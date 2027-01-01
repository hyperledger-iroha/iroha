#!/usr/bin/env python3
"""Check the reviewed Rust anchors of the Sumeragi Lean models.

Requires Python 3.11+ and this checkout. Paths resolve relative to this file.
Run with --check (the default). Run with --refresh after reviewing the affected
model, its hypotheses, and the changed Rust item. A matching digest records that
review for a particular source revision. Kernel checking is a separate Lake job.
"""

from __future__ import annotations

import argparse
import hashlib
import json
import sys
from pathlib import Path

from isi_catalog import CatalogError, rust_item
from sumeragi_driver_refinement import MODEL as DRIVER_MODEL
from sumeragi_driver_refinement import sources as driver_sources, wiring_anchors

ROOT = Path(__file__).resolve().parents[2]
MANIFEST = ROOT / "formal" / "lean" / "sumeragi_anchors.json"

# A worker may stop issuing rows. Only the ordered consumer can return a verdict.
ORDERED_ROWS = (
    "fn ordered_rows<", "trait RowOutcome {", "impl RowOutcome for Hash32 {",
    "impl RowOutcome for Result<(), AvailabilityError> {",
)

# The author, receiver and chain interpret the same payload hash. Cover both
# native overrides, the driver's forwarding implementation and the cold path.
PAYLOAD_PREIMAGE = ("pub const TAG_PAY:", "pub fn payload_hash(")
PAYLOAD_HASH = {
    "crypto": ("fn hash_payload(",),
    "bytes/shared": (
        "const DIGEST_SLOTS:", "enum Owner<const SLOTS: usize> {",
        "impl<D: SharedDomain> ByteSequence<SharedBytes<D>> {",
        "impl crate::availability::PayloadBytes {", "impl<D> Clone for SharedBytes<D> {",
        "impl<D: SharedDomain> ByteStorage for SharedBytes<D> {",
    ),
    "crates/iroha_core/src/sumeragi/crypto.rs": ("fn hash_payload(", "fn hash_chunks("),
    "crates/iroha_core/src/sumeragi/crypto/funded.rs": ("fn hash_payload(", "fn hash_chunks("),
    "crates/iroha_core/src/sumeragi/driver/mod.rs": ("fn hash_payload(", "fn hash_chunks("),
}

