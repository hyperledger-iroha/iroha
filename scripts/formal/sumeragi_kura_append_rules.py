"""Production global block-store declarations for the Sumeragi driver correspondence gate."""

import re

from sumeragi_rust_source import _token_pattern

LIB = "crates/iroha_data_model/src/lib.rs"
NODE = "crates/iroha_core/src/sumeragi"
CORE = "crates/iroha_sumeragi/src"
STORE = f"{NODE}/block_store.rs"
KURA = "crates/iroha_core/src/kura.rs"
READ = f"{NODE}/block_store/committed_read.rs"
WRITE = f"{NODE}/block_store/publication.rs"
EXECUTION = f"{NODE}/block_store/execution.rs"
WITNESSED = f"{NODE}/executor/witnessed_block.rs"
SEAL = "crates/iroha_core/src/state/output_seal.rs"
PRODUCER = "crates/iroha_core/src/state/output_producer.rs"
MEMBERSHIP = "crates/iroha_core/src/state/carrier_source_admission.rs"
LIFECYCLE_SUPPORT = "crates/iroha_core/src/runtime/lifecycle_support.rs"
VALID = "crates/iroha_core/src/block.rs"
RESULT = "crates/iroha_data_model/src/sumeragi_finality/certified_result.rs"
BLOCK = "crates/iroha_data_model/src/block/mod.rs"
BLOCK_PAYLOAD = "crates/iroha_data_model/src/block/payload.rs"
PROPOSAL_OWNER = "crates/iroha_data_model/src/block/output_proposal.rs"
OUTPUT_STAGING = "crates/iroha_data_model/src/block/output_staging.rs"
OUTPUT_STRUCTURE = "crates/iroha_data_model/src/block/native_results.rs"
REGISTRY = "crates/iroha_data_model/src/sumeragi_finality/checked_wire/parent.rs"
COMPARED = "crates/iroha_data_model/src/sumeragi_finality/checked_wire/publication.rs"
PROJECTION = "crates/iroha_data_model/src/block/proposal.rs"
CUSTODY = f"{CORE}/availability/artifact/custody.rs"
IMPL = "impl BlockStore for KuraBlockStore"

RULES = {
    "kuraAppendDelegate": (STORE, IMPL, "fn append(&self, body:"),
    "kuraWrite": (WRITE, "KuraBlockStore", "pub(super) fn write("),
    "kuraIndexWitness": (STORE, "PreparedIndexWitness<'_>", "pub(crate) fn covers(&self, indexed:"),
    "kuraIndexStructure": (WRITE, "PreparedIndexWitness<'_>", "pub(crate) fn covers_structure(&self, indexed:"),
    "kuraIndexValidationScope": (COMPARED, "impl <'a> ComparedProposal<'a>", "pub fn validation_scope("),
    "kuraIndexValidation": (KURA, "Kura", "fn index_outputs_valid("),
    "kuraStagingGet": (STORE, "Staging", "pub fn get(&self, block_hash:"),
    "kuraStagePrepared": (STORE, "Staging", "pub(super) fn stage_prepared("),
    "kuraReplaceStaged": (STORE, "Staging", "fn replace("),
    "kuraSnapshotAppend": (STORE, "Staging", "fn get_for_append("),
    "kuraWireEligible": (STORE, None, "pub(crate) fn can_reuse_publication_wire("),
    "kuraWitnessedFrame": (WITNESSED, "WitnessedBlock", "pub(super) fn verify("),
    "kuraCertifyFrame": (WITNESSED, "WitnessedBlock", "pub(super) fn certify("),
    "kuraPreparedMeasurement": (WITNESSED, "PreparedWireIdentity", "pub(in crate::sumeragi) fn for_block("),
    "kuraRecordAppend": (STORE, "Staging", "fn record_append("),
    "kuraAppendedIdentity": (STORE, "Staging", "pub(super) fn appended_identity<'block>("),
    "kuraCertifiedSource": (READ, None, "pub(super) fn certified_source("),
    "kuraMatchesPayload": (WRITE, None, "pub(super) fn matches_payload<'a>("),
    "kuraOriginalProposal": (BLOCK, "SignedBlock", "pub fn matches_original_proposal_wire("),
    "kuraCompareProposal": (BLOCK, "SignedBlock", "fn matches_proposal_wire("),
    "kuraFinalityMerkle": (BLOCK_PAYLOAD, "SignedBlock", "pub fn validate_finality_merkle_commitments("),
    "kuraAttachedOutputMerkle": (BLOCK_PAYLOAD, "SignedBlock", "fn validate_attached_output_merkle("),
    "kuraWitnessedOutputSeal": (SEAL, "StateBlock<'_>", "fn validated_output_seal("),
    "kuraValidateExecutionOutputs": (BLOCK, "SignedBlock", "pub fn validate_execution_outputs("),
    "kuraOutputMerkleCache": (BLOCK_PAYLOAD, "SignedBlock", "pub fn validate_output_merkle_cache("),
    "kuraValidateOutputStructure": (OUTPUT_STRUCTURE, "SignedBlock", "pub fn validate_execution_result_structure("),
    "kuraValidateProposalCommitments": (OUTPUT_STRUCTURE, "SignedBlock", "pub fn validate_proposal_commitments("),
    "kuraValidateExecuted": (EXECUTION, None, "pub(super) fn validate("),
    "kuraValidateAppend": (EXECUTION, None, "pub(super) fn validate_for_append("),
    "kuraValidateIdentity": (EXECUTION, None, "fn validate_with("),
}

