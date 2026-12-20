//! Bind a snapshot and topology to a parameter from independently verified State.
use super::*;
mod store;
use iroha_crypto::soranet::directory::GUARD_DIRECTORY_MAX_RELAYS_V1;
use iroha_data_model::{
    NetworkId,
    parameter::{CustomParameter, CustomParameterId, Parameters},
    sumeragi_finality::{VerifiedSumeragiBlock, VerifiedWorldStateSnapshotV1},
};
use iroha_primitives::json::Json;
pub use store::DirectoryStore;

/// Independently reviewed control and hosting evidence.
#[derive(Clone, Debug, NoritoSerialize, NoritoDeserialize)]
pub struct RelayTopology {
    /// Certified relay identity.
    pub relay: [u8; 32],
    /// Common ownership group.
    pub operator: [u8; 32],
    /// Hosting provider group.
    pub hosting: [u8; 32],
    /// Origin autonomous system.
    pub asn: u32,
    /// Absence removes the exit role.
    pub bond: Option<RelayBondLedgerEntryV1>,
}
/// Evidence committed with a snapshot.
#[derive(Clone, Debug, NoritoSerialize, NoritoDeserialize)]
pub struct DirectoryPolicy {
    /// Required proof-of-work costs and validity bounds for private reads.
    pub read_puzzle: circuit::ReadPuzzle,
    /// Exit eligibility policy.
    pub bonds: RelayBondPolicyV1,
    /// Exact snapshot membership, sorted by identity.
    pub relays: Vec<RelayTopology>,
}
/// Proposed directory publication.
#[derive(Clone, Debug, NoritoSerialize, NoritoDeserialize, norito::NoritoSchema)]
#[norito_schema(name = "sorafs_orchestrator::soranet::DirectoryHead")]
pub struct DirectoryHead {
    /// Genesis-derived network identifier.
    pub network: [u8; 32],
    /// Publication number starting at one.
    pub epoch: u64,
    /// Previous commitment, zero only at epoch one.
    pub previous: [u8; 32],
    /// Exact Norito snapshot digest, including validity and issuer set.
    pub snapshot: [u8; 32],
    /// Authenticated topology and bond evidence.
    pub policy: DirectoryPolicy,
}
/// Publication validation errors.
#[derive(Debug, Error)]
pub enum DirectoryError {
    /// Invalid evidence.
    #[error("noncanonical SoraNet directory policy")]
    Policy,
    /// Unapproved publication.
    #[error("SoraNet directory commitment does not match finalized state")]
    Commitment,
    /// Skipped or repeated publication.
    #[error("SoraNet directory continuity check failed")]
    Continuity,
    /// Refused local checkpoint custody or encoding.
    #[error("SoraNet directory checkpoint unavailable: {0}")]
    Checkpoint(#[from] std::io::Error),
    /// Invalid snapshot.
    #[error(transparent)]
    Snapshot(#[from] GuardDirectoryError),
}
/// Native finality evidence for one directory publication. Select the trust
/// anchors and the fresh global tip independently of the directory publisher.
#[derive(Clone, Copy)]
pub struct DirectoryProof<'a> {
    /// Expected genesis identity.
    pub network: NetworkId,
    /// Expected global chain.
    pub chain: &'a str,
    /// Independently selected native World registry.
    pub schema: iroha_crypto::Hash,
    /// Locally retained checkpoint height. Persist the accepted height across restarts.
    pub minimum_height: u64,
    /// Independently verified current block.
    pub tip: &'a VerifiedSumeragiBlock,
    /// Complete authenticated World at that block.
    pub world: &'a VerifiedWorldStateSnapshotV1,
    /// Exact parameters preimage for this World.
    pub parameters: &'a Parameters,
}
impl DirectoryProof<'_> {
    fn verify(&self, head: &DirectoryHead) -> Result<(), DirectoryError> {
        let proposed = head.parameter()?;
        if head.network != *self.network.as_bytes() {
            return Err(DirectoryError::Commitment);
        }
        self.verify_parameter(&proposed)
    }

