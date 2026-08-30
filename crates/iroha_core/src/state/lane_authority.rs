//! Typed lane-route authority resolution results.

use std::{collections::BTreeSet, num::NonZeroUsize};

use iroha_crypto::Hash;
use iroha_data_model::{
    NetworkId,
    account::AccountId,
    block::consensus::LaneBlockDescriptorV1,
    nexus::{DataSpaceId, LaneId, PublicLaneValidatorStatus},
    peer::PeerId,
};
use iroha_primitives::numeric::Quantity;
use mv::storage::StorageReadOnly;
use thiserror::Error;

use super::{
    ResolvedLaneAuthorityInputs, State, WorldReadOnly, bounded_authority,
    consensus_lane_dataspace_at_height, decode_autoscale_lane_committee,
    lane_claims_autoscale_managed, lane_uses_reserved_autoscale_metadata,
    nexus_active_lane_dataspace_at_height, nexus_lane_active_for_authority,
    nexus_lane_committee_size, nexus_manifest_authority_eligible_lanes_at_height,
    nexus_staking_authority_lane_at_height, peer_has_live_consensus_key,
    public_lane_validator_record_matches_key,
};
use crate::governance::manifest::{GovernanceRules, LaneManifestRegistry};

const TAIRA_RESET11_H4_LANE0_DESCRIPTOR_HASH: [u8; Hash::LENGTH] = [
    0xd4, 0xdf, 0xdd, 0x60, 0x08, 0x4f, 0xa1, 0x90, 0xe7, 0x86, 0xc9, 0x71, 0x73, 0xf8, 0x5d, 0x63,
    0xec, 0xe9, 0xd0, 0xb3, 0x96, 0x7b, 0x36, 0xba, 0x4f, 0x92, 0x69, 0xcf, 0x36, 0x21, 0xc2, 0x3b,
];

const TAIRA_RESET11_H7_LANE2_DESCRIPTOR_HASH: [u8; Hash::LENGTH] = [
    0x43, 0xcd, 0x25, 0xec, 0x05, 0x7a, 0x61, 0x4c, 0x06, 0xbc, 0x45, 0x72, 0xdb, 0xb5, 0x64, 0xbd,
    0xee, 0x13, 0x44, 0x0a, 0xea, 0xe2, 0x4a, 0x9c, 0x8a, 0xcb, 0x23, 0x9a, 0xf6, 0x02, 0x91, 0xf1,
];

fn is_exact_taira_pre_release_projection_gap_identity(
    descriptor_hash: Hash,
    proposal_height: u64,
    lane_id: LaneId,
) -> bool {
    (descriptor_hash == Hash::prehashed(TAIRA_RESET11_H4_LANE0_DESCRIPTOR_HASH)
        && proposal_height == 4
        && lane_id == LaneId::SINGLE)
        || (descriptor_hash == Hash::prehashed(TAIRA_RESET11_H7_LANE2_DESCRIPTOR_HASH)
            && proposal_height == 7
            && lane_id == LaneId::new(2))
}

fn is_exact_taira_pre_release_projection_gap(descriptor: &LaneBlockDescriptorV1) -> bool {
    is_exact_taira_pre_release_projection_gap_identity(
        descriptor.descriptor_hash,
        descriptor.proposal_height,
        descriptor.lane_id,
    ) && descriptor.dataspace_id == DataSpaceId::UNIVERSAL
        && descriptor.previous_lane_block_height == 0
        && descriptor.previous_lane_block_descriptor_hash.is_none()
        && descriptor.lane_block_height == 1
        && descriptor.lane_block_view == 0
}

#[cfg(test)]
mod taira_pre_release_projection_gap_tests {
    use std::{num::NonZeroUsize, sync::Arc};

    use iroha_crypto::{HashOf, PublicKey};
    use iroha_data_model::{
        ChainId,
        block::{BlockHeader, decode_framed_signed_block},
    };
    use sha2::{Digest, Sha256};

    use super::*;
    use crate::{kura::Kura, query::store::LiveQueryStore, state::World};

    const RESET11_BLOCK_SLICES: [(usize, usize, &str, &str); 7] = [
        (
            0,
            30_839,
            "4d985221196a12032a6d82d4209d46070a3a4f5994a73593e14eab380b220af4",
            "1e8819ab7b55a4e7e41ea3eb8e42aee66d77cc07461ba3b70181428425809231",
        ),
        (
            30_839,
            1_963,
            "3699cb51920af49bfc783bfab230895159762bed1945527f33632128f4369da4",
            "220f9f62721e4a09e8d271363fb3c764b0bba46963a86fee5a7d4d74630961e3",
        ),
        (
            32_802,
            2_180,
            "266ecf0033f874f2917cce81745c7db8bf2f0315d6d15bb50e93150a75b709d9",
            "8282822e96f1a2a0e9186fbe0e5ccc89b2ba4266d69c15e0d394ca793998df75",
        ),
        (
            34_982,
            3_546,
            "2eb0dc89e29b5c0e417129d1aa07104eff97369829dde6c3b43b2b7dda47892b",
            "4c77b61878f46f1b2f9c276ae5a562c989f1c2879a34486bb8d5fc2db273e6bb",
        ),
        (
            38_528,
            2_115,
            "4c4b78a860536903ffdb8a170d27d77ec47d76fbbca1e1dc1a5a686730c463be",
            "8f28750b1acdbfa4e38d2609602729c049df9bbf0bc1763302aef98f1c8db651",
        ),
        (
            40_643,
            2_180,
            "2cc2720d32bd3330120b060c8108cbb2950a99e4eb212b18289022af6838e333",
            "1bbc30547138ed635466ca5e08a25543bc29e105619c4f0b761be4ccafe489b1",
        ),
        (
            42_823,
            69_172,
            "18dba830d6a13bf61ce58e9071dd6c74448153e2abb9bbc236fe05d396346e95",
            "0e3a0e86b8119d40b58954db7fbd0262c1d445cb08e00712cdc0fb6f34144a0f",
        ),
    ];

