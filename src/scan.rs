//! Directory scanning: recursive size totals per folder, per-category byte totals and
//! flat directory listings. Everything here is independent of the UI so it can run on
//! worker threads.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::Mutex;

pub const CAT_COUNT: usize = 8;
pub const CATEGORIES: [&str; CAT_COUNT] = [
    "Documents",
    "Images",
    "Video",
    "Audio",
    "Code",
    "Archives",
    "System",
    "Other",
];

const MAX_DEPTH: u32 = 48;

#[derive(Clone, Copy, Debug, Default)]
pub struct Totals {
    pub size: u64,
    pub files: u64,
    pub cats: [u64; CAT_COUNT],
}

impl Totals {
    pub fn merge(&mut self, other: &Totals) {
        self.size += other.size;
        self.files += other.files;
        for (a, b) in self.cats.iter_mut().zip(other.cats.iter()) {
            *a += *b;
        }
    }

    fn add_file(&mut self, len: u64, cat: usize) {
        self.size += len;
        self.files += 1;
        self.cats[cat] += len;
    }

    /// Applies the difference between `old` and `new` to these totals.
    ///
    /// Used when one sub-tree is rescanned: its ancestors keep their previous totals,
    /// which would then disagree with the refreshed child, so the delta is added in.
    pub fn adjust_by(&mut self, old: &Totals, new: &Totals) {
        let delta = |o: u64, n: u64| n as i64 - o as i64;
        self.size = self.size.saturating_add_signed(delta(old.size, new.size));
        self.files = self.files.saturating_add_signed(delta(old.files, new.files));
        for (total, (o, n)) in self.cats.iter_mut().zip(old.cats.iter().zip(new.cats.iter())) {
            *total = total.saturating_add_signed(delta(*o, *n));
        }
    }

    /// Categories with a non-zero size, largest first.
    pub fn category_breakdown(&self) -> Vec<(usize, u64)> {
        let mut v: Vec<(usize, u64)> = self
            .cats
            .iter()
            .enumerate()
            .filter(|(_, size)| **size > 0)
            .map(|(i, size)| (i, *size))
            .collect();
        v.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(&b.0)));
        v
    }
}

#[derive(Clone)]
pub struct Entry {
    pub path: PathBuf,
    pub name: String,
    pub is_dir: bool,
    pub totals: Totals,
    /// False while the entry's size is still being computed.
    pub sized: bool,
}

/// Category index for a file extension (without the dot).
pub fn category_for_ext(ext: &str) -> usize {
    match ext.to_ascii_lowercase().as_str() {
        "pdf" | "doc" | "docx" | "xls" | "xlsx" | "ppt" | "pptx" | "txt" | "md" | "rtf" | "odt"
        | "ods" | "odp" | "csv" | "epub" | "hwp" | "hwpx" | "pages" | "numbers" | "key" | "tex" => {
            0
        }
        "png" | "jpg" | "jpeg" | "gif" | "bmp" | "webp" | "svg" | "ico" | "tif" | "tiff"
        | "heic" | "heif" | "psd" | "raw" | "cr2" | "nef" | "arw" | "ai" => 1,
        "mp4" | "mkv" | "avi" | "mov" | "wmv" | "flv" | "webm" | "m4v" | "mpg" | "mpeg" | "3gp" => {
            2
        }
        "mp3" | "wav" | "flac" | "aac" | "ogg" | "m4a" | "wma" | "opus" | "mid" | "aiff" => 3,
        "rs" | "c" | "h" | "cpp" | "hpp" | "cc" | "cs" | "java" | "kt" | "kts" | "py" | "js"
        | "jsx" | "ts" | "tsx" | "go" | "rb" | "php" | "swift" | "m" | "mm" | "sh" | "bash"
        | "zsh" | "ps1" | "bat" | "html" | "htm" | "css" | "scss" | "sass" | "less" | "json"
        | "xml" | "yml" | "yaml" | "toml" | "ini" | "sql" | "vue" | "svelte" | "lua" | "pl"
        | "dart" | "ex" | "exs" | "hs" | "scala" | "gradle" | "cmake" | "mk" | "diff" | "patch" => {
            4
        }
        "zip" | "rar" | "7z" | "tar" | "gz" | "bz2" | "xz" | "zst" | "iso" | "dmg" | "cab"
        | "tgz" | "lz4" => 5,
        "exe" | "dll" | "sys" | "msi" | "drv" | "so" | "dylib" | "bin" | "lib" | "obj" | "o"
        | "pdb" | "dat" | "cache" | "tmp" | "log" | "bak" | "lnk" | "app" | "plist" | "cfg"
        | "lock" | "class" | "jar" | "wasm" => 6,
        _ => 7,
    }
}

