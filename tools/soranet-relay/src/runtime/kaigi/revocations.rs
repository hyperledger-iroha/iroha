//! The newest revocation of every channel, kept until its grant expires. The ended sessions that it
//! names are kept only while a ticket for one of them can hold.
//!
//! One store serves all circuits. A change reaches every live session at once through a watch
//! channel, and the disk before the next route opens. Entries are never evicted to make room.
use crate::store_clock;
use iroha_crypto::soranet::durable_snapshot::DurableSnapshot;
use iroha_data_model::soranet::{
    Digest32, RelayId,
    kaigi_route::{
        KAIGI_ROUTE_SESSION_MAX_MS_V1, KaigiRouteError, KaigiRouteGrantBodyV1,
        KaigiRouteRevocationV1, KaigiRouteTicketBodyV1,
    },
};
use norito::codec::{Decode, Encode};
use std::{collections::HashMap, io, path::Path, sync::Arc, time::Duration};
use tokio::sync::{Mutex, watch};

const SNAPSHOT_VERSION_V1: u8 = 1;
/// Most ended sessions retained for all channels together.
const REVOKED_SESSIONS_MAX: usize = 65_536;
/// Bytes of a snapshot with every channel and session the configuration admits.
const SNAPSHOT_MAX_BYTES: usize = 16 * 1024 * 1024;

/// One issuer's channel at one hub. Whatever a relay holds against it affects nobody else's
/// channel, even one that reuses the channel identifier.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Decode, Encode, norito::NoritoSchema,
)]
#[norito_schema(name = "soranet_relay::runtime::kaigi::RevokedChannelV1")]
pub(super) struct Channel {
    hub_public_key: [u8; 32],
    issuer_public_key: [u8; 32],
    channel_id: Digest32,
}
impl Channel {
    pub(super) fn of(grant: &KaigiRouteGrantBodyV1) -> Self {
        Self {
            hub_public_key: grant.hub_public_key,
            issuer_public_key: grant.issuer_public_key,
            channel_id: grant.channel_id,
        }
    }
}
#[derive(Debug, Clone, PartialEq, Eq, Decode, Encode, norito::NoritoSchema)]
#[norito_schema(name = "soranet_relay::runtime::kaigi::RevocationEntryV1")]
struct Entry {
    channel: Channel,
    /// End of the latest grant this relay has seen for the channel.
    expires_at_ms: u64,
    /// When the last ticket for a session that `revocation` names has ended. Issuers date no ticket
    /// ahead. If one does, the hub still refuses the session, because it keeps the names.
    sessions_until_ms: u64,
    /// The signature was checked on arrival. It covers the names that are dropped later.
    revocation: KaigiRouteRevocationV1,
}
#[derive(Debug, Decode, Encode, norito::NoritoSchema)]
#[norito_schema(name = "soranet_relay::runtime::kaigi::RevocationSnapshotV1")]
struct Snapshot {
    version: u8,
    relay_id: RelayId,
    pruned_through_ms: u64,
    entries: Vec<Entry>,
}

/// What every session reads.
#[derive(Debug, Default)]
pub(super) struct Live {
    entries: HashMap<Channel, Entry>,
    /// Ended sessions in all entries.
    sessions: usize,
    /// Entries or names were dropped up to this time. A grant or ticket that ended by then stays
    /// refused, even if the system clock moves back.
    pruned_through_ms: u64,
    /// Rises with every change that must reach the disk.
    revision: u64,
}
impl Live {
    fn prune(&mut self, now_ms: u64) {
        let before = (self.entries.len(), self.sessions);
        self.entries.retain(|_, entry| {
            if entry.sessions_until_ms <= now_ms {
                entry.revocation.body.revoked_sessions = Vec::new();
            }
            entry.expires_at_ms > now_ms
        });
        self.sessions = self.entries.values().map(sessions).sum();
        if (self.entries.len(), self.sessions) != before {
            self.pruned_through_ms = self.pruned_through_ms.max(now_ms);
            self.revision += 1;
        }
    }

    /// Refuse a ticket that its issuer has ended.
    pub(super) fn check(
        &self,
        grant: &KaigiRouteGrantBodyV1,
        ticket: &KaigiRouteTicketBodyV1,
    ) -> Result<(), KaigiRouteError> {
        if grant.expires_at_ms <= self.pruned_through_ms {
            return Err(KaigiRouteError::Expired);
        }
        self.entries
            .get(&Channel::of(grant))
            .map_or(Ok(()), |entry| entry.revocation.admit(ticket))
    }
}
fn sessions(entry: &Entry) -> usize {
    entry.revocation.body.revoked_sessions.len()
}

struct File {
    snapshot: DurableSnapshot,
    revision: u64,
}

/// Durable revocations of one relay.
pub(super) struct Revocations {
    relay_id: RelayId,
    capacity: usize,
    live: watch::Sender<Live>,
    file: Arc<Mutex<File>>,
}
impl Revocations {
    /// Open the store and prove that it can be written. Fails when an earlier wrong clock would
    /// make it refuse grants that still hold.
    pub(super) fn open(
        path: &Path,
        relay_id: RelayId,
        capacity: usize,
        now_ms: u64,
    ) -> io::Result<Self> {
        let (snapshot, bytes) = DurableSnapshot::open(path, SNAPSHOT_MAX_BYTES)?;
        let mut live = Live::default();
        if let Some(bytes) = bytes {
            live = load(&bytes, &relay_id, capacity)?;
            let lead = Duration::from_millis(live.pruned_through_ms.saturating_sub(now_ms));
            store_clock::check("Kaigi revocation store", lead).map_err(io::Error::other)?;
            live.prune(now_ms);
        }
        let mut file = File {
            snapshot,
            revision: live.revision,
        };
        file.snapshot.publish(&encode(&live, relay_id)?)?;
        Ok(Self {
            relay_id,
            capacity,
            live: watch::Sender::new(live),
            file: Arc::new(Mutex::new(file)),
        })
    }