# Each group names a reviewed model and the code supplying its concrete inputs
# and rules. The same handler can discharge obligations for several models.
MODELS = {
    DRIVER_MODEL: wiring_anchors(),
    "Sumeragi.TimeoutExclusion": {
        "message": ("fn permits_fresh_with(", "fn required_high(", "fn justify_defect(", "fn header_defect("),
        "preimage": ("fn att_digest_preimage(", "fn att_digest("),
        "machine/timeout": ("fn useful_alternate(", "fn remember_alternate(", "fn on_tc(", "fn on_verified_tc("),
        "machine/proposal": ("fn check_justify(", "fn accept_proposal("),
        "machine/propose": ("fn retry_excluded_high(", "fn on_payload_authored(", "fn propose_block(", "fn send_proposal("),
        "machine/timers": ("fn broadcast_status(", "fn probe_tick("),
        "machine/sync": ("fn fetch_tick(",),
        "machine/round": ("fn enter_height(",),
        "machine/restart": ("fn record_round_certificates_verify(", "fn restore_round("),
        "machine/mod": ("fn persist(", "fn keeps_body("),
        "safety": ("fn check_consistency(", "fn proposal_signature_verifies("),
        "crates/iroha_core/src/sumeragi/driver/custody.rs": (
            "impl RecordLock {", "fn refuses(", "pub fn record_routed(", "pub fn durable(", "pub fn releasable(",
        ),
    },
    "Sumeragi.BodyRetention": {
        "crates/iroha_core/src/sumeragi/driver/custody.rs": (
            "impl RecordLock {", "impl SignedViews {", "pub fn releasable(",
            "pub fn new(custody: BodyCustody)", "pub(super) fn attach(", "pub fn store(", "pub fn retire_through(",
            "pub fn record_routed(", "pub fn superseded(", "pub fn durable(",
        ),
        "crates/iroha_core/src/sumeragi/driver/mod.rs": (
            "pub fn set_body_custody(", "fn release_bodies(",
        ),
        "machine/mod": ("pub fn keeps_body(", "pub fn restored_body_signing_ceiling("),
        "machine/restart": ("pub fn new(",),
        "machine/prepare_replay": ("pub(super) fn recover_prepare(", "fn stored_prepare("),
        "crates/iroha_core/src/sumeragi/records.rs": ("fn load(&self, instance:",),
    },
    "Sumeragi.PrepareReplay": {
        "crates/iroha_core/src/sumeragi/driver/mod.rs": (
            "pub fn complete(", "pub fn poll(", "fn acknowledge_dispatched_prepare(",
        ),
        "api": ("pub fn bound(n: usize,", "pub(crate) const fn prepare_replay_slots("),
        "machine/mod": ("fn finish_call(", "fn footprint("),
        "safety": ("pub struct SafetyRecord {", "pub fn prepare_signature_verifies(", "fn verifies_prepare("),
        "machine/prepare_replay": (
            "pub fn retain_first_prepare(", "pub fn dispatched_prepare(", "pub fn acknowledge_prepare(",
            "pub fn request_prepare_replay(", "pub(super) fn retire_prepare_replay(",
            "pub(super) fn receive_prepare_replay(", "pub(super) fn replay_prepare(",
        ),
        "machine/intake": ("pub(super) fn on_message(",),
        "machine/timers": ("fn rebroadcast(",),
    },
    "Sumeragi.KuraAppend": {
        "crates/iroha_core/src/block/valid/stateless_cache.rs": ("fn covering_suffix<", "fn refresh<"),
        # StoredTranscript.Spans and the typed encoders behind the two result projections.
        "crates/iroha_data_model/src/block/payload.rs": ("pub struct BlockResult {",),
        "crates/iroha_data_model/src/fastpq.rs": (
            "pub struct TransferTranscript {", "pub struct TransferDeltaTranscript {",
            "pub struct TransferSmtWitness {", "pub struct TransferTranscriptBundle {",
        ),
        "crates/iroha_data_model/src/isi/mod.rs": ("pub(crate) fn read_aos_field<",),
        "crates/iroha_data_model/src/account.rs": ("impl norito::SerializePayload for AccountId {",),
        "crates/iroha_data_model/src/account/commitment.rs": ("pub const ACCOUNT_ID_LEN:",),
        "crates/iroha_data_model/src/asset/id.rs": ("impl SerializePayload for AssetDefinitionId {",),
        "crates/iroha_crypto/src/hash.rs": ("pub const LENGTH:", "impl norito::core::SerializePayload for Hash {"),
        "crates/iroha_primitives/src/bigint.rs": ("pub fn twos_byte_len(",),
        "crates/iroha_primitives/src/numeric.rs": ("impl SerializePayload for Quantity {",),
        "crates/iroha_core/src/block.rs": (
            "pub struct ValidBlock {", "impl Clone for ValidBlock {",
            "fn validate_with_profile<'state>(", "fn execute_and_record_canonical_outputs_in_context(",
            "impl AsRef<SignedBlock> for ValidBlock {", "impl From<ValidBlock> for SignedBlock {",
            "pub(crate) fn with_commit_certificate(", "pub fn commit_unchecked(",
            "pub(super) fn from_execution(block: ValidBlock,",
        ),
        "crates/iroha_data_model/src/block/mod.rs": (
            "pub fn set_commit_certificate(", "pub fn executed_block_wire_identity(",
        ),
        "crates/iroha_data_model/src/block/shared.rs": (
            "pub fn initialize(self, block: SignedBlock)", "pub fn ptr_eq(left: &Self, right: &Self)",
        ),
    },
    "Sumeragi.AvailabilityCompletionQueue": {
        "availability/artifact/custody": ("pub struct AvailabilitySource {", "impl AvailabilitySource {"),
        "machine/sync": ("fn wanted_body_hash(", "fn on_body("),
        "types": ("fn contains(&self, height:",),
        "crates/iroha_core/src/sumeragi/driver/mod.rs": ("fn effect(", "fn complete(", "fn next_input("),
        "crates/iroha_core/src/sumeragi/driver/serve.rs": ("fn next(", "fn done("),
        "crates/iroha_core/src/sumeragi/driver/payload_worker.rs": ("fn accept(", "fn receive("),
    },
    "Sumeragi.AvailabilitySafety": {
        "crypto": ("pub trait AvailabilityWorkers: Crypto + Sync {", "fn availability_workers("),
        "crates/iroha_core/src/sumeragi/crypto.rs": (
            "fn with_availability_pool(", "fn can_fan_out(", "fn visit_rows(",
            "fn visit_rows_beside(",
            "impl AvailabilityWorkers for BlsCrypto {",
            "fn availability_workers(", "fn verify_individual(", "fn verify(&self, pk:",
        ),
        "crates/iroha_core/src/sumeragi/crypto/funded.rs": (
            "fn set_availability_pool(", "impl AvailabilityWorkers for FundedBlsCommittee {",
            "fn availability_workers(", "fn lookup(&self, key:", "fn verify(&self, pk:",
        ),
        "types": ("pub fn signature_len(",),
        "availability": ("fn validate(", "fn shape(", "fn codec_shape("),
        "availability/artifact": (
            "fn content_end(", "fn unsigned_content(", "fn content_digest(", "fn row_digest(",
            *ORDERED_ROWS, "fn statement(", "fn verify_table<", "fn verify_availability<",
            "fn verify_availability_with_payload<", "fn verify_manifest<",
            "fn verify_manifest_with_payload<", "impl HashedPayload<'_> {",
            "impl VerifiedAvailability<'_> {", "impl VerifiedManifest<'_> {",
        ),
        "availability/artifact/acquisition": ("fn prepare(", "fn push(", "fn reconstruct(", "fn complete("),
        "availability/artifact/custody": ("fn check_header(", "fn reconstruct(", "fn finish("),
        "crates/iroha_primitives/src/erasure/rs16/compact.rs": (
            "fn new(payload:", "fn chunk_range(", "fn row_bytes(", "fn reconstruct_with_backend(",
        ),
        "crates/iroha_primitives/src/erasure/rs16/compact/funded.rs": ("fn reconstruct_funded(",),
    },
    "Sumeragi.AvailabilityFrontier": {
        "availability/artifact/acquisition": (
            "pub fn new(source:", "fn prepare(", "fn push(", "fn reconstruct(",
        ),
    },
    "Sumeragi.AvailabilityRustRules": {
        "availability/artifact/acquisition": (
            "pub fn new(source:", "fn prepare(", "fn verified(", "fn push(", "fn complete(", "fn reconstruct(",
        ),
    },
    "Sumeragi.AvailabilityNativeFrontier": {
        "availability/artifact": ("impl VerifiedAvailability<'_> {", "impl VerifiedManifest<'_> {"),
        "availability/artifact/acquisition": ("fn prepare(", "fn push(", "fn reconstruct("),
        "crates/iroha_primitives/src/erasure/rs16/compact.rs": (
            "fn new(payload:", "fn chunk_count(", "fn chunk_range(", "fn stripe_count(",
        ),
    },
    "Sumeragi.AvailabilityFrontierWork": {
        "availability": ("fn validate(", "fn shape(", "fn codec_shape("),
        "availability/artifact/acquisition": ("fn prepare(", "fn push("),
        "crates/iroha_primitives/src/erasure/rs16/compact.rs": ("fn new(payload:",),
    },
    "Sumeragi.AvailabilityNativeScan": {
        "availability/artifact/acquisition": ("fn prepare(", "fn push("),
    },
    "Sumeragi.AvailabilityNativeBroadcast": {
        "availability/artifact/acquisition": ("fn push(", "fn reconstruct(", "fn complete("),
        "availability/artifact/custody": ("fn reconstruct(", "fn finish("),
        "crates/iroha_core/src/sumeragi/driver/payload_worker.rs": ("fn receive(",),
    },
    "Sumeragi.AvailabilitySystematicWeights": {
        "crates/iroha_primitives/src/erasure/rs16.rs": (
            "fn systematic_weights(", "fn interpolation_row(", "fn gf_pow(", "fn gf_inv(",
        ),
    },
    "Sumeragi.AvailabilitySelectedWeights": {
        "crates/iroha_primitives/src/erasure/rs16/compact.rs": ("fn selected_weights(",),
        "crates/iroha_primitives/src/erasure/rs16/compact/line.rs": ("fn select_basis(",),
        "crates/iroha_primitives/src/erasure/rs16.rs": ("fn systematic_weights(", "fn interpolation_row("),
    },
    "Sumeragi.AvailabilityWeightBasis": {
        "crates/iroha_primitives/src/erasure/rs16/compact.rs": ("fn selected_weights(", "fn reconstruct_with_backend("),
        "crates/iroha_primitives/src/erasure/rs16/compact/line.rs": ("fn select_basis(",),
        "crates/iroha_primitives/src/erasure/rs16.rs": ("fn systematic_weights(", "fn interpolation_row("),
    },
    "Sumeragi.AvailabilityWeightRules": {
        "crates/iroha_primitives/src/erasure/rs16/compact.rs": ("fn selected_weights(",),
        "crates/iroha_primitives/src/erasure/rs16/compact/line.rs": ("fn select_basis(",),
        "crates/iroha_primitives/src/erasure/rs16.rs": ("fn systematic_weights(",),
    },
    "Sumeragi.AvailabilitySeedBuffer": {
        "crates/iroha_primitives/src/erasure/rs16.rs": ("fn systematic_weights(", "fn gf_inv("),
    },
    "Sumeragi.AvailabilityWeightCompaction": {
        "crates/iroha_primitives/src/erasure/rs16/compact.rs": ("fn selected_weights(",),
    },
    "Sumeragi.AvailabilityWeightWorkspace": {
        "crates/iroha_primitives/src/erasure/rs16/compact.rs": ("fn selected_weights(", "fn reconstruct_with_backend("),
        "crates/iroha_primitives/src/erasure/rs16/compact/line.rs": ("fn select_basis(",),
        "crates/iroha_primitives/src/erasure/rs16.rs": ("fn systematic_weights(", "fn interpolation_row("),
    },
    "Sumeragi.AvailabilityTrace": {
        "availability/artifact/acquisition": (
            "pub fn new(source:", "fn received_rows(", "fn prepare(", "fn push(",
            "fn reconstruct(", "fn complete(",
        ),
        "availability/artifact": ("fn signed_frame(", "impl Fixture {"),
        "availability/artifact/acquisition/lean_trace": (
            "fn finish_line(", "fn chunk(", "fn push(", "fn poll(", "fn signed_rows_conform_to_lean(",
        ),
    },
    "Sumeragi.AvailabilityPairRecovery": {
        "crates/iroha_primitives/src/erasure/rs16/compact.rs": (
            "fn encode_parity_rows(", "fn selected_weights(", "fn reconstruct_with_backend(",
        ),
        "crates/iroha_primitives/src/erasure/rs16/compact/line.rs": ("fn select_basis(",),
        "crates/iroha_primitives/src/erasure/rs16.rs": ("fn interpolation_row(", "fn gf_pow("),
        "crates/iroha_primitives/src/erasure/rs16/kernel.rs": ("const fn xtime(", "fn combine<'a>("),
    },
    "Sumeragi.AvailabilityPairLiveness": {
        "availability/artifact/acquisition": ("fn push(", "fn reconstruct(", "fn complete("),
        "crates/iroha_primitives/src/erasure/rs16/compact/line.rs": ("fn select_basis(",),
        "crates/iroha_primitives/src/erasure/rs16/compact.rs": ("fn reconstruct_with_backend(",),
        "crates/iroha_core/src/sumeragi/driver/payload_worker.rs": ("fn receive(",),
    },
    "Sumeragi.AvailabilityPairTrace": {
        "availability/artifact": ("impl Fixture {", "fn signed_frame("),
        "availability/artifact/acquisition": ("fn prepare(", "fn push(", "fn complete(", "fn reconstruct("),
        "availability/artifact/acquisition/lean_trace": (
            "fn chunk(", "fn push(", "fn poll(", "fn all_signed_row_pairs_conform_to_lean(",
        ),
    },
    "Sumeragi.AvailabilityCompactPair": {
        "crates/iroha_primitives/src/erasure/rs16/compact.rs": (
            "fn new(payload:", "fn encode_with_backend(", "fn encode_parity_rows(",
            "fn selected_weights(", "fn reconstruct_with_backend(",
        ),
        "crates/iroha_primitives/src/erasure/rs16.rs": (
            "fn gf_pow(", "fn systematic_weights(", "fn interpolation_row(", "fn prepare(",
        ),
        "crates/iroha_primitives/src/erasure/rs16/kernel.rs": (
            "const fn xtime(", "fn combine<'a>(", "fn scalar(",
        ),
    },
    "Sumeragi.AvailabilityInterpolation": {
        "crates/iroha_primitives/src/erasure/rs16.rs": (
            "const FIELD_POLY:", "const FIELD_ORDER:", "const FIELD_MASK:", "const ORDER_MINUS_ONE:",
            "fn tables(", "fn gf_mul(", "fn gf_inv(", "fn gf_pow(",
            "fn systematic_weights(", "fn interpolation_row(", "fn prepare(",
        ),
        "crates/iroha_primitives/src/erasure/rs16/compact/line.rs": ("fn select_basis(",),
        "crates/iroha_primitives/src/erasure/rs16/compact.rs": (
            "fn selected_weights(", "fn encode_parity_rows(", "fn reconstruct_with_backend(",
        ),
        "crates/iroha_primitives/src/erasure/rs16/kernel.rs": ("fn combine<'a>(",),
    },
    "Sumeragi.AvailabilityKernelRules": {
        "crates/iroha_primitives/src/erasure/rs16/kernel.rs": (
            "const fn xtime(", "fn products<const N:", "impl NibbleTables {", "impl ByteTables {",
        ),
    },
    "Sumeragi.AvailabilityFieldRules": {
        "crates/iroha_primitives/src/erasure/rs16.rs": (
            "const FIELD_ORDER:", "const FIELD_MASK:", "const FIELD_POLY:", "const ORDER_MINUS_ONE:",
            "struct FieldTables", "fn tables(", "fn gf_mul(", "fn gf_inv(", "fn gf_pow(",
            "fn interpolation_row(",
        ),
    },
    "Sumeragi.AvailabilityFieldPowers": {
        "crates/iroha_primitives/src/erasure/rs16/kernel.rs": ("const fn xtime(", "fn basis("),
        "crates/iroha_primitives/src/erasure/rs16/reference.rs": ("fn mul(a:",),
    },
    "Sumeragi.AvailabilityFieldCycle": {
        "crates/iroha_primitives/src/erasure/rs16.rs": (
            "const FIELD_POLY:", "const ORDER_MINUS_ONE:", "fn tables(", "fn gf_pow(",
        ),
    },
    "Sumeragi.AvailabilityFieldTableBuild": {
        "crates/iroha_primitives/src/erasure/rs16.rs": ("struct FieldTables", "fn tables("),
    },
    "Sumeragi.AvailabilityFieldArithmetic": {
        "crates/iroha_primitives/src/erasure/rs16.rs": (
            "fn tables(", "fn gf_mul(", "fn gf_inv(", "fn gf_pow(",
        ),
    },
    "Sumeragi.AvailabilityNativeField": {
        "crates/iroha_primitives/src/erasure/rs16.rs": ("fn gf_mul(", "fn gf_inv(", "fn gf_pow("),
        "crates/iroha_primitives/src/erasure/rs16/kernel.rs": ("const fn xtime(",),
    },
    "Sumeragi.AvailabilityFieldCoefficients": {
        "crates/iroha_primitives/src/erasure/rs16.rs": ("fn interpolation_row(", "fn prepare("),
    },
    "Sumeragi.AvailabilityFieldWeights": {
        "crates/iroha_primitives/src/erasure/rs16.rs": ("fn systematic_weights(", "fn interpolation_row("),
        "crates/iroha_primitives/src/erasure/rs16/compact.rs": ("fn selected_weights(",),
        "crates/iroha_primitives/src/erasure/rs16/compact/line.rs": ("fn select_basis(",),
    },
    "Sumeragi.AvailabilityWorkRules": {
        "crates/iroha_primitives/src/erasure/rs16/compact.rs": (
            "fn new(payload:", "fn new(shape:", "fn encode_with_backend(", "fn reconstruct_with_backend(",
        ),
        "crates/iroha_primitives/src/erasure/rs16/compact/line.rs": ("fn select_basis(",),
        "crates/iroha_primitives/src/erasure/rs16.rs": ("fn prepare(",),
    },
    "Sumeragi.AvailabilityWorkPartition": {
        "crates/iroha_primitives/src/erasure/rs16/compact.rs": (
            "fn new(payload:", "fn new(shape:", "fn encode_with_backend(", "fn reconstruct_with_backend(",
        ),
        "crates/iroha_primitives/src/erasure/rs16/compact/line.rs": ("fn select_basis(",),
        "crates/iroha_primitives/src/erasure/rs16.rs": ("fn prepare(",),
    },
    "Sumeragi.AvailabilityRowSlices": {
        "crates/iroha_primitives/src/erasure/rs16/compact.rs": (
            "fn new(payload:", "fn chunk_range(", "fn row_bytes(", "fn stripe_range(", "fn reconstruct_with_backend(",
        ),
    },
    "Sumeragi.AvailabilityNeonRules": {
        "crates/iroha_primitives/src/erasure/rs16/kernel.rs": ("mod neon {", "fn combine<'a>(", "fn tail("),
    },
    "Sumeragi.AvailabilityNeon": {
        "crates/iroha_primitives/src/erasure/rs16/kernel.rs": ("mod neon {", "fn combine<'a>(", "fn tail("),
    },
    "Sumeragi.AvailabilityAvx2Rules": {
        "crates/iroha_primitives/src/erasure/rs16/kernel.rs": ("mod avx2 {", "fn combine<'a>(", "fn tail("),
    },
    "Sumeragi.AvailabilityAvx2": {
        "crates/iroha_primitives/src/erasure/rs16/kernel.rs": ("mod avx2 {", "fn combine<'a>(", "fn tail("),
    },
    "Sumeragi.AvailabilityEncoderRules": {
        "crates/iroha_primitives/src/erasure/rs16/compact.rs": (
            "fn new(payload:", "fn row_bytes(", "fn stripe_range(", "fn encode_with_backend(", "fn encode_parity_rows(",
        ),
    },
    "Sumeragi.AvailabilityEncoder": {
        "crates/iroha_primitives/src/erasure/rs16/compact.rs": (
            "fn new(payload:", "fn next_interleaved_chunk(", "fn encode_into(", "fn encode_with_backend(",
            "fn encode_parity_rows(",
        ),
        "crates/iroha_primitives/src/erasure/rs16/compact/funded.rs": ("fn encode_funded(",),
        "crates/iroha_primitives/src/erasure/rs16.rs": ("fn prepare(", "fn interpolation_row("),
        "crates/iroha_core/src/sumeragi/driver/payload_jobs.rs": ("fn next_row_index(", "fn chunk("),
    },
    "Sumeragi.AvailabilityBackend": {
        "crates/iroha_primitives/src/erasure/rs16.rs": ("fn choose_backend(",),
        "crates/iroha_primitives/src/erasure/rs16/compact.rs": ("fn reconstruct_with_backend(",),
        "crates/iroha_primitives/src/erasure/rs16/kernel.rs": ("fn apply(", "mod neon {", "mod avx2 {"),
    },
    "Sumeragi.AvailabilitySimdLane": {
        "crates/iroha_primitives/src/erasure/rs16/kernel.rs": (
            "impl NibbleTables {", "fn combine<'a>(", "fn tail(", "mod neon {", "mod avx2 {",
        ),
    },
    "Sumeragi.AvailabilityScalarRules": {
        "availability": ("const MAX_DA_DATA_SHARDS:",),
        "crates/iroha_primitives/src/erasure/rs16/kernel.rs": (
            "const GROUP:", "const SMALL_ROW_BYTES:", "fn combine<'a>(", "fn apply(", "fn scalar(", "fn tail(",
        ),
    },
    "Sumeragi.AvailabilityScalarDecoder": {
        "crates/iroha_primitives/src/erasure/rs16/compact.rs": (
            "fn reconstruct_with_backend(", "fn selected_weights(",
        ),
        "crates/iroha_primitives/src/erasure/rs16/compact/line.rs": ("fn select_basis(",),
        "crates/iroha_primitives/src/erasure/rs16.rs": ("fn interpolation_row(", "fn prepare("),
        "crates/iroha_primitives/src/erasure/rs16/kernel.rs": ("fn combine<'a>(", "fn scalar("),
    },
    "Sumeragi.AvailabilityScalarWrites": {
        "availability": ("const MAX_DA_DATA_SHARDS:",),
        "crates/iroha_primitives/src/erasure/rs16/kernel.rs": (
            "const GROUP:", "const SMALL_ROW_BYTES:", "fn combine<'a>(", "fn apply(", "fn scalar(", "fn tail(",
        ),
    },
    "Sumeragi.AvailabilityReturnRules": {
        "crates/iroha_primitives/src/erasure/rs16/compact.rs": (
            "fn chunk_range(", "fn row_bytes(", "fn stripe_range(", "fn reconstruct_with_backend(",
        ),
    },
    "Sumeragi.AvailabilityReturn": {
        **PAYLOAD_HASH,
        "preimage": PAYLOAD_PREIMAGE,
        "crates/iroha_primitives/src/erasure/rs16/compact.rs": (
            "fn chunk_range(", "fn row_bytes(", "fn stripe_range(", "fn reconstruct_with_backend(",
        ),
        "crates/iroha_sumeragi/src/availability/artifact/custody.rs": ("fn reconstruct(",),
        "crates/iroha_sumeragi/src/availability/artifact.rs": (
            *ORDERED_ROWS, "fn check_codeword(", "fn check_payload(", "impl HashedPayload<'_> {",
        ),
    },
    "Sumeragi.AvailabilityFieldDecoder": {
        "crates/iroha_primitives/src/erasure/rs16.rs": ("fn interpolation_row(",),
        "crates/iroha_primitives/src/erasure/rs16/compact.rs": (
            "fn selected_weights(", "fn encode_parity_rows(", "fn reconstruct_with_backend(",
        ),
        "crates/iroha_primitives/src/erasure/rs16/kernel.rs": ("fn combine<'a>(",),
    },
    "Sumeragi.AvailabilityWordProduct": {
        "crates/iroha_primitives/src/erasure/rs16/kernel.rs": ("const fn xtime(", "fn basis("),
        "crates/iroha_primitives/src/erasure/rs16/reference.rs": ("const POLY:", "fn mul(a:"),
    },
    "Sumeragi.AvailabilityKernelProducts": {
        "crates/iroha_primitives/src/erasure/rs16/kernel.rs": ("fn basis(", "fn products<const N:"),
    },
    "Sumeragi.AvailabilityKernelDecoder": {
        "crates/iroha_primitives/src/erasure/rs16/compact.rs": (
            "fn reconstruct_with_backend(", "fn encode_parity_rows(",
        ),
        "crates/iroha_primitives/src/erasure/rs16/compact/line.rs": ("fn select_basis(",),
        "crates/iroha_primitives/src/erasure/rs16/kernel.rs": ("fn combine<'a>(",),
    },
    "Sumeragi.AvailabilityKernelLookup": {
        "crates/iroha_primitives/src/erasure/rs16/kernel.rs": (
            "impl NibbleTables {", "impl ByteTables {",
        ),
    },
    "Sumeragi.AvailabilityKernelRow": {
        "crates/iroha_primitives/src/erasure/rs16/kernel.rs": (
            "const GROUP:", "fn combine<'a>(", "fn apply(", "fn scalar(", "fn tail(",
        ),
        "crates/iroha_primitives/src/erasure/rs16/compact.rs": (
            "fn encode_parity_rows(", "fn reconstruct_with_backend(",
        ),
    },
    "Sumeragi.AvailabilityCodec": {
        "availability": ("const MAX_DA_DATA_SHARDS:", "const MAX_DA_PARITY_SHARDS:"),
        "crates/iroha_primitives/src/erasure/rs16/compact/line.rs": ("fn select_basis(",),
        "crates/iroha_primitives/src/erasure/rs16/compact.rs": (
            "fn reconstruct_with_backend(", "fn encode_with_backend(", "fn selected_weights(",
            "fn encode_parity_rows(",
        ),
        "crates/iroha_primitives/src/erasure/rs16.rs": ("fn tables(", "fn gf_pow(", "fn interpolation_row("),
        "crates/iroha_primitives/src/erasure/rs16/kernel.rs": (
            "const fn xtime(", "fn combine<'a>(", "fn apply(", "fn scalar(", "mod neon {", "mod avx2 {",
        ),
    },
    "Sumeragi.AvailabilityCustody": {
        **PAYLOAD_HASH,
        "preimage": PAYLOAD_PREIMAGE,
        "machine/propose": ("fn request_authoring(", "fn on_payload_authored("),
        "topology": ("fn skipped_leader_keys(", "fn skipped_leaders("),
        "availability/artifact/author": ("fn prepare(", "fn complete("),
        "availability/artifact/custody": ("fn check_header(", "fn prepare(", "fn complete("),
        "availability/artifact": (
            *ORDERED_ROWS, "fn verify_manifest<", "fn verify_manifest_with_payload<",
            "fn check_payload(", "impl HashedPayload<'_> {", "fn check_codeword(",
        ),
        "crates/iroha_primitives/src/erasure/rs16/compact/funded.rs": ("fn encode_funded(",),
        "crates/iroha_core/src/sumeragi/availability_schedule.rs": ("fn resolve_source(",),
    },
    "Sumeragi.AvailabilityLiveness": {
        **PAYLOAD_HASH,
        "preimage": PAYLOAD_PREIMAGE,
        "availability/artifact": ORDERED_ROWS,
        "availability/artifact/acquisition": (
            "fn is_local_refusal(", "fn push(", "fn complete(", "fn reconstruct(",
        ),
        "availability/artifact/custody": ("fn reconstruct(", "fn finish("),
        "availability/artifact/author": ("fn prepare(",),
        "crates/iroha_core/src/sumeragi/driver/payload_jobs.rs": ("impl NetworkAcquisition {",),
        "crates/iroha_core/src/sumeragi/driver/payload_worker.rs": ("fn receive(",),
    },
    "Sumeragi.AvailabilityBroadcast": {
        "crates/iroha_primitives/src/erasure/rs16/compact.rs": ("fn new(payload:", "fn next_interleaved_chunk("),
        "crypto": ("fn verify_qc(",),
        "machine/proposal": ("fn put_body(", "fn try_prepare("),
        "machine/votes": ("fn record_vote(", "fn try_commit("),
        "machine/propose": ("fn on_payload_authored(",),
        "machine/sync": ("fn wanted_body_hash(", "fn on_body("),
        "crates/iroha_core/src/sumeragi/driver/mod.rs": ("fn route(",),
        "crates/iroha_core/src/sumeragi/driver/barrier.rs": ("fn gated(", "fn admit(", "fn release("),
        "crates/iroha_core/src/sumeragi/driver/persist.rs": ("fn done(",),
        "crates/iroha_core/src/sumeragi/driver/payload_jobs.rs": ("fn next_row_index(", "fn chunk("),
        "crates/iroha_core/src/sumeragi/driver/payload_worker.rs": ("fn send(",),
    },
    # DetachedSignatures proves slot-wise checking and exact lengths after
    # authenticated selection. The backend relation is a hypothesis. Keep
    # suite constants and every caller binding the statement under review.
    "Sumeragi.DetachedSignatures": {
        "types/signatures": (
            "pub const ML_DSA_SIGNATURE_LEN:", "pub const MAX_ML_DSA_SIGNATURES:",
            "pub const MAX_SIGNATURE_BUNDLE_BYTES:", "fn pq_length(",
        ),
        "crates/iroha_crypto/src/lib.rs": (
            "pub const ML_DSA_65_PUBLIC_KEY_BYTES:", "pub const ML_DSA_65_SIGNATURE_BYTES:",
        ),
        "types": ("pub fn is_mldsa(", "pub fn new(mut keys: Vec<PublicKey>)"),
        "crypto": ("fn verify_qc(", "fn verify_tc_inner(", "fn form_qc(", "fn form_tc("),
        "crypto/mldsa": ("pub fn verify(", "pub fn aggregate(", "pub fn verify_aggregate(", "pub fn verify_aggregate_multi("),
        "crates/iroha_crypto/src/consensus_signatures.rs": (
            "const VOTE:", "const POP:", "pub fn consensus_pop_verify(",
            "pub fn consensus_verify_mldsa(", "pub fn consensus_sign_mldsa(", "pub fn of_preimage(",
        ),
    },
    "Sumeragi.Committee": {
        "types": ("fn fault_threshold(", "fn quorum(", "fn keys_of(", "fn is_well_formed(&self, n:"),
        "crypto": ("fn verify_qc(", "fn verify_tc_inner(", "fn form_qc(", "fn form_tc("),
    },
    "Sumeragi.Signer": {
        "machine/mod": ("fn signer(", "fn persist("),
        "machine/proposal": ("fn try_prepare(",),
        "machine/votes": ("fn record_vote(", "fn on_qc(", "fn try_commit("),
        "machine/timeout": ("fn sign_timeout(", "fn advance_to("),
        "machine/restart": ("fn restore_round(",),
        "safety": ("fn timeout_view(", "fn resume_view(", "fn classify(", "fn anchored("),
    },
    "Sumeragi.Recovery": {
        "machine/intake": ("fn on_echo(", "fn check_anchoring(", "fn answer_probe("),
        "machine/restart": ("fn restore(", "fn restore_round("),
        "machine/round": ("fn enter_height(", "fn commit_height("),
        "safety": (
            "fn classify(", "fn abstain_below(", "fn check_recommit<", "fn anchor_threshold(",
            "fn anchored(", "fn select_signer(",
        ),
        "preimage": ("fn echo_preimage(",),
    },
    "Sumeragi.Safety": {
        "message": ("fn max_hq(", "fn justify_defect(", "fn header_defect("),
        "crypto": ("fn verify_qc(", "fn verify_tc_inner("),
        "machine/mod": ("fn verify_qc_cached(", "fn verify_tc_cached("),
        "machine/proposal": (
            "const NO_TC_RULE:", "fn on_proposal(", "fn check_justify(", "fn check_header(",
            "fn accept_proposal(", "fn certified_results(", "fn try_prepare(",
        ),
        "machine/propose": ("fn try_repropose(", "fn send_proposal("),
        "machine/votes": ("fn on_qc(", "fn try_commit("),
        "machine/timeout": ("fn sign_timeout(",),
        "preimage": ("fn vote_preimage(", "fn tmo_preimage("),
    },
    "Sumeragi.Chain": {
        **PAYLOAD_HASH,
        "message": ("fn parent_defect(", "fn header_defect("),
        "machine/proposal": (
            "fn check_parent(", "fn check_header(", "fn on_proposal(", "fn on_executed(",
            "fn try_prepare(",
        ),
        "machine/sync": ("fn wanted_body_hash(", "fn on_body("),
        "machine/votes": ("fn record_vote(",),
        "availability/artifact": (
            *ORDERED_ROWS, "fn verify_manifest<", "fn verify_availability<", "fn verify_table<",
            "fn check_payload(", "impl HashedPayload<'_> {",
        ),
        "availability/artifact/custody": ("fn reconstruct(", "fn check_header("),
        "availability/artifact/author": ("fn prepare(",),
        "machine/round": ("fn commit_height(", "fn install_commit(", "fn applied_config_updates("),
        "preimage": ("fn block_hash_preimage(", *PAYLOAD_PREIMAGE),
    },
    "Sumeragi.ChainGrowth": {
        "machine/round": (
            "fn commit_height(", "fn install_commit(", "fn enter_height(", "fn on_block_applied(",
            "fn applied_config_updates(",
        ),
    },
    "Sumeragi.LaneSafety": {
        "crates/iroha_core/src/tx.rs": ("fn regate(",),
        "crates/iroha_core/src/sumeragi/lanes/merge.rs": (
            "fn merge_window_closed(",
            "fn load(", "fn expand_from_view<", "fn own_input_covered(",
            "impl<'policy> Admissibility<'policy> {", "impl MergeWorkIdentity {",
            "impl MergeIdentityIndex {", "impl Expansion<'_> {", "impl MergeBudget {",
            "fn apply(", "fn checks_before_identity(",
        ),
        "crates/iroha_core/src/sumeragi/lanes/step.rs": ("fn apply_merges(",),
        "crates/iroha_data_model/src/sumeragi_lanes.rs": ("fn is_stale(",),
    },
    "Sumeragi.LaneLiveness": {
        "crates/iroha_core/src/sumeragi/lanes/merge.rs": (
            "fn merge_window_closed(", "fn in_merge_rotation(",
            "fn propose<", "fn block_capacity(", "impl MergeBudget {", "fn load(",
        ),
        "crates/iroha_core/src/sumeragi/lanes/global.rs": (
            "fn merge_rotation_width(", "fn proposal_ceiling(", "fn proposal_tip(",
        ),
        "crates/iroha_core/src/sumeragi/lanes/runner.rs": ("fn reconcile(self: &Arc<Self>)",),
        "crates/iroha_core/src/sumeragi/lanes/executor.rs": ("fn build(",),
        "crates/iroha_core/src/sumeragi/lanes/routing.rs": ("fn global_candidate(",),
        "crates/iroha_core/src/sumeragi/lanes/proposal_reads.rs": ("fn reserve_direct_inputs(",),
        "crates/iroha_core/src/sumeragi/lanes/step.rs": ("fn apply_merges(",),
        "crates/iroha_data_model/src/sumeragi_lanes.rs": (
            "fn validate(&self) -> Result<(), SumeragiLanePolicyError>", "fn is_stale(",
        ),
    },
    "Sumeragi.Rotation": {
        "topology": ("fn from_parts(", "fn leader(&self, view:", "fn modulo("),
    },
    "Sumeragi.Demotion": {
        "topology": ("pub fn skip_is_evidence(", "pub(crate) fn demoted_set_by<T>(", "pub fn demotion_window("),
    },
    "Sumeragi.Synchronization": {
        "machine/votes": ("fn on_qc(",),
        "machine/timeout": (
            "fn timeout_insert(", "fn on_timeout(", "fn sign_timeout(", "fn on_verified_tc(",
            "fn advance_to(",
        ),
        "machine/restart": ("fn restore_round(",),
        "safety": ("fn resume_view(",),
        "machine/timers": ("fn unsettled(", "fn status_deadline(", "fn broadcast_status("),
        "machine/intake": ("fn on_status(", "fn status_message("),
    },
    "Sumeragi.Liveness": {
        "pacemaker": (
            "fn view_timeout(t_base:", "fn uncapped_timeouts(", "fn level(&self, view:",
            "fn stage2_deadline(&self, t_lastvote:",
        ),
        "machine/propose": ("fn propose(", "fn try_repropose("),
        "machine/proposal": ("fn try_prepare(",),
        "machine/votes": (
            "fn try_form_qc(", "fn on_qc(", "fn try_commit(", "fn route(", "fn raise_stage(",
        ),
        "machine/timeout": (
            "fn sign_timeout(", "fn timeout_insert(", "fn try_form_tc(", "fn on_verified_tc(",
            "fn advance_to(",
        ),
        "machine/timers": (
            "fn stage_tick(", "fn retransmit_tick(", "fn view_deadline(", "fn rebroadcast(",
            "fn unsettled(", "fn status_deadline(", "fn broadcast_status(",
        ),
        "machine/intake": ("fn status_message(", "fn on_status("),
    },
    "Sumeragi.Pacemaker": {
        "pacemaker": (
            "fn view_timeout(t_base:", "fn level_cap(t_base:", "fn uncapped_timeouts(",
            "const MAX_VIEW_TIMEOUT:", "fn effective_t_max(", "fn level(&self, view:",
            "fn timeout_at(&self, level:", "const BUILD_GUARD_DEN:", "fn median(", "fn ewma(",
            "fn pace(", "fn lead(", "fn propose_time(", "fn aim(", "fn begin_build(",
            "fn exclude_wait(", "fn record_leader_commit(", "fn record_commit_latency(",
            "fn on_commit(",
        ),
        "machine/round": ("fn record_pacing(", "fn commit_height("),
        "machine/propose": ("fn aim_proposal(", "fn exclude_build_wait(", "fn request_build(",
                            "fn on_payload_built(", "fn propose("),
    },
    # The model takes authenticated offers, binding cells, degree-bounded
    # interpolation and eventual honest delivery as explicit hypotheses.
    "Sumeragi.PqBeacon": {
        "crates/iroha_model_base/src/topology.rs": (
            "const MIN_VALIDATORS_PER_HEIGHT:", "const MAX_FAULTS_PER_HEIGHT:",
            "const MAX_VALIDATORS_PER_HEIGHT:", "fn is_valid_committee_size(",
        ),
        "crates/iroha_data_model/src/sumeragi_finality/pq_beacon.rs": (
            "fn new(instance:", "fn threshold(", "fn quorum(", "fn key(",
            "fn dealer_domain(", "fn deal_message(", "fn verify_signature(",
            "fn check_row(", "fn receipt_message(", "fn receipt_challenge(",
            "fn verify_deal(", "fn validate_freeze(", "fn freeze(",
            "fn check_custody(", "fn verify_opening(",
        ),
        "crates/iroha_data_model/src/sumeragi_finality/pq_beacon/sharing.rs": (
            "fn width(", "fn triangle(", "fn index(", "fn mul(", "fn inverse(",
            "fn horner_step(", "fn tag(", "fn check(", "fn reconstruct(",
        ),
        "crates/iroha_core/src/sumeragi/pq_beacon/ceremony.rs": (
            "fn checked_custody(", "fn receive(", "fn restore(", "fn release(",
        ),
        "crates/iroha_core/src/sumeragi/pq_beacon.rs": (
            "fn from_parent(", "fn accept(", "fn outcome(",
        ),
    },
    "Sumeragi.Durability": {
        "safety": (
            "const BLS_SIGNATURE_SUITE:", "const ML_DSA_SIGNATURE_SUITE:", "fn signature_suite(",
            "pub fn encode(&self, crypto:", "pub fn decode(crypto:",
        ),
        "machine/mod": ("fn persist(",),
        "machine/restart": ("fn restore_round(",),
        "machine/intake": ("fn check_anchoring(",),
        "crates/iroha_core/src/sumeragi/driver/barrier.rs": (
            "fn gated(", "fn persisting(", "fn superseded(", "fn admit(", "fn release(",
        ),
        "crates/iroha_core/src/sumeragi/driver/mod.rs": ("fn route(", "fn effect("),
    },
    "Sumeragi.CompiledSigning": {
        "machine/mod": ("fn persist(", "fn send(", "fn broadcast("),
        "machine/proposal": ("fn try_prepare(",),
        "machine/propose": ("fn propose_block(", "fn send_proposal("),
        "machine/votes": ("fn record_vote(", "fn cast_vote(", "fn try_commit(", "fn route(", "fn on_qc("),
        "machine/timeout": ("fn sign_timeout(", "fn build_timeout("),
        "machine/timers": ("fn rebroadcast(",),
        "machine/round": ("fn enter_height(", "fn select_keys(", "fn take_restore("),
        "machine/restart": ("fn blank(", "fn restore(", "fn restore_round(", "fn local_keys("),
        "safety": ("fn fresh(",),
    },
    "Sumeragi.CompiledPool": {
        "machine/votes": (
            "fn signers_in_view(", "fn on_vote(", "fn pool_insert(", "fn try_form_qc(", "fn raise_stage(",
        ),
        "crypto": ("fn verify_vote(", "fn form_qc("),
    },
    "Sumeragi.CompiledEnter": {
        "machine/round": (
            "fn enter_height(", "fn reset_view(", "fn prune_probe(", "fn topology_of(", "fn update_t_max(",
            "fn select_keys(", "fn take_restore(",
        ),
        "machine/mod": ("fn any_unanchored(", "fn prune_bodies("),
        "machine/restart": ("fn restore_round(", "fn record_matches_tip("),
        "safety": ("fn select_signer(", "fn abstain_below(", "fn anchored("),
        "topology": ("fn initial_stage(",),
    },
    "Sumeragi.CompiledValidateHeight": {
        "availability/artifact": ("pub const MAX_AVAILABILITY_FRAME_BYTES:",),
        "types": ("pub const MAX_PUBLIC_KEY_LEN:",),
        "pacemaker": (
            "pub const FRAME_OVERHEAD:",
            "const fn minimum_transport_frame_bytes(", "fn validate_chain(", "fn validate_height(",
            "fn validate_height_parts(",
        ),
        "availability": ("fn validate(", "fn shape("),
    },
    "Sumeragi.CompiledSigningTrace": {
        "machine/mod": ("struct Mine {", "enum PqcVia {", "fn handle(", "fn persist(",
                        "fn verify_qc_cached("),
        "machine/votes": ("fn on_qc(", "fn try_commit(", "fn cast_vote(", "fn record_vote(",
                          "fn route(", "fn raise_stage("),
        "machine/timeout": ("fn sign_timeout(", "fn build_timeout(", "fn advance_to("),
        "machine/proposal": ("fn try_prepare(",),
        "machine/propose": ("fn propose(", "fn propose_block(", "fn send_proposal("),
        "machine/timers": ("fn retransmit_tick(", "fn rebroadcast("),
        "machine/round": ("fn commit_height(", "fn enter_height("),
    },
    "Sumeragi.CompiledFormation": {
        "machine/votes": (
            "fn pool_insert(", "fn try_form_qc(", "fn retry_certificates(", "fn cast_vote(",
            "fn record_vote(", "fn raise_stage(",
        ),
        "machine/mod": ("fn same_height(", "fn local_fault("),
        "message": ("fn value(",),
        "machine/restart": ("fn restore_round(",),
    },
    "Sumeragi.CompiledCertCache": {
        "machine/mod": ("fn hit(&mut self, digest: &Hash32) -> bool {", "fn contains(&self, digest: &Hash32) -> bool {",
                        "fn insert(&mut self, digest: Hash32) {", "fn reset(&mut self, cap: usize) {",
                        "fn verify_qc_cached(&mut self, qc: &Qc) -> bool {",
                        "fn verify_tc_cached(&mut self, tc: &TimeoutCert) -> bool {",
                        "fn cache_cert_qc(&mut self, qc: &Qc) {"),
        "machine/timeout": ("pub(super) fn try_form_tc(&mut self, view: u64) {",),
        "machine/votes": ("fn try_form_qc(&mut self, x: &Vote) {",),
        "machine/restart": ("pub(super) fn restore_round(&mut self, record: SafetyRecord) {",),
    },
    "Sumeragi.CompiledLearn": {
        "machine/votes": ("pub(super) fn on_qc(&mut self, c: Qc, via: PqcVia) {",),
        "machine/timeout": ("pub(super) fn on_timeout(&mut self, t: TimeoutVote) {",
                            "pub(super) fn on_tc(&mut self, tc: TimeoutCert) {",
                            "pub(super) fn on_verified_tc(&mut self, tc: TimeoutCert, justify: bool) {"),
        "machine/intake": ("fn on_current(&mut self, from: &PublicKey, msg: WireMessage) {",
                           "pub(super) fn on_status(&mut self, from: &PublicKey, s: Status) {"),
    },
    "Sumeragi.CompiledJustify": {
        "machine/proposal": ("const NO_TC_RULE: bool = cfg!(any(", "pub(super) fn on_proposal(",
                             "fn check_justify(&mut self, p: &Proposal) -> Option<Defect> {",
                             "fn check_header(&self, p: &Proposal, bh: Hash32) -> Option<Defect> {",
                             "pub(super) fn accept_proposal(",
                             "pub(super) fn certified_results(&self, bh: Hash32) -> Vec<Hash32> {"),
        "message": ("pub(crate) fn justify_defect(", "pub(crate) fn header_defect(", "pub fn max_hq(&self) -> Option<u64> {"),
        "crypto": ("pub fn verify_qc(&self, qc: &Qc) -> Result<(), CertError> {",
                   "pub fn verify_tc(&self, tc: &TimeoutCert) -> Result<(), CertError> {",
                   "pub fn verify_tc_with_verified_high_qc(&self, tc: &TimeoutCert) -> Result<(), CertError> {",
                   "fn verify_tc_inner(&self, tc: &TimeoutCert, check_high_qc: bool) -> Result<(), CertError> {"),
        # `Digests.commits` and `Step.tc`'s height guard (join part 3).
        "preimage": ("fn put_epoch(", "fn put_round(", "pub fn qc_digest_preimage(", "pub fn tc_digest_preimage(",
                     "fn qc_digest(", "fn tc_digest("),
        "machine/mod": ("fn verify_qc_cached(", "fn verify_tc_cached("),
    },
    "Sumeragi.CompiledRestore": {
        "machine/restart": (
            "fn restore(", "fn record_matches_tip(", "fn record_round_certificates_verify(",
            "fn record_has_round_certificates(",
        ),
        "safety": (
            "fn read_record(", "fn recommit_candidate(", "fn classify(", "fn abstain_below(",
            "fn unanchored(", "fn record(", "fn local_fault(", "fn check_consistency(",
        ),
        "machine/mod": ("fn halt(", "fn local_fault("),
    },
    "Sumeragi.RestartSigning": {
        "machine/restart": ("fn restore_round(",),
        "machine/timeout": ("fn build_timeout(",),
        "machine/votes": ("fn record_vote(",),
        "safety": ("fn timeout_view(", "fn resume_view(", "fn prepare_signature_verifies(", "fn verifies_prepare("),
    },
    "Sumeragi.NativeNoticeOrigin": {
        "crates/iroha_core/src/sumeragi/driver/exec.rs": (
            "fn into_recovery_refusal(", "fn new(applied:", "fn commit(&mut self, block:",
            "fn commit_step(", "fn done(&mut self, now: Millis, done: ExecDone)", "fn take_events(",
            "fn clear_commit_wait(", "fn retain_commit_wait(", "fn retry(&mut self, now: Millis, what:",
        ),
        "crates/iroha_core/src/sumeragi/driver/mod.rs": (
            "fn start(start: KernelStart)", "fn deliver(&mut self, event: Event)", "fn next_input(",
            "fn collect(&mut self)", "fn complete(", "fn route(&mut self, actions:",
        ),
        "crates/iroha_core/src/sumeragi/driver/serve.rs": ("fn done(&mut self, now: Millis, served: Served)",),
        "api": ("pub enum Event {",),
        "availability/artifact/custody": ("fn header(",),
    },
    "Sumeragi.CompiledIntake": {
        "machine/mod": ("enum PqcVia {", "fn handle(", "fn finish_call("),
        "machine/round": ("fn commit_height(", "fn install_commit("),
        "machine/votes": ("fn on_qc(", "fn try_form_qc("),
        "machine/intake": ("fn on_next_proposal(", "fn on_status(", "fn on_current("),
        "machine/timeout": ("fn on_timeout(", "fn on_verified_tc("),
        "machine/sync": ("fn next_height(", "fn process_sync_buffer("),
        "machine/restart": ("fn new(", "fn restore("),
        "safety": ("fn check_recommit<", "fn recommit_candidate("),
        "types": ("pub struct Hash32(", "pub struct EpochId {", "pub struct EpochConfig {"),
    },
    "Sumeragi.CompiledOwnProposal": {
        "machine/propose": ("fn leader_eligible(", "fn propose(", "fn aim_proposal(", "fn request_build(",
                            "fn request_authoring(", "fn on_payload_authored(", "fn propose_block(",
                            "fn send_proposal(", "fn resend_recorded_proposal(", "fn try_repropose("),
        "machine/proposal": ("fn accept_proposal(", "fn put_body("),
        "machine/round": ("fn reset_view(",),
        "safety": ("fn check_consistency(",),
    },
    "Sumeragi.OwnProposalJustified": {
        "machine/timeout": ("fn on_verified_tc(", "fn try_form_tc(", "fn on_tc("),
        "machine/proposal": ("fn check_justify(",),
        "machine/restart": ("fn blank(", "fn restore_round(", "fn record_matches_tip(",
                            "fn record_round_certificates_verify("),
        "machine/round": ("fn enter_height(",),
    },
    "Sumeragi.CompiledViewInvariant": {
        "machine/timeout": ("fn advance_to(", "fn on_verified_tc(", "fn sign_timeout(",
                            "fn timeout_insert("),
        "machine/votes": ("fn on_qc(",),
        "machine/proposal": ("fn check_held(", "fn signed_defect(", "fn reject_payload("),
        "machine/timers": ("fn on_tick(", "fn rebroadcast("),
        "machine/round": ("fn enter_height(", "fn select_keys(", "fn commit_height("),
        "machine/restart": ("fn restore_round(",),
        "machine/mod": ("fn prune_bodies(",),
        "safety": ("fn fresh(",),
    },
    "Sumeragi.SigningTraceEntry": {
        "machine/round": ("fn enter_height(", "fn select_keys("),
        "safety": ("fn fresh(",),
    },
    "Sumeragi.CompiledResend": {
        "machine/votes": ("fn raise_stage(", "fn route("),
        "machine/timers": ("fn retransmit_tick(", "fn rebroadcast(", "fn repush_proposal("),
        "machine/propose": ("fn resend_recorded_proposal(",),
        "machine/mod": ("fn has_pqc_of_view(", "fn members_except_me("),
    },
    "Sumeragi.CompiledVerifier": {
        "crypto": ("fn key(", "pub fn verify_qc(&self, qc: &Qc) -> Result<(), CertError> {",
                   "pub fn verify_commit_qc(", "fn reject_if<E>("),
    },
    "Sumeragi.CompiledTcVerifier": {
        "crypto": ("pub fn verify_tc(&self, tc: &TimeoutCert) -> Result<(), CertError> {",
                   "pub fn verify_tc_with_verified_high_qc(&self, tc: &TimeoutCert) -> Result<(), CertError> {",
                   "fn verify_tc_inner(&self, tc: &TimeoutCert, check_high_qc: bool) -> Result<(), CertError> {"),
        "message": ("pub fn max_hq(&self) -> Option<u64> {",),
    },
    "Sumeragi.CompiledFormTc": {
        "crypto": ("pub fn form_tc(", "fn aggregate_certificate(", "pub fn verify_timeout_signature(",
                   "pub fn verify_timeout(&self"),
        "message": ("pub fn hq(&self) -> Option<u64> {",),
        "machine/timeout": ("fn try_form_tc(",),
        "machine/mod": ("fn n(&self) -> usize {",),
    },
    "Sumeragi.CompiledBuildState": {
        "machine/propose": ("fn aim_proposal(", "fn request_build(", "fn build_tick(", "fn on_payload_built(",
                            "fn wait_for_work(", "fn on_control_witness_built(",
                            "fn on_payload_authored(",
                            "fn on_payload_ready(", "fn propose_block("),
        "machine/round": ("fn reset_view(", "fn enter_height(", "fn commit_height(",
                          "fn flush_pending_apply("),
        "machine/timeout": ("fn advance_to(", "fn on_verified_tc("),
        "machine/restart": ("fn restore_round(", "fn blank("),
        "machine/proposal": ("fn put_body(",),
        "machine/sync": ("fn wanted_body_hash(", "fn on_body("),
        "machine/mod": ("fn prune_bodies(",),
    },
    "Sumeragi.CompiledCommitStage": {
        "crates/iroha_core/src/sumeragi/driver/exec.rs": (
            "enum Stage", "fn commit_step(", "pub fn next(&mut self, now: Millis)",
            "fn done(&mut self, now: Millis, done: ExecDone)", "fn commit(&mut self, block:",
            "fn new(applied:", "fn take_events(",
        ),
    },
    "Sumeragi.NativeNoticeStages": {
        "crates/iroha_core/src/sumeragi/driver/exec.rs": (
            "enum Stage", "fn commit_step(", "pub fn next(&mut self, now: Millis)",
            "fn done(&mut self, now: Millis, done: ExecDone)",
            "fn require_recovery(&mut self, height: u64, reason: &str)",
            "fn answer(&mut self, job: &Job, outcome: ExecOutcome)",
            "pub fn transactions_available(&mut self)",
        ),
        "crates/iroha_core/src/sumeragi/driver/mod.rs": (
            "fn next_input(", "fn collect(&mut self)", "fn complete(", "fn deliver(&mut self, event: Event)",
        ),
    },
    "Sumeragi.CompiledRestoreView": {
        "machine/restart": ("fn restore_round(",),
        "safety": ("fn resume_view(", "fn timeout_view("),
        "machine/timeout": ("fn build_timeout(",),
        "machine/votes": ("fn record_vote(",),
        "machine/sync": ("fn want(",),
        "machine/mod": ("fn signer_keys(",),
    },
    "Sumeragi.RestoredViewInvariant": {
        "machine/restart": ("fn restore_round(",),
        "machine/round": ("fn enter_height(",),
    },
    "Sumeragi.CompiledCacheWriters": {
        "machine/mod": ("fn config(&self, height: u64)", "fn verifier<'a>(", "fn verify_qc_cached(",
                        "fn verify_tc_cached(", "fn cache_cert_qc("),
        "machine/round": ("fn enter_height(",),
        "machine/restart": ("fn restore_round(", "fn blank("),
        "machine/timeout": ("fn try_form_tc(",),
        "machine/votes": ("fn try_form_qc(",),
    },
    "Sumeragi.CompiledIntakeCache": {
        "machine/mod": ("fn config(&self, height: u64)", "fn verifier<'a>(", "fn verify_qc_cached(",
                        "fn verify_tc_cached("),
        "machine/sync": ("fn process_sync_buffer(",),
        "machine/restart": ("fn restore(", "fn restore_round(", "fn record_matches_tip(",
                            "fn record_round_certificates_verify("),
        "safety": ("fn recommit_candidate(", "fn check_recommit<"),
    },
    "Sumeragi.CompiledTimeoutPool": {
        "machine/timeout": ("fn timeout_insert(", "fn on_timeout(", "fn sign_timeout(", "fn build_timeout("),
        "machine/restart": ("fn restore_round(", "fn blank("),
        "machine/round": ("fn enter_height(",),
        "machine/mod": ("fn timeout_slot(",),
        "types": ("fn usize_of(",),
    },
    "Sumeragi.TcRouteBound": {
        "machine/timeout": ("fn on_verified_tc(", "fn on_tc(", "fn try_form_tc("),
        "machine/proposal": ("fn check_justify(",),
    },
    "Sumeragi.CompiledRecordCheck": {
        "safety": (
            "fn check_consistency(", "fn decode(", "fn read_record(", "fn prepare_signature_verifies(",
            "fn verifies_prepare(", "fn proposal_signature_verifies(",
        ),
        "message": ("fn check_qc(", "fn check_tc("),
        "types": ("fn is_well_formed(&self) -> bool",),
        "machine/restart": ("fn restore(", "fn local_keys(", "fn blank("),
        "machine/round": ("fn take_restore(", "fn enter_height("),
        "machine/intake": ("fn check_anchoring(",),
    },
    "Sumeragi.RestoredRecordRules": {
        "machine/restart": ("fn restore_round(", "fn record_matches_tip(", "fn record_round_certificates_verify("),
        "machine/propose": ("fn resend_recorded_proposal(",),
    },
    "Sumeragi.CompiledSignSitesProgram": {
        "machine/mod": ("fn sign(",),
        "machine/intake": ("fn answer_probe(",),
        "machine/propose": ("fn send_proposal(",),
        "machine/timeout": ("fn build_timeout(",),
        "machine/votes": ("fn record_vote(",),
        "crypto": ("fn sign_proposal(", "fn sign_prepare("),
    },
    "Sumeragi.CompiledVotePoolWritersProgram": {
        "machine/round": ("fn enter_height(",),
        "machine/timeout": ("fn advance_to(",),
        "machine/votes": ("fn pool_insert(", "fn cast_vote(", "fn on_vote(", "fn retain_views("),
        "machine/restart": ("fn restore_round(", "fn blank("),
    },
    "Sumeragi.TmoEncoder": {
        "preimage": (
            "pub const TAG_SIG", "pub const KIND_TIMEOUT: u8", "fn signing_prefix(", "fn put_epoch(",
            "fn enc_view(", "pub fn tmo_preimage(", "pub fn prop_preimage(", "pub fn echo_preimage(",
        ),
        "types": ("pub const fn as_bytes(&self) -> &[u8; 32]",),
        "crypto": ("fn verify_tc_inner(",),
        "message": ("/// The signing preimage of this timeout.",),
        "machine/timeout": ("fn build_timeout(",),
    },
    "Sumeragi.EntryCases": {
        "machine/round": ("fn take_restore(", "fn enter_height(", "fn prune_probe(", "fn select_keys("),
        "machine/intake": ("fn check_anchoring(",),
    },
    "Sumeragi.CompiledOnVote": {
        "machine/votes": ("fn on_vote(", "fn pool_insert("),
        "machine/mod": ("fn verifier<'a>(",),
        "crypto": ("fn verify_vote(",),
    },
    "Sumeragi.VotePoolShares": {
        "machine/votes": ("fn record_vote(", "fn cast_vote(", "fn on_vote(", "fn pool_insert(", "fn try_commit("),
        "machine/proposal": ("fn try_prepare(",),
    },
    "Sumeragi.CompiledTimeoutLink": {
        "machine/timeout": ("fn sign_timeout(", "fn build_timeout(", "fn timeout_insert("),
        "machine/restart": ("fn restore_round(",),
    },
}

