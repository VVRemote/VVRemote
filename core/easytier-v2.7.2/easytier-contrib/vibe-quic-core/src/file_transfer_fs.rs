//! Host filesystem helpers, drive & common-folder discovery, recursive directory tree walk,
//! `O(1)` head/tail SHA-256 source fingerprinting, and atomic staging commit for `vsp.file.v1`.

use std::collections::VecDeque;
use std::fs::{self, File};
use std::io::{Read, Seek, SeekFrom};
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, RwLock};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use dashmap::DashMap;
use serde::{Deserialize, Serialize};
use serde_json::json;
use sha2::{Digest, Sha256};

use crate::crypto_pair::hex_encode;
use crate::file_transfer::{
    ERR_CODE_DISK_IO, ERR_CODE_PERMISSION, ERR_CODE_SOURCE_DELETED, ERR_CODE_SOURCE_MODIFIED,
    NOTICE_KIND_PROGRESS,
};

const FINGERPRINT_SAMPLE_BYTES: usize = 64 * 1024;
const MAX_WALK_ENTRIES: usize = 12_000;
const STALE_PART_TTL: Duration = Duration::from_secs(24 * 3600);

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HostFileNotice {
    pub transfer_id: u64,
    pub kind: u32,
    pub is_folder: bool,
    pub title: String,
    pub saved_path: String,
    pub folder_path: String,
    pub done_bytes: u64,
    pub total_bytes: u64,
    pub done_files: u32,
    pub total_files: u32,
}

#[derive(Debug, Clone)]
pub struct HostPushOfferRecord {
    pub offer_id: u64,
    pub peer_ed25519: Option<[u8; 32]>,
    pub items: Vec<PathBuf>,
    pub title: String,
    pub is_folder: bool,
    pub total_bytes: u64,
    pub file_count: u32,
}

pub struct HostFileHub {
    default_dir: RwLock<Option<PathBuf>>,
    notices: Mutex<VecDeque<HostFileNotice>>,
    pub(crate) offers: DashMap<u64, HostPushOfferRecord>,
    next_id: AtomicU64,
}

impl Default for HostFileHub {
    fn default() -> Self {
        Self {
            default_dir: RwLock::new(None),
            notices: Mutex::new(VecDeque::with_capacity(128)),
            offers: DashMap::new(),
            next_id: AtomicU64::new(1),
        }
    }
}

impl HostFileHub {
    pub fn set_default_dir(&self, path: Option<PathBuf>) {
        if let Ok(mut guard) = self.default_dir.write() {
            *guard = path;
        }
    }

    pub fn effective_default_dir(&self) -> PathBuf {
        if let Ok(guard) = self.default_dir.read()
            && let Some(ref p) = *guard
            && !p.as_os_str().is_empty()
        {
            return p.clone();
        }
        os_default_downloads_dir()
    }

    pub fn push_notice(&self, notice: HostFileNotice) {
        let mut q = self.notices.lock().unwrap();
        if notice.kind == NOTICE_KIND_PROGRESS
            && let Some(back) = q.back_mut()
            && back.kind == NOTICE_KIND_PROGRESS
            && back.transfer_id == notice.transfer_id
        {
            *back = notice;
            return;
        }
        if q.len() >= 128 {
            q.pop_front();
        }
        q.push_back(notice);
    }

    pub fn pop_notice(&self) -> Option<HostFileNotice> {
        self.notices.lock().unwrap().pop_front()
    }

    pub fn next_transfer_id(&self) -> u64 {
        self.next_id.fetch_add(1, Ordering::Relaxed)
    }
}

pub(crate) fn now_unix_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64
}

pub(crate) fn system_time_ms(st: std::io::Result<SystemTime>) -> u64 {
    st.ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map_or(0, |d| d.as_millis() as u64)
}

fn os_user_home_dir() -> PathBuf {
    #[cfg(windows)]
    {
        if let Some(p) = std::env::var_os("USERPROFILE") {
            return PathBuf::from(p);
        }
    }
    if let Some(p) = std::env::var_os("HOME") {
        return PathBuf::from(p);
    }
    std::env::temp_dir()
}