    /// Verify the exact parameter in the selected Global decision's complete World.
    pub(crate) fn verify_parameter(
        &self,
        proposed: &CustomParameter,
    ) -> Result<(), DirectoryError> {
        if self.tip.height() < self.minimum_height
            || self
                .tip
                .verify_global_scope(self.network, self.chain)
                .is_err()
            || self.world.height() != self.tip.height()
            || self.world.context_id() != self.tip.context_id()
            || self.world.schema_hash() != self.schema
            || self
                .world
                .verify_cell_value("world.parameters", self.parameters)
                .is_err()
            || self.parameters.custom().get(proposed.id()) != Some(proposed)
        {
            return Err(DirectoryError::Commitment);
        }
        Ok(())
    }
}
#[derive(Clone, Debug)]
pub(super) struct Publication {
    pub(super) digest: [u8; 32],
    policy: DirectoryPolicy,
    shared: HashSet<(RelayId, RelayId)>,
}
// SRCv2 validates canonical hosts, ports and transports. Rust formats IPv4-mapped
// IPv6 addresses as ::ffff:a.b.c.d, so comparing the suffix keeps the signed
// port in the comparison and needs no address parsing in the pairwise loop.
fn endpoints_overlap(a: &str, b: &str) -> bool {
    if a == b {
        return true;
    }
    fn ipv4(address: &str) -> Option<&str> {
        address
            .strip_prefix("/ip4/")
            .or_else(|| address.strip_prefix("/ip6/::ffff:"))
    }
    if let Some(socket) = ipv4(a) {
        return ipv4(b) == Some(socket);
    }
    // A generic DNS name can select either address family.
    match (a.strip_prefix("/dns/"), b.strip_prefix("/dns/")) {
        (Some(address), _) => {
            b.strip_prefix("/dns4/")
                .or_else(|| b.strip_prefix("/dns6/"))
                == Some(address)
        }
        (_, Some(address)) => {
            a.strip_prefix("/dns4/")
                .or_else(|| a.strip_prefix("/dns6/"))
                == Some(address)
        }
        _ => false,
    }
}
#[test]
fn signed_socket_overlap_respects_the_transport_port_and_dns_family() {
    let v4 = "/ip4/8.8.8.8/udp/443/quic";
    let mapped = "/ip6/::ffff:8.8.8.8/udp/443/quic";
    assert!(endpoints_overlap(v4, mapped));
    assert!(endpoints_overlap(mapped, v4));
    assert!(!endpoints_overlap(v4, "/ip6/::ffff:8.8.8.8/udp/444/quic"));
    assert!(!endpoints_overlap(v4, "/ip6/::ffff:8.8.4.4/udp/443/quic"));
    let dns4 = "/dns4/relay.example/udp/443/quic";
    let dns6 = "/dns6/relay.example/udp/443/quic";
    assert!(!endpoints_overlap(dns4, dns6));
    assert!(endpoints_overlap(dns6, "/dns/relay.example/udp/443/quic"));
}
/// Compare signed material once at admission. Governance labels cannot override
/// direct evidence that two hops share an identity key or transport endpoint.
fn shared_authorities(
    entries: &[RelayDescriptor],
) -> Result<HashSet<(RelayId, RelayId)>, DirectoryError> {
    let mut shared = HashSet::new();
    for (index, left) in entries.iter().enumerate() {
        let a = &left
            .certificate()
            .ok_or(DirectoryError::Policy)?
            .certificate;
        for right in &entries[..index] {
            let b = &right
                .certificate()
                .ok_or(DirectoryError::Policy)?
                .certificate;
            if a.identity_mldsa65 == b.identity_mldsa65
                || a.endpoints.iter().any(|x| {
                    b.endpoints.iter().any(|y| {
                        x.tls_spki_sha256 == y.tls_spki_sha256
                            || endpoints_overlap(&x.quic_multiaddr, &y.quic_multiaddr)
                    })
                })
            {
                shared.insert((left.relay_id, right.relay_id));
                shared.insert((right.relay_id, left.relay_id));
            }
        }
    }
    Ok(shared)
}
/// Current chain-specific publication.
#[derive(Debug)]
pub struct DirectoryChain {
    checkpoint: Checkpoint,
    directory: RelayDirectory,
}