fn file_totals(path: &Path, len: u64) -> Totals {
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or_default()
        .to_owned();
    let mut t = Totals::default();
    t.add_file(len, category_for_ext(&ext));
    t
}

fn is_reparse_point(meta: &fs::Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x0400;
        meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0
    }
    #[cfg(not(windows))]
    {
        let _ = meta;
        false
    }
}

/// Recursive total of everything below `dir`. Symlinks and other reparse points are not
/// followed, so cycles cannot hang the scan.
pub fn dir_totals(dir: &Path, depth: u32) -> Totals {
    let mut totals = Totals::default();
    if depth > MAX_DEPTH {
        return totals;
    }
    let Ok(read) = fs::read_dir(dir) else {
        return totals;
    };
    for entry in read.flatten() {
        let Ok(meta) = entry.metadata() else { continue };
        if meta.is_symlink() || is_reparse_point(&meta) {
            continue;
        }
        let path = entry.path();
        if meta.is_dir() {
            totals.merge(&dir_totals(&path, depth + 1));
        } else {
            totals.merge(&file_totals(&path, meta.len()));
        }
    }
    totals
}

fn entry_of(dir_entry: &fs::DirEntry) -> Option<Entry> {
    let path = dir_entry.path();
    let name = dir_entry.file_name().to_string_lossy().into_owned();
    let meta = dir_entry.metadata().ok()?;
    if meta.is_symlink() || is_reparse_point(&meta) {
        // Keep the entry visible but do not walk into it (avoids cycles).
        let is_dir = meta.is_dir();
        return Some(Entry {
            path,
            name,
            is_dir,
            totals: Totals::default(),
            sized: true,
        });
    }
    if meta.is_dir() {
        Some(Entry {
            path: path.clone(),
            name,
            is_dir: true,
            totals: dir_totals(&path, 1),
            sized: true,
        })
    } else {
        Some(Entry {
            totals: file_totals(&path, meta.len()),
            path,
            name,
            is_dir: false,
            sized: true,
        })
    }
}

fn worker_count(items: usize) -> usize {
    let cores = std::thread::available_parallelism()
        .map(|n| n.get())
        .unwrap_or(4);
    cores.clamp(1, 16).min(items.max(1))
}

/// Lists `dir` in two passes so the UI can fill in immediately:
///
/// 1. every entry is announced with `sized == false` (name, kind only),
/// 2. each entry is sent again with `sized == true` and its recursive size.
///
/// Sub-trees are sized in parallel, one whole top-level sub-tree per worker.
pub fn list_dir_stream(dir: &Path, sink: &(dyn Fn(Entry) + Sync)) -> Result<(), String> {
    let read = fs::read_dir(dir).map_err(|e| e.to_string())?;
    let dirents: Vec<fs::DirEntry> = read.flatten().collect();
    if dirents.is_empty() {
        return Ok(());
    }

    for dirent in &dirents {
        let Ok(file_type) = dirent.file_type() else {
            continue;
        };
        sink(Entry {
            path: dirent.path(),
            name: dirent.file_name().to_string_lossy().into_owned(),
            is_dir: file_type.is_dir(),
            totals: Totals::default(),
            sized: false,
        });
    }

    let next = AtomicUsize::new(0);
    let workers = worker_count(dirents.len());
    std::thread::scope(|scope| {
        for _ in 0..workers {
            scope.spawn(|| loop {
                let i = next.fetch_add(1, Ordering::Relaxed);
                if i >= dirents.len() {
                    break;
                }
                if let Some(entry) = entry_of(&dirents[i]) {
                    sink(entry);
                }
            });
        }
    });

    Ok(())
}

/// One file found by [`collect_category_files`].
#[derive(Clone, Debug)]
pub struct FileHit {
    pub path: PathBuf,
    pub name: String,
    /// Folder of the file, relative to the scanned folder (for display).
    pub folder: String,
    pub size: u64,
}

