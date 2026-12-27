//! The TUN interface that carries one session's packets.
use std::{
    fs::File,
    future::Future,
    io::{self, Read as _, Write as _},
};
use tokio::io::unix::AsyncFd;

/// A device that reads and writes whole IP packets.
pub trait PacketDevice: Send + Sync + 'static {
    /// Reads one packet and returns its length.
    fn recv(&self, buffer: &mut [u8]) -> impl Future<Output = io::Result<usize>> + Send;
    /// Writes one packet and returns the accepted length.
    fn send(&self, packet: &[u8]) -> impl Future<Output = io::Result<usize>> + Send;
}
/// An exclusive, non-persistent TUN interface. The kernel removes it with the last copy of the
/// descriptor.
#[derive(Debug)]
pub struct TunDevice {
    file: AsyncFd<File>,
}
impl TunDevice {
    /// Creates the interface `name`, which must not exist yet.
    ///
    /// # Errors
    ///
    /// Returns an error when the interface exists or the kernel refuses it.
    #[cfg(target_os = "linux")]
    pub fn create(name: &str) -> io::Result<Self> {
        Self::from_owned_file(linux::open_exclusive_tun(name)?)
    }
    /// Refuses, because only Linux provides this TUN interface.
    ///
    /// # Errors
    ///
    /// Always returns [`io::ErrorKind::Unsupported`].
    #[cfg(not(target_os = "linux"))]
    pub fn create(name: &str) -> io::Result<Self> {
        Err(io::Error::new(
            io::ErrorKind::Unsupported,
            format!("cannot create {name}: sora-vpn-backend needs a Linux TUN host"),
        ))
    }
    /// Takes ownership of an open, nonblocking packet descriptor.
    ///
    /// # Errors
    ///
    /// Returns an error when the descriptor cannot be polled.
    pub fn from_owned_file(file: File) -> io::Result<Self> {
        // SAFETY: `File` owns a valid, stable descriptor. This private device
        // retains that owner in `AsyncFd` until deregistration/drop, and its I/O
        // methods only borrow the file; none replaces or closes the descriptor.
        // On registration failure, conversion drops the retained file owner.
        let file = unsafe { AsyncFd::register(file) }.map_err(io::Error::from)?;
        Ok(Self { file })
    }
    /// A second descriptor of the interface.
    #[cfg(all(test, target_os = "linux"))]
    pub(crate) fn copy(&self) -> io::Result<File> {
        self.file.get_ref().try_clone()
    }
}
impl PacketDevice for TunDevice {
    async fn recv(&self, buffer: &mut [u8]) -> io::Result<usize> {
        loop {
            let mut guard = self.file.readable().await?;
            if let Ok(result) = guard.try_io(|inner| inner.get_ref().read(buffer)) {
                return result;
            }
        }
    }
    async fn send(&self, packet: &[u8]) -> io::Result<usize> {
        loop {
            let mut guard = self.file.writable().await?;
            if let Ok(result) = guard.try_io(|inner| inner.get_ref().write(packet)) {
                return result;
            }
        }
    }
}
#[cfg(target_os = "linux")]
mod linux {
    use crate::address::LINUX_IFNAMSIZ;
    use std::{
        ffi::CStr,
        fs::{File, OpenOptions},
        io,
        os::{fd::AsRawFd as _, unix::fs::OpenOptionsExt as _},
    };

    const LINUX_IFF_TUN: nix::libc::c_short = 0x0001;
    const LINUX_IFF_NO_PI: nix::libc::c_short = 0x1000;
    const LINUX_IFF_TUN_EXCL: nix::libc::c_short = 0x8000_u16 as nix::libc::c_short;
    const LINUX_TUNSETIFF: nix::libc::c_ulong = 0x4004_54ca;