RULE_REASON = "rule without its own Rust pin"

# Why a module under formal/lean/Sumeragi has no entry in MODELS. "compared by <script>"
# names the script that matches the module's Rust text with the source tree.
REASONS = (
    "compared by sumeragi_driver_refinement.py",
    "compared by sumeragi_signing_refinement.py",
    "compared by sumeragi_timeout_refinement.py",
    # A translator writes the file from compiler output and its --check compares the two.
    "generated program",
    # Closed instances, controls, readers of replay transcripts and the axiom audit.
    "witness or fixture",
    # Every statement is about definitions of registered, compared or generated modules.
    "composition of registered modules",
    # The node does not implement the rule, or the module states a bound on any rule.
    "design only",
    # The module defines, interprets or assumes a Rust rule that no script compares with
    # its text. This is also the entry for a module whose kind is in doubt.
    RULE_REASON,
)

# Every module that MODELS does not register, by reason. --check fails if a module is in
# neither table or in both, and if an entry has no file.
UNREGISTERED = {
    reason: tuple(f"Sumeragi.{name}" for name in names.split())
    for reason, names in {
        "compared by sumeragi_driver_refinement.py": """
            AppliedNotice CertificateBitmap CommitApply CommitInstall CommitWorker CrashApplication
            DelayedApply DriverBarrier DriverCommitLock DriverFeedback DriverOutbox DriverPersistence
            DriverPrepareSigning DriverTick DriverTimeoutReservation DriverTransport DriverVoteFrame
            DriverVoteRoute ExecutorPrepare ExecutorPublication HeightResume KuraDurability KuraReopen
            ReceiveVote RouteCertificate RouteInstall TipWindow VoteIngress VotePool VotePreimage
        """,
        "compared by sumeragi_signing_refinement.py": """
            CommitSelection PrepareReservation SigningRefinement
        """,
        "compared by sumeragi_timeout_refinement.py": """
            TimeoutTableRefinement TimerConfiguration ViewDeadline
        """,
        "generated program": """
            ArithmeticPrograms CompiledAppliedProgram CompiledBodyProgram CompiledBuildStateProgram
            CompiledCacheWritersProgram CompiledCertCacheProgram CompiledCollectProgram
            CompiledCommitHeightProgram CompiledCommitRouteProgram CompiledCommitStageProgram
            CompiledDispatchProgram CompiledEnterProgram CompiledExecQueueProgram CompiledFlushProgram
            CompiledFormTcProgram CompiledFormationProgram CompiledInstallProgram CompiledIntakeProgram
            CompiledJustifyProgram CompiledLearnProgram CompiledOnVoteProgram CompiledOwnProposalProgram
            CompiledPlanProgram CompiledPlanValidationProgram CompiledPoolProgram CompiledRecordCheckProgram
            CompiledResendProgram CompiledRestoreProgram CompiledRestoreViewProgram CompiledResumeProgram
            CompiledSignerKeysProgram CompiledSigningProgram CompiledSigningTraceProgram
            CompiledTcVerifierProgram CompiledTimeoutLinkProgram CompiledTimeoutPoolProgram
            CompiledValidateHeightProgram CompiledVerifiedTcProgram CompiledVerifierProgram
            CompiledViewInvariantProgram CompiledWantedProgram CompiledWindowProgram InputProgram
            ProfileSitesEnterReleaseProgram TmoEncoderProgram
        """,
        "witness or fixture": """
            ApplyReplay AvailabilityExample AvailabilityWitness CompiledAgreementWitness
            CompiledCycleWitness CompiledFormTcWitness CompiledIntakeCacheWitness CompiledProgressWitness
            CompiledRulesRestartWitness CompiledRulesRestoredWitness CompiledRulesWitness
            CompiledTimeoutPoolWitness DriverPrepareWitness DriverReplay EntryCasesWitness
            FourValidatorExample JoinedReplay LaneSafetyWitness LivenessWitness NativeApplyControls
            NativeNoticeOriginWitness OwnProposalWitness ProofAudit RestartSigningWitness
            RestoredRecordRulesWitness RestoredViewInvariantWitness RouteControls SafetyWitness
            SigningTraceInvariantsWitness StoreReplay TcOverflowWitness TimeoutPoolLinksWitness
            TipWindowControls Trace TraceAgreement TraceControls VerifierContractsWitness
            VotePoolSharesWitness VoteReplay VoteReplayWire WitnessBase WitnessSession
        """,
        "composition of registered modules": """
            Availability CompiledApplied CompiledCollect CompiledCommitHeight CompiledExecQueue
            CompiledInstall CompiledPlan CompiledPlanValidation CompiledResume CompiledSignerKeys
            CompiledWanted CompiledWindow InputIR
        """,
        "design only": """
            Exclusion ExclusionFormation ExclusionRecovery ExclusionTrace RetentionLowerBound
        """,
        RULE_REASON: """
            AppliedWindow ApplyHeader ArchiveRetry ArithmeticIR Bootstrap CertifiedApply CertifiedStore
            CommitteeCycle CommitteeHandoff CompiledAgreement CompiledBody CompiledCommitRoute
            CompiledContinue CompiledCycle CompiledDispatch CompiledFlush CompiledFormationRoutes
            CompiledProgress CompiledRouteAgreement CompiledRules CompiledSafety CompiledVerifiedTc
            CrashFeedback DispatchSemantics DriverCommitPublication DriverCoupled DriverFairness
            DriverFileWorker DriverOrdering DriverPrepare DriverPreparePublication DriverPublication
            DriverRecordOrigin DriverTickService DriverTimeoutRelease EntryCasesCore FeedbackAgreement
            Finality FormationReentry HonestSafety HybridAccounting HybridGroups HybridOrigin IngressQuorum
            InputMachine NativeApply NodeApplication NodeTiming NoritoChecksum OwnProposalGate
            PacemakerRefinement PipelineTiming ProfileSites ProfileSitesBitmap ProfileSitesEnter
            ProfileSitesSync PublicationAgreement PublishedVote QuorumArithmetic ReceivedQuorum
            RouteFeedback RouteOccurrence RouteOrigin StoreAuthority TcOverflow TimeoutPoolLinks
            TimerCooldown VerifierContracts VoteAuthentication VoteExchange VoteOrigin VotePoolAgreement
            WorkerEmission
        """,
    }.items()
}