    /// Follow every change from now on.
    pub(super) fn subscribe(&self) -> watch::Receiver<Live> {
        self.live.subscribe()
    }

    /// Refuse an ended ticket, and keep the channel's entry for as long as this grant holds.
    pub(super) fn admit(
        &self,
        grant: &KaigiRouteGrantBodyV1,
        ticket: &KaigiRouteTicketBodyV1,
    ) -> Result<(), KaigiRouteError> {
        // Live sessions saw every name while it was here, so only new tickets need this.
        if ticket.expires_at_ms <= self.live.borrow().pruned_through_ms {
            return Err(KaigiRouteError::Expired);
        }
        self.live.send_if_modified(|live| {
            if let Some(entry) = live.entries.get_mut(&Channel::of(grant))
                && entry.expires_at_ms < grant.expires_at_ms
            {
                entry.expires_at_ms = grant.expires_at_ms;
                live.revision += 1;
            }
            false
        });
        self.live.borrow().check(grant, ticket)
    }

    /// Apply a revocation that verifies under `grant`. A sequence that is not higher than the
    /// stored one changes nothing. Returns whether the channel's newest revocation is retained:
    /// a full store keeps what it has.
    ///
    /// Sessions see the change at once. Call [`Self::ensure_durable`] for the disk.
    pub(super) fn apply(
        &self,
        grant: &KaigiRouteGrantBodyV1,
        revocation: &KaigiRouteRevocationV1,
        now_ms: u64,
    ) -> bool {
        let mut retained = true;
        self.live.send_if_modified(|live| {
            live.prune(now_ms);
            let channel = Channel::of(grant);
            let previous = live.entries.get(&channel);
            if previous
                .is_some_and(|entry| entry.revocation.body.sequence >= revocation.body.sequence)
            {
                return false;
            }
            let total = live.sessions - previous.map_or(0, sessions)
                + revocation.body.revoked_sessions.len();
            if total > REVOKED_SESSIONS_MAX
                || (previous.is_none() && live.entries.len() >= self.capacity)
            {
                retained = false;
                return false;
            }
            let expires_at_ms = previous
                .map_or(0, |entry| entry.expires_at_ms)
                .max(grant.expires_at_ms);
            live.entries.insert(
                channel,
                Entry {
                    channel,
                    expires_at_ms,
                    sessions_until_ms: now_ms.saturating_add(KAIGI_ROUTE_SESSION_MAX_MS_V1),
                    revocation: revocation.clone(),
                },
            );
            live.sessions = total;
            live.revision += 1;
            true
        });
        retained
    }

    /// Return once every change made before this call is on disk. A failed write is tried again
    /// by the next caller, so no route opens over an unwritten revocation.
    pub(super) async fn ensure_durable(&self) -> io::Result<()> {
        let mut file = Arc::clone(&self.file).lock_owned().await;
        if file.revision == self.live.borrow().revision {
            return Ok(());
        }
        let live = self.live.subscribe();
        let relay_id = self.relay_id;
        // The writer owns the lock, so a dropped caller cannot let a second write overtake it.
        tokio::task::spawn_blocking(move || {
            let (revision, bytes) = {
                let live = live.borrow();
                (live.revision, encode(&live, relay_id)?)
            };
            file.snapshot.publish(&bytes)?;
            file.revision = revision;
            Ok(())
        })
        .await
        .map_err(io::Error::other)?
    }

    /// Channels with a retained revocation.
    #[cfg(test)]
    pub(super) fn len(&self) -> usize {
        self.live.borrow().entries.len()
    }
}
fn encode(live: &Live, relay_id: RelayId) -> io::Result<Vec<u8>> {
    let mut entries: Vec<Entry> = live.entries.values().cloned().collect();
    entries.sort_unstable_by_key(|entry| entry.channel);
    norito::encode_canonical(&Snapshot {
        version: SNAPSHOT_VERSION_V1,
        relay_id,
        pruned_through_ms: live.pruned_through_ms,
        entries,
    })
    .map_err(io::Error::other)
}
fn load(bytes: &[u8], relay_id: &RelayId, capacity: usize) -> io::Result<Live> {
    let invalid = |reason| io::Error::new(io::ErrorKind::InvalidData, reason);
    let snapshot: Snapshot =
        norito::decode_canonical(bytes).map_err(|_| invalid("snapshot is not canonical"))?;
    if snapshot.version != SNAPSHOT_VERSION_V1 {
        return Err(invalid("unsupported snapshot version"));
    }
    if &snapshot.relay_id != relay_id {
        return Err(invalid("snapshot belongs to another relay"));
    }
    let count: usize = snapshot.entries.iter().map(sessions).sum();
    if snapshot.entries.len() > capacity || count > REVOKED_SESSIONS_MAX {
        return Err(invalid("snapshot exceeds the configured capacity"));
    }
    if !snapshot
        .entries
        .windows(2)
        .all(|pair| pair[0].channel < pair[1].channel)
        || !snapshot
            .entries
            .iter()
            .all(|entry| entry.revocation.body.channel_id == entry.channel.channel_id)
    {
        return Err(invalid(
            "snapshot entries are not one ordered entry per channel",
        ));
    }
    Ok(Live {
        entries: snapshot
            .entries
            .into_iter()
            .map(|entry| (entry.channel, entry))
            .collect(),
        sessions: count,
        pruned_through_ms: snapshot.pruned_through_ms,
        revision: 0,
    })
}

#[cfg(test)]
mod tests;
