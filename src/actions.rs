//! File-system actions triggered from the context menu: open in an editor, rename,
//! move to the recycle bin / trash, show the native properties dialog, compress to ZIP
//! and copy (used by drag & drop).

use std::fs;
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::process::Command;

/// Windows: do not flash a console window for the helper processes.
fn quiet_command(program: &str) -> Command {
    #[allow(unused_mut)]
    let mut command = Command::new(program);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        command.creation_flags(CREATE_NO_WINDOW);
    }
    command
}

/// Opens `path` in the platform's plain-text editor:
/// Notepad on Windows, TextEdit on macOS, the default handler on Linux.
pub fn open_in_editor(path: &Path) -> Result<(), String> {
    #[cfg(windows)]
    {
        quiet_command("notepad.exe")
            .arg(path)
            .spawn()
            .map(|_| ())
            .map_err(|e| format!("Could not start Notepad: {e}"))
    }
    #[cfg(target_os = "macos")]
    {
        quiet_command("open")
            .args(["-t"])
            .arg(path)
            .spawn()
            .map(|_| ())
            .map_err(|e| format!("Could not start the text editor: {e}"))
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        quiet_command("xdg-open")
            .arg(path)
            .spawn()
            .map(|_| ())
            .map_err(|e| format!("Could not open the file: {e}"))
    }
}

/// Opens `path` with the application the OS associates with it, the way a double-click
/// in Explorer / Finder does.
pub fn open_with_default(path: &Path) -> Result<(), String> {
    #[cfg(windows)]
    {
        // `explorer.exe <file>` runs the shell's default verb for it.
        quiet_command("explorer.exe")
            .arg(path)
            .spawn()
            .map(|_| ())
            .map_err(|e| format!("Could not open the file: {e}"))
    }
    #[cfg(target_os = "macos")]
    {
        quiet_command("open")
            .arg(path)
            .spawn()
            .map(|_| ())
            .map_err(|e| format!("Could not open the file: {e}"))
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        quiet_command("xdg-open")
            .arg(path)
            .spawn()
            .map(|_| ())
            .map_err(|e| format!("Could not open the file: {e}"))
    }
}

/// Shows the file properties dialog that the OS file manager uses.
///
/// Windows uses the Explorer property sheet, macOS the Finder info window. Linux has no
/// standard dialog, so callers should fall back to an in-app window
/// (see [`properties_supported`]).
pub fn show_properties(path: &Path) -> Result<(), String> {
    #[cfg(windows)]
    {
        use std::os::windows::ffi::OsStrExt;
        const SHOP_FILEPATH: u32 = 2;
        let path = path.to_path_buf();
        let wide: Vec<u16> = path
            .as_os_str()
            .encode_wide()
            .chain(std::iter::once(0))
            .collect();
        // The shell property sheet pumps its own message loop, so it runs on a worker
        // thread and keeps the main window responsive.
        std::thread::spawn(move || unsafe {
            sh_object_properties(0, SHOP_FILEPATH, wide.as_ptr(), std::ptr::null());
        });
        Ok(())
    }
    #[cfg(target_os = "macos")]
    {
        let script = format!(
            "tell application \"Finder\" to open information window of (POSIX file \"{}\" as alias)",
            path.to_string_lossy()
                .replace('\\', "\\\\")
                .replace('"', "\\\"")
        );
        quiet_command("osascript")
            .args(["-e", &script])
            .spawn()
            .map(|_| ())
            .map_err(|e| format!("Could not open the Finder info window: {e}"))
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        let _ = path;
        Err("no native properties dialog on this platform".to_owned())
    }
}

#[cfg(windows)]
#[link(name = "shell32")]
extern "system" {
    #[link_name = "SHObjectProperties"]
    fn sh_object_properties(
        hwnd: isize,
        object_type: u32,
        name: *const u16,
        page: *const u16,
    ) -> i32;
}

/// True when [`show_properties`] opens a native dialog on this OS.
pub const fn properties_supported() -> bool {
    cfg!(any(windows, target_os = "macos"))
}

