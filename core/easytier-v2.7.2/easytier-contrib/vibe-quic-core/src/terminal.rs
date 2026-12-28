//! Server-side non-evicting `ALPN_VIBE_TERMINAL` (`vsp.terminal.v1`) PTY / ConPTY shell handler.
//!
//! Spawns one interactive OS login shell per bidirectional `VCH1` stream, applies live `RESIZE`
//! updates (`TIOCSWINSZ` on Unix, `ResizePseudoConsole` on Windows), and terminates the child
//! process group immediately on `CLOSE`, stream EOF, or QUIC disconnect.

use std::sync::Arc;

use prost::Message;
use quinn::{Connection, RecvStream, SendStream};
use tokio::sync::mpsc;

use crate::channels::{
    CHANNEL_TERMINAL, EXT_FRAME_TERMINAL, TerminalMessage, VSP_TERMINAL_ACTION_CLOSE,
    VSP_TERMINAL_ACTION_DATA, VSP_TERMINAL_ACTION_ERROR, VSP_TERMINAL_ACTION_OPEN,
    VSP_TERMINAL_ACTION_RESIZE, read_channel_open_header, recv_extension_message_raw,
    send_extension_message,
};
use crate::crypto_pair::DeviceGrant;
use crate::protocol::PERM_TERMINAL;
use crate::server::VibeServerState;

pub const DEFAULT_TERM_COLS: u16 = 80;
pub const DEFAULT_TERM_ROWS: u16 = 24;
pub const MAX_TERM_COLS: u16 = 500;
pub const MAX_TERM_ROWS: u16 = 200;
#[cfg(any(target_os = "linux", target_os = "macos", windows))]
const PTY_READ_BUF_BYTES: usize = 4096;

#[inline]
pub fn clamp_terminal_size(cols: u32, rows: u32) -> (u16, u16) {
    let c = if cols == 0 {
        DEFAULT_TERM_COLS
    } else {
        (cols as u16).clamp(1, MAX_TERM_COLS)
    };
    let r = if rows == 0 {
        DEFAULT_TERM_ROWS
    } else {
        (rows as u16).clamp(1, MAX_TERM_ROWS)
    };
    (c, r)
}

pub(crate) async fn send_terminal_msg(
    tx: &mut SendStream,
    msg: &TerminalMessage,
) -> Result<(), String> {
    send_extension_message(tx, EXT_FRAME_TERMINAL, msg).await
}

pub(crate) async fn recv_terminal_msg(rx: &mut RecvStream) -> Result<TerminalMessage, String> {
    let (ty, raw) = recv_extension_message_raw(rx).await?;
    if ty != EXT_FRAME_TERMINAL {
        return Err(format!(
            "unexpected frame type 0x{ty:02x} on terminal channel"
        ));
    }
    TerminalMessage::decode(raw).map_err(|e| e.to_string())
}

fn error_message(detail: impl Into<String>) -> TerminalMessage {
    TerminalMessage {
        action: VSP_TERMINAL_ACTION_ERROR,
        data: detail.into().into_bytes(),
        ..Default::default()
    }
}

/// Serves a non-evicting `ALPN_VIBE_TERMINAL` connection.
pub(crate) async fn serve_terminal_connection(
    conn: &Connection,
    state: Arc<VibeServerState>,
    peer: [u8; 32],
    grant: DeviceGrant,
) -> Result<(), String> {
    if (grant.permissions_mask & PERM_TERMINAL) == 0 {
        return Err("terminal permission not granted".into());
    }
    loop {
        let accepted = tokio::select! {
            biased;
            _ = conn.closed() => break,
            bi = conn.accept_bi() => bi,
        };
        let Ok((mut tx, mut rx)) = accepted else {
            break;
        };
        let st = state.clone();
        let conn_clone = conn.clone();
        tokio::spawn(async move {
            let live_ok = st
                .authorized_ed25519
                .get(&peer)
                .is_some_and(|g| (g.value().permissions_mask & PERM_TERMINAL) != 0);
            if !live_ok {
                let _ =
                    send_terminal_msg(&mut tx, &error_message("terminal permission revoked")).await;
                let _ = tx.finish();
                return;
            }
            if let Ok((ch, _)) = read_channel_open_header(&mut rx).await
                && ch == CHANNEL_TERMINAL
            {
                let _ = serve_terminal_stream(&conn_clone, &mut tx, &mut rx).await;
            }
            let _ = tx.finish();
        });
    }
    Ok(())
}

