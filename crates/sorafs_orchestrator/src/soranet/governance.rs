//! Bind a snapshot and topology to a parameter from independently verified State.
use super::*;
mod evidence;
mod store;
pub use evidence::{
    ArchiveVersion, DirectoryArchive, DirectoryEvidence, MAX_DIRECTORY_EVIDENCE_BYTES,
};
use iroha_crypto::soranet::{
    certificate::RelayCertificateV2, directory::GUARD_DIRECTORY_MAX_RELAYS_V1,
};
use iroha_data_model::{
    NetworkId,
    parameter::{CustomParameter, CustomParameterId, Parameters},
    sumeragi_finality::{VerifiedSumeragiBlock, VerifiedWorldStateSnapshotV1},
};
use iroha_primitives::json::Json;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};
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
    /// The approved relays cannot form one independent three-hop path.
    #[error("SoraNet directory leaves no usable three-hop path")]
    NoPath,
    /// The profile exists without a checkpoint. Enrollment was interrupted or the file is lost.
    #[error(
        "SoraNet directory profile has no checkpoint: remove the profile directory to enroll again"
    )]
    NotEnrolled,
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
/// Signed evidence that one party can observe or act for a relay.
#[derive(PartialEq, Eq, Hash)]
enum Authority<'a> {
    Network(IpAddr),
    Name(&'a str),
    TlsKey(&'a [u8; 32]),
    Identity(&'a [u8]),
}
// Networks smaller than an IPv4 /24 or IPv6 /48 are not routed between autonomous
// systems. Two relays in one of them that name different ones contradict themselves.
fn network(address: IpAddr) -> IpAddr {
    match address.to_canonical() {
        IpAddr::V4(address) => Ipv4Addr::from_bits(address.to_bits() & (u32::MAX << 8)).into(),
        IpAddr::V6(address) => Ipv6Addr::from_bits(address.to_bits() & (u128::MAX << 80)).into(),
    }
}
// SRCv2 has validated every multiaddr. A port or address family does not
// separate two services on one host, and a TLS name identifies its holder. Names
// are not resolved, so only literal addresses reveal a common network.
fn authorities(certificate: &RelayCertificateV2) -> impl Iterator<Item = Authority<'_>> {
    let identities = [
        &certificate.identity_ed25519[..],
        &certificate.identity_mldsa65[..],
    ];
    let endpoints = certificate.endpoints.iter().flat_map(|endpoint| {
        let host = endpoint.quic_multiaddr.split('/').nth(2).unwrap_or("");
        [
            host.parse()
                .map_or(Authority::Name(host), |ip| Authority::Network(network(ip))),
            Authority::Name(&endpoint.tls_server_name),
            Authority::TlsKey(&endpoint.tls_spki_sha256),
        ]
    });
    identities
        .into_iter()
        .map(Authority::Identity)
        .chain(endpoints)
}
/// Compare signed material once at admission. Governance labels cannot override
/// direct evidence that two relays share a key, network, host or TLS name.
fn shared_authorities(
    entries: &[RelayDescriptor],
) -> Result<HashSet<(RelayId, RelayId)>, DirectoryError> {
    let mut holders = HashMap::<Authority<'_>, Vec<RelayId>>::new();
    let mut shared = HashSet::new();
    for relay in entries {
        let bundle = relay.certificate().ok_or(DirectoryError::Policy)?;
        for authority in authorities(&bundle.certificate) {
            let others = holders.entry(authority).or_default();
            for other in others.iter().filter(|other| **other != relay.relay_id) {
                shared.insert((relay.relay_id, *other));
                shared.insert((*other, relay.relay_id));
            }
            others.push(relay.relay_id);
        }
    }
    Ok(shared)
}
#[test]
fn a_shared_network_host_key_or_tls_name_links_two_relays() {
    use iroha_crypto::soranet::certificate::{RelayEndpointV2, RelayRolesV2};
    let certificate = |id: u8, address: &str, name: &str, spki: u8| RelayCertificateV2 {
        relay_id: [id; 32],
        identity_ed25519: [id; 32],
        identity_mldsa65: vec![id; 1952],
        descriptor_commit: [1; 32],
        roles: RelayRolesV2 {
            entry: true,
            middle: true,
            exit: true,
        },
        guard_weight: 1,
        bandwidth_bytes_per_sec: 1,
        reputation_weight: 1,
        endpoints: vec![RelayEndpointV2 {
            quic_multiaddr: address.into(),
            tls_server_name: name.into(),
            tls_spki_sha256: [spki; 32],
            priority: 0,
            tags: Vec::new(),
        }],
        capability_flags: Default::default(),
        handshake_suites: Vec::new(),
        published_at: 0,
        valid_after: 0,
        valid_until: 1,
        directory_hash: [1; 32],
        issuer_fingerprint: [1; 32],
    };
    let linked = |a: &RelayCertificateV2, b: &RelayCertificateV2| {
        let left = authorities(a).collect::<HashSet<_>>();
        authorities(b).any(|authority| left.contains(&authority))
    };
    let base = certificate(1, "/ip4/8.8.8.8/udp/443/quic", "a.example", 1);
    let named = certificate(1, "/dns4/a.example/udp/443/quic", "a.example", 1);
    for (relay, address, name, spki) in [
        (&base, "/ip4/8.8.8.8/udp/444/quic", "b.example", 2),
        (&base, "/ip6/::ffff:8.8.8.8/udp/444/quic", "b.example", 2),
        (&base, "/ip4/8.8.4.4/udp/443/quic", "a.example", 2),
        (&base, "/dns/a.example/udp/443/quic", "b.example", 2),
        (&base, "/ip4/8.8.4.4/udp/443/quic", "b.example", 1),
        (&named, "/dns6/a.example/udp/8443/quic", "b.example", 2),
    ] {
        let other = certificate(2, address, name, spki);
        assert!(linked(relay, &other) && linked(&other, relay), "{address}");
    }
    // Both sides of each prefix boundary, and one network in both address forms.
    for (left, right, expected) in [
        ("/ip4/8.8.8.0", "/ip4/8.8.8.255", true),
        ("/ip4/8.8.8.255", "/ip4/8.8.9.0", false),
        ("/ip4/8.8.8.0", "/ip4/8.8.7.255", false),
        ("/ip4/8.8.8.1", "/ip6/::ffff:8.8.8.254", true),
        ("/ip6/::ffff:8.8.8.1", "/ip6/::ffff:8.8.9.1", false),
        (
            "/ip6/2a00:1:2::",
            "/ip6/2a00:1:2:ffff:ffff:ffff:ffff:ffff",
            true,
        ),
        (
            "/ip6/2a00:1:2:ffff:ffff:ffff:ffff:ffff",
            "/ip6/2a00:1:3::",
            false,
        ),
        (
            "/ip6/2a00:1:2::",
            "/ip6/2a00:1:1:ffff:ffff:ffff:ffff:ffff",
            false,
        ),
    ] {
        let relay = |id, host| {
            certificate(
                id,
                &format!("{host}/udp/443/quic"),
                &format!("relay{id}.example"),
                id,
            )
        };
        assert_eq!(
            linked(&relay(1, left), &relay(2, right)),
            expected,
            "{left} {right}"
        );
    }
    let other = certificate(2, "/ip4/8.8.4.4/udp/443/quic", "b.example", 2);
    assert!(!linked(&base, &other));
    for same in [
        RelayCertificateV2 {
            identity_mldsa65: base.identity_mldsa65.clone(),
            ..other.clone()
        },
        RelayCertificateV2 {
            identity_ed25519: base.identity_ed25519,
            ..other
        },
    ] {
        assert!(linked(&base, &same));
    }
}
/// Current chain-specific publication.
#[derive(Debug)]
pub struct DirectoryChain {
    checkpoint: Checkpoint,
    previous: [u8; 32],
    directory: RelayDirectory,
}

#[derive(Clone, Debug, PartialEq, Eq, NoritoSerialize, NoritoDeserialize, norito::NoritoSchema)]
#[norito_schema(name = "sorafs_orchestrator::soranet::DirectoryCheckpointV1")]
struct Checkpoint {
    network: [u8; 32],
    chain: [u8; 32],
    height: u64,
    context: [u8; 32],
    epoch: u64,
    digest: [u8; 32],
    published: i64,
}
impl Checkpoint {
    // The World schema is absent on purpose: a governed catalog change gives the next
    // World another reviewed schema, and each proof authenticates its own.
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
        if self.network != next.network || self.chain != next.chain || !(same || successor) {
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

    /// Check a proposal and its exact snapshot by the rules every client applies
    /// after certification. This does not confer finality.
    ///
    /// # Errors
    /// Rejects malformed evidence and heads that leave no usable three-hop path.
    pub fn check(&self, bytes: &[u8], now: i64) -> Result<RelayDirectory, DirectoryError> {
        let at = u64::try_from(now).map_err(|_| DirectoryError::Policy)?;
        let (directory, _) = self.clone().admit(self.commitment()?, bytes, at, now)?;
        if !directory.entries.iter().any(|entry| {
            entry.roles.entry
                && entry.is_pq_capable_at(at)
                && !entry.endpoints.is_empty()
                && directory.has_path_for(&entry.relay_id, at)
        }) {
            return Err(DirectoryError::NoPath);
        }
        Ok(directory)
    }

    // `digest` is this head's commitment, already approved or merely proposed.
    fn admit(
        self,
        digest: [u8; 32],
        bytes: &[u8],
        certified_at: u64,
        now: i64,
    ) -> Result<(RelayDirectory, i64), DirectoryError> {
        let mut directory =
            RelayDirectory::from_guard_directory_bytes_at(bytes, self.snapshot, now)?;
        let now = u64::try_from(now).map_err(|_| DirectoryError::Policy)?;
        directory
            .active_valid_until_at(certified_at)
            .map_err(|_| DirectoryError::Policy)?;
        let published = directory.published_at().ok_or(DirectoryError::Policy)?;
        let bond_cut = u64::try_from(published).map_err(|_| DirectoryError::Policy)?;
        let relays = &self.policy.relays;
        if bond_cut > certified_at.min(now) || directory.entries.len() != relays.len() {
            return Err(DirectoryError::Policy);
        }
        let mut members = HashSet::new();
        for relay in &mut directory.entries {
            let index = relays
                .binary_search_by_key(&relay.relay_id, |r| r.relay)
                .map_err(|_| DirectoryError::Policy)?;
            if !members.insert(relay.relay_id) {
                return Err(DirectoryError::Policy);
            }
            // A relay that was not usable at certification waits for a later
            // certified tip. It does not withhold the other relays.
            if !relay.is_pq_capable_at(certified_at) {
                relay.roles = RelayRoles::new(false, false, false);
            }
            relay.path_metadata.asn = Some(relays[index].asn);
        }
        // A same-head refresh can never age a bond into eligibility.
        directory.enforce_exit_bond_policy(
            &self.policy.bonds,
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
            policy: self.policy,
        });
        Ok((directory, published))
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
        let previous = head.previous;
        let (network, epoch) = (head.network, head.epoch);
        let certified_at = proof.world.block_time_ms() / 1000;
        let (directory, published) = head.admit(digest, bytes, certified_at, now)?;
        let checkpoint = Checkpoint {
            network,
            height: proof.tip.height(),
            context: *proof.tip.context_id().as_ref(),
            chain: *blake3::hash(proof.chain.as_bytes()).as_bytes(),
            epoch,
            digest,
            published,
        };
        Ok(Self {
            checkpoint,
            previous,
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
    /// Current publication number.
    pub fn epoch(&self) -> u64 {
        self.checkpoint.epoch
    }
    /// Whether this publication directly follows `other` on the same chain.
    pub fn succeeds(&self, other: &Self) -> bool {
        other
            .checkpoint
            .verify_next(&self.checkpoint, self.previous, false)
            .is_ok()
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