/// Renames `path` to `new_name` inside its own directory.
pub fn rename(path: &Path, new_name: &str) -> Result<PathBuf, String> {
    let trimmed = new_name.trim();
    if trimmed.is_empty() {
        return Err("The name cannot be empty.".to_owned());
    }
    if trimmed.contains(['/', '\\']) {
        return Err("A name cannot contain slashes.".to_owned());
    }
    let Some(parent) = path.parent() else {
        return Err("This item cannot be renamed.".to_owned());
    };
    let target = parent.join(trimmed);
    if target == path {
        return Ok(target);
    }
    if target.exists() {
        return Err(format!("\"{trimmed}\" already exists."));
    }
    fs::rename(path, &target).map_err(|e| format!("Rename failed: {e}"))?;
    Ok(target)
}

/// Moves `path` to the recycle bin (Windows) or trash (macOS / Linux).
pub fn delete_to_trash(path: &Path) -> Result<(), String> {
    if !path.exists() {
        return Err("This item no longer exists.".to_owned());
    }
    trash::delete(path).map_err(|e| format!("Could not move to the trash: {e}"))
}

/// Copies `source` into the directory `target_dir`, keeping the original name and adding
/// a ` (2)`, ` (3)` … suffix when something with that name is already there.
/// Returns the path of the copy.
pub fn copy_into(source: &Path, target_dir: &Path) -> Result<PathBuf, String> {
    let name = source
        .file_name()
        .ok_or_else(|| "This item cannot be copied.".to_owned())?;
    let destination = unique_child(target_dir, &name.to_string_lossy());
    if source.is_dir() {
        copy_dir(source, &destination)?;
    } else {
        copy_file(source, &destination)?;
    }
    Ok(destination)
}

fn unique_child(dir: &Path, name: &str) -> PathBuf {
    let candidate = dir.join(name);
    if !candidate.exists() {
        return candidate;
    }
    let path = Path::new(name);
    let stem = path
        .file_stem()
        .map(|s| s.to_string_lossy().to_string())
        .unwrap_or_else(|| name.to_owned());
    let ext = path
        .extension()
        .map(|e| format!(".{}", e.to_string_lossy()))
        .unwrap_or_default();
    for index in 2..1000 {
        let candidate = dir.join(format!("{stem} ({index}){ext}"));
        if !candidate.exists() {
            return candidate;
        }
    }
    dir.join(format!("{stem} (copy){ext}"))
}

fn copy_file(from: &Path, to: &Path) -> Result<(), String> {
    fs::copy(from, to)
        .map(|_| ())
        .map_err(|e| format!("Copy of \"{}\" failed: {e}", from.display()))
}

fn copy_dir(from: &Path, to: &Path) -> Result<(), String> {
    fs::create_dir_all(to).map_err(|e| format!("Could not create \"{}\": {e}", to.display()))?;
    let read =
        fs::read_dir(from).map_err(|e| format!("Could not read \"{}\": {e}", from.display()))?;
    for entry in read.flatten() {
        let source = entry.path();
        let target = to.join(entry.file_name());
        let meta = match entry.metadata() {
            Ok(meta) => meta,
            Err(_) => continue,
        };
        if meta.is_symlink() {
            continue;
        }
        if meta.is_dir() {
            copy_dir(&source, &target)?;
        } else {
            copy_file(&source, &target)?;
        }
    }
    Ok(())
}

/// Name of the ZIP archive that [`compress`] would create for `path`.
pub fn archive_path(path: &Path) -> PathBuf {
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy().to_string())
        .unwrap_or_else(|| "archive".to_owned());
    let parent = path.parent().unwrap_or(Path::new("."));
    let mut candidate = parent.join(format!("{name}.zip"));
    let mut index = 2;
    while candidate.exists() {
        candidate = parent.join(format!("{name} ({index}).zip"));
        index += 1;
    }
    candidate
}

/// Compresses `path` (file or whole folder) into a ZIP archive next to it.
/// Returns the archive path. Call from a worker thread: it reads every byte.
pub fn compress(path: &Path) -> Result<PathBuf, String> {
    let archive = archive_path(path);
    let file = fs::File::create(&archive)
        .map_err(|e| format!("Could not create \"{}\": {e}", archive.display()))?;
    let mut zip = zip::ZipWriter::new(file);
    let options: zip::write::SimpleFileOptions = zip::write::SimpleFileOptions::default()
        .compression_method(zip::CompressionMethod::Deflated)
        .large_file(true);

    let base_name = path
        .file_name()
        .map(|n| n.to_string_lossy().to_string())
        .unwrap_or_default();

    let result = if path.is_dir() {
        zip.add_directory(format!("{base_name}/"), options)
            .map_err(|e| e.to_string())?;
        add_dir_recursive(&mut zip, path, &base_name, options)
    } else {
        add_file_entry(&mut zip, path, &base_name, options)
    };

    if let Err(error) = result {
        drop(zip);
        let _ = fs::remove_file(&archive);
        return Err(format!("Compression failed: {error}"));
    }
    zip.finish()
        .map_err(|e| format!("Could not finish the archive: {e}"))?;
    Ok(archive)
}

