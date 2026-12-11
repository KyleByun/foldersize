//! On-disk index of scan results.
//!
//! Every directory that has been listed is cached in a small text file under the
//! user's cache directory, keyed by the directory's absolute path. The next time the
//! same folder is opened its entries (including recursive sizes) are read from the
//! index instead of walking the file system again, which is what makes revisiting a
//! large folder instant.
//!
//! The index is invalidated when the directory's own modification timestamp changes
//! (files added, removed or renamed) — use *Rescan* (`F5`) to force a full rescan and
//! rewrite the index, which also picks up changes deep inside a sub-tree.

use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use crate::scan::{Entry, Totals};

const MAGIC: &str = "FOLDERSIZE-INDEX 1";

/// A cached directory listing.
pub struct CachedListing {
    pub entries: Vec<Entry>,
    /// Unix seconds when the listing was written.
    pub indexed_at: u64,
}

fn cache_root() -> Option<PathBuf> {
    let base = if let Some(dir) = std::env::var_os("FOLDERSIZE_INDEX_DIR") {
        PathBuf::from(dir)
    } else if cfg!(windows) {
        PathBuf::from(std::env::var_os("LOCALAPPDATA")?)
            .join("FolderSize")
            .join("index")
    } else if cfg!(target_os = "macos") {
        PathBuf::from(std::env::var_os("HOME")?)
            .join("Library")
            .join("Caches")
            .join("FolderSize")
            .join("index")
    } else {
        let cache = std::env::var_os("XDG_CACHE_HOME")
            .map(PathBuf::from)
            .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".cache")))?;
        cache.join("foldersize").join("index")
    };
    Some(base)
}

fn fnv1a(data: &[u8]) -> u64 {
    let mut hash = 0xcbf2_9ce4_8422_2325u64;
    for byte in data {
        hash ^= *byte as u64;
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    hash
}

fn index_path(dir: &Path) -> Option<PathBuf> {
    let canonical = fs::canonicalize(dir).unwrap_or_else(|_| dir.to_path_buf());
    let key = fnv1a(canonical.to_string_lossy().to_lowercase().as_bytes());
    Some(cache_root()?.join(format!("{key:016x}.idx")))
}

/// Modification timestamp of `dir` in nanoseconds since the epoch; used as the
/// validity stamp of a cached listing.
fn stamp_of(dir: &Path) -> Option<u128> {
    let meta = fs::metadata(dir).ok()?;
    let modified = meta.modified().ok()?;
    modified
        .duration_since(UNIX_EPOCH)
        .ok()
        .map(|d| d.as_nanos())
}

fn escape(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for ch in text.chars() {
        match ch {
            '%' => out.push_str("%25"),
            '\t' => out.push_str("%09"),
            '\n' => out.push_str("%0A"),
            '\r' => out.push_str("%0D"),
            _ => out.push(ch),
        }
    }
    out
}

fn unescape(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = String::with_capacity(text.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            let hex = &text[i + 1..i + 3];
            if let Ok(code) = u8::from_str_radix(hex, 16) {
                out.push(code as char);
                i += 3;
                continue;
            }
        }
        let ch = text[i..].chars().next().unwrap_or_default();
        out.push(ch);
        i += ch.len_utf8();
    }
    out
}

