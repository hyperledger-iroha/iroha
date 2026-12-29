//! Merge-ledger helpers (reduction, validation, and related utilities).
use iroha_crypto::{Hash, HashOf, MerkleTree};
use iroha_data_model::{
    NetworkId,
    block::BlockHeader,
    merge::{
        LaneDrainCertificateV1, MERGE_LEDGER_ENTRY_VERSION_V3, MergeExecutionBatch,
        MergeLaneAuthorityCatalogV1, MergeLaneBinding, MergeLaneExecution, MergeLaneSnapshot,
        MergeLedgerEntry, MergeQuorumCertificate,
    },
    nexus::{LaneCatalog, LaneConfig},
    peer::PeerId,
    transaction::signed::{TransactionEntrypoint, TransactionResult},
};
use iroha_zkp_halo2::poseidon;
use norito::codec::{Decode, Encode};
/// Domain separator applied to the merge-hint reduction payloads.
const MERGE_REDUCE_DOMAIN_TAG: &[u8] = b"iroha:merge:reduce:v1\0";
/// Domain separator applied to merge-committee signature payloads.
const MERGE_QC_DOMAIN_TAG: &[u8] = b"iroha:merge:qc:v3\0";
/// Domain separator for exact lane-incarnation activation commitments.
const MERGE_ACTIVATION_ROOT_DOMAIN_TAG: &[u8] = b"iroha:merge:lane-activations:v1\0";
/// Domain separator for individual lane configuration commitments.
const MERGE_LANE_CONFIG_DOMAIN_TAG: &[u8] = b"iroha:merge:lane-config:v2\0";
/// Domain separator for a complete consensus-relevant lane catalog commitment.
const MERGE_LANE_CONSENSUS_CATALOG_DOMAIN_TAG: &[u8] = b"iroha:merge:lane-consensus-catalog:v1\0";
/// Domain separator for one lane execution transcript.
const MERGE_LANE_EXECUTION_DOMAIN_TAG: &[u8] = b"iroha:merge:lane-execution:v1\0";
/// Domain separator for the ordered execution root.
const MERGE_EXECUTION_ROOT_DOMAIN_TAG: &[u8] = b"iroha:merge:execution-root:v1\0";
/// Domain separator for the stable, pre-write-set batch identity used by replay markers.
const MERGE_EXECUTION_IDENTITY_DOMAIN_TAG: &[u8] = b"iroha:merge:execution-identity:v1\0";
/// Domain separator for the deterministic post-state transition commitment.
const MERGE_POST_STATE_DOMAIN_TAG: &[u8] = b"iroha:merge:post-state:v1\0";
/// Domain separator for a complete merge execution batch.
const MERGE_EXECUTION_BATCH_DOMAIN_TAG: &[u8] = b"iroha:merge:execution-batch:v1\0";
const MERGE_CANDIDATE_BODY_DOMAIN_TAG: &[u8] = b"iroha:merge:candidate-body:v3\0";
/// Merge-ledger entry data required for signature payloads.
#[derive(Debug, Clone, PartialEq, Eq, Encode, Decode)]
#[norito(deny_unknown_fields)]
#[derive(norito::NoritoSchema)]
#[norito_schema(name = "iroha_core::merge::MergeLedgerCandidate")]
pub struct MergeLedgerCandidate {
    /// Exact merge-entry layout this candidate will become.
    pub version: u8,
    /// Epoch/height for the merge entry.
    pub epoch_id: u64,
    /// Merge committee view derived from lane tips.
    pub view: u64,
    /// Exact global block height authorized to carry the candidate.
    pub carrier_height: u64,
    /// Exact canonical parent authorized for the global carrier.
    pub carrier_parent_hash: HashOf<BlockHeader>,
    /// Canonical hash of the active catalog used to assemble the candidate.
    pub lane_catalog_hash: Hash,
    /// Exact active lane binding set bound to the catalog hash.
    pub active_lanes: Vec<MergeLaneBinding>,
    /// Compact exact lane committees aligned with `active_lanes`.
    pub lane_authority_catalog: MergeLaneAuthorityCatalogV1,
    /// Canonical active-incarnation root.
    pub incarnation_root: Hash,
    /// Canonical incarnation-activation root.
    pub activation_root: Hash,
    /// Canonical per-lane snapshots for this merge entry.
    pub lane_snapshots: Vec<MergeLaneSnapshot>,
    /// Optional commit-certified autonomous lane execution batch.
    pub execution_batch: Option<MergeExecutionBatch>,
    /// Lane-committee drain certificates globally ordered by this candidate.
    pub lane_drain_certificates: Vec<LaneDrainCertificateV1>,
    /// Deterministic reduction of `merge_hint_roots` across all lanes.
    pub global_state_root: Hash,
}
impl MergeLedgerCandidate {
    /// Current supported candidate/entry layout.
    pub const VERSION: u8 = MERGE_LEDGER_ENTRY_VERSION_V3;
    /// Return whether this candidate advertises the current first-release layout.
    #[must_use]
    pub const fn has_current_version(&self) -> bool {
        self.version == Self::VERSION
    }
    /// Return the canonical framed Norito body transferred before QC signing.
    #[must_use]
    pub fn canonical_bytes(&self) -> Vec<u8> {
        norito::encode_canonical(self)
            .expect("merge candidate must have a canonical Norito encoding")
    }
    /// Return the domain-separated hash of [`Self::canonical_bytes`].
    #[must_use]
    pub fn canonical_hash(&self) -> Hash {
        let bytes = self.canonical_bytes();
        Hash::new_from_chunks(&[MERGE_CANDIDATE_BODY_DOMAIN_TAG, bytes.as_slice()])
    }
    /// Return whether the candidate fits the shared full-entry transfer cap.
    #[must_use]
    pub fn canonical_size_within_limit(&self) -> bool {
        self.canonical_bytes().len() <= iroha_data_model::merge::MAX_MERGE_LEDGER_ENTRY_BYTES
    }
    /// Canonical lane tips derived from [`Self::lane_snapshots`].
    #[must_use]
    pub fn lane_tips(&self) -> Vec<HashOf<BlockHeader>> {
        self.lane_snapshots
            .iter()
            .map(|snapshot| snapshot.tip_hash)
            .collect()
    }
    /// Canonical merge-hint roots derived from [`Self::lane_snapshots`].
    #[must_use]
    pub fn merge_hint_roots(&self) -> Vec<Hash> {
        self.lane_snapshots
            .iter()
            .map(|snapshot| snapshot.merge_hint_root)
            .collect()
    }
    /// Convert this candidate into a full merge-ledger entry with the supplied QC.
    #[must_use]
    pub fn into_entry(self, merge_qc: MergeQuorumCertificate) -> MergeLedgerEntry {
        MergeLedgerEntry {
            version: self.version,
            epoch_id: self.epoch_id,
            lane_catalog_hash: self.lane_catalog_hash,
            active_lanes: self.active_lanes,
            lane_authority_catalog: self.lane_authority_catalog,
            incarnation_root: self.incarnation_root,
            activation_root: self.activation_root,
            lane_snapshots: self.lane_snapshots,
            execution_batch: self.execution_batch,
            lane_drain_certificates: self.lane_drain_certificates,
            global_state_root: self.global_state_root,
            merge_qc,
        }
    }
}
impl From<&MergeLedgerEntry> for MergeLedgerCandidate {
    fn from(entry: &MergeLedgerEntry) -> Self {
        Self {
            version: entry.version,
            epoch_id: entry.epoch_id,
            view: entry.merge_qc.view,
            carrier_height: entry.merge_qc.carrier_height,
            carrier_parent_hash: entry.merge_qc.carrier_parent_hash,
            lane_catalog_hash: entry.lane_catalog_hash,
            active_lanes: entry.active_lanes.clone(),
            lane_authority_catalog: entry.lane_authority_catalog.clone(),
            incarnation_root: entry.incarnation_root,
            activation_root: entry.activation_root,
            lane_snapshots: entry.lane_snapshots.clone(),
            execution_batch: entry.execution_batch.clone(),
            lane_drain_certificates: entry.lane_drain_certificates.clone(),
            global_state_root: entry.global_state_root,
        }
    }
}
/// Return the canonical framed Norito bytes used by hash-addressed merge-entry
/// sidecars and compact globally ordered references.
#[must_use]
pub fn canonical_merge_ledger_entry_bytes(entry: &MergeLedgerEntry) -> Vec<u8> {
    entry.canonical_bytes()
}
/// Compute the domain-separated digest of a complete merge-ledger entry,
/// including its merge QC and execution batch.
#[must_use]
pub fn merge_ledger_entry_hash(entry: &MergeLedgerEntry) -> HashOf<MergeLedgerEntry> {
    entry.canonical_hash()
}
/// Return the exact canonical framed byte length committed by a compact merge-entry reference.
#[must_use]
pub fn merge_ledger_entry_encoded_len(entry: &MergeLedgerEntry) -> u64 {
    entry.canonical_encoded_len()
}
/// Verify the hash and exact byte length of a caller-resolved merge sidecar.
#[must_use]
pub fn merge_ledger_entry_reference_matches(
    entry: &MergeLedgerEntry,
    expected_hash: HashOf<MergeLedgerEntry>,
    expected_encoded_len: u64,
) -> bool {
    entry.canonical_encoded_len() == expected_encoded_len && entry.canonical_hash() == expected_hash
}
#[derive(Encode)]
struct MergeLedgerSignPayload {
    version: u8,
    network_id: NetworkId,
    validator_set_hash_version: u16,
    validator_set_hash: HashOf<Vec<PeerId>>,
    view: u64,
    epoch_id: u64,
    carrier_height: u64,
    carrier_parent_hash: HashOf<BlockHeader>,
    lane_catalog_hash: Hash,
    active_lanes: Vec<MergeLaneBinding>,
    lane_authority_catalog: MergeLaneAuthorityCatalogV1,
    incarnation_root: Hash,
    activation_root: Hash,
    lane_snapshots: Vec<MergeLaneSnapshot>,
    execution_batch: Option<MergeExecutionBatch>,
    lane_drain_certificates: Vec<LaneDrainCertificateV1>,
    global_state_root: Hash,
}
/// Compute the deterministic message digest for merge-committee signatures.
#[must_use]
pub fn merge_qc_message_digest(
    network_id: &NetworkId,
    candidate: &MergeLedgerCandidate,
    validator_set_hash_version: u16,
    validator_set_hash: HashOf<Vec<PeerId>>,
) -> Hash {
    let payload = MergeLedgerSignPayload {
        version: candidate.version,
        network_id: *network_id,
        validator_set_hash_version,
        validator_set_hash,
        view: candidate.view,
        epoch_id: candidate.epoch_id,
        carrier_height: candidate.carrier_height,
        carrier_parent_hash: candidate.carrier_parent_hash,
        lane_catalog_hash: candidate.lane_catalog_hash,
        active_lanes: candidate.active_lanes.clone(),
        lane_authority_catalog: candidate.lane_authority_catalog.clone(),
        incarnation_root: candidate.incarnation_root,
        activation_root: candidate.activation_root,
        lane_snapshots: candidate.lane_snapshots.clone(),
        execution_batch: candidate.execution_batch.clone(),
        lane_drain_certificates: candidate.lane_drain_certificates.clone(),
        global_state_root: candidate.global_state_root,
    };
    let payload_bytes = payload.encode();
    let mut preimage = Vec::with_capacity(MERGE_QC_DOMAIN_TAG.len() + payload_bytes.len());
    preimage.extend_from_slice(MERGE_QC_DOMAIN_TAG);
    preimage.extend_from_slice(&payload_bytes);
    Hash::new(preimage)
}
/// Compute the canonical activation root for an already canonical incarnation list.
#[must_use]
pub fn merge_activation_root(active_lanes: &[MergeLaneBinding]) -> Hash {
    let encoded = active_lanes.to_vec().encode();
    Hash::new_from_chunks(&[MERGE_ACTIVATION_ROOT_DOMAIN_TAG, encoded.as_slice()])
}
/// Compute the canonical consensus configuration hash embedded in an active merge binding.
///
/// Human-facing aliases, descriptions, and arbitrary instrumentation metadata remain committed by
/// the exact lifecycle catalog hash, but do not alter this functional projection.
#[must_use]
pub fn merge_lane_config_hash(lane: &LaneConfig) -> Hash {
    let encoded = lane.consensus_projection().encode();
    Hash::new_from_chunks(&[MERGE_LANE_CONFIG_DOMAIN_TAG, encoded.as_slice()])
}
/// Compute the canonical functional configuration hash of a complete lane catalog.
///
/// This shares the exact projection used by [`merge_lane_config_hash`] and binds the sparse
/// namespace bound as well as the canonically ordered active lanes.
#[must_use]
pub fn merge_lane_consensus_catalog_hash(catalog: &LaneCatalog) -> Hash {
    let encoded = catalog.consensus_projection().encode();
    Hash::new_from_chunks(&[MERGE_LANE_CONSENSUS_CATALOG_DOMAIN_TAG, encoded.as_slice()])
}
/// Compute the canonical digest of one lane execution transcript.
#[must_use]
pub fn merge_lane_execution_hash(execution: &MergeLaneExecution) -> Hash {
    let encoded = execution.encode();
    Hash::new_from_chunks(&[MERGE_LANE_EXECUTION_DOMAIN_TAG, encoded.as_slice()])
}
/// Compute the ordered root of all lane execution transcripts in a batch.
#[must_use]
pub fn merge_execution_root(executions: &[MergeLaneExecution]) -> Hash {
    let transcript_hashes = executions
        .iter()
        .map(merge_lane_execution_hash)
        .collect::<Vec<_>>();
    let encoded = transcript_hashes.encode();
    Hash::new_from_chunks(&[MERGE_EXECUTION_ROOT_DOMAIN_TAG, encoded.as_slice()])
}
/// Strip carrier payload roots while retaining every block-context field that
/// can affect deterministic transaction admission/execution (height, parent,
/// ledger time, and view). This avoids a hash cycle with the compact merge
/// reference while preventing replay under a synthetic zero timestamp/view.
#[must_use]
pub fn merge_application_header_from_carrier(carrier: &BlockHeader) -> BlockHeader {
    BlockHeader::new(
        carrier.height(),
        carrier.prev_block_hash(),
        None,
        None,
        u64::try_from(carrier.creation_time().as_millis()).unwrap_or(u64::MAX),
        carrier.view_change_index(),
    )
}
/// Return entrypoint hashes in the exact lane/batch execution order used by
/// merge-sidecar inclusion proofs.
#[must_use]
pub fn merge_execution_entrypoint_hashes(
    executions: &[MergeLaneExecution],
) -> Vec<HashOf<TransactionEntrypoint>> {
    executions
        .iter()
        .flat_map(|execution| {
            execution
                .entrypoints
                .iter()
                .map(|entrypoint| entrypoint.hash())
        })
        .collect()
}
/// Return result hashes in the exact lane/batch execution order used by
/// merge-sidecar inclusion proofs.
#[must_use]
pub fn merge_execution_result_hashes(
    executions: &[MergeLaneExecution],
) -> Vec<HashOf<TransactionResult>> {
    executions
        .iter()
        .flat_map(|execution| execution.results.iter().map(|result| result.hash()))
        .collect()
}
/// Compute the canonical ordered entrypoint Merkle root for a non-empty batch.
#[must_use]
pub fn merge_execution_entrypoint_merkle_root(
    executions: &[MergeLaneExecution],
) -> Option<HashOf<MerkleTree<TransactionEntrypoint>>> {
    merge_execution_entrypoint_hashes(executions)
        .into_iter()
        .collect::<MerkleTree<TransactionEntrypoint>>()
        .root()
}
/// Compute the canonical ordered result Merkle root for a non-empty batch.
#[must_use]
pub fn merge_execution_result_merkle_root(
    executions: &[MergeLaneExecution],
) -> Option<HashOf<MerkleTree<TransactionResult>>> {
    merge_execution_result_hashes(executions)
        .into_iter()
        .collect::<MerkleTree<TransactionResult>>()
        .root()
}
#[derive(Encode)]
struct MergePostStatePreimage {
    base_state_height: u64,
    base_state_hash: HashOf<BlockHeader>,
    write_set_root: Hash,
}
/// Compute the deterministic post-state identity represented by a batch.
///
/// `base_state_hash` is the canonical committed WSV snapshot hash, not the latest global block
/// hash. `write_set_root` commits every changed key/value in the ordered execution overlay (plus
/// direct transaction membership). Together they form a canonical post-state identity that detects
/// divergent writes even when two executions return equal success/failure result vectors.
#[must_use]
pub fn merge_expected_post_state_hash(
    base_state_height: u64,
    base_state_hash: HashOf<BlockHeader>,
    write_set_root: Hash,
) -> HashOf<BlockHeader> {
    let encoded = MergePostStatePreimage {
        base_state_height,
        base_state_hash,
        write_set_root,
    }
    .encode();
    HashOf::from_untyped_unchecked(Hash::new_from_chunks(&[
        MERGE_POST_STATE_DOMAIN_TAG,
        encoded.as_slice(),
    ]))
}
#[derive(Encode)]
struct MergeExecutionBatchPreimage {
    version: u8,
    base_state_height: u64,
    base_state_hash: HashOf<BlockHeader>,
    application_block_header: BlockHeader,
    lanes: Vec<MergeLaneExecution>,
    entrypoint_count: u64,
    entrypoint_merkle_root: HashOf<MerkleTree<TransactionEntrypoint>>,
    result_merkle_root: HashOf<MerkleTree<TransactionResult>>,
    execution_root: Hash,
    application_write_set_root: Hash,
    write_set_root: Hash,
    expected_post_state_hash: HashOf<BlockHeader>,
}
/// Compute the canonical digest of a complete execution batch.
#[must_use]
pub fn merge_execution_batch_hash(batch: &MergeExecutionBatch) -> Hash {
    let encoded = MergeExecutionBatchPreimage {
        version: batch.version,
        base_state_height: batch.base_state_height,
        base_state_hash: batch.base_state_hash,
        application_block_header: batch.application_block_header.clone(),
        lanes: batch.lanes.clone(),
        entrypoint_count: batch.entrypoint_count,
        entrypoint_merkle_root: batch.entrypoint_merkle_root,
        result_merkle_root: batch.result_merkle_root,
        execution_root: batch.execution_root,
        application_write_set_root: batch.application_write_set_root,
        write_set_root: batch.write_set_root,
        expected_post_state_hash: batch.expected_post_state_hash,
    }
    .encode();
    Hash::new_from_chunks(&[MERGE_EXECUTION_BATCH_DOMAIN_TAG, encoded.as_slice()])
}
#[derive(Encode)]
struct MergeExecutionIdentityPreimage {
    version: u8,
    base_state_height: u64,
    base_state_hash: HashOf<BlockHeader>,
    application_block_header: BlockHeader,
    entrypoint_count: u64,
    entrypoint_merkle_root: HashOf<MerkleTree<TransactionEntrypoint>>,
    result_merkle_root: HashOf<MerkleTree<TransactionResult>>,
    execution_root: Hash,
    application_write_set_root: Hash,
}
/// Compute the stable pre-marker identity of a merge execution batch.
///
/// Replay markers use this identity instead of the final batch hash because the
/// markers themselves are part of the final write set. Excluding only the
/// marker-dependent fields avoids a commitment cycle while the final batch hash
/// and merge QC still cover the complete marker-inclusive write-set root.
#[must_use]
pub fn merge_execution_batch_identity_hash(batch: &MergeExecutionBatch) -> Hash {
    let encoded = MergeExecutionIdentityPreimage {
        version: batch.version,
        base_state_height: batch.base_state_height,
        base_state_hash: batch.base_state_hash,
        application_block_header: batch.application_block_header.clone(),
        entrypoint_count: batch.entrypoint_count,
        entrypoint_merkle_root: batch.entrypoint_merkle_root,
        result_merkle_root: batch.result_merkle_root,
        execution_root: batch.execution_root,
        application_write_set_root: batch.application_write_set_root,
    }
    .encode();
    Hash::new_from_chunks(&[MERGE_EXECUTION_IDENTITY_DOMAIN_TAG, encoded.as_slice()])
}
/// Return whether all redundant execution-batch commitments are canonical.
#[must_use]
pub fn merge_execution_batch_commitments_match(batch: &MergeExecutionBatch) -> bool {
    let execution_root = merge_execution_root(&batch.lanes);
    let entrypoint_hashes = merge_execution_entrypoint_hashes(&batch.lanes);
    let result_hashes = merge_execution_result_hashes(&batch.lanes);
    execution_root == batch.execution_root
        && u64::try_from(entrypoint_hashes.len()).ok() == Some(batch.entrypoint_count)
        && result_hashes.len() == entrypoint_hashes.len()
        && entrypoint_hashes
            .into_iter()
            .collect::<MerkleTree<TransactionEntrypoint>>()
            .root()
            == Some(batch.entrypoint_merkle_root)
        && result_hashes
            .into_iter()
            .collect::<MerkleTree<TransactionResult>>()
            .root()
            == Some(batch.result_merkle_root)
        && merge_expected_post_state_hash(
            batch.base_state_height,
            batch.base_state_hash,
            batch.write_set_root,
        ) == batch.expected_post_state_hash
        && merge_execution_batch_hash(batch) == batch.batch_hash
}
/// Deterministically fold lane merge-hint roots into a single global root.
///
/// The reduction uses the Poseidon2 permutation (rate 2, capacity 1) with the
/// domain separator `iroha:merge:reduce:v1\0`. For a single-lane deployment the
/// reduction degenerates to identity so existing pipelines remain unchanged.
#[must_use]
pub fn reduce_merge_hint_roots(roots: &[Hash]) -> Hash {
    match roots.len() {
        0 => Hash::prehashed(poseidon::hash_bytes(MERGE_REDUCE_DOMAIN_TAG)),
        1 => roots[0],
        _ => {
            let mut acc = poseidon::hash_bytes(MERGE_REDUCE_DOMAIN_TAG);
            let mut payload = Vec::with_capacity(Hash::LENGTH * 2);
            for root in roots {
                payload.clear();
                payload.extend_from_slice(&acc);
                payload.extend_from_slice(root.as_ref());
                acc = poseidon::hash_bytes(&payload);
            }
            Hash::prehashed(acc)
        }
    }
}
#[cfg(test)]
mod tests {