    fn archived_fixture(compressed_hex: &str, expected_sha256: &str) -> Vec<u8> {
        let compressed = hex::decode(compressed_hex.lines().collect::<String>())
            .expect("decode archived reset-11 fixture hex");
        let bytes = zstd::stream::decode_all(compressed.as_slice())
            .expect("decompress archived reset-11 fixture");
        assert_eq!(
            hex::encode(Sha256::digest(&bytes)),
            expected_sha256,
            "archived reset-11 public evidence changed"
        );
        bytes
    }

    fn archived_reset11_blocks() -> Vec<u8> {
        archived_fixture(
            include_str!(concat!(
                env!("CARGO_MANIFEST_DIR"),
                "/tests/fixtures/taira_reset11_h7/blocks_h1_h7.zst.hex"
            )),
            "c7900654c6199ecf650e07ba3e5cdda461c50ffa655c5d8792de053b30fab288",
        )
    }

    fn archived_reset11_h7_finality_record() -> Vec<u8> {
        archived_fixture(
            include_str!(concat!(
                env!("CARGO_MANIFEST_DIR"),
                "/tests/fixtures/taira_reset11_h7/h7_v2_finality_record.zst.hex"
            )),
            "8af0c444ad280484e82d579635e410abc736c23c83b4ec348a357ac7264f1fdd",
        )
    }

    fn archived_reset11_lane2_certified_block() -> crate::kura::CertifiedLaneBlockArtifact {
        let bytes = archived_fixture(
            include_str!(concat!(
                env!("CARGO_MANIFEST_DIR"),
                "/tests/fixtures/taira_reset11_h7/lane2_certified_block.zst.hex"
            )),
            "c78abe37a3a5977144559cad9a4798fd3fb62d96acbf60f7f14a4b02198e330e",
        );
        let artifact = norito::decode_canonical(&bytes)
            .expect("decode archived reset-11 lane-2 certified block");
        Kura::validate_certified_lane_block_artifact(&artifact)
            .expect("authenticate archived reset-11 lane-2 certificate");
        artifact
    }

    fn reset11_hash(encoded: &str) -> Hash {
        encoded.parse().expect("parse archived reset-11 hash")
    }

    fn reset11_height6_h7_lane2_descriptor() -> LaneBlockDescriptorV1 {
        let validator_set = [
            "ea01308F5F05CC7275265B1CFC6F00F749274AB486549C333B9C959067EBD15524565D2399039149D1E021DFAC4B858458F1C5",
            "ea0130AD2315DE61804983BEA7E56275CBF56D790455C71A57842D6052F6E51FB92C5BF3F96C4C09D7F2F840F3284371478B9F",
            "ea0130B30D4B49DCAC7892CB6DD0B44F4694150EAA0F07DEEE51BE881E7B41C4A15A18EF356F56C7C9B8DCC3D40DA98CBF956E",
            "ea0130B77C1EE42203B058E1173B6757AD93ADF643EAA3D6253FF7D1205C4D42D4705E4989D3786A8295FDECD9640DE156E136",
        ]
        .into_iter()
        .map(|encoded| {
            PeerId::new(
                encoded
                    .parse::<PublicKey>()
                    .expect("parse archived reset-11 validator key"),
            )
        })
        .collect::<Vec<_>>();
        LaneBlockDescriptorV1 {
            lane_id: LaneId::new(2),
            dataspace_id: DataSpaceId::UNIVERSAL,
            lane_incarnation: reset11_hash(
                "bc3d417d0d1c34969179097db3616a2fc04f65ed86ce3b1ef09ceef529613981",
            ),
            proposal_height: 7,
            previous_lane_block_height: 0,
            previous_lane_block_descriptor_hash: None,
            lane_block_height: 1,
            lane_block_view: 0,
            subject_hash: reset11_hash(
                "b813e27b35e347713f7a08b00c7443b00980c7d71a43858c63745359e442aa99",
            ),
            payload_ownership_hash: reset11_hash(
                "270d15a49d15df549896f0dbbac0ab378350d1a8c2c5ef1b95b6333983217b49",
            ),
            rbc_instance_hash: reset11_hash(
                "7290d907c36cb658fd0e460eba6443051671af259b6776524a9ea6a812ed9777",
            ),
            accepted_candidate_indices: vec![0],
            accepted_transaction_hashes: vec![reset11_hash(
                "f256cb09f7b4c32217f681fcd05a9bd0b9d3d7772e52ebca9f7ac363caec50d9",
            )],
            validator_set_hash_version: 1,
            validator_set_hash: HashOf::from_untyped_unchecked(reset11_hash(
                "14ef1c0debcfd3ade363e60a83d5e1834c4ca3468a6b71140528d6d5441c39ab",
            )),
            validator_set,
            validator_count: 4,
            min_quorum: 3,
            qc_mode_tag: "iroha2-consensus::npos-sumeragi@v2::height-context:81b45f8c742478d5cbe4a40927f88b6f3f62b25b800eef49cf9a529e388fa0a3::epoch:0::lane-relay:v1:0:2".to_owned(),
            descriptor_hash: Hash::prehashed(TAIRA_RESET11_H7_LANE2_DESCRIPTOR_HASH),
        }
    }

