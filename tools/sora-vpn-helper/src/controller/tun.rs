//! The tunnel interface.
//!
//! The supervisor creates it, and the network worker gets a copy of its descriptor. The kernel
//! removes the interface with the last copy, together with its routes and name servers. Any process
//! with a copy could change that. The filter of the worker forbids it, and [`end_persistence`]
//! undoes it.

use std::{
    ffi::CStr,
    fs, io,
    os::{
        fd::{AsRawFd as _, OwnedFd},
        unix::fs::OpenOptionsExt as _,
    },
};

use nix::{fcntl, libc};
use sora_vpn_helper::tunnel::PacketDevice;
use tokio::io::{Interest, unix::AsyncFd};

use crate::controller::error::{ControllerError, refused};

const DEVICE: &str = "/dev/net/tun";
/// Whole IP packets without a header of the driver.
const PACKETS: libc::c_int = libc::IFF_TUN | libc::IFF_NO_PI;

/// Create an interface. This fails if there is already one with the same name.
pub(crate) fn create(name: &str) -> Result<OwnedFd, ControllerError> {
    let file = match fs::OpenOptions::new()
        .read(true)
        .write(true)
        .custom_flags(libc::O_NONBLOCK)
        .open(DEVICE)
    {
        Ok(file) => file,
        Err(error) => return refused(format!("cannot open {DEVICE}: {error}")),
    };
    let mut request = named_request(name)?;
    request.ifr_ifru.ifru_flags = flags(PACKETS | libc::IFF_TUN_EXCL);
    // SAFETY: the descriptor is open, and the kernel reads and writes one complete request.
    if unsafe { libc::ioctl(file.as_raw_fd(), libc::TUNSETIFF, &raw mut request) } < 0 {
        let error = io::Error::last_os_error();
        return refused(format!("cannot create the interface {name}: {error}"));
    }
    Ok(file.into())
}

/// Let an interface use IPv6 even if the host turns it off for new ones.
pub(crate) fn enable_ipv6(name: &str) -> io::Result<()> {
    match fs::write(format!("/proc/sys/net/ipv6/conf/{name}/disable_ipv6"), "0") {
        // The kernel has no IPv6.
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        other => other,
    }
}

/// Let the kernel remove the interface with the last descriptor, also if somebody made it
/// persistent.
pub(crate) fn end_persistence(interface: &OwnedFd) -> io::Result<()> {
    set_persistent(interface, 0)
}