#[derive(Clone, Debug, PartialEq, Eq, NoritoSerialize, NoritoDeserialize, norito::NoritoSchema)]
#[norito_schema(name = "sorafs_orchestrator::soranet::DirectoryCheckpointV1")]
struct Checkpoint {
    network: [u8; 32],
    chain: [u8; 32],
    schema: [u8; 32],
    height: u64,
    context: [u8; 32],
    epoch: u64,
    digest: [u8; 32],
    published: i64,
}
impl Checkpoint {
    fn verify_next(
        &self,
        next: &Self,
        previous: [u8; 32],
        refresh: bool,
    ) -> Result<(), DirectoryError> {
        let same = refresh
            && self.epoch == next.epoch
            && self.digest == next.digest
            && self.published == next.published
            && (next.height > self.height || next == self);
        let successor = self.epoch.checked_add(1) == Some(next.epoch)
            && previous == self.digest
            && next.height > self.height
            && next.published > self.published;
        if self.network != next.network
            || self.chain != next.chain
            || self.schema != next.schema
            || !(same || successor)
        {
            return Err(DirectoryError::Continuity);
        }
        Ok(())
    }
}
impl DirectoryHead {
    /// Decode one bounded canonical proposal. Authorization still requires the
    /// matching certified World and exact snapshot.
    ///
    /// # Errors
    /// Rejects malformed, noncanonical or oversized proposals.
    pub fn decode(bytes: &[u8]) -> Result<Self, DirectoryError> {
        if bytes.len() > 256 * 1024 {
            return Err(DirectoryError::Policy);
        }
        let head: Self = norito::decode_canonical_with_limits(
            bytes,
            DecodeLimits::new(4096, 65536, 65536, 1024 * 1024, 64),
        )
        .map_err(|_| DirectoryError::Policy)?;
        head.commitment()?;
        Ok(head)
    }
    /// Compute a proposal commitment.
    ///
    /// # Errors
    /// Rejects incomplete or noncanonical membership.
    pub fn commitment(&self) -> Result<[u8; 32], DirectoryError> {
        self.policy.read_puzzle.parameters()?;
        let relays = &self.policy.relays;
        if self.epoch == 0
            || self.network == [0; 32]
            || self.snapshot == [0; 32]
            || (self.epoch == 1) != (self.previous == [0; 32])
            || relays.is_empty()
            || relays.len() > GUARD_DIRECTORY_MAX_RELAYS_V1
            || self.policy.bonds.minimum_exit_bond.is_zero()
            || self.policy.bonds.uptime_floor_is_strict()
            || self.policy.bonds.slash_penalty_basis_points > 10_000
            || relays.windows(2).any(|pair| pair[0].relay >= pair[1].relay)
            || relays.iter().any(|r| {
                r.relay == [0; 32]
                    || r.operator == [0; 32]
                    || r.hosting == [0; 32]
                    || r.asn == 0
                    || r.bond.as_ref().is_some_and(|b| b.relay_id != r.relay)
            })
        {
            return Err(DirectoryError::Policy);
        }
        let bytes = norito::encode_canonical(self).map_err(|_| DirectoryError::Policy)?;
        let mut h = Blake3Hasher::new();
        h.update(b"iroha.soranet.directory.head.v1");
        h.update(&bytes);
        Ok(*h.finalize().as_bytes())
    }

    /// Prepare a governed publication proposal. This does not confer finality.
    ///
    /// # Errors
    /// Rejects malformed evidence.
    pub fn parameter(&self) -> Result<CustomParameter, DirectoryError> {
        let id: CustomParameterId = "soranet_directory_v1"
            .parse()
            .map_err(|_| DirectoryError::Policy)?;
        Ok(CustomParameter::new(
            id,
            Json::new(hex::encode(self.commitment()?)),
        ))
    }
}
impl DirectoryChain {
    pub(super) fn read_puzzle(
        &self,
    ) -> Result<iroha_crypto::soranet::puzzle::Parameters, DirectoryError> {
        self.directory
            .governed
            .as_ref()
            .ok_or(DirectoryError::Policy)?
            .policy
            .read_puzzle
            .parameters()
    }