    #[test]
    fn archived_height6_h7_lane2_descriptor_recomputes_both_canonical_hashes() {
        let descriptor = reset11_height6_h7_lane2_descriptor();

        assert_eq!(
            descriptor.computed_validator_set_hash(),
            descriptor.validator_set_hash
        );
        assert_eq!(
            descriptor.computed_descriptor_hash(),
            Hash::prehashed(TAIRA_RESET11_H7_LANE2_DESCRIPTOR_HASH)
        );
        assert_eq!(
            descriptor.computed_descriptor_hash(),
            descriptor.descriptor_hash
        );
    }

    /// Provenance: reset-11 validator-1 public Kura evidence acquired under
    /// receipt SHA-256 0ae3805485274233e097786bd001de037ade27be61bad9106c82d86b1c884536.
    #[cfg(feature = "bls")]
    #[test]
    fn archived_height6_h7_lane2_authenticates_exact_finality_committee() {
        let blocks = archived_reset11_blocks();
        let network_id =
            NetworkId::from_genesis_hash(HashOf::<BlockHeader>::from_untyped_unchecked(
                reset11_hash("1e8819ab7b55a4e7e41ea3eb8e42aee66d77cc07461ba3b70181428425809231"),
            ));
        let kura = Kura::blank_kura_for_testing();
        let state = State::try_new_with_chain_and_network_id_with_default_telemetry(
            World::default(),
            Arc::clone(&kura),
            LiveQueryStore::start_test(),
            ChainId::from("taira-reset11-h7-authenticated-committee"),
            network_id,
        )
        .expect("construct exact-network reset-11 state");
        let mut h7 = None;
        let mut previous_hash = None;
        let mut committed_hashes = state.block_hashes.block();
        for (index, (offset, length, slice_sha256, block_hash)) in
            RESET11_BLOCK_SLICES.into_iter().enumerate()
        {
            let slice = &blocks[offset..offset + length];
            assert_eq!(hex::encode(Sha256::digest(slice)), slice_sha256);
            let block = decode_framed_signed_block(slice)
                .expect("decode canonical archived reset-11 block frame");
            let height = index + 1;
            assert_eq!(block.header().height().get(), height as u64);
            assert_eq!(block.header().prev_block_hash(), previous_hash);
            assert_eq!(
                block.hash(),
                HashOf::from_untyped_unchecked(reset11_hash(block_hash))
            );
            previous_hash = Some(block.hash());
            // The authorized public evidence subset contains the exact canonical
            // block log but not every historical certified-merge sidecar. Install
            // those already authenticated bytes through Kura's test-only raw
            // canonical path; do not synthesize sidecar authority or rewrite the
            // archived carriers.
            let block = Arc::new(block);
            kura.persist_block_immediate_for_bench(&block)
                .expect("persist exact archived reset-11 block bytes");
            kura.append_pending_block_for_bench(Arc::clone(&block));
            committed_hashes.push_for_tests(block.hash());
            if height == 7 {
                h7 = Some(Arc::clone(&block));
            }
        }
        committed_hashes.commit();
        kura.flush_archived_block_fixture_for_test()
            .expect("publish the archived reset-11 H1-H7 durable marker");
        assert_eq!(
            kura.exact_durable_blocks_count()
                .expect("count archived reset-11 blocks"),
            7
        );
        let h7 = h7.expect("archived chain contains H7");
        assert!(
            h7.execution_context()
                .expect("archived H7 execution context")
                .lane_payload_ownerships
                .is_empty(),
            "reset-11 H7 predates the global lane-ownership projection"
        );

        let finality_bytes = archived_reset11_h7_finality_record();
        let (finalized_header, finality) =
            Kura::decode_v2_finality_record_bytes_for_test(&finality_bytes)
                .expect("decode and verify archived reset-11 H7 finality");
        assert_eq!(finalized_header, h7.header());
        assert_eq!(finality.block_hash, h7.hash());
        assert_eq!(finality.height_context.network_id, network_id);
        assert_eq!(finality.height_context.height, 7);
        assert_eq!(finality.height_context.roster.len(), 4);
        assert_eq!(finality.height_context.quorum.min_signers, 3);
        assert_eq!(finality.height_context.quorum.total_power, 4);

        let mut roster_drift = finality.clone();
        roster_drift.height_context.roster.swap(0, 1);
        assert!(roster_drift.verify().is_err());
        assert!(kura.store_v2_finality_artifact(&roster_drift).is_err());
        let (installed_header, installed_finality) = kura
            .install_archived_v2_finality_record_for_test(&h7, &finality_bytes)
            .expect("install exact archived reset-11 H7 finality envelope");
        assert_eq!(installed_header, finalized_header);
        assert_eq!(installed_finality, finality);

        let certified = archived_reset11_lane2_certified_block();
        let descriptor = certified.proposal.descriptor;
        assert_eq!(descriptor, reset11_height6_h7_lane2_descriptor());
        assert_eq!(
            descriptor.computed_descriptor_hash(),
            Hash::prehashed(TAIRA_RESET11_H7_LANE2_DESCRIPTOR_HASH)
        );
        let committee = authenticated_committee_for_descriptor(&state, &descriptor)
            .expect("recover authenticated reset-11 H7 lane-2 committee");
        assert_eq!(committee, descriptor.validator_set);
        assert_eq!(
            committee,
            finality
                .height_context
                .roster
                .iter()
                .map(|entry| entry.validator.clone())
                .collect::<Vec<_>>()
        );

        let mut field_drift = descriptor;
        field_drift.subject_hash =
            reset11_hash("b913e27b35e347713f7a08b00c7443b00980c7d71a43858c63745359e442aa99");
        field_drift.descriptor_hash = field_drift.computed_descriptor_hash();
        assert_eq!(
            field_drift.computed_descriptor_hash(),
            field_drift.descriptor_hash
        );
        assert_eq!(
            authenticated_committee_for_descriptor(&state, &field_drift),
            Err("finalized proposal-height block does not bind this lane descriptor")
        );
        assert!(
            state
                .block_by_height(NonZeroUsize::new(7).expect("H7 is non-zero"))
                .is_some()
        );
    }

