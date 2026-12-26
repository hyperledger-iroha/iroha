//! UDP on 127.0.0.1 for tests of certified endpoints.
//!
//! A certified endpoint has a public address. The socket below sends every packet
//! to the same port on 127.0.0.1 instead, and shows the public address as the sender
//! of the answer. No packet leaves the machine. The connector still checks the signed
//! address or name, port, address policy, certificate chain and pin. No product code
//! uses this module.
use quinn::{
    AsyncUdpSocket, Endpoint, Runtime, UdpPoller,
    udp::{RecvMeta, Transmit},
};
use std::{
    collections::HashMap,
    io::{self, IoSliceMut},
    net::{IpAddr, Ipv4Addr, SocketAddr},
    pin::Pin,
    sync::{Arc, Mutex},
    task::{Context, Poll},
};

/// A public address for resolvers in tests.
pub const ANSWER: Ipv4Addr = Ipv4Addr::new(8, 8, 8, 8);

#[derive(Debug)]
struct Loopback {
    socket: Arc<dyn AsyncUdpSocket>,
    /// Public address of the relay on each port.
    relays: Mutex<HashMap<u16, IpAddr>>,
}

impl AsyncUdpSocket for Loopback {
    fn create_io_poller(self: Arc<Self>) -> Pin<Box<dyn UdpPoller>> {
        self.socket.clone().create_io_poller()
    }
    fn try_send(&self, transmit: &Transmit<'_>) -> io::Result<()> {
        let mut local = transmit.clone();
        let relay = local.destination;
        assert!(!relay.ip().is_loopback());
        let known = self.relays.lock().unwrap().insert(relay.port(), relay.ip());
        assert!(
            known.is_none_or(|ip| ip == relay.ip()),
            "two relays on one port"
        );
        local.destination.set_ip(Ipv4Addr::LOCALHOST.into());
        self.socket.try_send(&local)
    }
    fn poll_recv(
        &self,
        cx: &mut Context<'_>,
        bufs: &mut [IoSliceMut<'_>],
        meta: &mut [RecvMeta],
    ) -> Poll<io::Result<usize>> {
        let count = std::task::ready!(self.socket.poll_recv(cx, bufs, meta))?;
        let relays = self.relays.lock().unwrap();
        for packet in &mut meta[..count] {
            assert!(packet.addr.ip().is_loopback());
            packet.addr.set_ip(relays[&packet.addr.port()]);
        }
        Poll::Ready(Ok(count))
    }
    fn local_addr(&self) -> io::Result<SocketAddr> {
        self.socket.local_addr()
    }
}

/// Client endpoint on a free loopback port. It reaches nothing but loopback sockets.
///
/// # Panics
/// Panics outside a Tokio runtime or without a loopback socket.
pub fn outbound() -> Endpoint {
    let socket = std::net::UdpSocket::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    let runtime = Arc::new(quinn::TokioRuntime);
    let socket = Loopback {
        socket: runtime.wrap_udp_socket(socket).unwrap(),
        relays: Mutex::default(),
    };
    Endpoint::new_with_abstract_socket(Default::default(), None, Arc::new(socket), runtime).unwrap()
}