    /// Bootstrap from an independently verified current checkpoint.
    ///
    /// # Errors
    /// Refuses mismatched networks, parameters, snapshots and topology.
    pub fn from_finalized(
        proof: DirectoryProof<'_>,
        head: DirectoryHead,
        bytes: &[u8],
        now: i64,
    ) -> Result<Self, DirectoryError> {
        proof.verify(&head)?;
        let digest = head.commitment()?;
        let mut directory =
            RelayDirectory::from_guard_directory_bytes_at(bytes, head.snapshot, now)?;
        let now = u64::try_from(now).map_err(|_| DirectoryError::Policy)?;
        let certified_at = proof.world.block_time_ms() / 1000;
        directory
            .active_valid_until_at(certified_at)
            .map_err(|_| DirectoryError::Policy)?;
        let published = directory.published_at().ok_or(DirectoryError::Policy)?;
        let bond_cut = u64::try_from(published).map_err(|_| DirectoryError::Policy)?;
        let relays = &head.policy.relays;
        if bond_cut > certified_at.min(now) || directory.entries.len() != relays.len() {
            return Err(DirectoryError::Policy);
        }
        let mut members = HashSet::new();
        for relay in &mut directory.entries {
            let index = relays
                .binary_search_by_key(&relay.relay_id, |r| r.relay)
                .map_err(|_| DirectoryError::Policy)?;
            if !members.insert(relay.relay_id)
                || !relay.is_pq_capable_at(now)
                || !relay.is_pq_capable_at(certified_at)
            {
                return Err(DirectoryError::Policy);
            }
            relay.path_metadata.asn = Some(relays[index].asn);
        }
        // A same-head refresh can never age a bond into eligibility.
        directory.enforce_exit_bond_policy(
            &head.policy.bonds,
            relays.iter().filter_map(|r| {
                r.bond
                    .as_ref()
                    .filter(|b| b.bonded_since_unix <= bond_cut)
                    .map(|b| (&r.relay, b))
            }),
        );
        directory.governed = Some(Publication {
            shared: shared_authorities(&directory.entries)?,
            digest,
            policy: head.policy,
        });
        let checkpoint = Checkpoint {
            network: head.network,
            height: proof.tip.height(),
            context: *proof.tip.context_id().as_ref(),
            schema: *proof.schema.as_ref(),
            chain: *blake3::hash(proof.chain.as_bytes()).as_bytes(),
            epoch: head.epoch,
            digest,
            published,
        };
        Ok(Self {
            checkpoint,
            directory,
        })
    }
    /// Install the next finalized publication atomically.
    ///
    /// # Errors
    /// Rejects gaps, rollback, forks and invalid evidence.
    pub fn advance(
        &mut self,
        proof: DirectoryProof<'_>,
        head: DirectoryHead,
        bytes: &[u8],
        now: i64,
    ) -> Result<(), DirectoryError> {
        let previous = head.previous;
        let next = Self::from_finalized(proof, head, bytes, now)?;
        self.checkpoint
            .verify_next(&next.checkpoint, previous, false)?;
        *self = next;
        Ok(())
    }
    /// Verified height to retain as the minimum on restart.
    pub fn height(&self) -> u64 {
        self.checkpoint.height
    }
    /// Current commitment.
    pub fn commitment(&self) -> [u8; 32] {
        self.checkpoint.digest
    }
    /// Authenticated directory for path selection.
    pub fn directory(&self) -> &RelayDirectory {
        &self.directory
    }
}
impl RelayDirectory {
    pub(super) fn has_exit_for(&self, entry: &RelayId, middle: &RelayId, now: u64) -> bool {
        self.governed.is_none()
            || self.entries.iter().any(|exit| {
                exit.roles.exit()
                    && exit.is_pq_capable_at(now)
                    && !exit.endpoints.is_empty()
                    && self.independent(&exit.relay_id, &[*entry, *middle])
            })
    }
    pub(super) fn has_path_for(&self, entry: &RelayId, now: u64) -> bool {
        self.governed.is_none()
            || self.entries.iter().any(|middle| {
                middle.roles.middle
                    && middle.is_pq_capable_at(now)
                    && !middle.endpoints.is_empty()
                    && self.independent(&middle.relay_id, &[*entry])
                    && self.has_exit_for(entry, &middle.relay_id, now)
            })
    }
    fn topology(&self, id: &[u8; 32]) -> Option<&RelayTopology> {
        let relays = &self.governed.as_ref()?.policy.relays;
        relays
            .binary_search_by_key(id, |r| r.relay)
            .ok()
            .map(|i| &relays[i])
    }
    pub(super) fn independent(&self, id: &[u8; 32], others: &[[u8; 32]]) -> bool {
        // Pinned snapshots may produce diagnostic plans. Only DirectoryChain
        // authorizes transport, and always supplies the full policy.
        let Some(publication) = self.governed.as_ref() else {
            return !others.contains(id);
        };
        let Some(current) = self.topology(id) else {
            return false;
        };
        others.iter().all(|id| {
            self.topology(id).is_some_and(|other| {
                current.operator != other.operator
                    && current.hosting != other.hosting
                    && current.asn != other.asn
                    && !publication.shared.contains(&(current.relay, other.relay))
            })
        })
    }
}
