//! Enumerates mounted drives/volumes with their total and free space.
//! Uses `sysinfo`, which implements this per platform (Windows volumes, macOS mounts,
//! Linux mount points).

use std::path::{Path, PathBuf};

#[derive(Clone, Debug)]
pub struct Drive {
    /// Short name shown in the UI ("C:", "/", "/home").
    pub label: String,
    /// Mount point the UI opens when the row is clicked.
    pub mount: PathBuf,
    pub total: u64,
    pub free: u64,
}

impl Drive {
    pub fn used(&self) -> u64 {
        self.total.saturating_sub(self.free)
    }

    pub fn used_fraction(&self) -> f32 {
        if self.total == 0 {
            0.0
        } else {
            self.used() as f32 / self.total as f32
        }
    }
}

fn is_pseudo_mount(path: &Path) -> bool {
    let text = path.to_string_lossy();
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        const PSEUDO: [&str; 7] = [
            "/proc",
            "/sys",
            "/dev",
            "/run",
            "/snap",
            "/var/lib/docker",
            "/var/lib/snapd",
        ];
        if PSEUDO.iter().any(|p| text == *p) {
            return true;
        }
        if text.starts_with("/proc/") || text.starts_with("/sys/") || text.starts_with("/dev/") {
            return true;
        }
    }
    let _ = &text;
    false
}

fn label_for(mount: &Path, volume_name: Option<&str>) -> String {
    let mount_text = mount.to_string_lossy().to_string();
    #[cfg(windows)]
    {
        let short = mount_text.trim_end_matches(['\\', '/']).to_string();
        match volume_name {
            Some(name) if !name.trim().is_empty() && !name.eq_ignore_ascii_case(&short) => {
                format!("{short} ({})", name.trim())
            }
            _ => short,
        }
    }
    #[cfg(not(windows))]
    {
        let _ = volume_name;
        if mount_text == "/" {
            "Root (/)".to_owned()
        } else {
            mount_text.clone()
        }
    }
}

pub fn list() -> Vec<Drive> {
    let mut drives = Vec::new();
    let disks = sysinfo::Disks::new_with_refreshed_list();
    for disk in &disks {
        let total = disk.total_space();
        if total == 0 {
            continue;
        }
        let mount = disk.mount_point();
        if is_pseudo_mount(mount) {
            continue;
        }
        let volume_name = disk.name().to_str();
        drives.push(Drive {
            label: label_for(mount, volume_name),
            mount: mount.to_path_buf(),
            total,
            free: disk.available_space(),
        });
    }
    drives.sort_by_key(|d| d.label.to_lowercase());
    drives
}