#[cfg(windows)]
fn known_folder(name: &str) -> Option<PathBuf> {
    use std::ffi::{OsString, c_void};
    use std::os::windows::ffi::OsStringExt;

    #[repr(C)]
    struct Guid(u32, u16, u16, [u8; 8]);
    #[link(name = "shell32")]
    unsafe extern "system" {
        fn SHGetKnownFolderPath(id: *const Guid, flags: u32, token: *mut c_void, out: *mut *mut u16) -> i32;
    }
    #[link(name = "ole32")]
    unsafe extern "system" { fn CoTaskMemFree(p: *mut c_void); }

    // Use the interactive user's shell folders, including redirected and OneDrive paths.
    let id = match name {
        "Desktop" => Guid(0xb4bfcc3a, 0xdb2c, 0x424c, [0xb0,0x29,0x7f,0xe9,0x9a,0x87,0xc6,0x41]),
        "Downloads" => Guid(0x374de290, 0x123f, 0x4565, [0x91,0x64,0x39,0xc4,0x92,0x5e,0x46,0x7b]),
        "Documents" => Guid(0xfdd39ad0, 0x238f, 0x46af, [0xad,0xb4,0x6c,0x85,0x48,0x03,0x69,0xc7]),
        _ => return None,
    };
    let mut p = std::ptr::null_mut();
    // SAFETY: Windows returns a CoTaskMem-allocated, terminated UTF-16 string on success.
    unsafe {
        let hr = SHGetKnownFolderPath(&id, 0, std::ptr::null_mut(), &mut p);
        if p.is_null() { return None; }
        let result = (hr >= 0).then(|| {
            let mut n = 0;
            while *p.add(n) != 0 { n += 1; }
            PathBuf::from(OsString::from_wide(std::slice::from_raw_parts(p, n)))
        });
        CoTaskMemFree(p.cast());
        result
    }
}

fn user_folder(name: &str) -> PathBuf {
    #[cfg(windows)]
    if let Some(path) = known_folder(name) { return path; }
    os_user_home_dir().join(name)
}

pub fn os_default_downloads_dir() -> PathBuf {
    let dl = user_folder("Downloads");
    if dl.is_dir() { dl } else { os_user_home_dir() }
}

/// Validates and normalizes a relative path (`"FolderA/sub/file.txt"`), preserving subfolder
/// hierarchy while strictly rejecting `..`, `.`, drive roots, leading `/`, colons, and control chars.
pub fn sanitize_relative_transfer_path(raw: &str) -> Option<PathBuf> {
    let normalized = raw.trim().replace('\\', "/");
    if normalized.is_empty() || normalized.starts_with('/') || normalized.contains('\0') {
        return None;
    }
    let mut out = PathBuf::new();
    let mut count = 0usize;
    for part in normalized.split('/') {
        if part.is_empty() || part == "." || part == ".." || part.contains(':') {
            return None;
        }
        if part.chars().any(|c| (c as u32) < 0x20) {
            return None;
        }
        if let Some(Component::Normal(os)) = Path::new(part).components().next() {
            out.push(os);
            count += 1;
        } else {
            return None;
        }
    }
    (count > 0).then_some(out)
}

/// Computes `(size_bytes, mtime_unix_ms, head_64k_tail_64k_sha256)` in `O(1)` (`<= 128 KiB` read).
pub fn compute_file_fingerprint(path: &Path) -> Result<(u64, u64, [u8; 32]), u64> {
    open_fingerprinted_file(path).map(|(_, size, mtime_ms, fp)| (size, mtime_ms, fp))
}