    #[test]
    fn accepts_only_the_two_exact_descriptor_identities() {
        let lane0 = Hash::prehashed(TAIRA_RESET11_H4_LANE0_DESCRIPTOR_HASH);
        let lane2 = Hash::prehashed(TAIRA_RESET11_H7_LANE2_DESCRIPTOR_HASH);

        assert!(is_exact_taira_pre_release_projection_gap_identity(
            lane0,
            4,
            LaneId::SINGLE
        ));
        assert!(is_exact_taira_pre_release_projection_gap_identity(
            lane2,
            7,
            LaneId::new(2)
        ));
        assert!(!is_exact_taira_pre_release_projection_gap_identity(
            lane2,
            6,
            LaneId::new(2)
        ));
        assert!(!is_exact_taira_pre_release_projection_gap_identity(
            lane2,
            7,
            LaneId::new(1)
        ));
        assert!(!is_exact_taira_pre_release_projection_gap_identity(
            lane0,
            7,
            LaneId::new(2)
        ));
    }

    #[test]
    fn accepts_only_the_exact_height6_h7_lane2_recovery_shape() {
        let descriptor = reset11_height6_h7_lane2_descriptor();
        assert!(is_exact_taira_pre_release_projection_gap(&descriptor));

        let mut wrong_dataspace = descriptor.clone();
        wrong_dataspace.dataspace_id = DataSpaceId::new(1);
        assert!(!is_exact_taira_pre_release_projection_gap(&wrong_dataspace));

        let mut wrong_predecessor_height = descriptor.clone();
        wrong_predecessor_height.previous_lane_block_height = 1;
        assert!(!is_exact_taira_pre_release_projection_gap(
            &wrong_predecessor_height
        ));

        let mut unexpected_predecessor_hash = descriptor.clone();
        unexpected_predecessor_hash.previous_lane_block_descriptor_hash =
            Some(Hash::prehashed([0x15; Hash::LENGTH]));
        assert!(!is_exact_taira_pre_release_projection_gap(
            &unexpected_predecessor_hash
        ));

        let mut wrong_lane_height = descriptor.clone();
        wrong_lane_height.lane_block_height = 2;
        assert!(!is_exact_taira_pre_release_projection_gap(
            &wrong_lane_height
        ));

        let mut wrong_lane_view = descriptor;
        wrong_lane_view.lane_block_view = 1;
        assert!(!is_exact_taira_pre_release_projection_gap(&wrong_lane_view));
    }
}

/// Exact lane/dataspace route whose consensus authority is being resolved.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LaneAuthorityRoute {
    lane_id: LaneId,
    dataspace_id: DataSpaceId,
}

impl LaneAuthorityRoute {
    /// Construct an exact lane/dataspace authority route.
    #[must_use]
    pub const fn new(lane_id: LaneId, dataspace_id: DataSpaceId) -> Self {
        Self {
            lane_id,
            dataspace_id,
        }
    }

    /// Lane bound to this route.
    #[must_use]
    pub const fn lane_id(self) -> LaneId {
        self.lane_id
    }

    /// Dataspace bound to this route.
    #[must_use]
    pub const fn dataspace_id(self) -> DataSpaceId {
        self.dataspace_id
    }
}

/// Canonical exact `3f+1` authority resolved for one route and height.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LaneAuthorityCommittee {
    route: LaneAuthorityRoute,
    authority_height: u64,
    fault_tolerance: u32,
    validators: Vec<PeerId>,
}

impl LaneAuthorityCommittee {
    /// Construct a committee after exact route, geometry, and source validation.
    pub(super) fn new(
        route: LaneAuthorityRoute,
        authority_height: u64,
        fault_tolerance: u32,
        validators: Vec<PeerId>,
    ) -> Self {
        Self {
            route,
            authority_height,
            fault_tolerance,
            validators,
        }
    }

    /// Exact route authorized by this committee.
    #[must_use]
    pub const fn route(&self) -> LaneAuthorityRoute {
        self.route
    }

    /// Consensus height whose route, epoch seed, and live pool were resolved.
    #[must_use]
    pub const fn authority_height(&self) -> u64 {
        self.authority_height
    }

    /// Dataspace fault tolerance used to derive the exact committee size.
    #[must_use]
    pub const fn fault_tolerance(&self) -> u32 {
        self.fault_tolerance
    }

    /// Canonically ordered exact `3f+1` validators.
    #[must_use]
    pub fn validators(&self) -> &[PeerId] {
        &self.validators
    }

    /// Consume this authority and return its canonical validators.
    #[must_use]
    pub fn into_validators(self) -> Vec<PeerId> {
        self.validators
    }
}

