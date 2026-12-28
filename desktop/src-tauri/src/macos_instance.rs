//! LaunchServices delivers Dock opens to an existing app. This socket also
//! covers terminal launches and a restart while the old workbench is exiting.
#[cfg(any(test, feature = "desktop-shell"))]
use std::fs::{self, File, OpenOptions, TryLockError};
#[cfg(any(test, feature = "desktop-shell"))]
use std::io;
#[cfg(any(test, feature = "desktop-shell"))]
use std::os::fd::AsRawFd;
#[cfg(any(test, feature = "desktop-shell"))]
use std::os::unix::{
    fs::{DirBuilderExt, FileTypeExt, MetadataExt, OpenOptionsExt},
    net::{UnixListener, UnixStream},
};
#[cfg(any(test, feature = "desktop-shell"))]
use std::path::Path;

#[cfg(any(test, feature = "desktop-shell"))]
pub(super) fn is_local_user(peer: &UnixStream) -> bool {
    let (mut uid, mut gid) = (0, 0);
    // SAFETY: the stream remains open and both output slots live for the call.
    unsafe { libc::getpeereid(peer.as_raw_fd(), &mut uid, &mut gid) == 0 && uid == libc::geteuid() }
}

// A child can briefly keep a duplicate open across process creation. End
// ownership explicitly instead of waiting for the last descriptor to close.
#[cfg(any(test, feature = "desktop-shell"))]
#[derive(Debug)]
pub(super) struct OwnerLock(File);

#[cfg(any(test, feature = "desktop-shell"))]
impl Drop for OwnerLock {
    fn drop(&mut self) {
        let _ = self.0.unlock();
    }
}

#[cfg(any(test, feature = "desktop-shell"))]
fn bind(dir: &Path, wake: bool) -> io::Result<(OwnerLock, UnixListener)> {
    match fs::DirBuilder::new().mode(0o700).create(dir) {
        Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
        result => result?,
    }
    let metadata = dir.symlink_metadata()?;
    let uid = unsafe { libc::geteuid() };
    if !metadata.is_dir() || metadata.uid() != uid || metadata.mode() & 0o077 != 0 {
        return Err(io::ErrorKind::PermissionDenied.into());
    }
    let address = dir.join("wake.sock");
    let guard = OpenOptions::new().create(true).write(true).truncate(false)
        .custom_flags(libc::O_NOFOLLOW).mode(0o600).open(dir.join("owner.lock"))?;
    match guard.try_lock() {
        Err(TryLockError::WouldBlock) => {
            if wake { let _ = UnixStream::connect(&address); }
            return Err(io::ErrorKind::AddrInUse.into());
        }
        Err(TryLockError::Error(e)) => return Err(e),
        Ok(()) => {}
    }
    let guard = OwnerLock(guard);
    // Only the lock owner can remove an orphan from a previous launch.
    if let Ok(old) = address.symlink_metadata() {
        if !old.file_type().is_socket() || old.uid() != uid {
            return Err(io::ErrorKind::PermissionDenied.into());
        }
        fs::remove_file(&address)?;
    }
    Ok((guard, UnixListener::bind(address)?))
}

pub(crate) fn darwin_user_temp_dir() -> Option<String> {
    const CS_DARWIN_USER_TEMP_DIR: libc::c_int = 65537;
    let mut buf = [0u8; 256];
    // SAFETY: `buf` is valid writable memory of `buf.len()` bytes for `confstr`.
    let len = unsafe {
        libc::confstr(
            CS_DARWIN_USER_TEMP_DIR,
            buf.as_mut_ptr().cast(),
            buf.len(),
        )
    };
    if len == 0 || len >= buf.len() {
        return None;
    }
    let nul = buf[..len].iter().position(|&b| b == 0).unwrap_or(len);
    let s = std::str::from_utf8(&buf[..nul]).ok()?.trim_end_matches('/');
    (s.starts_with('/') && s.len() <= 76).then(|| s.to_string())
}

#[cfg(feature = "desktop-shell")]
pub(super) fn acquire(wake: bool) -> Option<(OwnerLock, UnixListener)> {
    let uid = unsafe { libc::geteuid() };
    let dir = darwin_user_temp_dir()
        .map(|base| format!("{base}/vvremote-lobby"))
        .unwrap_or_else(|| format!("/tmp/vvremote-lobby-{uid}"));
    match bind(Path::new(&dir), wake) {
        Ok(owner) => Some(owner),
        Err(e) => {
            if e.kind() != io::ErrorKind::AddrInUse {
                eprintln!("Could not open the workbench session socket: {e}");
            }
            None
        }
    }
}

#[test]
fn restart_does_not_wake_old_lobby_and_orphan_does_not_block_relaunch() {
    let dir = std::path::PathBuf::from(format!("/tmp/vvremote-lobby-test-{}", std::process::id()));
    let (owner, listener) = bind(&dir, false).unwrap();
    listener.set_nonblocking(true).unwrap();
    assert_eq!(bind(&dir, false).unwrap_err().kind(), io::ErrorKind::AddrInUse);
    assert_eq!(listener.accept().unwrap_err().kind(), io::ErrorKind::WouldBlock);
    assert_eq!(bind(&dir, true).unwrap_err().kind(), io::ErrorKind::AddrInUse);
    assert!(is_local_user(&listener.accept().unwrap().0));

    // Hold the same two descriptors a concurrent launch and the wake thread
    // may keep alive. Relaunch must work before either copy disappears.
    let inherited = owner.0.try_clone().unwrap();
    let wake_thread = listener.try_clone().unwrap();
    drop(listener);
    drop(owner);
    let next = bind(&dir, false).unwrap();
    drop(inherited);
    drop(wake_thread);
    assert_eq!(bind(&dir, false).unwrap_err().kind(), io::ErrorKind::AddrInUse);
    drop(next);
    fs::remove_file(dir.join("wake.sock")).unwrap();
    fs::remove_file(dir.join("owner.lock")).unwrap();
    fs::remove_dir(dir).unwrap();
}