/// Retain the handle used to sample the file, so a transfer cannot accidentally
/// concatenate data from different files when the source path is replaced.
pub(crate) fn open_fingerprinted_file(path: &Path) -> Result<(File, u64, u64, [u8; 32]), u64> {
    let meta = match fs::symlink_metadata(path) {
        Ok(m) => m,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Err(ERR_CODE_SOURCE_DELETED),
        Err(_) => return Err(ERR_CODE_DISK_IO),
    };
    if !meta.file_type().is_file() || meta.file_type().is_symlink() {
        return Err(ERR_CODE_SOURCE_DELETED);
    }
    let size = meta.len();
    let mtime_ms = system_time_ms(meta.modified());

    let mut file = File::open(path).map_err(|e| {
        if e.kind() == std::io::ErrorKind::NotFound {
            ERR_CODE_SOURCE_DELETED
        } else {
            ERR_CODE_DISK_IO
        }
    })?;

    let mut hasher = Sha256::new();
    hasher.update(b"VSP-FP1");
    hasher.update(size.to_le_bytes());
    hasher.update(mtime_ms.to_le_bytes());

    let head_len = size.min(FINGERPRINT_SAMPLE_BYTES as u64) as usize;
    if head_len > 0 {
        let mut head = vec![0u8; head_len];
        file.read_exact(&mut head)
            .map_err(|_| ERR_CODE_SOURCE_MODIFIED)?;
        hasher.update(&head);
    }
    if size > FINGERPRINT_SAMPLE_BYTES as u64 {
        file.seek(SeekFrom::Start(size - (FINGERPRINT_SAMPLE_BYTES as u64)))
            .map_err(|_| ERR_CODE_SOURCE_MODIFIED)?;
        let mut tail = vec![0u8; FINGERPRINT_SAMPLE_BYTES];
        file.read_exact(&mut tail)
            .map_err(|_| ERR_CODE_SOURCE_MODIFIED)?;
        hasher.update(&tail);
    }

    let after = file.metadata().map_err(|_| ERR_CODE_SOURCE_DELETED)?;
    if after.len() != size || system_time_ms(after.modified()) != mtime_ms {
        return Err(ERR_CODE_SOURCE_MODIFIED);
    }
    let digest = hasher.finalize();
    let mut fp = [0u8; 32];
    fp.copy_from_slice(&digest);
    Ok((file, size, mtime_ms, fp))
}

#[cfg(windows)]
fn list_windows_drives_json() -> Vec<serde_json::Value> {
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetLogicalDrives() -> u32;
        fn GetDiskFreeSpaceExW(
            lpDirectoryName: *const u16,
            lpFreeBytesAvailableToCaller: *mut u64,
            lpTotalNumberOfBytes: *mut u64,
            lpTotalNumberOfFreeBytes: *mut u64,
        ) -> i32;
    }
    let mask = unsafe { GetLogicalDrives() };
    let mut out = Vec::new();
    for bit in 0..26u32 {
        if (mask & (1u32 << bit)) == 0 {
            continue;
        }
        let letter = (b'A' + bit as u8) as char;
        let root_str = format!("{letter}:\\");
        let wide: Vec<u16> = root_str.encode_utf16().chain(std::iter::once(0)).collect();
        let mut avail = 0u64;
        let mut total = 0u64;
        let mut free_all = 0u64;
        let ok = unsafe {
            GetDiskFreeSpaceExW(wide.as_ptr(), &mut avail, &mut total, &mut free_all) != 0
        };
        if ok || Path::new(&root_str).is_dir() {
            out.push(json!({
                "label": format!("{letter}:"),
                "path": root_str,
                "total_bytes": total,
                "free_bytes": avail,
            }));
        }
    }
    out
}

#[cfg(not(windows))]
fn query_unix_fs_space(path: &Path) -> (u64, u64) {
    #[cfg(any(target_os = "linux", target_os = "android", target_vendor = "apple"))]
    {
        use std::ffi::CString;
        use std::os::unix::ffi::OsStrExt;
        let Ok(c_path) = CString::new(path.as_os_str().as_bytes()) else {
            return (0, 0);
        };
        let mut stat: libc::statvfs = unsafe { std::mem::zeroed() };
        if unsafe { libc::statvfs(c_path.as_ptr(), &mut stat) } == 0 {
            let block_size = if stat.f_frsize > 0 {
                stat.f_frsize as u64
            } else {
                stat.f_bsize as u64
            };
            let total = (stat.f_blocks as u64).saturating_mul(block_size);
            let free = (stat.f_bavail as u64).saturating_mul(block_size);
            return (total, free);
        }
        (0, 0)
    }
    #[cfg(not(any(target_os = "linux", target_os = "android", target_vendor = "apple")))]
    {
        let _ = path;
        (0, 0)
    }
}