/// Fail-closed error while resolving canonical lane authority.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Error)]
pub enum LaneAuthorityError {
    /// The requested dataspace is absent from the committed catalog.
    #[error("lane authority dataspace {dataspace_id} is not configured")]
    UnknownDataspace {
        /// Missing dataspace identifier.
        dataspace_id: DataSpaceId,
    },
    /// The lane is not active on the requested dataspace at this height.
    #[error(
        "lane {lane_id} is not active on dataspace {dataspace_id} at authority height {authority_height}"
    )]
    InactiveRoute {
        /// Requested lane.
        lane_id: LaneId,
        /// Requested dataspace.
        dataspace_id: DataSpaceId,
        /// Requested consensus height.
        authority_height: u64,
    },
    /// The dataspace's configured `f` cannot form a protocol-bounded `3f+1` committee.
    #[error(
        "dataspace {dataspace_id} fault tolerance {fault_tolerance} does not define a valid bounded 3f+1 lane committee"
    )]
    InvalidGeometry {
        /// Dataspace whose geometry is invalid.
        dataspace_id: DataSpaceId,
        /// Configured Byzantine fault tolerance.
        fault_tolerance: u32,
    },
    /// Manifest/staking authority inputs are inconsistent with the exact route.
    #[error(
        "lane {lane_id} dataspace {dataspace_id} has inconsistent manifest or staking authority at height {authority_height}"
    )]
    InvalidAuthoritySource {
        /// Requested lane.
        lane_id: LaneId,
        /// Requested dataspace.
        dataspace_id: DataSpaceId,
        /// Requested consensus height.
        authority_height: u64,
    },
    /// The live canonical pool cannot fill the exact `3f+1` committee.
    #[error(
        "lane {lane_id} dataspace {dataspace_id} requires {required} validators at height {authority_height}, but its canonical pool has {actual}"
    )]
    UndersizedPool {
        /// Requested lane.
        lane_id: LaneId,
        /// Requested dataspace.
        dataspace_id: DataSpaceId,
        /// Requested consensus height.
        authority_height: u64,
        /// Exact `3f+1` size.
        required: usize,
        /// Unique validators available from the canonical source.
        actual: usize,
    },
    /// An immutable autoscale pin does not have the dataspace's exact `3f+1` shape.
    #[error(
        "autoscale lane {lane_id} dataspace {dataspace_id} pins {actual} validators, expected exactly {required}"
    )]
    InvalidAutoscalePin {
        /// Autoscale lane.
        lane_id: LaneId,
        /// Bound dataspace.
        dataspace_id: DataSpaceId,
        /// Exact `3f+1` size.
        required: usize,
        /// Pinned validator count.
        actual: usize,
    },
    /// Canonical peer encoding failed while deriving the seeded committee order.
    #[error("failed to encode a lane authority peer canonically")]
    CanonicalPeerEncoding,
}

/// Snapshot the bounded authority inputs for one active lane and height.
pub(super) fn inputs_from_nexus(
    lane_id: LaneId,
    validator_mode: iroha_config::parameters::actual::LaneValidatorMode,
    nexus: &iroha_config::parameters::actual::Nexus,
    block_height: u64,
) -> Option<ResolvedLaneAuthorityInputs> {
    let dataspace_id = State::nexus_authoritative_lane_dataspace(lane_id, nexus)?;
    nexus_lane_active_for_authority(lane_id, dataspace_id, nexus, block_height).then_some(())?;
    let lane = nexus
        .lane_catalog
        .lanes()
        .iter()
        .find(|lane| lane.id == lane_id)?;
    // Snapshot only the protocol-bounded authority material. Cloning the
    // full lane would duplicate arbitrary dashboard metadata on every
    // routed query even though authority resolution never reads it.
    let autoscale_validator_set = lane_claims_autoscale_managed(lane).then(|| {
        decode_autoscale_lane_committee(lane)
            .ok()
            .flatten()
            .map_or_else(Vec::new, |committee| committee.validator_set)
    });
    let manifest_authority_lanes = nexus_manifest_authority_eligible_lanes_at_height(
        lane_id,
        dataspace_id,
        nexus,
        block_height,
    );
    let staking_authority_lanes = if lane_uses_reserved_autoscale_metadata(lane) {
        matches!(
            validator_mode,
            iroha_config::parameters::actual::LaneValidatorMode::StakeElected
        )
        .then_some(BTreeSet::from([lane_id]))
        .unwrap_or_default()
    } else {
        nexus
            .lane_catalog
            .lanes()
            .iter()
            .filter(|candidate| !lane_uses_reserved_autoscale_metadata(candidate))
            .filter(|candidate| {
                nexus_active_lane_dataspace_at_height(candidate.id, nexus, block_height)
                    == Some(dataspace_id)
            })
            .filter(|candidate| {
                matches!(
                    nexus
                        .staking
                        .validator_mode(candidate.id, &nexus.lane_catalog),
                    iroha_config::parameters::actual::LaneValidatorMode::StakeElected
                )
            })
            .map(|candidate| candidate.id)
            .collect()
    };
    let staking_owner_lane = if lane_uses_reserved_autoscale_metadata(lane) {
        Some(lane_id)
    } else {
        nexus_staking_authority_lane_at_height(lane_id, nexus, block_height)
    };
    Some(ResolvedLaneAuthorityInputs {
        bounded: bounded_authority::LaneAuthorityInputs {
            dataspace_id,
            autoscale_validator_set,
            validator_mode,
            minimum_stake: nexus.staking.min_validator_stake.clone(),
            max_validators: nexus.staking.max_validators.get(),
        },
        manifest_authority_lanes,
        staking_authority_lanes,
        staking_owner_lane,
    })
}