def coverage(lean: Path) -> list[str]:
    """List modules that neither table explains, that both do, or that have no file."""
    problems = [f"unknown reason for unregistered modules: {reason}" for reason in UNREGISTERED if reason not in REASONS]
    reasons: dict[str, list[str]] = {}
    for reason, names in UNREGISTERED.items():
        for name in names:
            reasons.setdefault(name, []).append(reason)
    present = {
        ".".join(path.relative_to(lean).with_suffix("").parts) for path in (lean / "Sumeragi").rglob("*.lean")
    }
    for name in sorted(present - MODELS.keys() - reasons.keys()):
        problems.append(f"{name}: in neither MODELS nor UNREGISTERED; register it or give the reason")
    for name in sorted((MODELS.keys() | reasons.keys()) - present):
        problems.append(f"missing Lean module {name}")
    for name in sorted(MODELS.keys() & reasons.keys()):
        problems.append(f"{name}: both registered in MODELS and listed in UNREGISTERED")
    for name, given in sorted(reasons.items()):
        if len(given) > 1:
            problems.append(f"{name}: listed in UNREGISTERED more than once: {', '.join(given)}")
    return problems


def reviewed_sources(prefix: str = "") -> dict[str, dict[str, str]]:
    """Read the implementation at each anchor and hash the complete Rust item."""
    result = {}
    for model, files in MODELS.items():
        if not model.startswith(prefix):
            continue
        model_path = ROOT / "formal/lean" / Path(*model.split(".")).with_suffix(".lean")
        if not model_path.is_file():
            raise CatalogError(f"missing Lean module {model}")
        if model == DRIVER_MODEL:
            # Several message types implement check_limits with the same signature.
            # Use the same impl-qualified lookup as the native driver source check.
            _, pins = driver_sources(ROOT)
            result[model] = pins
            continue
        items = {}
        for module, declarations in files.items():
            path = module if module.endswith(".rs") else f"crates/iroha_sumeragi/src/{module}.rs"
            for declaration in declarations:
                anchor = f"{path}::{declaration}"
                _, _, source = rust_item(anchor)
                items[anchor] = hashlib.sha256(source.encode("utf-8")).hexdigest()
        result[model] = items
    return result