#[cfg(not(windows))]
fn unescape_proc_mount_field(raw: &str) -> String {
    let bytes = raw.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'\\'
            && i + 3 < bytes.len()
            && bytes[i + 1..i + 4].iter().all(|b| (b'0'..=b'7').contains(b))
        {
            let oct = (bytes[i + 1] - b'0') * 64
                + (bytes[i + 2] - b'0') * 8
                + (bytes[i + 3] - b'0');
            out.push(oct);
            i += 4;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

#[cfg(not(windows))]
fn is_pseudo_linux_fstype(fstype: &str) -> bool {
    matches!(
        fstype,
        "autofs"
            | "binfmt_misc"
            | "bpf"
            | "cgroup"
            | "cgroup2"
            | "configfs"
            | "debugfs"
            | "devpts"
            | "devtmpfs"
            | "efivarfs"
            | "fuse.gvfsd-fuse"
            | "fuse.portal"
            | "hugetlbfs"
            | "mqueue"
            | "nsfs"
            | "overlay"
            | "proc"
            | "pstore"
            | "ramfs"
            | "rpc_pipefs"
            | "securityfs"
            | "squashfs"
            | "sysfs"
            | "tmpfs"
            | "tracefs"
    )
}

#[cfg(not(windows))]
fn parse_linux_external_mounts(proc_mounts: &str) -> Vec<(String, PathBuf)> {
    let mut out = Vec::new();
    for line in proc_mounts.lines() {
        let mut parts = line.split_whitespace();
        let Some(_source) = parts.next() else { continue };
        let Some(raw_mount) = parts.next() else { continue };
        let Some(fstype) = parts.next() else { continue };
        if is_pseudo_linux_fstype(fstype) {
            continue;
        }
        let mount_str = unescape_proc_mount_field(raw_mount);
        let is_external = mount_str.starts_with("/media/")
            || mount_str.starts_with("/run/media/")
            || mount_str.starts_with("/mnt/");
        if !is_external {
            continue;
        }
        let mount_path = PathBuf::from(&mount_str);
        let label = mount_path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| mount_str.clone());
        out.push((label, mount_path));
    }
    out
}

#[cfg(not(windows))]
fn list_unix_roots_json() -> Vec<serde_json::Value> {
    use std::collections::HashSet;

    let mut out = Vec::new();
    let mut seen_paths: HashSet<PathBuf> = HashSet::new();

    let mut push_root = |label: String, path: PathBuf| {
        if !path.is_dir() {
            return;
        }
        let dedup_key = fs::canonicalize(&path).unwrap_or_else(|_| path.clone());
        if !seen_paths.insert(dedup_key) {
            return;
        }
        let (total_bytes, free_bytes) = query_unix_fs_space(&path);
        out.push(json!({
            "label": label,
            "path": path.to_string_lossy(),
            "total_bytes": total_bytes,
            "free_bytes": free_bytes,
        }));
    };

    push_root("/".to_string(), PathBuf::from("/"));
    push_root("Home".to_string(), os_user_home_dir());

    #[cfg(target_os = "macos")]
    if let Ok(entries) = fs::read_dir("/Volumes") {
        let mut volumes: Vec<(String, PathBuf)> = Vec::new();
        for entry in entries.flatten() {
            let name = entry.file_name().to_string_lossy().into_owned();
            if name.is_empty() || name.starts_with('.') {
                continue;
            }
            let path = entry.path();
            if path.is_dir() {
                volumes.push((name, path));
            }
        }
        volumes.sort_by(|a, b| a.0.to_lowercase().cmp(&b.0.to_lowercase()));
        for (label, path) in volumes {
            push_root(label, path);
        }
    }

    #[cfg(target_os = "linux")]
    if let Ok(mounts_raw) = fs::read_to_string("/proc/mounts") {
        let mut mounts = parse_linux_external_mounts(&mounts_raw);
        mounts.sort_by(|a, b| a.0.to_lowercase().cmp(&b.0.to_lowercase()));
        for (label, path) in mounts {
            push_root(label, path);
        }
    }

    out
}

fn build_roots_overview_json(hub: &HostFileHub) -> String {
    let recv_dir = hub.effective_default_dir();
    let candidates = [
        ("desktop", "桌面", user_folder("Desktop")),
        ("downloads", "下载", user_folder("Downloads")),
        ("documents", "文档", user_folder("Documents")),
    ];
    let mut quick_dirs = Vec::new();
    for (kind, label, path) in candidates {
        if path.is_dir() {
            quick_dirs.push(json!({
                "kind": kind,
                "label": label,
                "path": path.to_string_lossy(),
            }));
        }
    }
    #[cfg(windows)]
    let drives = list_windows_drives_json();
    #[cfg(not(windows))]
    let drives = list_unix_roots_json();

    json!({
        "ok": true,
        "mode": "roots",
        "default_receive_dir": recv_dir.to_string_lossy(),
        "quick_dirs": quick_dirs,
        "drives": drives,
    })
    .to_string()
}

#[cfg(test)]
#[test]
fn quick_dirs_use_the_current_users_shell_paths_and_real_labels() {
    let raw = build_roots_overview_json(&HostFileHub::default());
    let result: serde_json::Value = serde_json::from_str(&raw).unwrap();
    let dirs = result["quick_dirs"].as_array().unwrap();
    let expected = [("desktop", "Desktop"), ("downloads", "Downloads"), ("documents", "Documents")];
    assert!(dirs.len() <= expected.len());
    for (key, folder) in expected {
        let path = user_folder(folder);
        let row = dirs.iter().find(|r| r["kind"] == key);
        assert_eq!(row.is_some(), path.is_dir());
        if let Some(item) = row {
            assert_eq!(item["path"].as_str().unwrap(), path.to_string_lossy());
            assert!(item["label"].as_str().is_some_and(|v| !v.is_empty()));
        }
    }
}

#[cfg(all(test, not(windows)))]
#[test]
fn unix_roots_report_real_statvfs_capacity_and_parse_external_mounts() {
    let drives = list_unix_roots_json();
    let root = drives
        .iter()
        .find(|d| d["label"] == "/" && d["path"] == "/")
        .expect("root '/' drive must be listed on Unix");
    let total = root["total_bytes"].as_u64().unwrap();
    let free = root["free_bytes"].as_u64().unwrap();
    assert!(total > 0, "expected non-zero statvfs total_bytes for /");
    assert!(free <= total, "free_bytes ({free}) must not exceed total_bytes ({total})");

    let home = os_user_home_dir();
    if home.is_dir() && fs::canonicalize(&home).ok() != fs::canonicalize("/").ok() {
        let home_row = drives
            .iter()
            .find(|d| d["label"] == "Home")
            .expect("Home drive must be listed when distinct from /");
        assert!(
            home_row["total_bytes"].as_u64().unwrap() > 0,
            "expected non-zero statvfs total_bytes for Home"
        );
    }

    let sample_mounts = "\
/dev/nvme0n1p2 / ext4 rw,relatime 0 0
tmpfs /run/media/user/ignored_tmp tmpfs rw,nosuid 0 0
/dev/sdb1 /media/user/My\\040USB exfat rw,nosuid,nodev 0 0
/dev/sdc1 /run/media/user/BackupDrive ext4 rw,relatime 0 0
/dev/sdd1 /mnt/data xfs rw,relatime 0 0
overlay /mnt/ignored_overlay overlay rw 0 0
/dev/sda1 /boot/efi vfat rw 0 0
";
    let parsed = parse_linux_external_mounts(sample_mounts);
    assert_eq!(
        parsed,
        vec![
            ("My USB".to_string(), PathBuf::from("/media/user/My USB")),
            ("BackupDrive".to_string(), PathBuf::from("/run/media/user/BackupDrive")),
            ("data".to_string(), PathBuf::from("/mnt/data")),
        ]
    );
}

fn compute_parent_dir_string(dir: &Path) -> String {
    let Some(parent) = dir.parent() else {
        return String::new();
    };
    if parent == dir || parent.as_os_str().is_empty() {
        String::new()
    } else {
        parent.to_string_lossy().into_owned()
    }
}

pub(crate) fn list_directory_json(hub: &HostFileHub, raw_path: &str) -> Result<String, (u64, String)> {
    let trimmed = raw_path.trim();
    if trimmed.is_empty() {
        return Ok(build_roots_overview_json(hub));
    }
    if let Some(offer_str) = trimmed.strip_prefix("offer:") {
        let oid: u64 = offer_str.parse().unwrap_or(0);
        let Some(rec) = hub.offers.get(&oid) else {
            return Err((ERR_CODE_SOURCE_DELETED, "offer expired or missing".into()));
        };
        let mut entries = Vec::new();
        for item in &rec.items {
            if let Ok(meta) = fs::symlink_metadata(item) {
                if meta.file_type().is_symlink() {
                    continue;
                }
                let name = item
                    .file_name()
                    .map_or_else(|| item.to_string_lossy().into_owned(), |n| n.to_string_lossy().into_owned());
                entries.push(json!({
                    "name": name,
                    "full_path": item.to_string_lossy(),
                    "is_dir": meta.is_dir(),
                    "size": if meta.is_file() { meta.len() } else { 0 },
                    "mtime_ms": system_time_ms(meta.modified()),
                }));
            }
        }
        return Ok(json!({
            "ok": true,
            "mode": "offer",
            "offer_id": oid,
            "title": rec.title,
            "total_bytes": rec.total_bytes,
            "file_count": rec.file_count,
            "entries": entries,
        })
        .to_string());
    }

    let dir_path = PathBuf::from(trimmed);
    let meta = fs::metadata(&dir_path).map_err(|e| {
        if e.kind() == std::io::ErrorKind::NotFound {
            (ERR_CODE_SOURCE_DELETED, "directory not found".into())
        } else {
            (ERR_CODE_PERMISSION, e.to_string())
        }
    })?;
    if !meta.is_dir() {
        return Err((ERR_CODE_SOURCE_DELETED, "target is not a directory".into()));
    }
    prune_stale_staging_files(&dir_path);

    let rd = fs::read_dir(&dir_path).map_err(|e| (ERR_CODE_PERMISSION, e.to_string()))?;
    let mut dirs = Vec::new();
    let mut files = Vec::new();
    for entry in rd.flatten() {
        let fname = entry.file_name().to_string_lossy().into_owned();
        if fname.starts_with(".vsp_part_") {
            continue;
        }
        let Ok(ft) = entry.file_type() else { continue };
        if ft.is_symlink() {
            continue;
        }
        let Ok(em) = entry.metadata() else { continue };
        let mtime_ms = system_time_ms(em.modified());
        if ft.is_dir() {
            dirs.push((fname, mtime_ms));
        } else if ft.is_file() {
            files.push((fname, em.len(), mtime_ms));
        }
        if dirs.len() + files.len() >= 1500 {
            break;
        }
    }
    dirs.sort_by(|a, b| a.0.to_lowercase().cmp(&b.0.to_lowercase()));
    files.sort_by(|a, b| b.2.cmp(&a.2).then_with(|| a.0.to_lowercase().cmp(&b.0.to_lowercase())));

    let mut entries = Vec::with_capacity(dirs.len() + files.len());
    for (name, mtime_ms) in dirs {
        entries.push(json!({"name": name, "is_dir": true, "size": 0u64, "mtime_ms": mtime_ms}));
    }
    for (name, size, mtime_ms) in files {
        entries.push(json!({"name": name, "is_dir": false, "size": size, "mtime_ms": mtime_ms}));
    }

    Ok(json!({
        "ok": true,
        "mode": "dir",
        "path": dir_path.to_string_lossy(),
        "parent": compute_parent_dir_string(&dir_path),
        "default_receive_dir": hub.effective_default_dir().to_string_lossy(),
        "entries": entries,
    })
    .to_string())
}

fn walk_error(error: std::io::Error) -> (u64, String) {
    let code = match error.kind() {
        std::io::ErrorKind::NotFound => ERR_CODE_SOURCE_DELETED,
        std::io::ErrorKind::PermissionDenied => ERR_CODE_PERMISSION,
        _ => ERR_CODE_DISK_IO,
    };
    (code, error.to_string())
}

fn require_walk_space(entries: usize) -> Result<(), (u64, String)> {
    if entries >= MAX_WALK_ENTRIES {
        return Err((ERR_CODE_DISK_IO, format!("Folder exceeds {MAX_WALK_ENTRIES} entries")));
    }
    Ok(())
}

#[cfg(test)]
#[test]
fn deleted_or_excess_folder_cannot_succeed_with_an_incomplete_manifest() {
    let missing = std::env::temp_dir().join(format!("vsp-missing-{}", std::process::id()));
    let mut empty = Vec::new();
    let mut files = Vec::new();
    let mut bytes = 0;
    let error = walk_tree_recursive(&missing, "folder", &mut empty, &mut files, &mut bytes)
        .expect_err("deleted folder");
    assert_eq!(error.0, ERR_CODE_SOURCE_DELETED);
    assert!(require_walk_space(MAX_WALK_ENTRIES - 1).is_ok());
    assert!(require_walk_space(MAX_WALK_ENTRIES).is_err());
}

pub(crate) fn walk_tree_recursive(
    cur: &Path,
    rel_prefix: &str,
    dirs_out: &mut Vec<String>,
    files_out: &mut Vec<serde_json::Value>,
    total_bytes: &mut u64,
) -> Result<(), (u64, String)> {
    // A partial manifest must never be reported as a completed directory.
    require_walk_space(dirs_out.len() + files_out.len())?;
    let rd = fs::read_dir(cur).map_err(walk_error)?;
    let mut has_children = false;
    for entry in rd {
        let entry = entry.map_err(walk_error)?;
        let name = entry.file_name().to_string_lossy().into_owned();
        if name.starts_with(".vsp_part_") {
            continue;
        }
        let ft = entry.file_type().map_err(walk_error)?;
        if ft.is_symlink() {
            continue;
        }
        require_walk_space(dirs_out.len() + files_out.len())?;
        has_children = true;
        let child_rel = if rel_prefix.is_empty() {
            name.clone()
        } else {
            format!("{rel_prefix}/{name}")
        };
        let child_path = entry.path();
        if ft.is_dir() {
            walk_tree_recursive(&child_path, &child_rel, dirs_out, files_out, total_bytes)?;
        } else if ft.is_file() {
            let meta = entry.metadata().map_err(walk_error)?;
            let sz = meta.len();
            *total_bytes = total_bytes.saturating_add(sz);
            files_out.push(json!({
                "rel": child_rel,
                "path": child_path.to_string_lossy(),
                "size": sz,
                "mtime_ms": system_time_ms(meta.modified()),
            }));
        }
    }
    if !has_children && !rel_prefix.is_empty() {
        dirs_out.push(rel_prefix.to_string());
    }
    Ok(())
}

pub(crate) fn walk_directory_or_offer_json(
    hub: &HostFileHub,
    raw_spec: &str,
) -> Result<String, (u64, String)> {
    let trimmed = raw_spec.trim();
    if let Some(offer_str) = trimmed.strip_prefix("offer:") {
        let oid: u64 = offer_str.parse().unwrap_or(0);
        let Some(rec) = hub.offers.get(&oid) else {
            return Err((ERR_CODE_SOURCE_DELETED, "offer expired or missing".into()));
        };
        let mut dirs = Vec::new();
        let mut files = Vec::new();
        let mut total_bytes = 0u64;
        for item in &rec.items {
            require_walk_space(dirs.len() + files.len())?;
            let meta = fs::symlink_metadata(item).map_err(walk_error)?;
            if meta.file_type().is_symlink() {
                return Err((ERR_CODE_SOURCE_MODIFIED, "Offered source changed".into()));
            }
            let leaf = item
                .file_name()
                .map_or_else(|| "item".to_string(), |n| n.to_string_lossy().into_owned());
            if meta.is_dir() {
                walk_tree_recursive(item, &leaf, &mut dirs, &mut files, &mut total_bytes)?;
            } else if meta.is_file() {
                let sz = meta.len();
                total_bytes = total_bytes.saturating_add(sz);
                files.push(json!({
                    "rel": leaf,
                    "path": item.to_string_lossy(),
                    "size": sz,
                    "mtime_ms": system_time_ms(meta.modified()),
                }));
            }
        }
        return Ok(json!({
            "ok": true,
            "offer_id": oid,
            "root_name": rec.title,
            "is_folder": rec.is_folder,
            "total_bytes": total_bytes,
            "dirs": dirs,
            "files": files,
        })
        .to_string());
    }

    let root = PathBuf::from(trimmed);
    let meta = fs::symlink_metadata(&root).map_err(|e| {
        if e.kind() == std::io::ErrorKind::NotFound {
            (ERR_CODE_SOURCE_DELETED, "folder not found".into())
        } else {
            (ERR_CODE_PERMISSION, e.to_string())
        }
    })?;
    if !meta.is_dir() || meta.file_type().is_symlink() {
        return Err((ERR_CODE_SOURCE_DELETED, "folder missing or symlink".into()));
    }
    let root_name = root
        .file_name()
        .map_or_else(|| "Folder".to_string(), |n| n.to_string_lossy().into_owned());
    let mut dirs = Vec::new();
    let mut files = Vec::new();
    let mut total_bytes = 0u64;
    walk_tree_recursive(&root, &root_name, &mut dirs, &mut files, &mut total_bytes)?;
    Ok(json!({
        "ok": true,
        "offer_id": 0u64,
        "root_name": root_name,
        "is_folder": true,
        "total_bytes": total_bytes,
        "dirs": dirs,
        "files": files,
    })
    .to_string())
}

pub(crate) fn prune_stale_staging_files(dir: &Path) {
    let Ok(rd) = fs::read_dir(dir) else { return };
    let now = SystemTime::now();
    for entry in rd.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        if !name.starts_with(".vsp_part_") {
            continue;
        }
        if let Ok(meta) = entry.metadata()
            && let Ok(mod_t) = meta.modified()
            && now.duration_since(mod_t).unwrap_or_default() > STALE_PART_TTL
        {
            let _ = fs::remove_file(entry.path());
        }
    }
}

