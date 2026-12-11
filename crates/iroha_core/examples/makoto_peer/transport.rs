//! Bounded blocking-pipe adapter for one authenticated Sumeragi service peer.
use std::{
    collections::BTreeMap,
    io::{self, Read, Write},
    sync::Arc,
    time::Duration,
};

use iroha_config::parameters::actual::Network;
use iroha_core::{
    IrohaNetwork, NetworkMessage,
    sumeragi::{
        crypto::core_key,
        driver::traits::{Frame, Net, SendOutcome},
        net::{P2pNet, subscription_filters},
    },
};
use iroha_data_model::NetworkId;
use iroha_futures::supervisor::{Child, ShutdownSignal};
use iroha_model_base::peer::Peer;
use iroha_p2p::{
    P2pIdentityKeys,
    network::{
        HandshakeCapabilities,
        message::{UpdatePeers, UpdateTopology},
    },
    peer::message::PeerMessage,
};
use iroha_sumeragi::{
    message::{MAX_SYNC_ENTRIES, SyncRequest, TrafficClass, WireMessage},
    types::Hash32,
};
use tokio::sync::mpsc;

pub type Error = Box<dyn std::error::Error + Send + Sync>;
pub type Result<T> = std::result::Result<T, Error>;

// The request has fixed-size protocol fields. In particular a peer cannot ask the
// adapter to relay arbitrary consensus votes, proposals or payloads through stdin.
const MAX_REQUEST: usize = 1024;

pub fn read_record(mut input: impl Read, limit: usize) -> Result<Option<Vec<u8>>> {
    let mut prefix = [0; 4];
    if input.read(&mut prefix[..1])? == 0 {
        return Ok(None);
    }
    input.read_exact(&mut prefix[1..])?;
    let size = u32::from_le_bytes(prefix) as usize;
    if size == 0 || size > limit {
        return Err("pipe frame exceeds the allowed size".into());
    }
    let mut bytes = vec![0; size];
    input.read_exact(&mut bytes)?;
    Ok(Some(bytes))
}

pub fn write_record(mut output: impl Write, bytes: &[u8]) -> Result<()> {
    output.write_all(&u32::try_from(bytes.len())?.to_le_bytes())?;
    output.write_all(bytes)?;
    output.flush()?;
    Ok(())
}

pub struct Endpoint {
    pub network: IrohaNetwork,
    source: Peer,
    instance: Hash32,
    pub bulk_limit: usize,
    timeout: Duration,
    shutdown: ShutdownSignal,
    _child: Child,
}

impl Drop for Endpoint {
    fn drop(&mut self) {
        self.shutdown.send();
    }
}

impl Endpoint {
    pub async fn connect(
        keys: P2pIdentityKeys,
        config: Network,
        network_id: NetworkId,
        caps: HandshakeCapabilities,
        source: Peer,
        instance: Hash32,
        listener: Option<std::net::TcpListener>,
    ) -> Result<Self> {
        if keys.node().public_key() == source.id().public_key() {
            return Err("observer and remote peer must have distinct identities".into());
        }
        core_key(source.id().public_key())?;
        // The p2p API takes std sets; build them from iterators so the crate's
        // disallowed `HashSet` type is never named here.
        let remote = source.id().clone();
        let shutdown = ShutdownSignal::new();
        let timeout = config.idle_timeout;
        let bulk_limit = config.max_frame_bytes_block_sync;
        let (network, child) = IrohaNetwork::start_with_crypto_and_initial_authorities(
            keys,
            config,
            network_id,
            caps,
            std::iter::once(remote.clone()).collect(),
            Default::default(),
            listener,
            shutdown.clone(),
        )
        .await?;
        network.update_topology(UpdateTopology(std::iter::once(remote).collect()));
        network.update_peers_addresses(UpdatePeers(vec![(
            source.id().clone(),
            source.address().clone(),
        )]));
        Ok(Self {
            network,
            source,
            instance,
            bulk_limit,
            timeout,
            shutdown,
            _child: child,
        })
    }