fn add_dir_recursive<W: Write + std::io::Seek>(
    zip: &mut zip::ZipWriter<W>,
    dir: &Path,
    prefix: &str,
    options: zip::write::SimpleFileOptions,
) -> Result<(), String> {
    let read =
        fs::read_dir(dir).map_err(|e| format!("Could not read \"{}\": {e}", dir.display()))?;
    for entry in read.flatten() {
        let path = entry.path();
        let name = entry.file_name().to_string_lossy().to_string();
        let relative = format!("{prefix}/{name}");
        let Ok(meta) = entry.metadata() else { continue };
        if meta.is_symlink() {
            continue;
        }
        if meta.is_dir() {
            zip.add_directory(format!("{relative}/"), options)
                .map_err(|e| e.to_string())?;
            add_dir_recursive(zip, &path, &relative, options)?;
        } else {
            add_file_entry(zip, &path, &relative, options)?;
        }
    }
    Ok(())
}

fn add_file_entry<W: Write + std::io::Seek>(
    zip: &mut zip::ZipWriter<W>,
    path: &Path,
    name: &str,
    options: zip::write::SimpleFileOptions,
) -> Result<(), String> {
    zip.start_file(name, options).map_err(|e| e.to_string())?;
    let mut file =
        fs::File::open(path).map_err(|e| format!("Could not open \"{}\": {e}", path.display()))?;
    let mut buffer = vec![0u8; 64 * 1024];
    loop {
        let read = file
            .read(&mut buffer)
            .map_err(|e| format!("Could not read \"{}\": {e}", path.display()))?;
        if read == 0 {
            break;
        }
        zip.write_all(&buffer[..read])
            .map_err(|e| format!("Could not write the archive: {e}"))?;
    }
    Ok(())
}

/// Opens the containing folder in the OS file manager with `path` selected where the
/// platform supports it.
pub fn reveal_in_file_manager(path: &Path) -> io::Result<()> {
    #[cfg(windows)]
    {
        quiet_command("explorer.exe")
            .arg(format!("/select,{}", path.display()))
            .spawn()?;
        Ok(())
    }
    #[cfg(target_os = "macos")]
    {
        quiet_command("open").args(["-R"]).arg(path).spawn()?;
        Ok(())
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        let dir = path.parent().unwrap_or(path);
        quiet_command("xdg-open").arg(dir).spawn()?;
        Ok(())
    }
}

/// Short metadata summary used by the in-app properties window on platforms without a
/// native dialog.
pub struct Details {
    pub name: String,
    pub location: String,
    pub kind: String,
    pub size: u64,
    pub files: u64,
    pub folders: u64,
    pub modified: Option<String>,
    pub readable: bool,
    pub writable: bool,
}

pub fn details(path: &Path, size: u64, files: u64, folders: u64) -> Details {
    let meta = fs::metadata(path).ok();
    let modified = meta
        .as_ref()
        .and_then(|m| m.modified().ok())
        .and_then(|time| {
            time.duration_since(std::time::UNIX_EPOCH)
                .ok()
                .map(|d| d.as_secs() as i64)
        })
        .map(format_unix_time);
    Details {
        name: path
            .file_name()
            .map(|n| n.to_string_lossy().to_string())
            .unwrap_or_else(|| path.to_string_lossy().to_string()),
        location: path
            .parent()
            .map(|p| p.to_string_lossy().to_string())
            .unwrap_or_default(),
        kind: if path.is_dir() {
            "Folder".to_owned()
        } else {
            path.extension()
                .and_then(|e| e.to_str())
                .map(|e| format!("{e} file"))
                .unwrap_or_else(|| "File".to_owned())
        },
        size,
        files,
        folders,
        modified,
        readable: meta.is_some(),
        writable: !path.exists()
            || fs::OpenOptions::new().write(true).open(path).is_ok()
            || path.is_dir(),
    }
}