pub(crate) fn staging_paths(base_dir: &Path, peer: &[u8; 32], final_path: &Path) -> (PathBuf, PathBuf) {
    let mut h = Sha256::new();
    h.update(peer);
    h.update(final_path.to_string_lossy().as_bytes());
    let key = &hex_encode(&h.finalize())[..24];
    (
        base_dir.join(format!(".vsp_part_{key}.part")),
        base_dir.join(format!(".vsp_part_{key}.meta")),
    )
}

pub(crate) fn commit_part_to_destination(part_path: &Path, target_path: &Path) -> Result<PathBuf, String> {
    if let Some(parent) = target_path.parent() {
        fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    }
    if fs::rename(part_path, target_path).is_ok() {
        return Ok(target_path.to_path_buf());
    }
    if target_path.exists()
        && fs::remove_file(target_path).is_ok()
        && fs::rename(part_path, target_path).is_ok()
    {
        return Ok(target_path.to_path_buf());
    }
    let parent = target_path.parent().unwrap_or_else(|| Path::new("."));
    let stem = target_path
        .file_stem()
        .map_or_else(|| "file".to_string(), |s| s.to_string_lossy().into_owned());
    let ext = target_path
        .extension()
        .map_or_else(String::new, |e| format!(".{}", e.to_string_lossy()));
    for idx in 1..=999u32 {
        let alt = parent.join(format!("{stem} ({idx}){ext}"));
        if !alt.exists() && fs::rename(part_path, &alt).is_ok() {
            return Ok(alt);
        }
    }
    Err("unable to commit destination file".into())
}
