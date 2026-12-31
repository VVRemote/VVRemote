//! Write only the fixed, sanitized entries supplied by the diagnostic recorder.
use std::fs::{self, File, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::process::Command;
use zip::{CompressionMethod, DateTime, ZipWriter, write::SimpleFileOptions};

fn timestamp(ms: u64) -> io::Result<(String, DateTime)> {
    // Work in UTC so DST transitions cannot move the start time backwards.
    let seconds = ms / 1_000;
    let mut days = seconds / 86_400;
    for year in 1970u16..=9999 {
        let leap = year % 4 == 0 && (year % 100 != 0 || year % 400 == 0);
        let length = if leap { 366 } else { 365 };
        if days >= length {
            days -= length;
            continue;
        }
        let months = [
            31,
            if leap { 29 } else { 28 },
            31,
            30,
            31,
            30,
            31,
            31,
            30,
            31,
            30,
            31,
        ];
        for (i, n) in months.into_iter().enumerate() {
            if days >= n {
                days -= n;
                continue;
            }
            let month = i as u8 + 1;
            let day = days as u8 + 1;
            let h = (seconds / 3_600 % 24) as u8;
            let m = (seconds / 60 % 60) as u8;
            let s = (seconds % 60) as u8;
            let name = format!("VVRemote_Diag_{year:04}{month:02}{day:02}_{h:02}{m:02}{s:02}Z");
            // The ZIP date field supports only 1980 through 2107.
            let date = DateTime::from_date_and_time(year, month, day, h, m, s).unwrap_or_default();
            return Ok((name, date));
        }
    }
    Err(io::ErrorKind::InvalidInput.into())
}

fn write_entries(file: File, date: DateTime, files: &[(&str, Vec<u8>)]) -> io::Result<()> {
    let mut writer = ZipWriter::new(file);
    let options = SimpleFileOptions::default()
        .last_modified_time(date)
        .compression_method(CompressionMethod::Deflated)
        .unix_permissions(0o600);
    for (name, data) in files {
        if name.contains(['\\', ':', '\0']) || name.split('/').any(|p| matches!(p, "" | "." | ".."))
        {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        writer.start_file(*name, options)?;
        writer.write_all(data)?;
    }
    writer.finish()?.sync_all()
}

pub(super) fn save(dir: &Path, started_ms: u64, files: &[(&str, Vec<u8>)]) -> io::Result<PathBuf> {
    if files.is_empty() {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    let (stem, date) = timestamp(started_ms)?;
    fs::create_dir_all(dir)?;
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    for attempt in 0..1000 {
        let path = if attempt == 0 {
            dir.join(format!("{stem}.zip"))
        } else {
            dir.join(format!("{stem}_{attempt}.zip"))
        };
        let file = match options.open(&path) {
            Ok(file) => file,
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(e),
        };
        if let Err(e) = write_entries(file, date, files) {
            let _ = fs::remove_file(&path);
            return Err(e);
        }
        return Ok(path);
    }
    Err(io::ErrorKind::AlreadyExists.into())
}

// The caller supplies the last successfully written path from native state.
pub(super) fn reveal(path: &Path) -> io::Result<()> {
    if !path.is_absolute() || !fs::symlink_metadata(path)?.is_file() {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        #[link(name = "kernel32")]
        unsafe extern "system" {
            fn GetWindowsDirectoryW(buffer: *mut u16, size: u32) -> u32;
        }
        let mut buffer = [0u16; 512];
        // SAFETY: the buffer contains the indicated number of writable code units.
        let n = unsafe { GetWindowsDirectoryW(buffer.as_mut_ptr(), buffer.len() as u32) } as usize;
        if n == 0 || n >= buffer.len() {
            return Err(io::ErrorKind::NotFound.into());
        }
        let windows = PathBuf::from(String::from_utf16_lossy(&buffer[..n]));
        Command::new(windows.join("explorer.exe"))
            .arg("/select,")
            .arg(path)
            .creation_flags(0x0800_0000)
            .spawn()?;
        Ok(())
    }
    #[cfg(target_os = "macos")]
    {
        if Command::new("/usr/bin/open")
            .arg("-R")
            .arg(path)
            .status()?
            .success()
        {
            Ok(())
        } else {
            Err(io::ErrorKind::Other.into())
        }
    }
    #[cfg(target_os = "linux")]
    {
        if let Ok(uri) = url::Url::from_file_path(path) {
            let selected = Command::new("dbus-send")
                .args([
                    "--session",
                    "--print-reply",
                    "--reply-timeout=1500",
                    "--dest=org.freedesktop.FileManager1",
                    "/org/freedesktop/FileManager1",
                    "org.freedesktop.FileManager1.ShowItems",
                ])
                .arg(format!("array:string:{}", uri.as_str().replace(',', "%2C")))
                .arg("string:")
                .output();
            if selected.is_ok_and(|o| o.status.success()) {
                return Ok(());
            }
        }
        let folder = path.parent().ok_or(io::ErrorKind::InvalidInput)?;
        if Command::new("xdg-open").arg(folder).status()?.success() {
            Ok(())
        } else {
            Err(io::ErrorKind::Other.into())
        }
    }
    #[cfg(not(any(windows, target_os = "linux", target_os = "macos")))]
    Err(io::ErrorKind::Unsupported.into())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Read;

    #[test]
    fn utc_name_and_legacy_zip_clock() {
        assert_eq!(timestamp(0).unwrap().0, "VVRemote_Diag_19700101_000000Z");
        assert_eq!(
            timestamp(1_709_164_800_000).unwrap().0,
            "VVRemote_Diag_20240229_000000Z"
        );
        assert!(timestamp(u64::MAX).is_err());
    }

    #[test]
    fn compressed_round_trip_collision_and_cleanup() {
        let root = std::env::temp_dir().join(format!(
            "VV 诊断,{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir(&root).unwrap();
        let dir = root.join("下载 文件");
        let files = [
            (
                "system/驱动.json",
                "{\"型号\":\"显卡\"}".as_bytes().to_vec(),
            ),
            ("network/history.jsonl", b"{}\n".repeat(128)),
        ];
        let first = save(&dir, 0, &files).unwrap();
        let second = save(&dir, 0, &[("manifest.json", b"{}".to_vec())]).unwrap();
        assert_ne!(first, second);
        let mut zip = zip::ZipArchive::new(File::open(&first).unwrap()).unwrap();
        assert_eq!(zip.len(), files.len());
        for (name, expected) in files {
            let mut entry = zip.by_name(name).unwrap();
            assert_eq!(entry.compression(), CompressionMethod::Deflated);
            let mut bytes = Vec::new();
            entry.read_to_end(&mut bytes).unwrap();
            assert_eq!(bytes, expected);
        }
        drop(zip);
        assert!(save(&dir, 0, &[("a.json", vec![]), ("../bad", vec![])]).is_err());
        assert_eq!(fs::read_dir(&dir).unwrap().count(), 2);
        fs::remove_file(first).unwrap();
        fs::remove_file(second).unwrap();
        fs::remove_dir(dir).unwrap();
        fs::remove_dir(root).unwrap();
    }
}