async fn serve_terminal_stream(
    conn: &Connection,
    tx: &mut SendStream,
    rx: &mut RecvStream,
) -> Result<(), String> {
    let open = recv_terminal_msg(rx).await?;
    if open.action != VSP_TERMINAL_ACTION_OPEN {
        let _ =
            send_terminal_msg(tx, &error_message("expected OPEN as first terminal frame")).await;
        return Err("expected OPEN as first terminal frame".into());
    }
    let (cols, rows) = clamp_terminal_size(open.cols, open.rows);
    let spawned = match platform::spawn_pty(cols, rows) {
        Ok(s) => s,
        Err(e) => {
            let _ = send_terminal_msg(tx, &error_message(e.clone())).await;
            return Err(e);
        }
    };

    let (mut pty_rx, pty_handle) = spawned;
    let pty_handle = Arc::new(pty_handle);
    let (stdin_tx, mut stdin_rx) = mpsc::channel::<Vec<u8>>(64);

    let write_handle = Arc::clone(&pty_handle);
    let writer_task = tokio::task::spawn_blocking(move || {
        while let Some(chunk) = stdin_rx.blocking_recv() {
            if write_handle.write_all(&chunk).is_err() {
                break;
            }
        }
    });

    let mut exit_code: Option<i32> = None;
    loop {
        tokio::select! {
            biased;
            _ = conn.closed() => {
                pty_handle.terminate();
                break;
            }
            out = pty_rx.recv() => {
                match out {
                    Some(PtyOutput::Data(bytes)) => {
                        if send_terminal_msg(tx, &TerminalMessage {
                            action: VSP_TERMINAL_ACTION_DATA,
                            data: bytes,
                            ..Default::default()
                        }).await.is_err() {
                            pty_handle.terminate();
                            break;
                        }
                    }
                    Some(PtyOutput::Exited(code)) => {
                        exit_code = Some(code);
                        break;
                    }
                    None => {
                        exit_code = Some(pty_handle.wait_exit_code());
                        break;
                    }
                }
            }
            incoming = recv_terminal_msg(rx) => {
                match incoming {
                    Ok(msg) => match msg.action {
                        VSP_TERMINAL_ACTION_DATA => {
                            if !msg.data.is_empty() && stdin_tx.send(msg.data).await.is_err() {
                                break;
                            }
                        }
                        VSP_TERMINAL_ACTION_RESIZE => {
                            let (c, r) = clamp_terminal_size(msg.cols, msg.rows);
                            let _ = pty_handle.resize(c, r);
                        }
                        VSP_TERMINAL_ACTION_CLOSE => {
                            pty_handle.terminate();
                            exit_code = Some(pty_handle.wait_exit_code());
                            break;
                        }
                        _ => {}
                    },
                    Err(_) => {
                        pty_handle.terminate();
                        break;
                    }
                }
            }
        }
    }

    drop(stdin_tx);
    pty_handle.terminate();
    let _ = writer_task.await;

    if let Some(code) = exit_code {
        let _ = send_terminal_msg(
            tx,
            &TerminalMessage {
                action: VSP_TERMINAL_ACTION_CLOSE,
                exit_code: code,
                ..Default::default()
            },
        )
        .await;
    }
    Ok(())
}

enum PtyOutput {
    #[cfg_attr(
        not(any(target_os = "linux", target_os = "macos", windows)),
        allow(dead_code)
    )]
    Data(Vec<u8>),
    #[cfg_attr(not(windows), allow(dead_code))]
    Exited(i32),
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
mod platform {
    use super::{PTY_READ_BUF_BYTES, PtyOutput};
    use std::ffi::{CStr, CString};
    use std::fs::File;
    use std::io::{Read, Write};
    use std::os::fd::{AsRawFd, FromRawFd, OwnedFd, RawFd};
    use std::os::unix::process::{CommandExt, ExitStatusExt};
    use std::process::{Child, Command};
    use std::sync::Mutex;
    use std::sync::atomic::{AtomicBool, Ordering};
    use tokio::sync::mpsc;