/// Walks the sub-tree of `root` and reports files whose category is `cat`, largest first.
/// `sink` receives a fresh snapshot roughly every few hundred matches, so the caller can
/// show partial results; `cancel` stops the walk on the next directory entry.
pub fn collect_category_files(
    root: &Path,
    cat: usize,
    limit: usize,
    cancel: &AtomicBool,
    sink: &(dyn Fn(Vec<FileHit>) + Sync),
) {
    let found: Mutex<Vec<FileHit>> = Mutex::new(Vec::new());
    let progress = AtomicUsize::new(0);
    let mut subdirs: Vec<PathBuf> = Vec::new();

    // Files sitting directly in the inspected folder never belong to a sub-tree walk.
    if let Ok(read) = fs::read_dir(root) {
        for entry in read.flatten() {
            let Ok(meta) = entry.metadata() else { continue };
            if meta.is_symlink() || is_reparse_point(&meta) {
                continue;
            }
            let path = entry.path();
            if meta.is_dir() {
                subdirs.push(path);
                continue;
            }
            if let Some(hit) = hit_for(root, &path, meta.len(), cat) {
                if let Ok(mut list) = found.lock() {
                    list.push(hit);
                }
            }
        }
    }

    if subdirs.is_empty() {
        if !cancel.load(Ordering::Relaxed) {
            sink(sorted_snapshot(&found));
        }
        return;
    }

    let next = AtomicUsize::new(0);
    std::thread::scope(|scope| {
        for _ in 0..worker_count(subdirs.len()) {
            scope.spawn(|| loop {
                let i = next.fetch_add(1, Ordering::Relaxed);
                if i >= subdirs.len() || cancel.load(Ordering::Relaxed) {
                    break;
                }
                walk_category(root, &subdirs[i], cat, cancel, limit, &found, &progress);
                if !cancel.load(Ordering::Relaxed) {
                    sink(sorted_snapshot(&found));
                }
            });
        }
    });

    if !cancel.load(Ordering::Relaxed) {
        sink(sorted_snapshot(&found));
    }
}

fn sorted_snapshot(found: &Mutex<Vec<FileHit>>) -> Vec<FileHit> {
    let mut list = found.lock().map(|v| v.clone()).unwrap_or_default();
    list.sort_by_key(|h| std::cmp::Reverse(h.size));
    list
}

/// Builds a hit for  when it belongs to .
fn hit_for(root: &Path, path: &Path, size: u64, cat: usize) -> Option<FileHit> {
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or_default()
        .to_owned();
    if category_for_ext(&ext) != cat {
        return None;
    }
    let relative = path
        .strip_prefix(root)
        .unwrap_or(path)
        .to_string_lossy()
        .to_string();
    let folder = Path::new(&relative)
        .parent()
        .map(|p| p.to_string_lossy().to_string())
        .unwrap_or_default();
    Some(FileHit {
        path: path.to_path_buf(),
        name: path
            .file_name()
            .map(|n| n.to_string_lossy().to_string())
            .unwrap_or_default(),
        folder,
        size,
    })
}

fn walk_category(
    root: &Path,
    dir: &Path,
    cat: usize,
    cancel: &AtomicBool,
    limit: usize,
    found: &Mutex<Vec<FileHit>>,
    progress: &AtomicUsize,
) {
    if cancel.load(Ordering::Relaxed) {
        return;
    }
    let Ok(read) = fs::read_dir(dir) else {
        return;
    };
    let mut next_dirs: Vec<PathBuf> = Vec::new();
    for entry in read.flatten() {
        if cancel.load(Ordering::Relaxed) {
            return;
        }
        let Ok(meta) = entry.metadata() else { continue };
        if meta.is_symlink() || is_reparse_point(&meta) {
            continue;
        }
        let path = entry.path();
        if meta.is_dir() {
            next_dirs.push(path);
            continue;
        }
        let Some(hit) = hit_for(root, &path, meta.len(), cat) else {
            continue;
        };
        if let Ok(mut list) = found.lock() {
            list.push(hit);
            if list.len() > limit * 2 {
                list.sort_by_key(|h| std::cmp::Reverse(h.size));
                list.truncate(limit);
            }
        }
        progress.fetch_add(1, Ordering::Relaxed);
    }
    for sub in next_dirs {
        walk_category(root, &sub, cat, cancel, limit, found, progress);
    }
}

pub fn human_size(bytes: u64) -> String {
    const UNITS: [&str; 6] = ["B", "KB", "MB", "GB", "TB", "PB"];
    if bytes < 1024 {
        return format!("{bytes} B");
    }
    let mut value = bytes as f64;
    let mut unit = 0;
    while value >= 1024.0 && unit < UNITS.len() - 1 {
        value /= 1024.0;
        unit += 1;
    }
    if value < 10.0 {
        format!("{value:.1} {}", UNITS[unit])
    } else {
        format!("{value:.0} {}", UNITS[unit])
    }
}

