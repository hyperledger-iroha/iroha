"""Production global block-store declarations for the Sumeragi driver correspondence gate."""

import re

from sumeragi_rust_source import _token_pattern

LIB = "crates/iroha_data_model/src/lib.rs"
NODE = "crates/iroha_core/src/sumeragi"
CORE = "crates/iroha_sumeragi/src"
STORE = f"{NODE}/block_store.rs"
READ = f"{NODE}/block_store/committed_read.rs"
WRITE = f"{NODE}/block_store/publication.rs"
EXECUTION = f"{NODE}/block_store/execution.rs"
WITNESSED = f"{NODE}/executor/witnessed_block.rs"
SEAL = "crates/iroha_core/src/state/output_seal.rs"
RESULT = "crates/iroha_data_model/src/sumeragi_finality/certified_result.rs"
BLOCK = "crates/iroha_data_model/src/block/mod.rs"
BLOCK_PAYLOAD = "crates/iroha_data_model/src/block/payload.rs"
OUTPUT_STRUCTURE = "crates/iroha_data_model/src/block/native_results.rs"
PROJECTION = "crates/iroha_data_model/src/block/proposal.rs"
CUSTODY = f"{CORE}/availability/artifact/custody.rs"
IMPL = "impl BlockStore for KuraBlockStore"

RULES = {
    "kuraAppendDelegate": (STORE, IMPL, "fn append(&self, body:"),
    "kuraWrite": (WRITE, "KuraBlockStore", "pub(super) fn write("),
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
    "kuraMatchesPayload": (WRITE, None, "pub(super) fn matches_payload("),
    "kuraOriginalProposal": (BLOCK, "SignedBlock", "pub fn matches_original_proposal_wire("),
    "kuraCompareProposal": (BLOCK, "SignedBlock", "fn matches_preflighted_proposal("),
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
    "kuraMeasureWitness": (SEAL, "StateBlock<'_>", "pub(crate) fn verify_sumeragi_execution_witness("),
    "kuraCheckWitnessMeasurement": (SEAL, "StateBlock<'_>", "fn verify_publication_witness<'block>("),
    "kuraMeasureAttachment": (SEAL, "impl <'block> MeasuredOutputAttachment<'block>", "fn measure(block: &'block SignedBlock)"),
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

ATTRIBUTES = {key: "#[must_use]" for key in ("kuraStagingGet", "kuraConstruct", "kuraResultDigest")}

BINDING_TOKENS = {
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