    pub(super) fn open_exclusive_tun(requested_name: &str) -> io::Result<File> {
        let name_bytes = requested_name.as_bytes();
        if name_bytes.is_empty() || name_bytes.len() >= LINUX_IFNAMSIZ {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                format!("invalid Linux interface name {requested_name}"),
            ));
        }
        // `OpenOptions` adds O_CLOEXEC, so `ip` and `iptables` children started
        // for other sessions cannot inherit and keep this interface alive.
        let file = OpenOptions::new()
            .read(true)
            .write(true)
            .custom_flags(nix::libc::O_NONBLOCK)
            .open("/dev/net/tun")?;
        // SAFETY: an all-zero `ifreq` is valid. The copied name is shorter than
        // the field, so it stays NUL-terminated.
        let mut request = unsafe { std::mem::zeroed::<nix::libc::ifreq>() };
        unsafe {
            std::ptr::copy_nonoverlapping(
                name_bytes.as_ptr().cast::<nix::libc::c_char>(),
                request.ifr_name.as_mut_ptr(),
                name_bytes.len(),
            );
            request.ifr_ifru.ifru_flags = create_flags() as _;
        }
        // SAFETY: the descriptor is open and `request` outlives the call.
        if unsafe { nix::libc::ioctl(file.as_raw_fd(), LINUX_TUNSETIFF as _, &mut request) } < 0 {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: the kernel returns a NUL-terminated interface name.
        let name = unsafe { CStr::from_ptr(request.ifr_name.as_ptr()) }.to_string_lossy();
        verify_requested_name(requested_name, &name)?;
        Ok(file)
    }
    pub(super) const fn create_flags() -> nix::libc::c_short {
        LINUX_IFF_TUN | LINUX_IFF_NO_PI | LINUX_IFF_TUN_EXCL
    }
    pub(super) fn verify_requested_name(requested: &str, returned: &str) -> io::Result<()> {
        if returned != requested {
            return Err(io::Error::other(format!(
                "kernel returned TUN interface `{returned}` instead of requested `{requested}`"
            )));
        }
        Ok(())
    }
    #[cfg(test)]
    mod tests {
        use super::*;
        #[test]
        fn tun_creation_requests_exclusive_interface_ownership() {
            let flags = create_flags();
            assert_ne!(flags & LINUX_IFF_TUN, 0);
            assert_ne!(flags & LINUX_IFF_NO_PI, 0);
            assert_ne!(flags & LINUX_IFF_TUN_EXCL, 0);
            verify_requested_name("svpn0", "svpn0").expect("exact kernel name");
            assert!(verify_requested_name("svpn0", "svpn1").is_err());
        }
        // TODO: Linux with CAP_NET_ADMIN; run
        // `sudo -E unshare --net cargo test -p sora-vpn-backend --lib tun_descriptor -- --ignored`.
        #[test]
        #[ignore = "creates a TUN interface; needs CAP_NET_ADMIN in a private network namespace"]
        fn tun_descriptor_is_exclusive_and_closed_on_exec() {
            let _alone = crate::test_support::REAL_HOST.blocking_lock();
            let file = open_exclusive_tun("svpntest0").expect("create interface");
            // SAFETY: F_GETFD only reads flags of an open descriptor.
            let flags = unsafe { nix::libc::fcntl(file.as_raw_fd(), nix::libc::F_GETFD) };
            assert_ne!(flags & nix::libc::FD_CLOEXEC, 0);
            assert!(open_exclusive_tun("svpntest0").is_err(), "exclusive name");
            drop(file);
            open_exclusive_tun("svpntest0").expect("closing removes the interface");
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        os::fd::{AsRawFd as _, OwnedFd},
        time::Duration,
    };
    use tokio::time::timeout;
    #[tokio::test]
    async fn tun_file_registration_retains_io_and_closes_on_drop() {
        let (socket, mut peer) = std::os::unix::net::UnixStream::pair().expect("socket pair");
        socket.set_nonblocking(true).expect("nonblocking device");
        peer.set_read_timeout(Some(Duration::from_secs(5)))
            .expect("bounded peer read");
        let file = File::from(OwnedFd::from(socket));
        let descriptor = file.as_raw_fd();
        let device = TunDevice::from_owned_file(file).expect("register owned descriptor");
        for payload in [b"first", b"again"] {
            peer.write_all(payload).expect("write inbound bytes");
            let mut received = [0; 5];
            let mut count = 0;
            while count < received.len() {
                let read = timeout(Duration::from_secs(5), device.recv(&mut received[count..]))
                    .await
                    .expect("bounded device read")
                    .expect("read inbound bytes");
                assert_ne!(read, 0);
                count += read;
            }
            assert_eq!(&received, payload);
            assert_eq!(device.file.get_ref().as_raw_fd(), descriptor);
        }
        let mut count = 0;
        while count < b"reply".len() {
            let written = timeout(Duration::from_secs(5), device.send(&b"reply"[count..]))
                .await
                .expect("bounded device write")
                .expect("write outbound bytes");
            assert_ne!(written, 0);
            count += written;
        }
        let mut received = [0; 5];
        peer.read_exact(&mut received).expect("read outbound bytes");
        assert_eq!(&received, b"reply");
        drop(device);
        assert_eq!(peer.read(&mut received).expect("peer observes close"), 0);
    }
    #[cfg(target_os = "linux")]
    #[tokio::test]
    async fn tun_file_registration_preserves_poll_registration_error() {
        let file = File::open("/dev/null").expect("non-pollable file");
        let error =
            TunDevice::from_owned_file(file).expect_err("epoll must reject a non-pollable file");
        assert_eq!(error.raw_os_error(), Some(nix::libc::EPERM));
    }
}
