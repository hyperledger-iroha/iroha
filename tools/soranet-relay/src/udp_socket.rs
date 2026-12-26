//! UDP sockets of the QUIC listeners.
//!
//! While the relay is busy, arriving packets wait in the receive buffer of the one socket that all
//! circuits share. The system drops what does not fit, without a word to the relay. Linux counts
//! more than two kilobytes for a packet of 1,232 bytes, so its default size holds 93 of them. That
//! is 5 ms of 100 strict circuits.
use std::{
    io,
    net::{SocketAddr, UdpSocket},
    sync::Arc,
};

use quinn::{
    Endpoint, EndpointConfig, ServerConfig, TokioRuntime,
    udp::{UdpSockRef, UdpSocketState},
};
use tracing::warn;

/// Size that the relay requests for the receive buffer of a listener.
///
/// The send buffer keeps its default size. Quinn waits while it is full, so nothing is lost, and a
/// larger one would only hide a path that is too slow.
pub(crate) const BUFFER_BYTES: usize = 8 * 1_024 * 1_024;

/// Open a QUIC listener at `address`.
pub(crate) fn listen(config: ServerConfig, address: SocketAddr) -> io::Result<Endpoint> {
    let socket = bind(address)?;
    let runtime = Arc::new(TokioRuntime);
    Endpoint::new(EndpointConfig::default(), Some(config), socket, runtime)
}

/// Bind a socket with a large receive buffer. A system that grants less does not stop the relay.
pub(crate) fn bind(address: SocketAddr) -> io::Result<UdpSocket> {
    let socket = UdpSocket::bind(address)?;
    let options = UdpSocketState::new(UdpSockRef::from(&socket))?;
    let size = || options.recv_buffer_size(UdpSockRef::from(&socket));
    enlarge(size()?, |bytes| {
        options.set_recv_buffer_size(UdpSockRef::from(&socket), bytes)
    });
    let receive_bytes = receive_buffer(&socket)?;
    if receive_bytes < BUFFER_BYTES {
        warn!(
            receive_bytes,
            wanted_bytes = BUFFER_BYTES,
            "the system limits the receive buffer, so it may drop packets of all circuits; \
             on Linux raise net.core.rmem_max"
        );
    }
    Ok(socket)
}

/// Size of the receive buffer that the system grants to `socket`.
pub(crate) fn receive_buffer(socket: &UdpSocket) -> io::Result<usize> {
    UdpSocketState::new(UdpSockRef::from(socket))?
        .recv_buffer_size(UdpSockRef::from(socket))
        .map(granted)
}

/// Request [`BUFFER_BYTES`]. Linux grants what it allows, other systems may refuse a large request.
fn enlarge(current: usize, set: impl Fn(usize) -> io::Result<()>) {
    let mut bytes = BUFFER_BYTES;
    while bytes > current && set(bytes).is_err() {
        bytes /= 2;
    }
}

/// Linux doubles the requested size for its own records and reports the double.
const fn granted(reported: usize) -> usize {
    if cfg!(target_os = "linux") {
        reported / 2
    } else {
        reported
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{cell::RefCell, net::Ipv4Addr};

    /// Packets of the size of a strict record that wait in `socket` while nobody reads it.
    fn held(socket: &UdpSocket) -> usize {
        let target = socket.local_addr().expect("address");
        let sender = UdpSocket::bind((Ipv4Addr::LOCALHOST, 0)).expect("sender");
        for _ in 0..2_000 {
            // The system may refuse to send when the receiver is full.
            let _ = sender.send_to(&[0; 1_232], target);
        }
        socket.set_nonblocking(true).expect("nonblocking");
        let mut buffer = [0; 2_048];
        std::iter::from_fn(|| socket.recv(&mut buffer).ok()).count()
    }

    #[test]
    fn a_listener_survives_a_longer_pause_than_an_ordinary_socket() {
        let address = SocketAddr::from((Ipv4Addr::LOCALHOST, 0));
        let ordinary = held(&UdpSocket::bind(address).expect("ordinary socket"));
        let listener = held(&bind(address).expect("listener"));
        assert!(ordinary > 0);
        assert!(listener > ordinary, "{listener} and {ordinary} packets");
        let size =
            |socket: io::Result<UdpSocket>| receive_buffer(&socket.expect("socket")).expect("size");
        assert!(size(bind(address)) > size(UdpSocket::bind(address)));
    }

    #[test]
    fn a_refused_size_is_halved_and_a_buffer_never_shrinks() {
        let requests = |current, limit| {
            let requests = RefCell::new(Vec::new());
            enlarge(current, |bytes| {
                requests.borrow_mut().push(bytes / 1_024);
                if bytes > limit {
                    return Err(io::Error::from(io::ErrorKind::OutOfMemory));
                }
                Ok(())
            });
            requests.into_inner()
        };
        assert_eq!(requests(200_000, usize::MAX), [8_192]);
        assert_eq!(requests(200_000, 3_000_000), [8_192, 4_096, 2_048]);
        assert_eq!(requests(5_000_000, 3_000_000), [8_192]);
        assert!(requests(BUFFER_BYTES, usize::MAX).is_empty());
    }
}