    // Pin framing independently of a successful payload roundtrip. These checks
    // exercise only local codec roots, not consensus or journal authentication.
    fn assert_explicit_schema_frame<T: norito::NoritoSerialize>(
        value: &T,
        name: &str,
        digest: [u8; 16],
    ) -> Vec<u8> {
        use norito::core::{DecodeFlagsGuard, Header, header_flags};
        // Observe the compiler name in tests; production identity is always the declaration.
        assert_eq!(core::any::type_name::<T>(), name);
        assert_eq!(T::nominal_name(), name);
        assert_eq!(T::frame_name(), name);
        assert_eq!(norito::schema::identity::frame_hash::<T>(), digest);
        let bytes = norito::encode_canonical(value).expect("canonical explicit-schema frame");
        let header = Header::read(bytes.as_slice()).expect("canonical frame header");
        assert_eq!(header.schema, digest);
        assert_eq!(header.compression, norito::core::Compression::None);
        assert_eq!(
            norito::canonical_frame_len(value).expect("exact frame length"),
            bytes.len()
        );
        norito::core::from_bytes_view(&bytes).expect("structurally valid canonical frame");
        let default = {
            let _layout = DecodeFlagsGuard::enter(norito::core::default_encode_flags());
            norito::to_bytes(value).expect("default-layout frame")
        };
        assert_eq!(bytes, default);
        for flags in [
            0,
            header_flags::PACKED_SEQ | header_flags::COMPACT_LEN,
            header_flags::PACKED_STRUCT | header_flags::COMPACT_LEN,
        ] {
            let _ambient = DecodeFlagsGuard::enter(flags);
            assert_eq!(
                norito::encode_canonical(value).expect("ambient-independent frame"),
                bytes
            );
            assert_eq!(
                norito::canonical_frame_len(value).expect("ambient-independent count"),
                bytes.len()
            );
            assert_eq!(norito::core::effective_decode_flags(), Some(flags));
        }
        bytes
    }
    fn assert_explicit_schema_roundtrip<T>(value: &T, name: &str, digest: [u8; 16]) -> T
    where
        T: norito::NoritoSerialize,
        for<'de> T: norito::NoritoDeserialize<'de>,
    {
        let bytes = assert_explicit_schema_frame(value, name, digest);
        let decoded: T = norito::decode_canonical(&bytes).expect("decode exact canonical frame");
        assert_eq!(
            norito::encode_canonical(&decoded).expect("canonical roundtrip"),
            bytes
        );
        let alternate =
            norito::core::default_encode_flags() ^ norito::core::header_flags::COMPACT_LEN;
        {
            let _ambient = norito::core::DecodeFlagsGuard::enter(alternate);
            let decoded: T =
                norito::decode_canonical(&bytes).expect("ambient-independent decoding");
            assert_eq!(
                norito::encode_canonical(&decoded).expect("ambient roundtrip"),
                bytes
            );
            assert_eq!(norito::core::effective_decode_flags(), Some(alternate));
        }
        let wrong_digest = norito::schema::identity::frame_hash::<u64>();
        assert_ne!(wrong_digest, digest);
        let mut wrong = bytes.clone();
        wrong[6..22].copy_from_slice(&wrong_digest);
        norito::core::from_bytes_view(&wrong)
            .expect("wrong schema retains a structurally valid frame");
        assert!(matches!(
            norito::decode_canonical::<T>(&wrong),
            Err(norito::Error::SchemaMismatch)
        ));
        let mut trailing = bytes.clone();
        trailing.push(0);
        assert!(norito::decode_canonical::<T>(&trailing).is_err());
        assert!(norito::decode_canonical::<T>(&bytes[..bytes.len() - 1]).is_err());
        decoded
    }