    pub struct PtyHandle {
        master_fd: OwnedFd,
        child_pid: u32,
        child: Mutex<Option<Child>>,
        terminated: AtomicBool,
    }

    impl PtyHandle {
        pub fn write_all(&self, data: &[u8]) -> Result<(), String> {
            let mut offset = 0usize;
            while offset < data.len() {
                let n = unsafe {
                    libc::write(
                        self.master_fd.as_raw_fd(),
                        data[offset..].as_ptr().cast(),
                        data.len() - offset,
                    )
                };
                if n < 0 {
                    let err = std::io::Error::last_os_error();
                    if err.kind() == std::io::ErrorKind::Interrupted {
                        continue;
                    }
                    return Err(format!("pty write failed: {err}"));
                }
                if n == 0 {
                    break;
                }
                offset += n as usize;
            }
            Ok(())
        }

        pub fn resize(&self, cols: u16, rows: u16) -> Result<(), String> {
            let ws = libc::winsize {
                ws_row: rows,
                ws_col: cols,
                ws_xpixel: 0,
                ws_ypixel: 0,
            };
            let rc = unsafe { libc::ioctl(self.master_fd.as_raw_fd(), libc::TIOCSWINSZ, &ws) };
            if rc != 0 {
                return Err(format!(
                    "TIOCSWINSZ failed: {}",
                    std::io::Error::last_os_error()
                ));
            }
            Ok(())
        }

        pub fn terminate(&self) {
            if self.terminated.swap(true, Ordering::AcqRel) {
                return;
            }
            let pgid = -(self.child_pid as libc::pid_t);
            unsafe {
                let _ = libc::kill(pgid, libc::SIGHUP);
                let _ = libc::kill(pgid, libc::SIGKILL);
            }
            if let Ok(mut guard) = self.child.lock()
                && let Some(ref mut child) = *guard
            {
                let _ = child.kill();
                let _ = child.wait();
            }
        }

        pub fn wait_exit_code(&self) -> i32 {
            if let Ok(mut guard) = self.child.lock()
                && let Some(ref mut child) = *guard
                && let Ok(status) = child.wait()
            {
                return status
                    .code()
                    .or_else(|| status.signal().map(|s| 128 + s))
                    .unwrap_or(0);
            }
            0
        }
    }

    impl Drop for PtyHandle {
        fn drop(&mut self) {
            self.terminate();
        }
    }

    fn resolve_slave_path(master_fd: RawFd) -> Result<CString, String> {
        #[cfg(target_os = "linux")]
        {
            let mut buf = [0u8; 256];
            let rc = unsafe { libc::ptsname_r(master_fd, buf.as_mut_ptr().cast(), buf.len()) };
            if rc != 0 {
                return Err(format!(
                    "ptsname_r failed: {}",
                    std::io::Error::from_raw_os_error(rc)
                ));
            }
            let cstr = unsafe { CStr::from_ptr(buf.as_ptr().cast()) };
            Ok(cstr.to_owned())
        }
        #[cfg(target_os = "macos")]
        {
            static PTSNAME_LOCK: Mutex<()> = Mutex::new(());
            let _lock = PTSNAME_LOCK.lock().unwrap();
            let ptr = unsafe { libc::ptsname(master_fd) };
            if ptr.is_null() {
                return Err(format!(
                    "ptsname failed: {}",
                    std::io::Error::last_os_error()
                ));
            }
            let cstr = unsafe { CStr::from_ptr(ptr) };
            Ok(cstr.to_owned())
        }
    }

    fn set_cloexec(fd: RawFd) {
        unsafe {
            let flags = libc::fcntl(fd, libc::F_GETFD);
            if flags >= 0 {
                let _ = libc::fcntl(fd, libc::F_SETFD, flags | libc::FD_CLOEXEC);
            }
        }
    }