pub fn human_count(n: u64) -> String {
    let s = n.to_string();
    let mut out = String::new();
    for (i, ch) in s.chars().enumerate() {
        if i > 0 && (s.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(ch);
    }
    out
}

/// Formats a 0..=1 fraction as a whole percentage, keeping tiny non-zero values visible.
pub fn pct_whole(frac: f32) -> String {
    if frac <= 0.0 {
        "0%".to_owned()
    } else if frac < 0.01 {
        "<1%".to_owned()
    } else {
        format!("{:.0}%", (frac * 100.0).min(100.0))
    }
}

/// Formats a 0..=1 fraction with one decimal.
pub fn pct_precise(frac: f32) -> String {
    if frac <= 0.0 {
        "0%".to_owned()
    } else if frac < 0.001 {
        "<0.1%".to_owned()
    } else {
        format!("{:.1}%", (frac * 100.0).min(100.0))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn adjust_by_applies_the_difference() {
        let old = Totals {
            size: 100,
            files: 2,
            cats: [10, 90, 0, 0, 0, 0, 0, 0],
        };
        let new = Totals {
            size: 400,
            files: 5,
            cats: [10, 150, 240, 0, 0, 0, 0, 0],
        };
        let mut ancestor = Totals {
            size: 1_000,
            files: 9,
            cats: [100, 400, 500, 0, 0, 0, 0, 0],
        };
        ancestor.adjust_by(&old, &new);
        assert_eq!(ancestor.size, 1_300);
        assert_eq!(ancestor.files, 12);
        assert_eq!(ancestor.cats[1], 460);
        assert_eq!(ancestor.cats[2], 740);
    }

    #[test]
    fn adjust_by_never_goes_below_zero() {
        let old = Totals {
            size: 500,
            files: 3,
            cats: [500, 0, 0, 0, 0, 0, 0, 0],
        };
        let new = Totals::default();
        let mut ancestor = Totals {
            size: 100,
            files: 1,
            cats: [100, 0, 0, 0, 0, 0, 0, 0],
        };
        ancestor.adjust_by(&old, &new);
        assert_eq!(ancestor.size, 0);
        assert_eq!(ancestor.files, 0);
        assert_eq!(ancestor.cats[0], 0);
    }

    #[test]
    fn sizes_are_human_readable() {
        assert_eq!(human_size(0), "0 B");
        assert_eq!(human_size(999), "999 B");
        assert_eq!(human_size(1024), "1.0 KB");
        assert_eq!(human_size(218_000), "213 KB");
        assert_eq!(human_size(1024 * 1024 * 1024), "1.0 GB");
    }

    #[test]
    fn extensions_map_to_categories() {
        assert_eq!(category_for_ext("pdf"), 0);
        assert_eq!(category_for_ext("PNG"), 1);
        assert_eq!(category_for_ext("rs"), 4);
        assert_eq!(category_for_ext("zip"), 5);
        assert_eq!(category_for_ext("dll"), 6);
        assert_eq!(category_for_ext("unknown"), 7);
    }

    #[test]
    fn category_scan_finds_files_in_the_root_and_in_subfolders() {
        let base = std::env::temp_dir().join("foldersize-category-test");
        let _ = fs::remove_dir_all(&base);
        fs::create_dir_all(base.join("nested")).unwrap();
        fs::write(base.join("direct.mp3"), vec![1u8; 100]).unwrap();
        fs::write(base.join("nested/deep.mp3"), vec![2u8; 300]).unwrap();
        fs::write(base.join("nested/skip.txt"), vec![3u8; 50]).unwrap();

        let results = Mutex::new(Vec::new());
        let cancel = AtomicBool::new(false);
        collect_category_files(&base, 3, 100, &cancel, &|files| {
            *results.lock().unwrap() = files;
        });
        let files = results.into_inner().unwrap();
        let names: Vec<&str> = files.iter().map(|f| f.name.as_str()).collect();
        assert_eq!(files.len(), 2, "expected both audio files, got {names:?}");
        assert_eq!(files[0].name, "deep.mp3", "largest first");
        assert!(names.contains(&"direct.mp3"));
        assert!(files[0].folder.ends_with("nested"));
        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn counts_use_thousand_separators() {
        assert_eq!(human_count(999), "999");
        assert_eq!(human_count(1234567), "1,234,567");
    }
}