/// Resolve the unique manifest authority source for one exact lane route.
pub(super) fn manifest_rules_for_lane<'a>(
    lane_id: LaneId,
    manifest_registry: &'a LaneManifestRegistry,
    inputs: &ResolvedLaneAuthorityInputs,
) -> Result<Option<&'a GovernanceRules>, ()> {
    manifest_registry
        .dataspace_authority_rules_for_lanes(
            lane_id,
            inputs.bounded.dataspace_id,
            &inputs.manifest_authority_lanes,
        )
        .map_err(|_| ())
}

/// Resolve one physical dataspace's live stake projection.
///
/// Lane-keyed stake rows are canonical storage projections of dataspace-wide
/// authority. Empty sibling projections are ignored, while more than one
/// non-empty projection fails closed instead of retaining duplicate state
/// that a later lane-local mutation can split. Autoscale rows stay exact-lane;
/// their immutable peer committee is resolved before this helper.
fn live_dataspace_stake_candidates(
    world: &impl WorldReadOnly,
    inputs: &ResolvedLaneAuthorityInputs,
    block_height: u64,
) -> Option<Vec<(AccountId, PeerId, Quantity)>> {
    live_stake_candidates_for_lanes(
        world,
        &inputs.staking_authority_lanes,
        inputs.staking_owner_lane,
        &inputs.bounded.minimum_stake,
        inputs.bounded.max_validators,
        block_height,
    )
}

/// Resolve one canonical live stake projection across dataspace sibling lanes.
pub(super) fn live_stake_candidates_for_lanes(
    world: &impl WorldReadOnly,
    source_lanes: &BTreeSet<LaneId>,
    canonical_owner: Option<LaneId>,
    minimum_stake: &Quantity,
    configured_limit: u32,
    block_height: u64,
) -> Option<Vec<(AccountId, PeerId, Quantity)>> {
    let limit = bounded_authority::staking_validator_limit_from(configured_limit)?;
    let mut selected = Vec::with_capacity(limit);
    let mut selected_projection = None;
    for (key, record) in world.public_lane_validators().iter() {
        if !source_lanes.contains(&key.0)
            || !public_lane_validator_record_matches_key(key, record)
            || !matches!(record.status, PublicLaneValidatorStatus::Active)
            || !crate::smartcontracts::isi::staking::meets_min_stake(
                &record.self_stake,
                minimum_stake,
            )
            .unwrap_or(false)
            || !world.peers().iter().any(|peer| peer == &record.peer_id)
            || !peer_has_live_consensus_key(world, &record.peer_id, block_height)
        {
            continue;
        }
        if selected_projection.is_some_and(|lane| lane != key.0) {
            return None;
        }
        selected_projection = Some(key.0);
        bounded_authority::insert_unique_by(
            &mut selected,
            record,
            limit,
            |lhs, rhs| lhs.validator == rhs.validator,
            |lhs, rhs| {
                rhs.total_stake
                    .cmp(&lhs.total_stake)
                    .then_with(|| lhs.validator.cmp(&rhs.validator))
                    .then_with(|| lhs.peer_id.cmp(&rhs.peer_id))
            },
        );
    }
    if selected_projection.is_some() && selected_projection != canonical_owner {
        return None;
    }
    Some(
        selected
            .into_iter()
            .map(|record| {
                (
                    record.validator.clone(),
                    record.peer_id.clone(),
                    record.total_stake.clone(),
                )
            })
            .collect(),
    )
}

/// Project stake-ranked candidates into a unique peer pool without reordering them.
pub(super) fn ranked_stake_peer_pool(
    candidates: Vec<(AccountId, PeerId, Quantity)>,
) -> Vec<PeerId> {
    let mut peers = Vec::with_capacity(candidates.len());
    for (_, peer_id, _) in candidates {
        if !peers.contains(&peer_id) {
            peers.push(peer_id);
        }
    }
    peers
}

/// Resolve validator accounts for test-only lane authority diagnostics.
#[cfg(any(test, feature = "iroha-core-tests"))]
pub(super) fn validator_accounts_with_inputs(
    world: &impl WorldReadOnly,
    lane_id: LaneId,
    manifest_registry: &LaneManifestRegistry,
    inputs: &ResolvedLaneAuthorityInputs,
    block_height: u64,
) -> Vec<AccountId> {
    let rules = match manifest_rules_for_lane(lane_id, manifest_registry, inputs) {
        Ok(rules) => rules,
        Err(()) => return Vec::new(),
    };
    if let Some(rules) = rules {
        if !rules.validator_bindings.is_empty() {
            let bindings = bounded_authority::live_manifest_validator_bindings(
                world,
                &rules.validator_bindings,
                &rules.validators,
                block_height,
            );
            return bindings
                .into_iter()
                .map(|binding| binding.validator)
                .collect();
        }
        return bounded_authority::live_manifest_validator_account_peers(
            world,
            &rules.validators,
            block_height,
        )
        .into_iter()
        .map(|(validator, _)| validator)
        .collect();
    }
    if inputs.staking_authority_lanes.len() == 1
        && inputs.staking_authority_lanes.contains(&lane_id)
        && inputs.staking_owner_lane == Some(lane_id)
        && matches!(
            inputs.bounded.validator_mode,
            iroha_config::parameters::actual::LaneValidatorMode::StakeElected
        )
    {
        return bounded_authority::stake_elected_validator_accounts(
            world,
            lane_id,
            &inputs.bounded.minimum_stake,
            inputs.bounded.max_validators,
            block_height,
        );
    }
    live_dataspace_stake_candidates(world, inputs, block_height)
        .unwrap_or_default()
        .into_iter()
        .map(|(account, _, _)| account)
        .collect()
}