    fn resolve_login_shell() -> String {
        if let Ok(shell) = std::env::var("SHELL")
            && !shell.trim().is_empty()
            && std::path::Path::new(&shell).exists()
        {
            return shell;
        }
        if std::path::Path::new("/bin/bash").exists() {
            return "/bin/bash".to_string();
        }
        "/bin/sh".to_string()
    }

    pub fn spawn_pty(
        cols: u16,
        rows: u16,
    ) -> Result<(mpsc::Receiver<PtyOutput>, PtyHandle), String> {
        let master_raw = unsafe { libc::posix_openpt(libc::O_RDWR | libc::O_NOCTTY) };
        if master_raw < 0 {
            return Err(format!(
                "posix_openpt failed: {}",
                std::io::Error::last_os_error()
            ));
        }
        set_cloexec(master_raw);
        let master_fd = unsafe { OwnedFd::from_raw_fd(master_raw) };

        if unsafe { libc::grantpt(master_fd.as_raw_fd()) } != 0 {
            return Err(format!(
                "grantpt failed: {}",
                std::io::Error::last_os_error()
            ));
        }
        if unsafe { libc::unlockpt(master_fd.as_raw_fd()) } != 0 {
            return Err(format!(
                "unlockpt failed: {}",
                std::io::Error::last_os_error()
            ));
        }
        let slave_path = resolve_slave_path(master_fd.as_raw_fd())?;
        let slave_raw = unsafe { libc::open(slave_path.as_ptr(), libc::O_RDWR | libc::O_NOCTTY) };
        if slave_raw < 0 {
            return Err(format!(
                "open slave pty failed: {}",
                std::io::Error::last_os_error()
            ));
        }
        set_cloexec(slave_raw);
        let slave_fd = unsafe { OwnedFd::from_raw_fd(slave_raw) };

        let ws = libc::winsize {
            ws_row: rows,
            ws_col: cols,
            ws_xpixel: 0,
            ws_ypixel: 0,
        };
        let _ = unsafe { libc::ioctl(master_fd.as_raw_fd(), libc::TIOCSWINSZ, &ws) };

        let shell = resolve_login_shell();
        let slave_for_child = slave_fd.as_raw_fd();
        let mut cmd = Command::new(&shell);
        cmd.env("TERM", "xterm-256color")
            .env("COLORTERM", "truecolor");

        unsafe {
            cmd.pre_exec(move || {
                if libc::setsid() < 0 {
                    return Err(std::io::Error::last_os_error());
                }
                #[allow(clippy::useless_conversion)]
                if libc::ioctl(slave_for_child, libc::TIOCSCTTY.into(), 0) < 0 {
                    return Err(std::io::Error::last_os_error());
                }
                for target_fd in 0..=2 {
                    if libc::dup2(slave_for_child, target_fd) < 0 {
                        return Err(std::io::Error::last_os_error());
                    }
                }
                if slave_for_child > 2 {
                    libc::close(slave_for_child);
                }
                Ok(())
            });
        }

        let child = cmd
            .spawn()
            .map_err(|e| format!("failed to spawn shell '{shell}': {e}"))?;
        let child_pid = child.id();
        // Close parent's copy of slave fd so master sees EOF when child exits.
        drop(slave_fd);

        let reader_raw = unsafe { libc::dup(master_fd.as_raw_fd()) };
        if reader_raw < 0 {
            return Err(format!(
                "dup master pty failed: {}",
                std::io::Error::last_os_error()
            ));
        }
        set_cloexec(reader_raw);
        let mut reader_file = unsafe { File::from_raw_fd(reader_raw) };

        let (tx, rx) = mpsc::channel(64);
        let handle = PtyHandle {
            master_fd,
            child_pid,
            child: Mutex::new(Some(child)),
            terminated: AtomicBool::new(false),
        };

        tokio::task::spawn_blocking(move || {
            let mut buf = [0u8; PTY_READ_BUF_BYTES];
            loop {
                match reader_file.read(&mut buf) {
                    Ok(0) => break,
                    Ok(n) => {
                        if tx
                            .blocking_send(PtyOutput::Data(buf[..n].to_vec()))
                            .is_err()
                        {
                            break;
                        }
                    }
                    Err(ref e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
                    Err(_) => break,
                }
            }
            let _ = reader_file.flush();
        });

        Ok((rx, handle))
    }
}

#[cfg(windows)]
mod platform {
    use super::{PTY_READ_BUF_BYTES, PtyOutput};
    use std::ffi::OsStr;
    use std::os::windows::ffi::OsStrExt;
    use std::ptr;
    use std::sync::Mutex;
    use std::sync::atomic::{AtomicBool, Ordering};
    use tokio::sync::mpsc;
    use windows_sys::Win32::Foundation::{CloseHandle, HANDLE, INVALID_HANDLE_VALUE, STILL_ACTIVE};
    use windows_sys::Win32::Security::SECURITY_ATTRIBUTES;
    use windows_sys::Win32::Storage::FileSystem::{ReadFile, WriteFile};
    use windows_sys::Win32::System::Console::{
        COORD, ClosePseudoConsole, CreatePseudoConsole, HPCON, ResizePseudoConsole,
    };
    use windows_sys::Win32::System::JobObjects::{
        AssignProcessToJobObject, CreateJobObjectW, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
        JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JobObjectExtendedLimitInformation,
        SetInformationJobObject,
    };
    use windows_sys::Win32::System::Pipes::CreatePipe;
    use windows_sys::Win32::System::Threading::{
        CreateProcessW, DeleteProcThreadAttributeList, EXTENDED_STARTUPINFO_PRESENT,
        GetExitCodeProcess, INFINITE, InitializeProcThreadAttributeList,
        PROC_THREAD_ATTRIBUTE_PSEUDOCONSOLE, PROCESS_INFORMATION, STARTUPINFOEXW,
        TerminateProcess, UpdateProcThreadAttribute, WaitForSingleObject,
    };

