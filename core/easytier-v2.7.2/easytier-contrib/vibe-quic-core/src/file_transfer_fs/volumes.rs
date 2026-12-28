//! Called by the directory-listing disk worker. Don't cache removable drives or
//! follow shortcuts that are left behind when a volume has been ejected.
use serde_json::{Value, json};
use std::path::{Path, PathBuf};

#[cfg(any(target_os = "linux", target_os = "android", target_vendor = "apple"))]
fn disk_space(path: &Path) -> Option<(u64, u64)> {
    use std::ffi::CString;
    use std::os::unix::ffi::OsStrExt;
    let name = CString::new(path.as_os_str().as_bytes()).ok()?;
    let mut info = std::mem::MaybeUninit::<libc::statvfs>::uninit();
    // SAFETY: name is NUL terminated and the output is read only on success.
    let info = unsafe {
        if libc::statvfs(name.as_ptr(), info.as_mut_ptr()) != 0 {
            return None;
        }
        info.assume_init()
    };
    let unit = if info.f_frsize == 0 {
        info.f_bsize
    } else {
        info.f_frsize
    } as u64;
    let total = (info.f_blocks as u64).saturating_mul(unit);
    // Exclude reserved blocks, matching the caller-visible Windows value.
    let available = (info.f_bavail as u64).saturating_mul(unit);
    (total > 0 && available <= total).then_some((total, available))
}

#[cfg(not(any(target_os = "linux", target_os = "android", target_vendor = "apple")))]
fn disk_space(_: &Path) -> Option<(u64, u64)> {
    None
}

#[cfg(target_os = "linux")]
fn linux_mount(line: &str) -> Option<PathBuf> {
    // Field 5 is the mount point in this process's mount namespace. Decode
    // escaped backslashes last, so a literal "\040" stays literal.
    let (fields, mount) = line.split_once(" - ")?;
    // Do not follow automount triggers during a directory listing. Hide
    // kernel control mounts even if they are nested below /mnt or /media.
    match mount.split_ascii_whitespace().next()? {
        "autofs" | "binfmt_misc" | "bpf" | "cgroup" | "cgroup2" | "configfs" | "debugfs"
        | "devpts" | "devtmpfs" | "efivarfs" | "fuse.gvfsd-fuse" | "fuse.portal" | "hugetlbfs"
        | "mqueue" | "nsfs" | "overlay" | "proc" | "pstore" | "rpc_pipefs" | "securityfs"
        | "sysfs" | "tracefs" => return None,
        _ => {}
    }
    let raw = fields.split_ascii_whitespace().nth(4)?;
    let path = PathBuf::from(
        raw.replace("\\040", " ")
            .replace("\\011", "\t")
            .replace("\\012", "\n")
            .replace("\\134", "\\"),
    );
    let external = ["/media", "/run/media", "/mnt"]
        .iter()
        .any(|base| path.starts_with(base));
    (external
        && !path
            .components()
            .any(|c| c == std::path::Component::ParentDir))
    .then_some(path)
}

#[cfg(target_os = "linux")]
fn mounted_volumes() -> Vec<PathBuf> {
    let Ok(mounts) = std::fs::read("/proc/self/mountinfo") else {
        return Vec::new();
    };
    mounts
        .split(|&b| b == b'\n')
        .filter_map(|line| linux_mount(std::str::from_utf8(line).ok()?))
        .collect()
}

#[cfg(target_os = "macos")]
fn mounted_volumes() -> Vec<PathBuf> {
    use std::os::unix::fs::MetadataExt;
    let base = Path::new("/Volumes");
    let (Ok(parent), Ok(entries)) = (base.metadata(), base.read_dir()) else {
        return Vec::new();
    };
    entries
        .flatten()
        .filter_map(|entry| {
            if entry.file_name().to_str()?.starts_with('.') {
                return None;
            }
            let meta = entry.metadata().ok()?;
            // A mount crosses devices. Finder aliases and stale directories do not.
            (meta.is_dir() && meta.dev() != parent.dev()).then(|| entry.path())
        })
        .collect()
}

#[cfg(not(any(target_os = "linux", target_os = "macos")))]
fn mounted_volumes() -> Vec<PathBuf> {
    Vec::new()
}

pub(super) fn list_unix_roots_json(home: PathBuf) -> Vec<Value> {
    let mut paths = mounted_volumes();
    paths.sort();
    paths.dedup();
    let mut rows = Vec::new();
    let mut add = |label: &str, path: &Path| {
        let Some(name) = path.to_str() else { return };
        if !path.is_absolute() || !path.is_dir() {
            return;
        }
        let mut row = json!({"path": name, "label": label});
        if let Some((total, available)) = disk_space(path) {
            row["total_bytes"] = total.into();
            row["free_bytes"] = available.into();
        }
        rows.push(row);
    };
    let root = Path::new("/");
    add("/", root);
    if home != root {
        add("Home", &home);
    }
    for path in paths {
        if path == home || path.is_symlink() {
            continue;
        }
        if let Some(label) = path.file_name().and_then(|name| name.to_str()) {
            add(label, &path);
        }
    }
    rows
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(any(target_os = "linux", target_os = "macos"))]
    #[test]
    fn available_space_uses_real_blocks_and_distinguishes_missing_paths() {
        let temp = std::env::temp_dir();
        let (total, available) = disk_space(&temp).unwrap();
        assert!(total > 0 && available <= total);
        assert_eq!(
            disk_space(&temp.join(format!("absent-vv-disk-{}", std::process::id()))),
            None
        );
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn mount_points_are_component_filtered_and_decoded_once() {
        let mount = |p: &str| linux_mount(&format!("31 22 8:1 / {p} rw - ext4 /dev/test rw"));
        for kind in ["proc", "sysfs", "autofs", "overlay", "fuse.portal"] {
            let line = format!("31 22 8:1 / /mnt/hidden rw shared:2 - {kind} none rw");
            assert!(linux_mount(&line).is_none());
        }
        assert_eq!(
            mount(r"/media/u/My\040drive"),
            Some("/media/u/My drive".into())
        );
        assert_eq!(
            mount(r"/run/media/u/a\134040b"),
            Some(r"/run/media/u/a\040b".into())
        );
        assert_eq!(mount("/mnt/备份"), Some("/mnt/备份".into()));
        for p in [
            "relative",
            "/media-backup/d",
            "/media/../tmp",
            "/sys",
            "/proc",
        ] {
            assert!(mount(p).is_none());
        }
    }
}
