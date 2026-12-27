//! One workbench per graphical session. The kernel drops the abstract address
//! with the last listener, including after an unclean exit.
use std::hash::{DefaultHasher, Hash, Hasher};
use std::io;
use std::os::fd::AsRawFd;
use std::os::linux::net::SocketAddrExt;
use std::os::unix::net::{SocketAddr, UnixListener, UnixStream};

fn session_address() -> io::Result<SocketAddr> {
    let mut key = DefaultHasher::new();
    for var in ["XDG_SESSION_ID", "WAYLAND_DISPLAY", "DISPLAY"] {
        std::env::var_os(var).hash(&mut key);
    }
    let uid = unsafe { libc::geteuid() };
    SocketAddr::from_abstract_name(format!("vvremote.{uid}.{:x}", key.finish()))
}

pub(super) fn is_local_user(peer: &UnixStream) -> bool {
    let mut cred = std::mem::MaybeUninit::<libc::ucred>::uninit();
    let mut len = size_of::<libc::ucred>() as libc::socklen_t;
    // SO_PEERCRED is supplied by the kernel, never supplied by the other app.
    unsafe {
        libc::getsockopt(
            peer.as_raw_fd(),
            libc::SOL_SOCKET,
            libc::SO_PEERCRED,
            cred.as_mut_ptr().cast(),
            &mut len,
        ) == 0
            && len as usize == size_of::<libc::ucred>()
            && cred.assume_init().uid == libc::geteuid()
    }
}

fn bind(addr: &SocketAddr, wake: bool) -> io::Result<UnixListener> {
    match UnixListener::bind_addr(addr) {
        Err(err) if err.kind() == io::ErrorKind::AddrInUse => {
            if wake {
                // A secondary click only opens the old window. A deliberate
                // restart waits quietly in acquire_for_launch instead.
                if UnixStream::connect_addr(addr).is_err() {
                    return UnixListener::bind_addr(addr);
                }
            }
            Err(err)
        }
        result => result,
    }
}

pub(super) fn acquire(wake: bool) -> Option<UnixListener> {
    match session_address().and_then(|addr| bind(&addr, wake)) {
        Ok(socket) => Some(socket),
        Err(err) => {
            if err.kind() != io::ErrorKind::AddrInUse {
                eprintln!("Could not open the workbench session socket: {err}");
            }
            None
        }
    }
}

#[test]
fn second_launch_wakes_once_and_relaunch_waits_for_the_previous_owner() {
    let addr = SocketAddr::from_abstract_name(format!("vd-test-{}", std::process::id())).unwrap();
    let owner = bind(&addr, false).unwrap();
    owner.set_nonblocking(true).unwrap();
    assert!(bind(&addr, false).is_err());
    assert_eq!(
        owner.accept().unwrap_err().kind(),
        io::ErrorKind::WouldBlock
    );
    assert!(bind(&addr, true).is_err());
    assert!(is_local_user(&owner.accept().unwrap().0));
    drop(owner);
    assert!(bind(&addr, false).is_ok());
}