    pub fn subscribe(
        &self,
        class: TrafficClass,
    ) -> Result<mpsc::Receiver<PeerMessage<NetworkMessage>>> {
        let (_, filter) = subscription_filters()
            .into_iter()
            .find(|(item, _)| *item == class)
            .ok_or("unknown traffic class")?;
        let (tx, rx) = mpsc::channel(4);
        self.network
            .subscribe_to_peers_messages_with_filter(tx, filter)
            .map_err(|_| "P2P subscriber registration failed")?;
        Ok(rx)
    }

    pub async fn wait_online(&self) -> Result<()> {
        let mut peers = self.network.online_peers_receiver();
        tokio::time::timeout(
            self.timeout,
            peers.wait_for(|set| set.iter().any(|peer| peer.id() == self.source.id())),
        )
        .await.map_err(|_| {
            format!("timed out awaiting an authenticated connection to {} at {} after {:?}; check reachability, admission and both peers' handshake capabilities",
                self.source.id().public_key(), self.source.address(), self.timeout)
        })??;
        Ok(())
    }

    pub async fn send(&self, bytes: Vec<u8>, class: TrafficClass) -> Result<()> {
        let frame = Frame {
            instance: self.instance,
            class,
            bytes: Arc::from(bytes),
        };
        let net = P2pNet::new(self.network.clone());
        let mut result = net.send(&core_key(self.source.id().public_key())?, &frame);
        tokio::time::timeout(self.timeout, async {
            loop {
                match std::mem::replace(&mut result, SendOutcome::Closed) {
                    SendOutcome::Admitted => return Ok(()),
                    SendOutcome::Closed | SendOutcome::Rejected => {
                        return Err("P2P request admission failed".into());
                    }
                    SendOutcome::Backpressured(pending) => {
                        tokio::time::sleep(Duration::from_millis(10)).await;
                        result = pending.retry();
                    }
                }
            }
        })
        .await?
    }

    /// Both signed origin and authenticated direct connection must name the selected peer.
    pub async fn receive<F>(
        &self,
        rx: &mut mpsc::Receiver<PeerMessage<NetworkMessage>>,
        select: F,
    ) -> Result<Vec<u8>>
    where
        F: Fn(&WireMessage) -> bool + Send + Sync,
    {
        tokio::time::timeout(self.timeout, async {
            while let Some(message) = rx.recv().await {
                let (origin, direct, body, _, _retention) = message.into_parts();
                if origin.id() != self.source.id() || direct != *self.source.id() {
                    continue;
                }
                let NetworkMessage::Sumeragi(frame) = body else {
                    continue;
                };
                if frame.instance() != self.instance {
                    continue;
                }
                let decoded = WireMessage::decode(frame.bytes(), self.bulk_limit)?;
                if decoded.instance() == &self.instance && select(&decoded) {
                    return Ok(frame.bytes().to_vec());
                }
            }
            Err("P2P subscription closed".into())
        })
        .await?
    }
}

fn check_request(bytes: &[u8], instance: Hash32, bulk_limit: usize) -> Result<SyncRequest> {
    let WireMessage::SyncRequest(request) = WireMessage::decode(bytes, MAX_REQUEST)? else {
        return Err("expected a Sumeragi SyncRequest".into());
    };
    if request.instance != instance
        || request.from_height < 2
        || request.max_count == 0
        || usize::from(request.max_count) > MAX_SYNC_ENTRIES
        || request.max_bytes == 0
        || request.max_bytes as usize > bulk_limit
    {
        return Err("invalid sync instance, height or response budget".into());
    }
    Ok(request)
}

