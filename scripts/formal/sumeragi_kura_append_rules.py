"""Production global block-store declarations for the Sumeragi driver correspondence gate."""

import re

from sumeragi_rust_source import _token_pattern

LIB = "crates/iroha_data_model/src/lib.rs"
NODE = "crates/iroha_core/src/sumeragi"
CORE = "crates/iroha_sumeragi/src"
STORE = f"{NODE}/block_store.rs"
READ = f"{NODE}/block_store/committed_read.rs"
WRITE = f"{NODE}/block_store/publication.rs"
RESULT = "crates/iroha_data_model/src/sumeragi_finality/certified_result.rs"
BLOCK = "crates/iroha_data_model/src/block/mod.rs"
PROJECTION = "crates/iroha_data_model/src/block/proposal.rs"
CUSTODY = f"{CORE}/availability/artifact/custody.rs"
IMPL = "impl BlockStore for KuraBlockStore"

RULES = {
    "kuraAppendDelegate": (STORE, IMPL, "fn append(&self, body:"),
    "kuraWrite": (WRITE, "KuraBlockStore", "pub(super) fn write("),
    "kuraStagingGet": (STORE, "Staging", "pub fn get(&self, block_hash:"),
    "kuraCertifiedSource": (READ, None, "pub(super) fn certified_source("),
    "kuraMatchesPayload": (WRITE, None, "pub(super) fn matches_payload("),
    "kuraOriginalProposal": (BLOCK, "SignedBlock", "pub fn matches_original_proposal_wire("),
    "kuraCompareProposal": (BLOCK, "SignedBlock", "fn matches_preflighted_proposal("),
    "kuraFinalityMerkle": ("crates/iroha_data_model/src/block/payload.rs", "SignedBlock", "pub fn validate_finality_merkle_commitments("),
    "kuraAttachedOutputMerkle": ("crates/iroha_data_model/src/block/payload.rs", "SignedBlock", "fn validate_attached_output_merkle("),
    "kuraValidateExecuted": (f"{NODE}/block_store/execution.rs", None, "pub(super) fn validate("),
}

WIRING = {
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
    "kuraBlockModule": (LIB, "pub mod block;"),
    "kuraPayloadModule": (BLOCK, '#[doc = "Payload container types shared between block variants."] pub mod payload;'),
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