/// Formats a Unix timestamp as `YYYY-MM-DD HH:MM` in the machine's local time.
pub fn format_unix_time(seconds: i64) -> String {
    #[cfg(unix)]
    {
        use std::os::raw::{c_char, c_int, c_long};
        #[repr(C)]
        struct Tm {
            tm_sec: c_int,
            tm_min: c_int,
            tm_hour: c_int,
            tm_mday: c_int,
            tm_mon: c_int,
            tm_year: c_int,
            tm_wday: c_int,
            tm_yday: c_int,
            tm_isdst: c_int,
            tm_gmtoff: c_long,
            tm_zone: *const c_char,
        }
        extern "C" {
            fn localtime_r(time: *const i64, out: *mut Tm) -> *mut Tm;
        }
        let mut tm = Tm {
            tm_sec: 0,
            tm_min: 0,
            tm_hour: 0,
            tm_mday: 0,
            tm_mon: 0,
            tm_year: 0,
            tm_wday: 0,
            tm_yday: 0,
            tm_isdst: 0,
            tm_gmtoff: 0,
            tm_zone: std::ptr::null(),
        };
        unsafe {
            if !localtime_r(&seconds, &mut tm).is_null() {
                return format!(
                    "{:04}-{:02}-{:02} {:02}:{:02}",
                    tm.tm_year + 1900,
                    tm.tm_mon + 1,
                    tm.tm_mday,
                    tm.tm_hour,
                    tm.tm_min
                );
            }
        }
    }
    #[cfg(windows)]
    {
        // Get-Date is only used when a properties window is opened, so the extra process
        // is acceptable and keeps this file free of a time crate.
        let script = format!(
            "[DateTimeOffset]::FromUnixTimeSeconds({seconds}).LocalDateTime.ToString('yyyy-MM-dd HH:mm')"
        );
        if let Ok(output) = quiet_command("powershell")
            .args(["-NoProfile", "-NonInteractive", "-Command", &script])
            .output()
        {
            let text = String::from_utf8_lossy(&output.stdout).trim().to_string();
            if !text.is_empty() {
                return text;
            }
        }
    }
    seconds.to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unique_names_never_collide() {
        let dir = std::env::temp_dir().join("foldersize-actions-test");
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("a.txt"), b"x").unwrap();
        assert_eq!(unique_child(&dir, "a.txt"), dir.join("a (2).txt"));
        fs::write(dir.join("a (2).txt"), b"x").unwrap();
        assert_eq!(unique_child(&dir, "a.txt"), dir.join("a (3).txt"));

        let dir_name = dir.join("folder");
        fs::create_dir_all(&dir_name).unwrap();
        assert_eq!(unique_child(&dir, "folder"), dir.join("folder (2)"));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn copy_dir_duplicates_contents() {
        let base = std::env::temp_dir().join("foldersize-copy-test");
        let _ = fs::remove_dir_all(&base);
        fs::create_dir_all(base.join("src/nested")).unwrap();
        fs::write(base.join("src/one.txt"), b"one").unwrap();
        fs::write(base.join("src/nested/two.txt"), b"two").unwrap();

        let copy = copy_into(&base.join("src"), &base).unwrap();
        assert_eq!(copy, base.join("src (2)"));
        assert_eq!(fs::read(copy.join("one.txt")).unwrap(), b"one");
        assert_eq!(fs::read(copy.join("nested/two.txt")).unwrap(), b"two");
        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn rename_rejects_slashes_and_empty_names() {
        let dir = std::env::temp_dir().join("foldersize-rename-test");
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let file = dir.join("old.txt");
        fs::write(&file, b"x").unwrap();

        assert!(rename(&file, "  ").is_err());
        assert!(rename(&file, "a/b.txt").is_err());
        let renamed = rename(&file, "new.txt").unwrap();
        assert_eq!(renamed, dir.join("new.txt"));
        assert!(renamed.exists());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn compress_creates_a_readable_archive() {
        let dir = std::env::temp_dir().join("foldersize-zip-test");
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join("data")).unwrap();
        fs::write(dir.join("data/note.txt"), b"hello zip").unwrap();

        let archive = compress(&dir.join("data")).unwrap();
        assert!(archive.exists(), "archive must exist");
        let file = fs::File::open(&archive).unwrap();
        let mut zip = zip::ZipArchive::new(file).unwrap();
        assert!(zip.len() >= 2);
        let mut text = String::new();
        zip.by_name("data/note.txt")
            .unwrap()
            .read_to_string(&mut text)
            .unwrap();
        assert_eq!(text, "hello zip");
        let _ = fs::remove_dir_all(&dir);
    }
}