    pub struct PtyHandle {
        hpc: Mutex<HPCON>,
        in_write: HANDLE,
        process: HANDLE,
        thread: HANDLE,
        job: HANDLE,
        terminated: AtomicBool,
    }

    unsafe impl Send for PtyHandle {}
    unsafe impl Sync for PtyHandle {}

    impl PtyHandle {
        pub fn write_all(&self, data: &[u8]) -> Result<(), String> {
            let mut offset = 0usize;
            while offset < data.len() {
                let mut written: u32 = 0;
                let chunk = &data[offset..data.len().min(offset + 65536)];
                let ok = unsafe {
                    WriteFile(
                        self.in_write,
                        chunk.as_ptr(),
                        chunk.len() as u32,
                        &mut written,
                        ptr::null_mut(),
                    )
                };
                if ok == 0 {
                    return Err(format!(
                        "ConPTY WriteFile failed: {}",
                        std::io::Error::last_os_error()
                    ));
                }
                if written == 0 {
                    break;
                }
                offset += written as usize;
            }
            Ok(())
        }

        pub fn resize(&self, cols: u16, rows: u16) -> Result<(), String> {
            let guard = self
                .hpc
                .lock()
                .map_err(|_| "hpc lock poisoned".to_string())?;
            if *guard == 0 {
                return Err("ConPTY already closed".into());
            }
            let hr = unsafe {
                ResizePseudoConsole(
                    *guard,
                    COORD {
                        X: cols as i16,
                        Y: rows as i16,
                    },
                )
            };
            if hr != 0 {
                return Err(format!("ResizePseudoConsole failed: 0x{hr:08x}"));
            }
            Ok(())
        }

        pub fn terminate(&self) {
            if self.terminated.swap(true, Ordering::AcqRel) {
                return;
            }
            if let Ok(mut guard) = self.hpc.lock()
                && *guard != 0
            {
                unsafe { ClosePseudoConsole(*guard) };
                *guard = 0;
            }
            unsafe {
                if self.job != ptr::null_mut() && self.job != INVALID_HANDLE_VALUE {
                    CloseHandle(self.job);
                }
                if self.process != ptr::null_mut() && self.process != INVALID_HANDLE_VALUE {
                    let _ = TerminateProcess(self.process, 1);
                }
            }
        }