    #[test]
    fn merge_candidate_has_an_explicit_canonical_frame() {
        let candidate = MergeLedgerCandidate {
            version: MergeLedgerCandidate::VERSION,
            epoch_id: 7,
            view: 3,
            carrier_height: 10,
            carrier_parent_hash: HashOf::from_untyped_unchecked(Hash::new(
                b"schema-carrier-parent",
            )),
            lane_catalog_hash: Hash::new(b"schema-catalog"),
            active_lanes: Vec::new(),
            lane_authority_catalog: MergeLaneAuthorityCatalogV1::default(),
            incarnation_root: Hash::new(b"schema-incarnation"),
            activation_root: Hash::new(b"schema-activation"),
            lane_snapshots: Vec::new(),
            execution_batch: None,
            lane_drain_certificates: Vec::new(),
            global_state_root: Hash::new(b"schema-state"),
        };
        let decoded = assert_explicit_schema_roundtrip(
            &candidate,
            "iroha_core::merge::MergeLedgerCandidate",
            [
                0x9a, 0xdd, 0xcb, 0x5f, 0xf9, 0x2d, 0xfa, 0x89, 0x0c, 0xaa, 0xd4, 0xfe, 0x53, 0xef,
                0x1b, 0x8a,
            ],
        );
        assert_eq!(decoded, candidate);
        assert_eq!(decoded.canonical_hash(), candidate.canonical_hash());
        assert_eq!(decoded.canonical_bytes(), candidate.canonical_bytes());
    }
    use super::*;
    use iroha_data_model::{
        da::{
            commitment::DaProofScheme,
            confidential_compute::{ConfidentialComputeMechanism, ConfidentialComputePolicy},
        },
        nexus::{
            DaManifestPolicy, DataSpaceId, LaneId, LaneLifecycleParameterV1, LaneSchedulerPolicy,
            LaneSettlementBufferPolicy, LaneStorageProfile, LaneVisibility, ShardId,
        },
    };
    use std::{
        collections::{BTreeMap, BTreeSet},
        num::{NonZeroU32, NonZeroU64},
    };
    fn settlement_buffer_policy() -> LaneSettlementBufferPolicy {
        let keypair =
            iroha_crypto::KeyPair::try_from_seed(vec![0xA5; 32], iroha_crypto::Algorithm::Ed25519)
                .expect("settlement account key");
        LaneSettlementBufferPolicy::new(
            iroha_data_model::account::AccountId::new(keypair.public_key().clone()),
            iroha_data_model::asset::AssetDefinitionId::derive_from_components(
                iroha_data_model::domain::DomainId::try_new("settlement", "universal")
                    .expect("settlement domain"),
                "xor".parse().expect("asset name"),
            ),
            "500".parse().expect("positive XOR capacity"),
        )
    }
    fn exact_catalog_hash(lane: LaneConfig) -> Hash {
        let catalog = LaneCatalog::new(NonZeroU32::new(1).expect("one is non-zero"), vec![lane])
            .expect("single default-id lane must form a valid catalog");
        LaneLifecycleParameterV1::catalog_hash(&catalog)
    }
    #[test]
    fn merge_lane_config_hash_excludes_display_fields_but_exact_catalog_hash_keeps_them() {
        let base = LaneConfig {
            description: Some("Primary settlement lane".to_owned()),
            ..LaneConfig::default()
        };
        let mut renamed = base.clone();
        renamed.alias = "renamed-primary".to_owned();
        let mut redescribed = base.clone();
        redescribed.description = Some("Updated operator-facing description".to_owned());
        let mut reannotated = base.clone();
        reannotated
            .metadata
            .insert("operator.policy".to_owned(), "strict".to_owned());
        let consensus_hash = merge_lane_config_hash(&base);
        assert_eq!(merge_lane_config_hash(&renamed), consensus_hash);
        assert_eq!(merge_lane_config_hash(&redescribed), consensus_hash);
        assert_eq!(merge_lane_config_hash(&reannotated), consensus_hash);
        let consensus_catalog_hash = merge_lane_consensus_catalog_hash(
            &LaneCatalog::new(NonZeroU32::MIN, vec![base.clone()]).expect("base catalog"),
        );
        for lane in [&renamed, &redescribed, &reannotated] {
            let catalog = LaneCatalog::new(NonZeroU32::MIN, vec![lane.clone()])
                .expect("display-only variant catalog");
            assert_eq!(
                merge_lane_consensus_catalog_hash(&catalog),
                consensus_catalog_hash
            );
        }
        let exact_hash = exact_catalog_hash(base);
        assert_ne!(exact_catalog_hash(renamed), exact_hash);
        assert_ne!(exact_catalog_hash(redescribed), exact_hash);
        assert_ne!(exact_catalog_hash(reannotated), exact_hash);
    }
    #[test]
    fn merge_lane_config_hash_commits_every_typed_policy_field() {
        let mut base = LaneConfig {
            lane_type: Some("retail".to_owned()),
            governance: Some("boi".to_owned()),
            settlement: Some("gross".to_owned()),
            storage: LaneStorageProfile::SplitReplica,
            scheduler: Some(LaneSchedulerPolicy::new(
                Some(NonZeroU64::new(100).expect("positive capacity")),
                None,
            )),
            ..LaneConfig::default()
        };
        base.metadata
            .insert("operator.policy".to_owned(), "strict".to_owned());
        let mut changed_id = base.clone();
        changed_id.id = LaneId::new(1);
        let mut changed_shard = base.clone();
        changed_shard.shard_id = Some(ShardId::new(7));
        let mut changed_dataspace = base.clone();
        changed_dataspace.dataspace_id = DataSpaceId::new(7);
        let mut changed_visibility = base.clone();
        changed_visibility.visibility = LaneVisibility::Restricted;
        let mut changed_lane_type = base.clone();
        changed_lane_type.lane_type = Some("wholesale".to_owned());
        let mut changed_governance = base.clone();
        changed_governance.governance = Some("committee".to_owned());
        let mut changed_settlement = base.clone();
        changed_settlement.settlement = Some("net".to_owned());
        let mut changed_storage = base.clone();
        changed_storage.storage = LaneStorageProfile::CommitmentOnly;
        let mut changed_manifest_policy = base.clone();
        changed_manifest_policy.manifest_policy = DaManifestPolicy::Audit;
        let mut changed_confidential_compute = base.clone();
        changed_confidential_compute.confidential_compute = Some(ConfidentialComputePolicy::new(
            ConfidentialComputeMechanism::SecretSharing,
            NonZeroU32::new(7).expect("key version is positive"),
            BTreeSet::from(["auditor".to_owned()]),
        ));
        let mut changed_scheduler = base.clone();
        changed_scheduler.scheduler = Some(LaneSchedulerPolicy::new(
            Some(NonZeroU64::new(101).expect("positive capacity")),
            None,
        ));
        let mut changed_settlement_buffer = base.clone();
        changed_settlement_buffer.settlement_buffer = Some(settlement_buffer_policy());
        let baseline_hash = merge_lane_config_hash(&base);
        for (field, changed) in [
            ("id", changed_id),
            ("shard_id", changed_shard),
            ("dataspace_id", changed_dataspace),
            ("visibility", changed_visibility),
            ("lane_type", changed_lane_type),
            ("governance", changed_governance),
            ("settlement", changed_settlement),
            ("storage", changed_storage),
            ("manifest_policy", changed_manifest_policy),
            ("confidential_compute", changed_confidential_compute),
            ("scheduler", changed_scheduler),
            ("settlement_buffer", changed_settlement_buffer),
        ] {
            assert_ne!(
                merge_lane_config_hash(&changed),
                baseline_hash,
                "changing {field} must change the merge lane consensus hash"
            );
        }
    }
    #[test]
    fn merge_lane_config_hash_matches_protocol_golden() {
        let mut lane = LaneConfig {
            id: LaneId::new(3),
            shard_id: None,
            dataspace_id: DataSpaceId::new(9),
            alias: "operator-display-name".to_owned(),
            description: Some("operator display description".to_owned()),
            visibility: LaneVisibility::Restricted,
            lane_type: Some("retail".to_owned()),
            governance: Some("boi".to_owned()),
            settlement: Some("gross".to_owned()),
            storage: LaneStorageProfile::SplitReplica,
            proof_scheme: DaProofScheme::MerkleSha256,
            manifest_policy: DaManifestPolicy::Audit,
            confidential_compute: Some(ConfidentialComputePolicy::new(
                ConfidentialComputeMechanism::SecretSharing,
                NonZeroU32::new(7).expect("key version is positive"),
                BTreeSet::from(["auditor".to_owned()]),
            )),
            scheduler: Some(LaneSchedulerPolicy::new(
                Some(NonZeroU64::new(100).expect("positive capacity")),
                None,
            )),
            settlement_buffer: Some(settlement_buffer_policy()),
            metadata: BTreeMap::new(),
        };
        lane.metadata
            .insert("operator.policy".to_owned(), "strict".to_owned());
        assert_eq!(
            merge_lane_config_hash(&lane).to_string(),
            "24e4eae584318ad03184f31d855660d0514bba520ba27e474f1cdfbcdbea75f5"
        );
    }
    #[test]
    fn typed_merge_proof_roots_bind_order_and_duplicate_leaves() {
        let first = HashOf::<TransactionEntrypoint>::from_untyped_unchecked(Hash::new(b"first"));
        let second = HashOf::<TransactionEntrypoint>::from_untyped_unchecked(Hash::new(b"second"));
        let ordered = vec![first, second]
            .into_iter()
            .collect::<MerkleTree<TransactionEntrypoint>>()
            .root()
            .expect("non-empty root");
        let reordered = vec![second, first]
            .into_iter()
            .collect::<MerkleTree<TransactionEntrypoint>>()
            .root()
            .expect("non-empty root");
        let duplicated = vec![first, first]
            .into_iter()
            .collect::<MerkleTree<TransactionEntrypoint>>()
            .root()
            .expect("non-empty root");
        assert_ne!(ordered, reordered);
        assert_ne!(ordered, duplicated);
    }
    #[test]
    fn reduces_empty_sequence_to_domain_digest() {
        let reduced = reduce_merge_hint_roots(&[]);
        let expected = Hash::prehashed(poseidon::hash_bytes(MERGE_REDUCE_DOMAIN_TAG));
        assert_eq!(reduced, expected);
    }
    #[test]
    fn single_lane_is_identity() {
        let lane_root = Hash::prehashed([0xAA; Hash::LENGTH]);
        let reduced = reduce_merge_hint_roots(&[lane_root]);
        assert_eq!(reduced, lane_root);
    }
    #[test]
    fn multi_lane_matches_golden() {
        let lanes = [
            Hash::prehashed([0x01; Hash::LENGTH]),
            Hash::prehashed([0x02; Hash::LENGTH]),
            Hash::prehashed([0x03; Hash::LENGTH]),
        ];
        let reduced = reduce_merge_hint_roots(&lanes);
        let mut acc = poseidon::hash_bytes(MERGE_REDUCE_DOMAIN_TAG);
        let mut payload = Vec::with_capacity(Hash::LENGTH * 2);
        for root in &lanes {
            payload.clear();
            payload.extend_from_slice(&acc);
            payload.extend_from_slice(root.as_ref());
            acc = poseidon::hash_bytes(&payload);
        }
        let expected = Hash::prehashed(acc);
        assert_eq!(reduced, expected);
    }
    #[test]
    fn merge_qc_message_digest_is_deterministic() {
        use iroha_crypto::{Algorithm, KeyPair};
        use iroha_data_model::{
            consensus::VALIDATOR_SET_HASH_VERSION_V1,
            merge::{LaneDrainCertificateBodyV1, LaneDrainIntentV1},
        };
        let lane_id = iroha_data_model::nexus::LaneId::new(1);
        let lane_incarnation = Hash::new(b"merge-test-lane-incarnation");
        let dataspace_id = iroha_data_model::nexus::DataSpaceId::new(7);
        let settlement_commitment = iroha_data_model::block::consensus::LaneBlockCommitment {
            block_height: 9,
            lane_id,
            lane_incarnation,
            dataspace_id,
            tx_count: 0,
            total_local_amount: "0".parse().expect("valid settlement quantity"),
            total_xor_due: "0".parse().expect("valid settlement quantity"),
            total_xor_after_haircut: "0".parse().expect("valid settlement quantity"),
            total_xor_variance: "0".parse().expect("valid settlement quantity"),
            swap_metadata: None,
            receipts: Vec::new(),
            nexus_fee_receipts: Vec::new(),
            native_amx_receipts: Vec::new(),
        };
        let active_lanes = vec![MergeLaneBinding {
            lane_id,
            dataspace_id,
            lane_config_hash: Hash::new(b"config"),
            incarnation: lane_incarnation,
            activation_height: 1,
        }];
        let candidate = MergeLedgerCandidate {
            version: MergeLedgerCandidate::VERSION,
            epoch_id: 7,
            view: 3,
            carrier_height: 10,
            carrier_parent_hash: HashOf::from_untyped_unchecked(Hash::new(b"carrier-parent")),
            lane_catalog_hash: Hash::new(b"catalog"),
            incarnation_root: Hash::new(b"incarnation-root"),
            activation_root: merge_activation_root(&active_lanes),
            active_lanes,
            lane_authority_catalog: MergeLaneAuthorityCatalogV1::default(),
            lane_snapshots: vec![MergeLaneSnapshot {
                lane_id,
                lane_incarnation,
                incarnation_activation_height: 1,
                proposal_height: 9,
                dataspace_id,
                lane_block_height: 9,
                tip_hash: HashOf::from_untyped_unchecked(Hash::new(b"lane-0")),
                merge_hint_root: Hash::new(b"hint-0"),
                settlement_hash: iroha_data_model::nexus::compute_settlement_hash(
                    &settlement_commitment,
                )
                .expect("test settlement should hash canonically"),
                settlement_commitment,
                relay_envelope: None,
            }],
            execution_batch: None,
            lane_drain_certificates: Vec::new(),
            global_state_root: Hash::new(b"global"),
        };
        let canonical_candidate_bytes = candidate.canonical_bytes();
        let canonical_candidate_hash = candidate.canonical_hash();
        {
            let alternate_flags =
                norito::core::default_encode_flags() ^ norito::core::header_flags::COMPACT_LEN;
            let _alternate = norito::core::DecodeFlagsGuard::enter(alternate_flags);
            assert_eq!(
                candidate.canonical_bytes(),
                canonical_candidate_bytes,
                "merge candidate bytes must ignore the caller's ambient Norito layout"
            );
            assert_eq!(
                candidate.canonical_hash(),
                canonical_candidate_hash,
                "merge candidate identity must ignore the caller's ambient Norito layout"
            );
        }
        let network_id = NetworkId::from_genesis_hash(
            HashOf::<BlockHeader>::from_untyped_unchecked(Hash::new(b"nexus-merge-genesis")),
        );
        let validator_set = Vec::<PeerId>::new();
        let validator_set_hash = HashOf::new(&validator_set);
        let digest_a = merge_qc_message_digest(&network_id, &candidate, 1, validator_set_hash);
        let digest_b = merge_qc_message_digest(&network_id, &candidate, 1, validator_set_hash);
        assert_eq!(digest_a, digest_b);
        let shared_label_a: iroha_data_model::ChainId =
            "shared-display-label".parse().expect("valid display label");
        let shared_label_b: iroha_data_model::ChainId =
            "shared-display-label".parse().expect("valid display label");
        assert_eq!(shared_label_a, shared_label_b);
        let foreign_network_id = NetworkId::from_genesis_hash(
            HashOf::<BlockHeader>::from_untyped_unchecked(Hash::new(b"foreign-merge-genesis")),
        );
        assert_ne!(
            digest_a,
            merge_qc_message_digest(&foreign_network_id, &candidate, 1, validator_set_hash,),
            "the same display label must not make different genesis lineages interchangeable",
        );
        let mut other_version = candidate.clone();
        other_version.version = MergeLedgerCandidate::VERSION + 1;
        assert_ne!(
            digest_a,
            merge_qc_message_digest(&network_id, &other_version, 1, validator_set_hash),
            "the entry layout version must be bound into the merge QC signature payload"
        );
        let mut historical_validators = (0xD1_u8..=0xD4)
            .map(|seed| {
                let key = KeyPair::try_from_seed(vec![seed; 32], Algorithm::BlsNormal)
                    .expect("derive historical committee fixture");
                PeerId::new(key.public_key().clone())
            })
            .collect::<Vec<_>>();
        historical_validators.sort();
        let mut other_authority = candidate.clone();
        other_authority.lane_authority_catalog =
            MergeLaneAuthorityCatalogV1::from_lane_committees(&[historical_validators])
                .expect("canonical historical authority");
        assert_ne!(candidate.canonical_hash(), other_authority.canonical_hash());
        assert_ne!(
            digest_a,
            merge_qc_message_digest(&network_id, &other_authority, 1, validator_set_hash),
            "the exact lane authority catalog must be sealed by the merge QC"
        );
        let drain_keypair = KeyPair::try_from_seed(
            b"merge-digest-drain-validator".to_vec(),
            Algorithm::BlsNormal,
        )
        .expect("derive drain validator fixture");
        let drain_validator = PeerId::new(drain_keypair.public_key().clone());
        let drain_validators = vec![drain_validator];
        let certificate = LaneDrainCertificateV1 {
            body: LaneDrainCertificateBodyV1 {
                version: 1,
                intent: LaneDrainIntentV1 {
                    version: 1,
                    network_id,
                    lane_id,
                    dataspace_id,
                    lane_incarnation,
                    close_global_height: 8,
                    initial_frontier: iroha_data_model::merge::LaneDrainFrontierV1::ordinary(
                        lane_id,
                        dataspace_id,
                        lane_incarnation,
                        9,
                        Some(Hash::new(b"drain-final")),
                    ),
                    validator_set_hash_version: VALIDATOR_SET_HASH_VERSION_V1,
                    validator_set_hash: HashOf::new(&drain_validators),
                    validator_set: drain_validators.clone(),
                    validator_count: 1,
                    min_quorum: 1,
                },
                final_frontier: iroha_data_model::merge::LaneDrainFrontierV1::ordinary(
                    lane_id,
                    dataspace_id,
                    lane_incarnation,
                    9,
                    Some(Hash::new(b"drain-final")),
                ),
            },
            validator_set: drain_validators,
            signers_bitmap: vec![1],
            signer_proofs: Vec::new(),
            aggregate_signature: vec![0x55; 96],
        };
        let mut drain_candidate = candidate;
        drain_candidate.lane_snapshots.clear();
        drain_candidate.global_state_root = reduce_merge_hint_roots(&[]);
        drain_candidate.lane_drain_certificates = vec![certificate];
        let drain_digest =
            merge_qc_message_digest(&network_id, &drain_candidate, 1, validator_set_hash);
        drain_candidate.lane_drain_certificates[0].aggregate_signature[0] ^= 0xFF;
        assert_ne!(
            merge_qc_message_digest(&network_id, &drain_candidate, 1, validator_set_hash,),
            drain_digest,
            "the merge QC digest must bind every carried drain-certificate byte"
        );
    }
}
