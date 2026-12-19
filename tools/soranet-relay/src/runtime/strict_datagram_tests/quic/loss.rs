//! Lose selected encrypted loopback packets before Quinn receives them.

use super::*;
use quinn::{
    AsyncUdpSocket, Runtime, UdpPoller,
    udp::{RecvMeta, Transmit},
};
use std::{io::IoSliceMut, net::Ipv4Addr, task::ready};
use tokio::sync::oneshot;

#[derive(Debug)]
struct LossSocket {
    inner: Arc<dyn AsyncUdpSocket>,
    armed: StdMutex<Option<oneshot::Sender<()>>>,
}

impl LossSocket {
    fn drop_next_cell(&self) -> oneshot::Receiver<()> {
        let (tx, rx) = oneshot::channel();
        assert!(self.armed.lock().unwrap().replace(tx).is_none());
        rx
    }
}

impl AsyncUdpSocket for LossSocket {
    fn create_io_poller(self: Arc<Self>) -> Pin<Box<dyn UdpPoller>> {
        self.inner.clone().create_io_poller()
    }

    fn local_addr(&self) -> io::Result<SocketAddr> {
        self.inner.local_addr()
    }

    fn try_send(&self, transmit: &Transmit<'_>) -> io::Result<()> {
        assert!(transmit.destination.ip().is_loopback());
        self.inner.try_send(transmit)
    }

    fn poll_recv(
        &self,
        cx: &mut Context<'_>,
        bufs: &mut [IoSliceMut<'_>],
        meta: &mut [RecvMeta],
    ) -> Poll<io::Result<usize>> {
        loop {
            // Read one UDP packet at a time. Once TLS is established the only
            // large packets carry a cell. Small ACKs must still reach Quinn.
            let count = ready!(self.inner.poll_recv(cx, &mut bufs[..1], &mut meta[..1]))?;
            if count == 1
                && meta[0].len >= CONSTANT_RATE_CELL_BYTES
                && let Some(dropped) = self.armed.lock().unwrap().take()
            {
                assert_eq!(meta[0].len, meta[0].stride);
                dropped.send(()).unwrap();
                continue;
            }
            return Poll::Ready(Ok(count));
        }
    }
}

#[tokio::test]
async fn strict_quic_repairs_a_udp_burst_and_lost_first_repair() {
    timeout(Duration::from_secs(30), async {
        let udp = std::net::UdpSocket::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let runtime = Arc::new(quinn::TokioRuntime);
        let socket = Arc::new(LossSocket {
            inner: runtime.wrap_udp_socket(udp).unwrap(),
            armed: StdMutex::new(None),
        });
        let dialer =
            Endpoint::new_with_abstract_socket(Default::default(), None, socket.clone(), runtime)
                .unwrap();
        // Exclude large probe packets and keep each cell in its own packet.
        let mut transport = TransportConfig::default();
        transport
            .mtu_discovery_config(None)
            .enable_segmentation_offload(false);
        let pair =
            super::super::super::tests::strict_test_quic_pair_with_client(dialer, transport).await;
        let mut session = Session::from_pair(pair);
        let initial_loss = session.relay.connection.stats().path.lost_packets;
        for slot in 0..240 {
            // Never advance the slot until the client has either read the
            // expected record number or observed its loss at the UDP socket.
            let loss = matches!(slot, 8..=10 | 56).then(|| socket.drop_next_cell());
            let now = session.epoch + TICK * slot;
            session.client.send(slot, now);
            let down = session.relay.send(slot, now);
            let up = session.relay.read(slot).await;
            session.relay.state.receive(&up, now);
            if let Some(dropped) = loss {
                assert_eq!(
                    down,
                    if slot == 56 {
                        TickKind::Repair
                    } else {
                        TickKind::Data
                    }
                );
                dropped.await.unwrap();
            } else {
                let cell = session.client.read(slot).await;
                session.client.state.receive(&cell, now);
            }
            if (8..104).contains(&slot) {
                assert_eq!(session.client.state.delivered.len(), 8);
            }
        }
        assert_eq!(session.relay.state.repairs, [56, 104, 106, 108]);
        assert!(session.client.state.repairs.is_empty());
        session.client.state.check_delivery(&session.relay.state);
        session.relay.state.check_delivery(&session.client.state);
        session.client.check_wire(240, 236);
        session.relay.check_wire(240, 240);
        assert!(session.relay.connection.stats().path.lost_packets >= initial_loss + 4);
        session.finish().await;
    })
    .await
    .expect("bounded QUIC exchange through a lossy UDP socket");
}