        pub fn wait_exit_code(&self) -> i32 {
            unsafe {
                let _ = WaitForSingleObject(self.process, 2000);
                let mut code: u32 = 0;
                if GetExitCodeProcess(self.process, &mut code) != 0 && code != STILL_ACTIVE as u32 {
                    return code as i32;
                }
            }
            0
        }
    }

    impl Drop for PtyHandle {
        fn drop(&mut self) {
            self.terminate();
            unsafe {
                if self.in_write != ptr::null_mut() && self.in_write != INVALID_HANDLE_VALUE {
                    CloseHandle(self.in_write);
                }
                if self.thread != ptr::null_mut() && self.thread != INVALID_HANDLE_VALUE {
                    CloseHandle(self.thread);
                }
                if self.process != ptr::null_mut() && self.process != INVALID_HANDLE_VALUE {
                    CloseHandle(self.process);
                }
            }
        }
    }

    fn resolve_windows_shell() -> Vec<u16> {
        let cmd = std::env::var("COMSPEC").unwrap_or_else(|_| "powershell.exe".to_string());
        OsStr::new(&cmd)
            .encode_wide()
            .chain(std::iter::once(0))
            .collect()
    }

    pub fn spawn_pty(
        cols: u16,
        rows: u16,
    ) -> Result<(mpsc::Receiver<PtyOutput>, PtyHandle), String> {
        let mut sa = SECURITY_ATTRIBUTES {
            nLength: std::mem::size_of::<SECURITY_ATTRIBUTES>() as u32,
            lpSecurityDescriptor: ptr::null_mut(),
            bInheritHandle: 0,
        };
        let mut in_read: HANDLE = ptr::null_mut();
        let mut in_write: HANDLE = ptr::null_mut();
        let mut out_read: HANDLE = ptr::null_mut();
        let mut out_write: HANDLE = ptr::null_mut();

        if unsafe { CreatePipe(&mut in_read, &mut in_write, &mut sa, 0) } == 0 {
            return Err("CreatePipe(in) failed".into());
        }
        if unsafe { CreatePipe(&mut out_read, &mut out_write, &mut sa, 0) } == 0 {
            unsafe {
                CloseHandle(in_read);
                CloseHandle(in_write);
            }
            return Err("CreatePipe(out) failed".into());
        }

        let mut hpc: HPCON = 0;
        let hr = unsafe {
            CreatePseudoConsole(
                COORD {
                    X: cols as i16,
                    Y: rows as i16,
                },
                in_read,
                out_write,
                0,
                &mut hpc,
            )
        };
        unsafe {
            CloseHandle(in_read);
            CloseHandle(out_write);
        }
        if hr != 0 {
            unsafe {
                CloseHandle(in_write);
                CloseHandle(out_read);
            }
            return Err(format!("CreatePseudoConsole failed: 0x{hr:08x}"));
        }

        let mut attr_size: usize = 0;
        unsafe {
            InitializeProcThreadAttributeList(ptr::null_mut(), 1, 0, &mut attr_size);
        }
        let mut attr_buf = vec![0u8; attr_size];
        let attr_list = attr_buf.as_mut_ptr().cast();
        if unsafe { InitializeProcThreadAttributeList(attr_list, 1, 0, &mut attr_size) } == 0 {
            unsafe {
                ClosePseudoConsole(hpc);
                CloseHandle(in_write);
                CloseHandle(out_read);
            }
            return Err("InitializeProcThreadAttributeList failed".into());
        }
        if unsafe {
            UpdateProcThreadAttribute(
                attr_list,
                0,
                PROC_THREAD_ATTRIBUTE_PSEUDOCONSOLE as usize,
                hpc as *const _,
                std::mem::size_of::<HPCON>(),
                ptr::null_mut(),
                ptr::null_mut(),
            )
        } == 0
        {
            unsafe {
                DeleteProcThreadAttributeList(attr_list);
                ClosePseudoConsole(hpc);
                CloseHandle(in_write);
                CloseHandle(out_read);
            }
            return Err("UpdateProcThreadAttribute failed".into());
        }

        let mut si: STARTUPINFOEXW = unsafe { std::mem::zeroed() };
        si.StartupInfo.cb = std::mem::size_of::<STARTUPINFOEXW>() as u32;
        si.lpAttributeList = attr_list;
        let mut pi: PROCESS_INFORMATION = unsafe { std::mem::zeroed() };
        let mut cmdline = resolve_windows_shell();

        let created = unsafe {
            CreateProcessW(
                ptr::null(),
                cmdline.as_mut_ptr(),
                ptr::null(),
                ptr::null(),
                0,
                EXTENDED_STARTUPINFO_PRESENT,
                ptr::null(),
                ptr::null(),
                &si.StartupInfo,
                &mut pi,
            )
        };
        unsafe {
            DeleteProcThreadAttributeList(attr_list);
        }
        if created == 0 {
            unsafe {
                ClosePseudoConsole(hpc);
                CloseHandle(in_write);
                CloseHandle(out_read);
            }
            return Err(format!(
                "CreateProcessW failed: {}",
                std::io::Error::last_os_error()
            ));
        }

        let job = unsafe { CreateJobObjectW(ptr::null(), ptr::null()) };
        if !job.is_null() {
            let mut info: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = unsafe { std::mem::zeroed() };
            info.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
            unsafe {
                let _ = SetInformationJobObject(
                    job,
                    JobObjectExtendedLimitInformation,
                    (&info as *const JOBOBJECT_EXTENDED_LIMIT_INFORMATION).cast(),
                    std::mem::size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
                );
                let _ = AssignProcessToJobObject(job, pi.hProcess);
            }
        }

        let (tx, rx) = mpsc::channel(64);
        let out_read_usize = out_read as usize;
        let proc_usize = pi.hProcess as usize;
        tokio::task::spawn_blocking(move || {
            let mut buf = [0u8; PTY_READ_BUF_BYTES];
            let out_h = out_read_usize as HANDLE;
            loop {
                let mut read_n: u32 = 0;
                let ok = unsafe {
                    ReadFile(
                        out_h,
                        buf.as_mut_ptr(),
                        buf.len() as u32,
                        &mut read_n,
                        ptr::null_mut(),
                    )
                };
                if ok == 0 || read_n == 0 {
                    break;
                }
                if tx
                    .blocking_send(PtyOutput::Data(buf[..read_n as usize].to_vec()))
                    .is_err()
                {
                    break;
                }
            }
            unsafe {
                CloseHandle(out_h);
                let _ = WaitForSingleObject(proc_usize as HANDLE, INFINITE);
                let mut code: u32 = 0;
                if GetExitCodeProcess(proc_usize as HANDLE, &mut code) != 0 {
                    let _ = tx.blocking_send(PtyOutput::Exited(code as i32));
                }
            }
        });

        Ok((
            rx,
            PtyHandle {
                hpc: Mutex::new(hpc),
                in_write,
                process: pi.hProcess,
                thread: pi.hThread,
                job,
                terminated: AtomicBool::new(false),
            },
        ))
    }
}

#[cfg(not(any(target_os = "linux", target_os = "macos", windows)))]
mod platform {
    use super::PtyOutput;
    use tokio::sync::mpsc;

    pub struct PtyHandle;

    impl PtyHandle {
        pub fn write_all(&self, _data: &[u8]) -> Result<(), String> {
            Err("remote terminal is only supported on desktop hosts".into())
        }
        pub fn resize(&self, _cols: u16, _rows: u16) -> Result<(), String> {
            Ok(())
        }
        pub fn terminate(&self) {}
        pub fn wait_exit_code(&self) -> i32 {
            1
        }
    }

    pub fn spawn_pty(
        _cols: u16,
        _rows: u16,
    ) -> Result<(mpsc::Receiver<PtyOutput>, PtyHandle), String> {
        Err("remote terminal is only supported on desktop hosts".into())
    }
}