fn set_persistent(interface: &OwnedFd, value: libc::c_ulong) -> io::Result<()> {
    // SAFETY: the descriptor is open, and the kernel takes the last argument as a number.
    if unsafe { libc::ioctl(interface.as_raw_fd(), libc::TUNSETPERSIST, value) } < 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

/// The interface as the network worker uses it.
pub(crate) struct TunDevice(AsyncFd<fs::File>);

impl TunDevice {
    /// Take over a received descriptor if it belongs to the interface with this name.
    pub(crate) fn adopt(descriptor: OwnedFd, name: &str) -> Result<Self, ControllerError> {
        let mut request = named_request("")?;
        // SAFETY: the descriptor is open, and the kernel writes one complete request.
        if unsafe { libc::ioctl(descriptor.as_raw_fd(), libc::TUNGETIFF, &raw mut request) } < 0 {
            return refused("the descriptor of the supervisor is not a tunnel interface");
        }
        // SAFETY: the kernel ends the name with a zero, and it always sets the flags.
        let (found, found_flags) = unsafe {
            (
                CStr::from_ptr(request.ifr_name.as_ptr()),
                request.ifr_ifru.ifru_flags,
            )
        };
        let mode =
            fcntl::OFlag::from_bits_truncate(fcntl::fcntl(&descriptor, fcntl::FcntlArg::F_GETFL)?);
        if found.to_bytes() != name.as_bytes()
            || found_flags != flags(PACKETS)
            || !mode.contains(fcntl::OFlag::O_NONBLOCK)
        {
            return refused("the supervisor has sent another interface");
        }
        Self::new(fs::File::from(descriptor))
    }

    fn new(file: fs::File) -> Result<Self, ControllerError> {
        // SAFETY: the value owns the open descriptor, and nothing replaces it before the value is
        // dropped.
        let file = unsafe { AsyncFd::register(file) }.map_err(io::Error::from)?;
        Ok(Self(file))
    }
}

impl PacketDevice for TunDevice {
    async fn recv(&self, packet: &mut [u8]) -> io::Result<usize> {
        self.0
            .async_io(Interest::READABLE, |file| {
                io::Read::read(&mut &*file, packet)
            })
            .await
    }

    async fn send(&self, packet: &[u8]) -> io::Result<usize> {
        self.0
            .async_io(Interest::WRITABLE, |file| {
                io::Write::write(&mut &*file, packet)
            })
            .await
    }
}

/// Request about the interface with this name, or about the one of the descriptor.
fn named_request(name: &str) -> Result<libc::ifreq, ControllerError> {
    // SAFETY: zeros are a valid value for all fields of this structure.
    let mut request: libc::ifreq = unsafe { std::mem::zeroed() };
    // The name must end with a zero.
    if name.len() >= request.ifr_name.len() {
        return refused(format!("the interface name {name} is too long"));
    }
    for (target, byte) in request.ifr_name.iter_mut().zip(name.bytes()) {
        *target = libc::c_char::from_ne_bytes([byte]);
    }
    Ok(request)
}

/// The kernel has 16 bits for the flags, and the highest one is in use.
fn flags(flags: libc::c_int) -> libc::c_short {
    let [low, high, ..] = flags.to_le_bytes();
    libc::c_short::from_le_bytes([low, high])
}

#[cfg(test)]
mod tests {
    use std::{os::unix::net::UnixDatagram, path::Path, time::Duration};

    use super::*;
    use crate::controller::command::COMMAND_TESTS;

    #[tokio::test]
    async fn packets_pass_one_by_one() {
        let (near, far) = UnixDatagram::pair().expect("sockets");
        far.set_nonblocking(true).expect("mode");
        let device = TunDevice::new(fs::File::from(OwnedFd::from(far))).expect("device");
        let mut packet = [0; 16];
        // An abandoned call takes no packet with it.
        let waiting = tokio::time::timeout(Duration::from_millis(10), device.recv(&mut packet));
        assert!(waiting.await.is_err());
        near.send(b"first").expect("send");
        near.send(b"second").expect("send");
        for expected in [&b"first"[..], b"second"] {
            let length = device.recv(&mut packet).await.expect("packet");
            assert_eq!(&packet[..length], expected);
        }
        assert_eq!(device.send(b"answer").await.expect("send"), 6);
        assert_eq!(near.recv(&mut packet).expect("packet"), 6);
    }

    #[test]
    fn other_descriptors_are_no_interface() {
        let null = fs::File::open("/dev/null").expect("file");
        assert!(TunDevice::adopt(null.into(), "srvpn0").is_err());
        assert!(create("a-name-that-is-too-long").is_err());
        let null = fs::File::open("/dev/null").expect("file");
        assert!(end_persistence(&null.into()).is_err());
    }

    // TODO: on Linux, run as root in a network namespace of its own:
    // `unshare --net cargo test -p sora-vpn-helper --bin sora-vpn-controller -- --ignored tun`.
    #[tokio::test]
    #[ignore = "needs root and creates an interface"]
    async fn an_interface_has_one_owner_and_ends_with_it() {
        const NAME: &str = "srvpntest0";
        // A command has a copy of every open descriptor until it runs, so no other test may start one.
        let _alone = COMMAND_TESTS.lock();
        let path = Path::new("/sys/class/net").join(NAME);
        let interface = create(NAME).expect("interface");
        enable_ipv6(NAME).expect("setting");
        assert!(path.exists());
        assert!(create(NAME).is_err(), "somebody else uses the name");
        let copy = interface.try_clone().expect("copy");
        assert!(TunDevice::adopt(copy, "srvpntest1").is_err());
        let device = TunDevice::adopt(interface.try_clone().expect("copy"), NAME).expect("device");
        drop(interface);
        assert!(path.exists());
        drop(device);
        assert!(!path.exists());

        // A process with a descriptor keeps the interface. Both ways out must work.
        let interface = create(NAME).expect("interface");
        set_persistent(&interface, 1).expect("persistent");
        end_persistence(&interface).expect("temporary again");
        drop(interface);
        assert!(!path.exists());
        let interface = create(NAME).expect("interface");
        set_persistent(&interface, 1).expect("persistent");
        drop(interface);
        assert!(path.exists());
        let deletion = std::process::Command::new("ip")
            .args(["link", "delete", "dev", NAME])
            .status()
            .expect("ip");
        assert!(deletion.success() && !path.exists());
    }
}