pub async fn bridge(endpoint: Endpoint) -> Result<()> {
    let mut row_counts = BTreeMap::new();
    let mut replies = endpoint.subscribe(TrafficClass::Bulk)?;
    endpoint.wait_online().await?;
    loop {
        let Some(bytes) =
            tokio::task::spawn_blocking(|| read_record(io::stdin().lock(), MAX_REQUEST)).await??
        else {
            return Ok(());
        };
        match WireMessage::decode(&bytes, MAX_REQUEST)? {
            WireMessage::SyncRequest(_) => {
                let request = check_request(&bytes, endpoint.instance, endpoint.bulk_limit)?;
                row_counts.clear();
                endpoint.send(bytes, TrafficClass::Control).await?;
                let reply = endpoint
                    .receive(&mut replies, |m| {
                        let WireMessage::SyncResponse(response) = m else {
                            return false;
                        };
                        response.blocks.len() <= usize::from(request.max_count)
                            && response.blocks.iter().enumerate().all(|(idx, entry)| {
                                request.from_height.checked_add(idx as u64)
                                    == Some(entry.manifest.header.height)
                                    && entry.commit_qc.height == entry.manifest.header.height
                            })
                    })
                    .await?;
                let WireMessage::SyncResponse(response) =
                    WireMessage::decode(&reply, endpoint.bulk_limit)?
                else {
                    return Err("expected solicited SyncResponse".into());
                };
                for entry in response.blocks {
                    let table = entry.manifest.availability;
                    if !table.has_valid_structure() {
                        return Err("malformed availability table".into());
                    }
                    let count = u32::from_be_bytes(table.as_slice()[..4].try_into()?);
                    row_counts.insert((entry.commit_qc.height, entry.commit_qc.block_hash), count);
                }
                tokio::task::spawn_blocking(move || write_record(io::stdout().lock(), &reply))
                    .await??;
            }
            WireMessage::PayloadRequest(request) if request.instance == endpoint.instance => {
                let &count = row_counts
                    .get(&(request.height, request.block_hash))
                    .ok_or("payload request is outside the last solicited sync response")?;
                endpoint.send(bytes, TrafficClass::Control).await?;
                let mut seen = vec![false; count as usize];
                // Bound the entire request, including duplicates, by the configured idle timeout.
                tokio::time::timeout(endpoint.timeout, async {
                    for _ in 0..count {
                        let reply = endpoint.receive(&mut replies, |m| {
                            matches!(m, WireMessage::PayloadChunk(row)
                                if row.height == request.height && row.block_hash == request.block_hash
                                    && row.index < count && !seen[row.index as usize])
                        }).await?;
                        let WireMessage::PayloadChunk(row) = WireMessage::decode(&reply, endpoint.bulk_limit)? else {
                            return Err::<(), Error>("expected a payload chunk".into());
                        };
                        seen[row.index as usize] = true;
                        tokio::task::spawn_blocking(move || write_record(io::stdout().lock(), &reply)).await??;
                    }
                    Ok(())
                }).await??;
            }
            _ => {
                return Err("only nonvoting sync and matching payload requests are allowed".into());
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn exact_pipe_framing_and_cap() {
        let mut bytes = Vec::new();
        write_record(&mut bytes, &[1, 2, 3]).unwrap();
        assert_eq!(read_record(&bytes[..], 3).unwrap(), Some(vec![1, 2, 3]));
        assert!(read_record(&bytes[..], 2).is_err());
        assert!(read_record(&bytes[..3], 3).is_err());
        assert!(read_record(&bytes[..6], 3).is_err());
        assert!(read_record(&[][..], 3).unwrap().is_none());
    }
    #[test]
    fn request_is_bound_to_the_instance_and_budget() {
        let instance = Hash32([1; 32]);
        let valid = SyncRequest {
            instance,
            from_height: 2,
            max_count: 1,
            max_bytes: 256,
        };
        let encode = |r| WireMessage::SyncRequest(r).encode().unwrap();
        assert_eq!(check_request(&encode(valid), instance, 256).unwrap(), valid);
        assert!(check_request(&encode(valid), Hash32([2; 32]), 256).is_err());
        assert!(check_request(&encode(valid), instance, 255).is_err());
        assert!(
            check_request(
                &encode(SyncRequest {
                    from_height: 1,
                    ..valid
                }),
                instance,
                256
            )
            .is_err()
        );
    }
}
