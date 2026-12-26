//! Clients of many networks on one loopback address.
//!
//! The relay limits what one client network may take. Not every system has more
//! than one loopback address, so the relay's socket reports a source address
//! that the test has chosen for the port of each client.

use quinn::{
    AsyncUdpSocket, Endpoint, UdpPoller,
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

/// The network of each client port.
#[derive(Debug, Clone, Default)]
pub(super) struct Networks(Arc<Mutex<HashMap<u16, IpAddr>>>);

impl Networks {
    /// Put the translation around the relay's socket.
    pub(super) fn wrap(&self, relay: Arc<dyn AsyncUdpSocket>) -> Arc<dyn AsyncUdpSocket> {
        Arc::new(TranslatedSocket {
            relay,
            networks: self.clone(),
        })
    }

    /// Open a client socket that the relay sees at `address`.
    pub(super) fn endpoint(&self, address: IpAddr) -> io::Result<Endpoint> {
        let endpoint = Endpoint::client(SocketAddr::from((Ipv4Addr::LOCALHOST, 0)))?;
        let port = endpoint.local_addr()?.port();
        self.0.lock().unwrap().insert(port, address);
        Ok(endpoint)
    }

    /// The address that the relay sees for a packet from `source`.
    fn seen(&self, source: SocketAddr) -> SocketAddr {
        let known = self.0.lock().unwrap().get(&source.port()).copied();
        SocketAddr::new(known.unwrap_or(source.ip()), source.port())
    }
}

#[derive(Debug)]
struct TranslatedSocket {
    relay: Arc<dyn AsyncUdpSocket>,
    networks: Networks,
}

impl AsyncUdpSocket for TranslatedSocket {
    fn create_io_poller(self: Arc<Self>) -> Pin<Box<dyn UdpPoller>> {
        Arc::clone(&self.relay).create_io_poller()
    }

    fn try_send(&self, transmit: &Transmit<'_>) -> io::Result<()> {
        self.relay.try_send(&Transmit {
            // Nothing leaves this host, whatever address the test has chosen.
            destination: SocketAddr::from((Ipv4Addr::LOCALHOST, transmit.destination.port())),
            ecn: transmit.ecn,
            contents: transmit.contents,
            segment_size: transmit.segment_size,
            src_ip: None,
        })
    }

    fn poll_recv(
        &self,
        cx: &mut Context<'_>,
        bufs: &mut [IoSliceMut<'_>],
        meta: &mut [RecvMeta],
    ) -> Poll<io::Result<usize>> {
        let received = self.relay.poll_recv(cx, bufs, meta);
        if let Poll::Ready(Ok(count)) = &received {
            for packet in &mut meta[..*count] {
                packet.addr = self.networks.seen(packet.addr);
            }
        }
        received
    }

    fn local_addr(&self) -> io::Result<SocketAddr> {
        self.relay.local_addr()
    }

    fn max_transmit_segments(&self) -> usize {
        self.relay.max_transmit_segments()
    }

    fn max_receive_segments(&self) -> usize {
        self.relay.max_receive_segments()
    }

    fn may_fragment(&self) -> bool {
        self.relay.may_fragment()
    }
}

#[tokio::test]
async fn the_relay_sees_the_chosen_address_of_each_client() {
    let networks = Networks::default();
    let address: IpAddr = "2001:db8:1:2::3".parse().unwrap();
    let client = networks.endpoint(address).unwrap();
    let port = client.local_addr().unwrap().port();
    let source = SocketAddr::from((Ipv4Addr::LOCALHOST, port));
    assert_eq!(networks.seen(source), SocketAddr::new(address, port));
    let unknown = SocketAddr::from((Ipv4Addr::LOCALHOST, port ^ 1));
    assert_eq!(networks.seen(unknown), unknown);
}