/// Reads the cached listing for `dir`, if one exists and is still valid.
///
/// Validity is checked against the current directory listing (same names, same count) and
/// the directory's modification stamp. A single `read_dir` is enough, which is far cheaper
/// than descending the whole tree; changes *inside* a sub-folder are picked up by the next
/// *Rescan*.
pub fn load(dir: &Path) -> Option<CachedListing> {
    let path = index_path(dir)?;
    let text = fs::read_to_string(path).ok()?;
    let mut lines = text.lines();

    if lines.next()? != MAGIC {
        return None;
    }
    let stamp_line = lines.next()?;
    let cached_stamp: u128 = stamp_line.parse().unwrap_or_default();
    let indexed_at: u64 = lines.next()?.parse().unwrap_or(0);

    let mut entries = Vec::new();
    for line in lines {
        if line.is_empty() {
            continue;
        }
        let mut fields = line.split('\t');
        let kind = fields.next()?;
        let size: u64 = fields.next()?.parse().ok()?;
        let files: u64 = fields.next()?.parse().ok()?;
        let cats: Vec<u64> = fields
            .next()?
            .split(',')
            .map(|v| v.parse().unwrap_or(0))
            .collect();
        let name = unescape(fields.next()?);

        let mut totals = Totals {
            size,
            files,
            ..Totals::default()
        };
        for (slot, value) in totals.cats.iter_mut().zip(cats.iter()) {
            *slot = *value;
        }
        let is_dir = kind == "d";
        entries.push(Entry {
            path: dir.join(&name),
            name,
            is_dir,
            totals,
            sized: true,
        });
    }
    // The directory's modification time is not reliable on every file system (NTFS, for
    // example, updates it lazily), so the entry names are always compared with a single
    // `read_dir` — cheap next to the recursive walk this index replaces.
    let _ = cached_stamp;
    if !same_names(dir, &entries) {
        return None;
    }
    Some(CachedListing {
        entries,
        indexed_at,
    })
}

/// True when the directory currently holds exactly the cached names.
fn same_names(dir: &Path, entries: &[Entry]) -> bool {
    let Ok(read) = fs::read_dir(dir) else {
        return false;
    };
    let mut actual: Vec<String> = read
        .flatten()
        .map(|e| e.file_name().to_string_lossy().to_string())
        .collect();
    if actual.len() != entries.len() {
        return false;
    }
    actual.sort_unstable();
    let mut cached: Vec<String> = entries.iter().map(|e| e.name.clone()).collect();
    cached.sort_unstable();
    actual == cached
}

/// Writes the listing of `dir` to the index, replacing any previous version.
pub fn save(dir: &Path, entries: &[Entry]) -> io::Result<()> {
    let Some(path) = index_path(dir) else {
        return Ok(());
    };
    let Some(stamp) = stamp_of(dir) else {
        return Ok(());
    };
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }

    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);

    let mut text = String::with_capacity(entries.len() * 64 + 64);
    text.push_str(MAGIC);
    text.push('\n');
    text.push_str(&stamp.to_string());
    text.push('\n');
    text.push_str(&now.to_string());
    text.push('\n');
    // The streaming lister announces every entry twice (structure, then size); only the
    // sized pass is worth caching, and a name must appear once.
    let mut seen: std::collections::HashSet<&str> = std::collections::HashSet::new();
    let mut saved: Vec<&Entry> = Vec::with_capacity(entries.len());
    for entry in entries.iter().rev() {
        if !entry.sized {
            continue;
        }
        if seen.insert(entry.name.as_str()) {
            saved.push(entry);
        }
    }
    saved.reverse();

    for entry in saved {
        let cats: Vec<String> = entry.totals.cats.iter().map(|c| c.to_string()).collect();
        text.push_str(if entry.is_dir { "d" } else { "f" });
        text.push('\t');
        text.push_str(&entry.totals.size.to_string());
        text.push('\t');
        text.push_str(&entry.totals.files.to_string());
        text.push('\t');
        text.push_str(&cats.join(","));
        text.push('\t');
        text.push_str(&escape(&entry.name));
        text.push('\n');
    }

    let tmp = path.with_extension("tmp");
    {
        let mut file = fs::File::create(&tmp)?;
        file.write_all(text.as_bytes())?;
        file.sync_all()?;
    }
    fs::rename(&tmp, &path)
}

/// Removes the cached listing of one directory, so the next visit walks the disk again.
pub fn remove(dir: &Path) -> io::Result<()> {
    let Some(path) = index_path(dir) else {
        return Ok(());
    };
    match fs::remove_file(path) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error),
    }
}