/// Resolve the canonical live manifest/stake pool or immutable autoscale pin.
pub(super) fn peer_pool_with_inputs(
    world: &impl WorldReadOnly,
    lane_id: LaneId,
    manifest_registry: &LaneManifestRegistry,
    inputs: &ResolvedLaneAuthorityInputs,
    block_height: u64,
) -> Result<Vec<PeerId>, ()> {
    if let Some(validator_set) = &inputs.bounded.autoscale_validator_set {
        // An autoscale lane has one immutable committee for its full
        // incarnation. Never apply current-world peer/key/manifest or
        // topology filters here: delayed QCs from this pinned authority
        // must remain verifiable after roster churn.
        return Ok(validator_set.clone());
    }
    let rules = manifest_rules_for_lane(lane_id, manifest_registry, inputs)?;
    if let Some(rules) = rules {
        if !rules.validator_bindings.is_empty() {
            let bindings = bounded_authority::live_manifest_validator_bindings(
                world,
                &rules.validator_bindings,
                &rules.validators,
                block_height,
            );
            return Ok(bindings
                .into_iter()
                .map(|binding| binding.peer_id)
                .collect());
        }
        return Ok(bounded_authority::live_manifest_validator_account_peers(
            world,
            &rules.validators,
            block_height,
        )
        .into_iter()
        .map(|(_, peer)| peer)
        .collect());
    }
    if inputs.staking_authority_lanes.len() == 1
        && inputs.staking_authority_lanes.contains(&lane_id)
        && inputs.staking_owner_lane == Some(lane_id)
        && matches!(
            inputs.bounded.validator_mode,
            iroha_config::parameters::actual::LaneValidatorMode::StakeElected
        )
    {
        return Ok(bounded_authority::stake_elected_peer_ids(
            world,
            lane_id,
            &inputs.bounded.minimum_stake,
            inputs.bounded.max_validators,
            block_height,
        ));
    }
    let Some(candidates) = live_dataspace_stake_candidates(world, inputs, block_height) else {
        return Err(());
    };
    Ok(ranked_stake_peer_pool(candidates))
}

/// Resolve an exact deterministic `3f+1` route committee from immutable state inputs.
pub(super) fn resolve_from_sources(
    world: &impl WorldReadOnly,
    network_id: &NetworkId,
    route: LaneAuthorityRoute,
    manifest_registry: &LaneManifestRegistry,
    nexus: &iroha_config::parameters::actual::Nexus,
    authority_height: u64,
) -> Result<LaneAuthorityCommittee, LaneAuthorityError> {
    let dataspace = nexus.dataspace_catalog.by_id(route.dataspace_id()).ok_or(
        LaneAuthorityError::UnknownDataspace {
            dataspace_id: route.dataspace_id(),
        },
    )?;
    if consensus_lane_dataspace_at_height(route.lane_id(), nexus, authority_height)
        != Some(route.dataspace_id())
    {
        return Err(LaneAuthorityError::InactiveRoute {
            lane_id: route.lane_id(),
            dataspace_id: route.dataspace_id(),
            authority_height,
        });
    }
    let fault_tolerance = dataspace.fault_tolerance;
    let required = nexus_lane_committee_size(nexus, route.dataspace_id()).ok_or(
        LaneAuthorityError::InvalidGeometry {
            dataspace_id: route.dataspace_id(),
            fault_tolerance,
        },
    )?;
    let validator_mode = nexus
        .staking
        .validator_mode(route.lane_id(), &nexus.lane_catalog);
    let inputs = inputs_from_nexus(route.lane_id(), validator_mode, nexus, authority_height)
        .filter(|inputs| inputs.bounded.dataspace_id == route.dataspace_id())
        .ok_or(LaneAuthorityError::InvalidAuthoritySource {
            lane_id: route.lane_id(),
            dataspace_id: route.dataspace_id(),
            authority_height,
        })?;
    let is_autoscale_pin = inputs.bounded.autoscale_validator_set.is_some();
    let pool = peer_pool_with_inputs(
        world,
        route.lane_id(),
        manifest_registry,
        &inputs,
        authority_height,
    )
    .map_err(|()| LaneAuthorityError::InvalidAuthoritySource {
        lane_id: route.lane_id(),
        dataspace_id: route.dataspace_id(),
        authority_height,
    })?;
    let unique_count = pool.iter().collect::<BTreeSet<_>>().len();
    if unique_count != pool.len() {
        return Err(LaneAuthorityError::InvalidAuthoritySource {
            lane_id: route.lane_id(),
            dataspace_id: route.dataspace_id(),
            authority_height,
        });
    }
    if is_autoscale_pin {
        if pool.len() != required || pool.windows(2).any(|pair| pair[0] >= pair[1]) {
            return Err(LaneAuthorityError::InvalidAutoscalePin {
                lane_id: route.lane_id(),
                dataspace_id: route.dataspace_id(),
                required,
                actual: pool.len(),
            });
        }
        return Ok(LaneAuthorityCommittee::new(
            route,
            authority_height,
            fault_tolerance,
            pool,
        ));
    }
    if pool.len() < required {
        return Err(LaneAuthorityError::UndersizedPool {
            lane_id: route.lane_id(),
            dataspace_id: route.dataspace_id(),
            authority_height,
            required,
            actual: pool.len(),
        });
    }
    let seed = State::lane_relay_committee_seed_from_sources(
        world,
        network_id,
        route.dataspace_id(),
        route.lane_id(),
        authority_height,
    );
    let mut validators = State::lane_relay_committee_from_pool(&pool, required, seed)
        .map_err(|_| LaneAuthorityError::CanonicalPeerEncoding)?;
    if validators.len() != required {
        return Err(LaneAuthorityError::UndersizedPool {
            lane_id: route.lane_id(),
            dataspace_id: route.dataspace_id(),
            authority_height,
            required,
            actual: validators.len(),
        });
    }
    validators.sort();
    Ok(LaneAuthorityCommittee::new(
        route,
        authority_height,
        fault_tolerance,
        validators,
    ))
}

