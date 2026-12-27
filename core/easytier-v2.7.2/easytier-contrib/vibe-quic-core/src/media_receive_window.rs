//! Controller receive capacity for a video train concurrent with a keyframe.
//! The OS must be able to absorb a packet train even when the GUI
//! and decoder briefly contend with the QUIC reactor.
use std::net::UdpSocket;

#[cfg(any(
    windows,
    target_os = "linux",
    target_os = "android",
    target_vendor = "apple"
))]
use socket2::SockRef;

#[cfg(any(
    windows,
    target_os = "linux",
    target_os = "android",
    target_vendor = "apple"
))]
#[derive(Default)]
struct State {
    bytes: usize,
    // A duplicate handle shares its socket options. No additional reader,
    // receive queue, address binding or application frame queue is created.
    controls: [Option<(UdpSocket, usize)>; 2],
}

#[derive(Default)]
pub(crate) struct ReceiveWindow {
    #[cfg(any(
        windows,
        target_os = "linux",
        target_os = "android",
        target_vendor = "apple"
    ))]
    state: std::sync::Mutex<State>,
}

impl ReceiveWindow {
    #[cfg(any(
        windows,
        target_os = "linux",
        target_os = "android",
        target_vendor = "apple"
    ))]
    const CAPACITY: usize = 512 * 1024;
    // A single maximum data/parity train can exceed a default 64 KiB
    // Winsock queue before the user-mode QUIC reactor gets scheduled.
    #[cfg(any(
        windows,
        target_os = "linux",
        target_os = "android",
        target_vendor = "apple"
    ))]
    const MEDIA: usize = 256 * 1024;

    pub(crate) fn attach(&self, socket: &UdpSocket) {
        #[cfg(any(
            windows,
            target_os = "linux",
            target_os = "android",
            target_vendor = "apple"
        ))]
        {
            let Ok(addr) = socket.local_addr() else {
                return;
            };
            let Ok(bytes) = SockRef::from(socket).recv_buffer_size() else {
                return;
            };
            // Linux and Android report double the SO_RCVBUF request
            // (kernel bookkeeping). Store the value needed to restore it.
            // Keep the OS limit in force, even if it is below our target.
            #[cfg(any(target_os = "linux", target_os = "android"))]
            let bytes = bytes.div_ceil(2);
            let mut guard = self.state.lock().unwrap();
            let index = usize::from(addr.is_ipv6());
            if let Some((old, bytes)) = guard.controls[index].take()
                && guard.bytes > bytes
            {
                let _ = SockRef::from(&old).set_recv_buffer_size(bytes);
            }
            if bytes >= Self::CAPACITY {
                return;
            }
            if let Ok(control) = socket.try_clone() {
                if guard.bytes > bytes {
                    let _ = SockRef::from(&control).set_recv_buffer_size(guard.bytes);
                }
                guard.controls[index] = Some((control, bytes));
            }
        }
        #[cfg(not(any(
            windows,
            target_os = "linux",
            target_os = "android",
            target_vendor = "apple"
        )))]
        let _ = socket;
    }

    pub(crate) fn select(&self, video: bool, moves: bool) {
        #[cfg(any(
            windows,
            target_os = "linux",
            target_os = "android",
            target_vendor = "apple"
        ))]
        {
            let mut guard = self.state.lock().unwrap();
            let wanted = if !video {
                0
            } else if moves {
                Self::CAPACITY
            } else {
                Self::MEDIA
            };
            if guard.bytes == wanted {
                return;
            }
            for (socket, original) in guard.controls.iter().flatten() {
                let _ = SockRef::from(socket).set_recv_buffer_size(wanted.max(*original));
            }
            guard.bytes = wanted;
        }
        #[cfg(not(any(
            windows,
            target_os = "linux",
            target_os = "android",
            target_vendor = "apple"
        )))]
        let _ = (video, moves);
    }
}

#[cfg(all(test, any(target_os = "linux", target_os = "android")))]
#[test]
fn media_socket_honors_kernel_limit_and_restores_the_original_size() {
    let window = ReceiveWindow::default();
    let socket = UdpSocket::bind("127.0.0.1:0").unwrap();
    SockRef::from(&socket)
        .set_recv_buffer_size(32 * 1024)
        .unwrap();
    let size = || SockRef::from(&socket).recv_buffer_size().unwrap();
    let before = size();
    window.attach(&socket);
    assert_eq!(size(), before);
    window.select(true, true);
    let active = size();
    assert!(active >= before && active <= ReceiveWindow::CAPACITY * 2);
    window.select(true, true);
    assert_eq!(size(), active);
    window.select(false, false);
    assert_eq!(size(), before);
}

#[cfg(all(windows, test))]
mod tests {
    use super::*;

    // Winsock can keep a per-handle copy of SO_RCVBUF. Read through a new
    // duplicate to query the underlying endpoint after changing a sibling.
    fn capacity(s: &UdpSocket) -> usize {
        let fresh = s.try_clone().unwrap();
        SockRef::from(&fresh).recv_buffer_size().unwrap()
    }

    #[test]
    fn only_the_active_controller_socket_changes_capacity() {
        let control = ReceiveWindow::default();
        let first = UdpSocket::bind("127.0.0.1:0").unwrap();
        let second = UdpSocket::bind("127.0.0.1:0").unwrap();
        let first_size = capacity(&first);
        let second_size = capacity(&second);
        control.attach(&first);
        assert_eq!(capacity(&first), first_size);
        control.select(true, false);
        assert!(capacity(&first) >= ReceiveWindow::MEDIA);
        control.select(true, true);
        assert!(capacity(&first) >= ReceiveWindow::CAPACITY);
        assert_eq!(capacity(&second), second_size);

        // One complete video train plus parity must fit before the first
        // wake of the receiver. The sender and receiver are local test sockets.
        second.connect(first.local_addr().unwrap()).unwrap();
        for i in 0..128_u8 {
            second.send(&[i; 1280]).unwrap();
        }
        first
            .set_read_timeout(Some(std::time::Duration::from_secs(1)))
            .unwrap();
        let mut got = [false; 128];
        let mut data = [0u8; 1280];
        for _ in 0..128 {
            assert_eq!(first.recv(&mut data).unwrap(), data.len());
            got[data[0] as usize] = true;
        }
        assert!(got.iter().all(|&ok| ok));

        control.select(false, false);
        assert_eq!(capacity(&first), first_size);
        control.select(true, true);
        control.attach(&second);
        assert_eq!(capacity(&first), first_size);
        assert!(capacity(&second) >= ReceiveWindow::CAPACITY);
        control.select(false, false);
        assert_eq!(capacity(&second), second_size);
    }
}
