#[cfg(target_os = "linux")]
fn choose_linux_paths(folder: bool, initial_dir: String) -> Vec<String> {
    use gtk::prelude::*;
    use gtk::{FileChooserAction, FileChooserNative, ResponseType};
    let (send, recv) = std::sync::mpsc::sync_channel(1);
    // Tauri owns GTK's main loop. Wait only on the existing blocking worker.
    gtk::glib::idle_add_once(move || {
        let (title, action) = if folder {
            (
                crate::ui_language::download_dialog(),
                FileChooserAction::SelectFolder,
            )
        } else {
            (crate::ui_language::upload_dialog(), FileChooserAction::Open)
        };
        let dialog = FileChooserNative::new(Some(title), None::<&gtk::Window>, action, None, None);
        dialog.set_modal(true);
        dialog.set_select_multiple(!folder);
        if !initial_dir.is_empty() {
            dialog.set_current_folder(&initial_dir);
        }
        let files = if dialog.run() == ResponseType::Accept {
            dialog
                .filenames()
                .into_iter()
                .filter_map(|p| p.into_os_string().into_string().ok())
                .collect()
        } else {
            Vec::new()
        };
        dialog.destroy();
        let _ = send.send(files);
    });
    recv.recv().unwrap_or_default()
}

pub async fn pick_native_folder_for_transfer() -> Option<PickedFileEntry> {
    let dir = pick_native_directory_dialog(String::new()).await?;
    let name = Path::new(&dir)
        .file_name()
        .and_then(|n| n.to_str())
        .filter(|s| !s.is_empty())
        .unwrap_or(&dir)
        .to_string();
    Some(PickedFileEntry {
        path: dir,
        file_name: name,
        size_bytes: 0,
        size_label: crate::ui_language::folder().into(),
    })
}

pub async fn pick_native_directory_dialog(initial_dir: String) -> Option<String> {
    tokio::task::spawn_blocking(move || {
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            const CREATE_NO_WINDOW: u32 = 0x0800_0000;
            let escaped = initial_dir.replace('\'', "''");
            let script = format!(
                "Add-Type -AssemblyName System.Windows.Forms; \
                 $d = New-Object System.Windows.Forms.FolderBrowserDialog; \
                 $d.Description = $env:VVREMOTE_DIALOG_TITLE; \
                 if ('{escaped}' -ne '' -and (Test-Path '{escaped}')) {{ $d.SelectedPath = '{escaped}' }}; \
                 if ($d.ShowDialog() -eq [System.Windows.Forms.DialogResult]::OK) {{ \
                   [Console]::OutputEncoding = [System.Text.Encoding]::UTF8; \
                   Write-Output $d.SelectedPath \
                 }}"
            );
            let out = Command::new("powershell")
                .env("VVREMOTE_DIALOG_TITLE", crate::ui_language::download_dialog())
                .args(["-NoProfile", "-Sta", "-Command", &script])
                .creation_flags(CREATE_NO_WINDOW)
                .output()
                .ok()?;
            let s = String::from_utf8_lossy(&out.stdout).trim().to_string();
            (!s.is_empty()).then_some(s)
        }
        #[cfg(target_os = "linux")]
        { choose_linux_paths(true, initial_dir).into_iter().next() }
        #[cfg(target_os = "macos")]
        { crate::macos::pick_paths(true, &initial_dir).into_iter().next() }
        #[cfg(not(any(windows, target_os = "linux", target_os = "macos")))]
        {
            let mut cmd = Command::new("zenity");
            cmd.args(["--file-selection", "--directory", "--title", crate::ui_language::download_dialog()]);
            if !initial_dir.trim().is_empty() {
                cmd.arg(format!("--filename={}/", initial_dir.trim()));
            }
            let out = cmd.output().ok()?;
            if !out.status.success() {
                return None;
            }
            let s = String::from_utf8_lossy(&out.stdout).trim().to_string();
            (!s.is_empty()).then_some(s)
        }
    })
    .await
    .ok()
    .flatten()
}

pub async fn pick_native_files_dialog() -> Vec<PickedFileEntry> {
    tokio::task::spawn_blocking(move || {
        let raw_paths: Vec<String> = {
            #[cfg(windows)]
            {
                use std::os::windows::process::CommandExt;
                const CREATE_NO_WINDOW: u32 = 0x0800_0000;
                let script = "Add-Type -AssemblyName System.Windows.Forms; \
                    $d = New-Object System.Windows.Forms.OpenFileDialog; \
                    $d.Multiselect = $true; \
                    $d.Title = $env:VVREMOTE_DIALOG_TITLE; \
                    if ($d.ShowDialog() -eq [System.Windows.Forms.DialogResult]::OK) { \
                      [Console]::OutputEncoding = [System.Text.Encoding]::UTF8; \
                      $d.FileNames | ForEach-Object { Write-Output $_ } \
                    }";
                Command::new("powershell")
                    .env("VVREMOTE_DIALOG_TITLE", crate::ui_language::upload_dialog())
                    .args(["-NoProfile", "-Sta", "-Command", script])
                    .creation_flags(CREATE_NO_WINDOW)
                    .output()
                    .ok()
                    .map(|o| {
                        String::from_utf8_lossy(&o.stdout)
                            .lines()
                            .map(str::trim)
                            .filter(|s| !s.is_empty())
                            .map(str::to_owned)
                            .collect()
                    })
                    .unwrap_or_default()
            }
            #[cfg(target_os = "linux")]
            {
                choose_linux_paths(false, String::new())
            }
            #[cfg(target_os = "macos")]
            {
                crate::macos::pick_paths(false, "")
            }
            #[cfg(not(any(windows, target_os = "linux", target_os = "macos")))]
            {
                Command::new("zenity")
                    .args([
                        "--file-selection",
                        "--multiple",
                        "--separator=\n",
                        "--title",
                        crate::ui_language::upload_dialog(),
                    ])
                    .output()
                    .ok()
                    .filter(|o| o.status.success())
                    .map(|o| {
                        String::from_utf8_lossy(&o.stdout)
                            .lines()
                            .map(str::trim)
                            .filter(|s| !s.is_empty())
                            .map(str::to_owned)
                            .collect()
                    })
                    .unwrap_or_default()
            }
        };

        raw_paths
            .into_iter()
            .filter_map(|p| {
                let meta = std::fs::metadata(&p).ok()?;
                if !meta.is_file() {
                    return None;
                }
                let name = Path::new(&p)
                    .file_name()
                    .and_then(|n| n.to_str())
                    .unwrap_or("file.bin")
                    .to_string();
                let sz = meta.len();
                Some(PickedFileEntry {
                    path: p,
                    file_name: name,
                    size_bytes: sz,
                    size_label: format_byte_size_label(sz),
                })
            })
            .collect()
    })
    .await
    .unwrap_or_default()
}