def differences(actual: dict, pinned: dict) -> list[str]:
    """List stale items and changes to the set of reviewed anchors."""
    problems = []
    for model in sorted(actual.keys() | pinned.keys()):
        if model not in actual or model not in pinned:
            problems.append(f"{model}: changed set of reviewed models")
            continue
        items, expected = actual[model], pinned[model]
        if not isinstance(expected, dict):
            problems.append(f"{model}: malformed source anchor table")
            continue
        for anchor in sorted(items.keys() | expected.keys()):
            if anchor not in items or anchor not in expected:
                problems.append(f"{model}: changed set of Rust anchors: {anchor}")
            elif items[anchor] != expected[anchor]:
                problems.append(f"{model}: Rust source changed: {anchor}")
    return problems


def main() -> int:
    """Check the manifest or refresh it after a source/model review."""
    parser = argparse.ArgumentParser(description=__doc__)
    mode = parser.add_mutually_exclusive_group()
    mode.add_argument("--check", action="store_true", help="check reviewed source digests (default)")
    mode.add_argument("--check-availability", action="store_true", help="check the DA/RBC source digests")
    mode.add_argument("--refresh", action="store_true", help="write the reviewed source digests")
    args = parser.parse_args()
    try:
        prefix = "Sumeragi.Availability" if args.check_availability else ""
        if not args.check_availability and not args.refresh:
            if problems := coverage(ROOT / "formal/lean"):
                print("\n".join(problems), file=sys.stderr)
                return 1
        actual = reviewed_sources(prefix)
        if args.refresh:
            MANIFEST.write_text(json.dumps(actual, indent=2, sort_keys=True) + "\n", encoding="utf-8")
            return 0
        pinned = json.loads(MANIFEST.read_text(encoding="utf-8"))
        if not isinstance(pinned, dict):
            raise ValueError("malformed reviewed source manifest")
        if args.check_availability:
            pinned = {key: value for key, value in pinned.items() if key.startswith(prefix)}
            if not actual:
                raise ValueError("missing DA/RBC source models")
        problems = differences(actual, pinned)
        if problems:
            print("\n".join(problems), file=sys.stderr)
            return 1
    except (CatalogError, OSError, ValueError) as error:
        print(error, file=sys.stderr)
        return 1
    print(f"Sumeragi source anchors match for {len(actual)} Lean models.")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