WIRING = {
    # Both durable retries and the fresh append lend the same witness to the
    # index. Public store and startup have no preparation to lend.
    "kuraStoreWithIndexWitness": (KURA, "Kura", "pub(crate) fn store_block_with_index_witness("),
    "kuraComparedShape": (REGISTRY, None, "pub(super) fn closed_transfer_body("),
    "kuraComparedRegistry": (REGISTRY, "Registry", "pub(super) fn current("),
    "kuraComparedRegistryCapture": (REGISTRY, "Registry", "pub(super) fn capture("),
    "kuraComparedRegistryMatches": (REGISTRY, "Registry", "fn same_installation("),
    "kuraCapacityWarning": (KURA, None, "fn capacity_warning("),
    "kuraCheckStorageBudget": (KURA, "Kura", "fn check_storage_budget("),
    "kuraBlockRequiredBytes": (KURA, "Kura", "fn block_required_bytes("),
    "kuraProposalComparison": (COMPARED, "impl <'a> ComparedProposal<'a>", "pub fn compare(block: &'a SignedBlock,"),
    "kuraPublicationProjection": ("crates/iroha_data_model/src/block/prepared_signatures/payload_comparison.rs", "SignedBlock", "pub(crate) fn matches_publication_proposal_wire("),
    "kuraComparedWire": (COMPARED, "impl <'a> ComparedProposal<'a>", "pub fn covers_stored_wire("),
    "kuraPublicationField": (COMPARED, "impl <'a> ComparedProposal<'a>", "pub(crate) fn payload_for("),
    "kuraCanonicalStoredWire": (BLOCK, "SignedBlock", "pub fn canonical_wire_with_proposal("),
    "kuraSetIndex": (KURA, "Kura", "fn set_transaction_entrypoint_index_entry("),
    "kuraStartupIndex": (KURA, "Kura", "fn insert_transaction_entrypoint_heights("),
    "kuraInsertHeight": ("crates/iroha_core/src/kura/canonical_cache_and_outbox.rs", "EntrypointHeights", "fn insert<K: Ord>("),
    "kuraRemoveHeight": ("crates/iroha_core/src/kura/canonical_cache_and_outbox.rs", "EntrypointHeights", "fn remove<K: Ord>("),
    "kuraBuildIndex": (KURA, "Kura", "fn index_transaction_entrypoints("),
    **{key: RULES[key] for key in (
        "kuraWitnessedOutputSeal",
        "kuraValidateExecutionOutputs",
        "kuraOutputMerkleCache",
        "kuraValidateOutputStructure",
    )},
    # WitnessedBlock::verify borrows the original ValidBlock. Block mutation
    # clears its measurement before handing out a mutable reference.
    "kuraValidWire": (VALID, "ValidBlock", "pub(crate) fn measured_execution_wire("),
    "kuraValidMutation": (VALID, "ValidBlock", "fn block_mut("),
    "kuraValidSign": (VALID, "ValidBlock", "pub fn try_sign("),
    "kuraValidReplace": (VALID, "ValidBlock", "pub fn replace_signatures("),
    "kuraValidConstruct": (VALID, "ValidBlock", "fn new_signatures_verified("),
    "kuraValidAttachment": (SEAL, "impl <'block> MeasuredOutputAttachment<'block>", "fn from_valid("),
    "kuraValidWitness": (SEAL, "StateBlock<'_>", "pub(crate) fn verify_valid_execution_witness("),
    "kuraValidOutput": (SEAL, "StateBlock<'_>", "pub(crate) fn verified_valid_execution_output<'block>("),
    "kuraVerifiedAttachment": (SEAL, "StateBlock<'_>", "fn verified_attachment<'block>("),
    "kuraVerifyMeasured": (SEAL, "StateBlock<'_>", "fn verify_measured_output_seal("),
    "kuraMeasureWitness": (SEAL, "StateBlock<'_>", "pub(crate) fn verify_captured_execution_witness("),
    "kuraCheckWitnessMeasurement": (SEAL, "StateBlock<'_>", "fn verify_publication_witness<'block>("),
    "kuraMeasureAttachment": (SEAL, "impl <'block> MeasuredOutputAttachment<'block>", "fn measure(block: &'block SignedBlock)"),
    # Seal-bound output verification (KuraAppend.SealBound): every Rust order that may skip
    # the complete validation (with the witness methods above), the seal's only mint and the
    # laws its theorems take.
    "kuraCheckWitnessWith": (SEAL, "StateBlock<'_>", "fn verify_publication_witness_with<'block>("),
    "kuraSealBoundMeasurement": (SEAL, "StateBlock<'_>", "fn seal_bound_measurement("),
    "kuraBoundSeal": (SEAL, "StateBlock<'_>", "fn bound_seal("),
    "kuraSealBoundOutput": (SEAL, "StateBlock<'_>", "pub(in crate::state) fn seal_bound_execution_output<'block>("),
    "kuraVerifiedOutput": (SEAL, "StateBlock<'_>", "pub(crate) fn verified_execution_output<'block>("),
    "kuraValidateSealWith": (SEAL, "StateBlock<'_>", "fn validated_output_seal_with("),
    "kuraAppendRevalidate": (SEAL, None, "fn appended_outputs_revalidate("),
    "kuraAuthorizeCaptured": (SEAL, "StateBlock<'_>", "pub(crate) fn authorize_captured_output_publication("),
    "kuraAuthorizeOutput": (SEAL, "StateBlock<'_>", "fn authorize_output_publication("),
    "kuraMeasureAfterAppend": (SEAL, "impl <'block> MeasuredOutputAttachment<'block>", "fn after_append("),
    "kuraSealBinding": (SEAL, "impl <'block> MeasuredOutputAttachment<'block>", "fn verify_binding("),
    "kuraProposalNew": (PROPOSAL_OWNER, "impl <'block> OutputProposal<'block>", "pub fn new(block: &'block mut SignedBlock)"),
    "kuraProposalChecked": (PROPOSAL_OWNER, "impl <'block> OutputProposal<'block>", "pub fn checked(&self)"),
    "kuraProposalDigestSchedule": (PROPOSAL_OWNER, "impl <'block> OutputProposal<'block>", "pub fn prepare_ordered_digest_during<T>("),
    "kuraComparedTransferDigest": (PROPOSAL_OWNER, "ComparedBlockPayload<'_>", "fn ordered_transfer_digest("),
    "kuraProposalDigest": (PROPOSAL_OWNER, "impl <'block> OutputProposal<'block>", "pub fn ordered_transaction_digest("),
    "kuraPreparedPayload": (PROPOSAL_OWNER, "impl <'wire> PreparedProposal<'wire>", "pub(super) fn compared_payload("),
    "kuraPayloadComparison": (BLOCK, "SignedBlock", "fn compared_proposal_payload<'a>("),
    "kuraPayloadTransfer": ("crates/iroha_data_model/src/block/prepared_signatures/payload_comparison.rs", None, "pub(in crate::block) fn closed_transfer("),
    "kuraDigestAtRoot": (PROPOSAL_OWNER, "OrderedDigest", "fn at_root("),
    "kuraDigestCurrent": (PROPOSAL_OWNER, "OrderedDigest", "fn current("),
    "kuraTransferDigest": ("crates/iroha_data_model/src/nexus/axt.rs", None, "pub(crate) fn try_axt_transfer_digest("),
    "kuraProposalInstall": (PROPOSAL_OWNER, "impl <'block> OutputProposal<'block>", "pub fn install("),
    "kuraProposalCommitRows": (BLOCK, "SignedBlock", "fn install_checked_outputs("),
    "kuraOutputTree": (PROPOSAL_OWNER, None, "pub(super) fn output_tree("),
    "kuraOutputRows": (OUTPUT_STAGING, None, "impl<'a> Rows<'a> {"),
    "kuraOutputEligibility": (OUTPUT_STAGING, None, "fn eligible()"),
    "kuraTranscriptRow": (OUTPUT_STAGING, None, "impl SerializePayload for MapEntry<'_> {"),
    "kuraOutputColumn": (OUTPUT_STAGING, None, "impl<const MAP: bool> SerializePayload for Column<'_, MAP> {"),
    "kuraOutputFields": (OUTPUT_STAGING, None, "struct Fields<'a, M: SerializePayload> {"),
    "kuraIndexedTree": ("crates/iroha_crypto/src/merkle.rs", "impl <T> MerkleTree<T>", "pub fn try_from_indexed_leaves("),
    "kuraMintSeal": (SEAL, "StateBlock<'_>", "fn attach_execution_outputs<'block, E>("),
    # The keyed membership step was extracted from the seal mint. Its earlier
    # call for AXT receipts and the repeated check must use the same funded source.
    "kuraReceiptSelection": ("crates/iroha_core/src/state/output_network.rs", "StateBlock<'_>", "pub(super) fn axt_source_receipts_selected("),
    "kuraStageKeyedMembership": (SEAL, "StateBlock<'_>", "fn stage_keyed_output_membership<E>("),
    "kuraPrepaidMembership": (MEMBERSHIP, "StateBlock<'_>", "pub(crate) fn stage_prepaid_ordinary_carrier_membership("),
    "kuraMembershipSource": (MEMBERSHIP, "PrepaidOrdinaryCarrierMembership", "fn matches("),
    "kuraFinalizeSources": ("crates/iroha_core/src/state/fastpq_source_inventory.rs", "StateBlock<'_>", "pub(super) fn finalize_owned_fastpq_source_inventory_with_pending("),
    "kuraRecountDuringInventory": (SEAL, None, "pub(super) fn recount_during_inventory<T, E>("),
    "kuraRetainedRowBytes": (SEAL, None, "pub(super) fn retained_row_bytes("),
    "kuraSealAfterAttach": (SEAL, "StateBlock<'_>", "pub(crate) fn execute_and_seal_ordinary_outputs_with_amx<E>("),
    "kuraFrozenCapacity": ("crates/iroha_core/src/state/output_capacity.rs", "StateBlock<'_>", "fn frozen_output_capacity("),
    "kuraCaptureCapacity": ("crates/iroha_core/src/state/output_capacity.rs", "StateBlock<'_>", "pub(super) fn capture_execution_output_capacity("),
    "kuraC10OutputsRequired": (LIFECYCLE_SUPPORT, None, "pub(crate) fn c10_outputs_required("),
    "kuraC10ForSelection": (LIFECYCLE_SUPPORT, None, "fn c10_for_selection("),
    "kuraCheckedMerklePayload": ("crates/iroha_crypto/src/merkle.rs", "impl <T> MerkleTree<T>", "pub fn checked_wire_payload("),
    "kuraMerkleView": ("crates/iroha_crypto/src/merkle.rs", "impl <T> MerkleTree<T>", "fn serialized_view("),
    "kuraProjection": (PROJECTION, "impl <'a> Proposal<'a>", "pub(super) fn new(block: &'a SignedBlock)"),
    "kuraProjectionLength": (PROJECTION, "impl <'a> Proposal<'a>", "pub(super) fn checked_payload_len("),
    "kuraProjectionPayload": (PROJECTION, "impl <'a> Payload<'a>", "fn new(source: &'a BlockPayload)"),
    "kuraProjectionMerge": (PROJECTION, "impl <'a> From<&'a SumeragiLaneMergeSection> for Merge<'a>", "fn from(section:"),
    "kuraAssemble": (f"{NODE}/node.rs", None, "fn assemble_prepared("),
    "kuraConstruct": (STORE, "KuraBlockStore", "pub fn new( kura: Arc<Kura>,"),
    "kuraHeight": (STORE, IMPL, "fn height(&self)"),
    "kuraCommittedBody": (STORE, "KuraBlockStore", "pub fn committed_body("),
    "kuraReadCommitted": (STORE, "KuraBlockStore", "fn read_committed<T>("),
    "kuraPollCommitted": (READ, "CommittedRead", "pub(super) fn poll(&mut self)"),
    "kuraBodyAdmitted": (CUSTODY, "impl <Source: Borrow<AvailabilitySource>> AvailableBody<Source>", "pub fn admitted_to("),
    "kuraSourceNew": (CUSTODY, "AvailabilitySource", "pub fn new( instance: Hash32,"),
    "kuraVerifyCommit": (f"{CORE}/crypto.rs", "impl <'a> Verifier<'a>", "pub fn verify_commit_qc("),
    "kuraVerifyQC": (f"{CORE}/crypto.rs", "impl <'a> Verifier<'a>", "pub fn verify_qc("),
    "kuraResultDigest": (RESULT, None, "pub fn result_of_preimage("),
    "kuraCheckBlock": (RESULT, "CertifiedResultV1", "pub fn check_block("),
}