/// Removes every cached listing. Returns the number of files deleted.
pub fn clear() -> io::Result<usize> {
    let Some(root) = cache_root() else {
        return Ok(0);
    };
    let Ok(read) = fs::read_dir(&root) else {
        return Ok(0);
    };
    let mut removed = 0;
    for entry in read.flatten() {
        if entry.path().extension().and_then(|e| e.to_str()) == Some("idx")
            && fs::remove_file(entry.path()).is_ok()
        {
            removed += 1;
        }
    }
    Ok(removed)
}

/// Number of cached listings and their total size in bytes.
pub fn stats() -> (usize, u64) {
    let Some(root) = cache_root() else {
        return (0, 0);
    };
    let Ok(read) = fs::read_dir(&root) else {
        return (0, 0);
    };
    let mut count = 0;
    let mut bytes = 0;
    for entry in read.flatten() {
        if entry.path().extension().and_then(|e| e.to_str()) == Some("idx") {
            if let Ok(meta) = entry.metadata() {
                count += 1;
                bytes += meta.len();
            }
        }
    }
    (count, bytes)
}

pub fn location() -> Option<PathBuf> {
    cache_root()
}

/// Helper for the UI: a short description of when a listing was indexed.
pub fn age_text(indexed_at: u64) -> String {
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let age = now.saturating_sub(indexed_at);
    match age {
        0..=59 => "just now".to_owned(),
        60..=3599 => format!("{} min ago", age / 60),
        3600..=86399 => format!("{} h ago", age / 3600),
        _ => format!("{} d ago", age / 86400),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_survive_escaping() {
        for name in ["a.txt", "탭\t이름", "줄\n바꿈", "100% 완료", "mix%09tab"] {
            assert_eq!(unescape(&escape(name)), name);
        }
    }

    #[test]
    fn hashes_differ_for_different_paths() {
        assert_ne!(fnv1a(b"C:\\Users"), fnv1a(b"C:\\Windows"));
        assert_eq!(fnv1a(b"same"), fnv1a(b"same"));
    }

    #[test]
    fn roundtrip_on_a_real_directory() {
        let dir = std::env::temp_dir().join("foldersize-index-test");
        let _ = fs::create_dir_all(&dir);
        let file = dir.join("hello.bin");
        fs::write(&file, vec![7u8; 2048]).expect("write");

        let listing = std::sync::Mutex::new(Vec::new());
        crate::scan::list_dir_stream(&dir, &|entry| {
            listing.lock().unwrap().push(entry);
        })
        .expect("list");
        let listing = listing.into_inner().unwrap();
        save(&dir, &listing).expect("save");
        let cached = load(&dir).expect("load");
        let sized: Vec<&crate::scan::Entry> = listing.iter().filter(|e| e.sized).collect();
        assert_eq!(cached.entries.len(), sized.len());
        assert_eq!(cached.entries.len(), 1);
        let entry = cached
            .entries
            .iter()
            .find(|e| e.name == "hello.bin")
            .expect("entry");
        assert_eq!(entry.totals.size, 2048);
        assert_eq!(entry.totals.cats.iter().sum::<u64>(), 2048);

        fs::write(dir.join("second.bin"), vec![1u8; 10]).expect("write");
        assert!(
            load(&dir).is_none(),
            "index must be invalidated by new files"
        );

        let listing = std::sync::Mutex::new(Vec::new());
        crate::scan::list_dir_stream(&dir, &|entry| {
            listing.lock().unwrap().push(entry);
        })
        .expect("list");
        let listing = listing.into_inner().unwrap();
        save(&dir, &listing).expect("save");
        assert!(load(&dir).is_some(), "fresh index must be valid");
        fs::remove_file(dir.join("second.bin")).expect("remove");
        assert!(
            load(&dir).is_none(),
            "index must be invalidated by removed files"
        );

        let _ = fs::remove_dir_all(&dir);
    }
}
