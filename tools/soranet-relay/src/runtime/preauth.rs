//! Bounded ownership between QUIC address validation and circuit registration.

use super::{
    Connection, HandshakeError, QUIC_CONNECTION_RECEIVE_WINDOW_BYTES_V1, QUIC_MAX_BIDI_STREAMS_V1,
    QUIC_MAX_PENDING_HANDSHAKES_V1, QUIC_MAX_UNI_STREAMS_V1, SORANET_QUIC_ALPN, VarInt,
};
use crate::client_network;
use std::{
    net::{IpAddr, SocketAddr},
    sync::{Arc, Mutex},
};

// A single validated address may serve many independent clients behind NAT.
// Bound its concurrent work without allowing one address to occupy all slots.
const MAX_PENDING_PER_IP: usize = QUIC_MAX_PENDING_HANDSHAKES_V1 / 4;

pub(super) struct PendingHandshakes {
    slots: Mutex<[Option<IpAddr>; QUIC_MAX_PENDING_HANDSHAKES_V1]>,
    per_ip: usize,
}

pub(super) struct PendingHandshake {
    pool: Arc<PendingHandshakes>,
    index: usize,
    ip: IpAddr,
}

impl PendingHandshakes {
    pub(super) fn new(max_circuits_per_client: u32) -> Arc<Self> {
        Arc::new(Self {
            slots: Mutex::new([None; QUIC_MAX_PENDING_HANDSHAKES_V1]),
            per_ip: (max_circuits_per_client as usize).min(MAX_PENDING_PER_IP),
        })
    }

    // Bounded scans under a single lock. No waiting tasks, per-IP queues,
    // allocations or history survive the last pending handshake from a source.
    pub(super) fn acquire(self: &Arc<Self>, remote: SocketAddr) -> Option<PendingHandshake> {
        let ip = client_network(remote.ip());
        let mut slots = self.slots.lock().ok()?;
        if slots.iter().filter(|slot| **slot == Some(ip)).count() >= self.per_ip {
            return None;
        }
        let index = slots.iter().position(Option::is_none)?;
        slots[index] = Some(ip);
        Some(PendingHandshake {
            pool: Arc::clone(self),
            index,
            ip,
        })
    }
}

impl PendingHandshake {
    pub(super) fn matches(&self, remote: SocketAddr) -> bool {
        self.ip == client_network(remote.ip())
    }
}

impl Drop for PendingHandshake {
    fn drop(&mut self) {
        // Poisoning permanently closes admission. Cleanup cannot reopen it or
        // panic during unwinding.
        let mut slots = self.pool.slots.lock().unwrap_or_else(|e| e.into_inner());
        slots[self.index] = None;
    }
}

pub(super) fn check_transport(
    connection: &Connection,
    expected_name: &str,
) -> Result<(), HandshakeError> {
    let data = connection
        .handshake_data()
        .and_then(|data| data.downcast::<quinn::crypto::rustls::HandshakeData>().ok())
        .ok_or(HandshakeError::InvalidClient("missing QUIC TLS handshake"))?;
    if data.server_name.as_deref() != Some(expected_name)
        || data.protocol.as_deref() != Some(SORANET_QUIC_ALPN)
    {
        return Err(HandshakeError::InvalidClient(
            "QUIC transport identity mismatch",
        ));
    }
    Ok(())
}

pub(super) fn grant_application_credit(connection: &Connection) {
    connection.set_receive_window(VarInt::from_u32(QUIC_CONNECTION_RECEIVE_WINDOW_BYTES_V1));
    connection.set_max_concurrent_bi_streams(VarInt::from_u32(QUIC_MAX_BIDI_STREAMS_V1));
    connection.set_max_concurrent_uni_streams(VarInt::from_u32(QUIC_MAX_UNI_STREAMS_V1));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pending_tls_slots_share_nat_and_mapped_addresses_without_starving_other_ips() {
        let pending = PendingHandshakes::new(2);
        let first = "192.0.2.1:41001".parse().unwrap();
        let second = "192.0.2.1:41002".parse().unwrap();
        let mapped = "[::ffff:192.0.2.1]:41003".parse().unwrap();
        let other = "192.0.2.2:41001".parse().unwrap();
        let a = pending.acquire(first).unwrap();
        let _b = pending.acquire(second).unwrap();
        assert!(a.matches(mapped));
        assert!(!a.matches(other));
        assert!(pending.acquire(mapped).is_none());
        let _c = pending.acquire(other).unwrap();
        drop(a);
        let _d = pending.acquire(mapped).unwrap();
        assert!(pending.acquire(first).is_none());
    }

    #[test]
    fn pending_tls_slots_bound_global_capacity_and_release_all_source_state() {
        let pending = PendingHandshakes::new(u32::MAX);
        let first = "192.0.2.1:3001".parse().unwrap();
        let mut occupied: Vec<_> = (0..MAX_PENDING_PER_IP)
            .map(|_| pending.acquire(first).unwrap())
            .collect();
        assert!(pending.acquire(first).is_none());
        for i in occupied.len()..QUIC_MAX_PENDING_HANDSHAKES_V1 {
            let address = SocketAddr::from(([192, 0, 2, i as u8], 3001));
            occupied.push(pending.acquire(address).unwrap());
        }
        let another = "198.51.100.2:3001".parse().unwrap();
        assert!(pending.acquire(another).is_none());
        occupied.pop();
        occupied.push(pending.acquire(another).unwrap());
        drop(occupied);
        assert!(pending.slots.lock().unwrap().iter().all(Option::is_none));
    }

    #[test]
    fn hosts_of_one_ipv6_network_share_the_pending_slots() {
        let pending = PendingHandshakes::new(1);
        let slot = pending
            .acquire("[2001:db8:1:2::1]:9001".parse().unwrap())
            .unwrap();
        let neighbour = "[2001:db8:1:2:ffff::9]:9001".parse().unwrap();
        assert!(pending.acquire(neighbour).is_none());
        let other = "[2001:db8:1:3::1]:9001".parse().unwrap();
        assert!(!slot.matches(other));
        assert!(pending.acquire(other).is_some());
        drop(slot);
        assert!(pending.acquire(neighbour).is_some());
    }

    #[tokio::test]
    async fn pending_tls_slot_is_released_on_task_cancellation() {
        let pending = PendingHandshakes::new(1);
        let remote = "[2001:db8::1]:9001".parse().unwrap();
        let slot = pending.acquire(remote).unwrap();
        let task = tokio::spawn(async move {
            let _slot = slot;
            std::future::pending::<()>().await;
        });
        assert!(pending.acquire(remote).is_none());
        task.abort();
        assert!(task.await.unwrap_err().is_cancelled());
        assert!(pending.acquire(remote).is_some());
    }
}