/// Recover a lane descriptor's immutable committee from the globally
/// finalized block that authenticated its proposal-height ownership.
///
/// This is deliberately separate from live authority resolution: current
/// manifest and stake records cannot reconstruct a historical committee
/// after churn.
pub(super) fn authenticated_committee_for_descriptor(
    state: &State,
    descriptor: &LaneBlockDescriptorV1,
) -> Result<Vec<PeerId>, &'static str> {
    if descriptor.computed_descriptor_hash() != descriptor.descriptor_hash {
        return Err("lane descriptor hash is not canonical");
    }
    let height = usize::try_from(descriptor.proposal_height)
        .ok()
        .and_then(NonZeroUsize::new)
        .ok_or("lane proposal height does not fit committed block storage")?;
    let block = state
        .block_by_height(height)
        .ok_or("lane proposal-height block is absent or unauthenticated")?;
    let (finalized_header, finality) = state
        .kura
        .v2_finality_artifact_with_header(descriptor.proposal_height)
        .map_err(|_| "lane proposal-height finality cannot be verified")?
        .ok_or("lane proposal-height V2 finality is absent")?;
    if finalized_header != block.header()
        || finality.block_hash != block.hash()
        || finality.height_context.height != descriptor.proposal_height
        || finality.height_context.network_id != state.network_id
    {
        return Err("lane proposal-height block and V2 finality disagree");
    }
    let bundle = block
        .execution_context()
        .ok_or("lane proposal-height block has no execution context")?;
    let mut exact = None;
    let mut bind = |validators: &[PeerId]| {
        if exact.is_some() {
            return Err("finalized proposal-height block ambiguously binds this lane descriptor");
        }
        exact = Some(validators.to_vec());
        Ok(())
    };
    for ownership in bundle.lane_payload_ownerships.iter().filter(|ownership| {
        ownership.proposal_height == descriptor.proposal_height
            && ownership.lane_id == descriptor.lane_id
            && ownership.dataspace_id == descriptor.dataspace_id
            && ownership.lane_incarnation == descriptor.lane_incarnation
            && ownership.lane_block_height == descriptor.lane_block_height
            && ownership.lane_block_view == descriptor.lane_block_view
            && ownership.subject_hash == descriptor.subject_hash
            && ownership.payload_ownership_hash == descriptor.payload_ownership_hash
            && ownership.rbc_instance_hash == descriptor.rbc_instance_hash
            && ownership.accepted_candidate_indices == descriptor.accepted_candidate_indices
            && ownership.accepted_transaction_hashes == descriptor.accepted_transaction_hashes
            && ownership.previous_lane_block_height == descriptor.previous_lane_block_height
            && ownership.previous_lane_block_descriptor_hash
                == descriptor.previous_lane_block_descriptor_hash
            && ownership.lane_block_descriptor_hash == Some(descriptor.descriptor_hash)
            && ownership.lane_block_descriptor_validator_set == descriptor.validator_set
            && ownership.lane_block_descriptor_validator_count == descriptor.validator_count
            && ownership.lane_block_descriptor_min_quorum == descriptor.min_quorum
            && ownership.qc_mode_tag == descriptor.qc_mode_tag
            && ownership.validate_replay_material().is_ok()
    }) {
        bind(&ownership.lane_block_descriptor_validator_set)?;
    }
    for envelope in &bundle.autonomous_lane_payloads {
        let payload = crate::lane_consensus::decode_autonomous_lane_payload_envelope(
            envelope,
            state.network_id,
            finality.height_context.epoch,
        )
        .map_err(
            |_| "finalized proposal-height block contains an invalid autonomous lane payload",
        )?;
        if payload.origin_proposal.descriptor == *descriptor {
            bind(&payload.origin_proposal.descriptor.validator_set)?;
        }
    }
    drop(bind);
    let Some(committee) = exact else {
        // Reset-11 was produced before global blocks persisted the complete
        // lane-payload ownership projection. Its two certified lane blocks
        // were nevertheless authorized with the producer's canonical
        // proposal-height committees. Retain that exact, narrow recovery
        // corridor only for the two authenticated descriptors emitted by the
        // reset producer. The live State height may already expose a staged
        // successor while this source is selected, so it is not a stable
        // discriminator here; the immutable descriptor and proposal-height
        // finality are.
        if crate::sumeragi::v2_context::uses_pre_release_taira_nexus_projection(&state.network_id)
            && is_exact_taira_pre_release_projection_gap(descriptor)
        {
            let committee = finality
                .height_context
                .roster
                .iter()
                .map(|entry| entry.validator.clone())
                .collect::<Vec<_>>();
            if !committee.is_empty()
                && finality
                    .height_context
                    .roster
                    .iter()
                    .all(|entry| entry.power == 1)
                && descriptor.validator_set == committee
                && descriptor.validator_set_hash == descriptor.computed_validator_set_hash()
                && usize::try_from(descriptor.validator_count).ok() == Some(committee.len())
                && finality.height_context.quorum.min_signers == descriptor.min_quorum
                && finality.height_context.quorum.total_power
                    == u64::from(descriptor.validator_count)
            {
                return Ok(committee);
            }
            return Err("reset-11 lane descriptor differs from its canonical committee");
        }
        return Err("finalized proposal-height block does not bind this lane descriptor");
    };
    Ok(committee)
}