ATTRIBUTES = {key: "#[must_use]" for key in ("kuraStagingGet", "kuraConstruct", "kuraResultDigest", "kuraComparedWire")}

ATTRIBUTES.update({
    "kuraPayloadComparison": '#[cfg(any(test, feature = "transparent_api"))]',
    "kuraProposalInstall": "#[allow(clippy::too_many_arguments)]",
    "kuraOutputFields": "#[derive(Encode)]",
    "kuraCheckedMerklePayload": "#[doc(hidden)]",
    "kuraProposalCommitRows": '#[cfg(any(test, feature = "transparent_api"))] #[allow(clippy::too_many_arguments)]',
})

BINDING_TOKENS = {
    "kuraStateModule": ("crates/iroha_core/src/lib.rs", "#[cfg_attr(test, deny(clippy::large_stack_arrays))] pub mod state;"),
    "kuraOutputCapacityModule": ("crates/iroha_core/src/state.rs", "mod output_capacity;"),
    "kuraCarrierSourceModule": ("crates/iroha_core/src/state.rs", "mod carrier_source_admission;"),
    "kuraProducerModule": ("crates/iroha_core/src/state/output_capacity.rs", '#[path = "output_producer.rs"] mod producer;'),
    "kuraSealModule": (PRODUCER, '#[path = "output_seal.rs"] mod seal;'),
    "kuraNetworkModule": (PRODUCER, '#[path = "output_network.rs"] mod network;'),
    "kuraRuntimeModule": ("crates/iroha_core/src/lib.rs", "#[cfg_attr(test, deny(clippy::large_stack_arrays))] pub mod runtime;"),
    "kuraLifecycleSupportModule": ("crates/iroha_core/src/runtime.rs", "pub(crate) mod lifecycle_support;"),
    "kuraProposalOwnerModule": (BLOCK, '#[cfg(any(test, feature = "transparent_api"))] mod output_proposal;'),
    "kuraOutputStagingModule": (BLOCK, '#[cfg(any(test, feature = "transparent_api"))] mod output_staging;'),
    "kuraComparisonModule": ("crates/iroha_data_model/src/sumeragi_finality/checked_wire.rs", "mod publication;"),
    "kuraWitnessedBlockModule": (f"{NODE}/executor.rs", "pub(super) mod witnessed_block;"),
    "kuraBlockModule": (LIB, "pub mod block;"),
    "kuraPayloadModule": (BLOCK, '#[doc = "Payload container types shared between block variants."] pub mod payload;'),
    "kuraOutputStructureModule": (BLOCK, "mod native_results;"),
    "kuraProjectionModule": (BLOCK, "mod proposal;"),
    "kuraBlockStoreModule": (f"{NODE}/mod.rs", "pub mod block_store;"),
    "kuraPublicationModule": (STORE, '#[path = "block_store/publication.rs"] mod publication;'),
    "kuraExecutionModule": (STORE, '#[path = "block_store/execution.rs"] mod execution;'),
    "kuraCommittedReadModule": (STORE, '#[path = "block_store/committed_read.rs"] mod committed_read;'),
}


def mask_test_lint(code: str) -> str:
    """Ignore only the data model's conditional test lint, preserving source offsets.

    The shared lexer has already blanked the reason string. Any additional
    attribute or condition must still pass the unconditional module check.
    """
    lint = "#![cfg_attr(test, expect(clippy::large_stack_arrays, reason = ))]"
    return re.sub(_token_pattern(lint), lambda m: " " * len(m[0]), code)
