// NoritoBridge C FFI header
// Place this header into the XCFramework at: NoritoBridge.xcframework/**/Headers/connect_norito_bridge.h
// And include a modulemap at: NoritoBridge.xcframework/**/Modules/module.modulemap
//
// module.modulemap example:
//   module NoritoBridge { header "connect_norito_bridge.h" export * }

#ifndef CONNECT_NORITO_BRIDGE_H
#define CONNECT_NORITO_BRIDGE_H

#include <stddef.h>
#include <stdint.h>

#ifdef __cplusplus
extern "C" {
#endif

#define CONNECT_NORITO_BRIDGE_ABI_VERSION 34

#define CONNECT_NORITO_ERR_ACCOUNT_ADDRESS -200
#define CONNECT_NORITO_ERR_UNSUPPORTED_ALGORITHM -21
#define CONNECT_NORITO_ERR_SORAFS_REFERENCE -114
#define CONNECT_NORITO_ERR_DETACHED_TRANSACTION_SCAFFOLD -501
#define CONNECT_NORITO_ERR_DETACHED_TRANSACTION_SIGNATURE -502
#define CONNECT_NORITO_ERR_CANONICAL_JSON -503
#define CONNECT_NORITO_ERR_VALIDATION_FEE_POLICY_PROOF -504
#define CONNECT_NORITO_ERR_RETAIL_FEE_ASSESSMENT -506
#define CONNECT_NORITO_ERR_PRIVATE_SETTLEMENT_RESPONSE -507
#define CONNECT_NORITO_ERR_COMMITTED_TRANSACTION_INCLUSION -508
#define CONNECT_NORITO_ERR_COMMITTED_TRANSACTION_QUERY -509
#define CONNECT_NORITO_ERR_FI_CHECKPOINT -510
#define CONNECT_NORITO_ERR_FI_CONTEXT -511
#define CONNECT_NORITO_ERR_FI_CHECKPOINT_ADVANCE -512
#define CONNECT_NORITO_ERR_WIRE_LAYOUT -515
#define CONNECT_NORITO_ERR_INSTRUCTION_UNREGISTERED -516
#define CONNECT_NORITO_ERR_INSTRUCTION_PAYLOAD -517
#define CONNECT_NORITO_ERR_TRANSACTION_ARCHIVE -518
#define CONNECT_NORITO_ERR_KAIGI_INVALID_INPUT -701
#define CONNECT_NORITO_ERR_KAIGI_INVALID_STATEMENT -702
#define CONNECT_NORITO_ERR_KAIGI_BLINDING_MISMATCH -703
#define CONNECT_NORITO_ERR_KAIGI_PROOF_REJECTED -704
#define CONNECT_NORITO_ERR_KAIGI_KEY_MISMATCH -705
#define CONNECT_NORITO_ERR_KAIGI_UNAVAILABLE -706
#define CONNECT_NORITO_ERR_KAIGI_INTERNAL -707

/* Explicit Norito layout selectors; nothing infers a layout from payload bytes. */
#define CONNECT_NORITO_LAYOUT_CURRENT 0
#define CONNECT_NORITO_LAYOUT_DENSE 1
/* Transaction archive framing: the versioned submission wire exists for the current layout only. */
#define CONNECT_NORITO_TX_FORMAT_VERSIONED 0
#define CONNECT_NORITO_TX_FORMAT_BARE 1
#define CONNECT_NORITO_TX_FORMAT_FRAMED 2
#define CONNECT_NORITO_ERR_CONNECT_IDENTITY -410
#define CONNECT_NORITO_ERR_CONNECT_APPROVAL -411

#define CONNECT_NORITO_PRIVATE_SETTLEMENT_REQUEST_MAX_BYTES_V1 1048576
#define CONNECT_NORITO_PRIVATE_SETTLEMENT_RESPONSE_MAX_BYTES_V1 33554432

#define CONNECT_NORITO_SORAFS_REFERENCE_ORDERBOOK_KIND_ORDER_REQUEST 1
#define CONNECT_NORITO_SORAFS_REFERENCE_ORDERBOOK_KIND_ORDER_CANCEL 2
#define CONNECT_NORITO_SORAFS_REFERENCE_ORDERBOOK_KIND_TRADE_EVENT 3
#define CONNECT_NORITO_SORAFS_REFERENCE_ORDERBOOK_KIND_SETTLEMENT_CHANNEL 4
#define CONNECT_NORITO_SORAFS_REFERENCE_ORDERBOOK_KIND_SETTLEMENT_RECEIPT 5
#define CONNECT_NORITO_SORAFS_REFERENCE_HEDGING_KIND_PRICE_FEED 1
#define CONNECT_NORITO_SORAFS_REFERENCE_HEDGING_KIND_REFERENCE_PRICE_DECISION 2
#define CONNECT_NORITO_SORAFS_REFERENCE_HEDGING_KIND_BILLING_LINE_ITEM 3
#define CONNECT_NORITO_SORAFS_REFERENCE_HEDGING_KIND_BILLING_STATEMENT 4
#define CONNECT_NORITO_SORAFS_ORDERBOOK_SIDE_BID 1
#define CONNECT_NORITO_SORAFS_ORDERBOOK_SIDE_ASK 2
#define CONNECT_NORITO_SORAFS_ORDERBOOK_TIER_HOT 1
#define CONNECT_NORITO_SORAFS_ORDERBOOK_TIER_WARM 2
#define CONNECT_NORITO_SORAFS_ORDERBOOK_TIER_ARCHIVE 3
#define CONNECT_NORITO_SORAFS_ORDERBOOK_CANCEL_REASON_OWNER_REQUESTED 1
#define CONNECT_NORITO_SORAFS_ORDERBOOK_CANCEL_REASON_EXPIRED 2
#define CONNECT_NORITO_SORAFS_ORDERBOOK_CANCEL_REASON_GOVERNANCE 3
#define CONNECT_NORITO_SORAFS_ORDERBOOK_CANCEL_REASON_REPLACED 4
#define CONNECT_NORITO_SORAFS_ORDERBOOK_OWNER_ACCOUNT_MAX_BYTES_V1 256
#define CONNECT_NORITO_SORAFS_REFERENCE_PDP_KIND_COMMITMENT 1
#define CONNECT_NORITO_SORAFS_REFERENCE_PDP_KIND_CHALLENGE 2
#define CONNECT_NORITO_SORAFS_REFERENCE_PDP_KIND_PROOF 3
#define CONNECT_NORITO_SORAFS_REFERENCE_BUNDLE_KIND_PROVIDER_ADVERT 1
#define CONNECT_NORITO_SORAFS_REFERENCE_BUNDLE_KIND_PROVIDER_ADMISSION_ENVELOPE 2
#define CONNECT_NORITO_SORAFS_REFERENCE_BUNDLE_KIND_REPLICATION_ORDER 3
#define CONNECT_NORITO_SORAFS_REFERENCE_BUNDLE_KIND_POR_CHALLENGE 4
#define CONNECT_NORITO_SORAFS_REFERENCE_BUNDLE_KIND_POR_PROOF 5
#define CONNECT_NORITO_SORAFS_REFERENCE_BUNDLE_KIND_POTR_RECEIPT 6
#define CONNECT_NORITO_SORAFS_REFERENCE_BUNDLE_KIND_REPAIR_EVIDENCE 7
#define CONNECT_NORITO_SORAFS_REFERENCE_BUNDLE_KIND_REPAIR_REPORT 8
#define CONNECT_NORITO_SORAFS_REFERENCE_BUNDLE_KIND_REPAIR_TASK_RECORD 9
#define CONNECT_NORITO_SORAFS_REFERENCE_BUNDLE_KIND_REPAIR_SLASH_PROPOSAL 10
#define CONNECT_NORITO_SORAFS_REFERENCE_BUNDLE_KIND_REPAIR_TASK_EVENT 11
#define CONNECT_NORITO_SORAFS_REFERENCE_BUNDLE_KIND_ORDERBOOK_ORDER_REQUEST 12
#define CONNECT_NORITO_SORAFS_REFERENCE_BUNDLE_KIND_ORDERBOOK_ORDER_CANCEL 13
#define CONNECT_NORITO_SORAFS_REFERENCE_BUNDLE_KIND_ORDERBOOK_TRADE_EVENT 14
#define CONNECT_NORITO_SORAFS_REFERENCE_BUNDLE_KIND_ORDERBOOK_SETTLEMENT_CHANNEL 15
#define CONNECT_NORITO_SORAFS_REFERENCE_BUNDLE_KIND_ORDERBOOK_SETTLEMENT_RECEIPT 16
#define CONNECT_NORITO_SORAFS_REFERENCE_BUNDLE_KIND_PDP_COMMITMENT 17
#define CONNECT_NORITO_SORAFS_REFERENCE_BUNDLE_KIND_PDP_CHALLENGE 18
#define CONNECT_NORITO_SORAFS_REFERENCE_BUNDLE_KIND_PDP_PROOF 19
#define CONNECT_NORITO_SORAFS_REFERENCE_GOVERNANCE_DAG_MAX_BLOCKS_V1 64
#define CONNECT_NORITO_SORAFS_REFERENCE_GOVERNANCE_DAG_CID_BYTES_V1 32
#define CONNECT_NORITO_SORAFS_REFERENCE_MAX_INPUT_BYTES_V1 67108864
#define CONNECT_NORITO_SORAFS_REFERENCE_MAX_LABEL_BYTES_V1 1024
#define CONNECT_NORITO_SORAFS_REFERENCE_BUNDLE_MAX_PAYLOADS_V1 64
#define CONNECT_NORITO_SORAFS_REFERENCE_BUNDLE_MAX_TOTAL_BYTES_V1 67108864

typedef struct ConnectNoritoSorafsReferenceInput {
  const uint8_t* bytes_ptr;
  size_t bytes_len;
  const uint8_t* label_ptr;
  size_t label_len;
} ConnectNoritoSorafsReferenceInput;

typedef struct ConnectNoritoSorafsReferenceBundlePayload {
  uint32_t kind;
  const uint8_t* bytes_ptr;
  size_t bytes_len;
  const uint8_t* label_ptr;
  size_t label_len;
} ConnectNoritoSorafsReferenceBundlePayload;

// ---------------- Bridge ABI ----------------
uint32_t connect_norito_bridge_abi_version(void);

// Local Parliament wallet. Import the ABI-34 bridge and require wallet revision 1.
// UTF-8 strings are length-delimited, without a terminator. Body, authenticated
// seal and current whole board are canonical Norito bytes. Inputs are borrowed
// only for the call. No signing key, credential, intent or proving tape crosses
// this boundary. No function performs network I/O or grants production authority.
// Register/vote return a positive single-use job or zero. At most four jobs are
// live at once. Always finish or close. Buffer calls return zero on success,
// nonzero on refusal, and clear both valid output slots on failure. Use
// connect_norito_free on success. All output slots must be disjoint and writable.
uint32_t connect_norito_parliament_wallet_revision_v1(void);
int64_t connect_norito_parliament_wallet_register_v1(
    const uint8_t* directory, size_t directory_len, const uint8_t* network, size_t network_len,
    const uint8_t* account, size_t account_len, const uint8_t* body, size_t body_len,
    const uint8_t* assignment_hex, size_t assignment_len);
int32_t connect_norito_parliament_wallet_registration_frame_v1(
    const uint8_t* json, size_t json_len, uint8_t** out, size_t* out_len);
int32_t connect_norito_parliament_wallet_disclosure_v1(
    const uint8_t* network, size_t network_len, const uint8_t* seal, size_t seal_len,
    const uint8_t* board, size_t board_len, uint8_t** out, size_t* out_len);
// Acknowledgement must echo the complete disclosure explicitly accepted by the voter.
int64_t connect_norito_parliament_wallet_vote_v1(
    const uint8_t* directory, size_t directory_len, const uint8_t* network, size_t network_len,
    const uint8_t* seal, size_t seal_len, const uint8_t* board, size_t board_len,
    const uint8_t* choice, size_t choice_len, const uint8_t* ack, size_t ack_len);
// Finish waits and consumes the job, yielding the public registration JSON or
// the stamped ballot frame. Cancel returns 1 if publication was suppressed.
// Close drops the handle, cancelling outstanding work. If another thread is
// finishing the job, join that call before assuming the worker has stopped.
int32_t connect_norito_parliament_wallet_finish_v1(int64_t job, uint8_t** out, size_t* out_len);
int32_t connect_norito_parliament_wallet_cancel_v1(int64_t job);
void connect_norito_parliament_wallet_close_v1(int64_t job);

// Private Kaigi proofs. Import the ABI-34 bridge and require proof revision 1.
// A statement is one canonical KaigiStatementV1 Norito frame built from certified
// call state. The blinding is exactly 32 canonical nonzero Pasta Fp bytes; it is
// borrowed for the call and every native copy is cleared. Artifacts are the
// commitment, the nullifier (or usage commitment) and the pre-state digest, 32
// bytes each, followed by the canonical proof envelope. Calls with output slots
// return zero and the result, or a CONNECT_NORITO_ERR_KAIGI_* code and its UTF-8
// text. Release every non-null buffer with connect_norito_free. A verified proof
// does not establish call state, nullifier freshness or ledger acceptance.
uint32_t connect_norito_kaigi_proof_revision_v1(void);
// Fills exactly 32 caller-owned bytes; reports only a code.
int32_t connect_norito_kaigi_blinding_generate_v1(uint8_t* out, size_t out_len);
// Authorization hash then usage hash of the keys this build proves with, 64 bytes.
int32_t connect_norito_kaigi_verifying_key_hashes_v1(uint8_t** out, size_t* out_len);
int32_t connect_norito_kaigi_derive_v1(
    const uint8_t* statement, size_t statement_len, const uint8_t* blinding, size_t blinding_len,
    uint8_t** out, size_t* out_len);
int32_t connect_norito_kaigi_prove_v1(
    const uint8_t* statement, size_t statement_len, const uint8_t* blinding, size_t blinding_len,
    uint8_t** out, size_t* out_len);
int32_t connect_norito_kaigi_verify_v1(
    const uint8_t* statement, size_t statement_len, const uint8_t* artifacts, size_t artifacts_len,
    const uint8_t* verifying_key_hash, size_t verifying_key_hash_len,
    uint8_t** out, size_t* out_len);
// Media key IDs and usage vouchers of typed Kaigi calls, with the same codes and
// buffers. A public key is its canonical multihash text, a body or voucher one
// canonical KaigiUsageVoucherBodyV1 or KaigiUsageVoucherV1 Norito frame, and a seed
// a 32-byte Ed25519 private key whose native copies are cleared.
int32_t connect_norito_kaigi_media_key_id_v1(
    const uint8_t* public_key, size_t public_key_len, uint8_t** out, size_t* out_len);
int32_t connect_norito_kaigi_voucher_key_v1(
    const uint8_t* seed, size_t seed_len, uint8_t** out, size_t* out_len);
int32_t connect_norito_kaigi_voucher_digest_v1(
    const uint8_t* body, size_t body_len, uint8_t** out, size_t* out_len);
int32_t connect_norito_kaigi_voucher_sign_v1(
    const uint8_t* body, size_t body_len, const uint8_t* seed, size_t seed_len,
    uint8_t** out, size_t* out_len);
int32_t connect_norito_kaigi_voucher_verify_v1(
    const uint8_t* voucher, size_t voucher_len, const uint8_t* voucher_key, size_t voucher_key_len,
    uint8_t** out, size_t* out_len);

// Independently signed runtime selects all six inputs. Authenticates historical Global tip only.
// Output is bounded JSON {height:decimal-string,context_id:hex,block_hash:hex}; free with connect_norito_free.
int32_t connect_norito_verify_fi_checkpoint_selection_v1(
    const uint8_t* checkpoint, unsigned long checkpoint_len,
    const uint8_t* network_utf8, unsigned long network_len,
    const uint8_t* chain_utf8, unsigned long chain_len,
    const uint8_t* sha256_32, unsigned long sha256_len,
    const uint8_t* height_decimal_utf8, unsigned long height_len,
    const uint8_t* context_32, unsigned long context_len,
    uint8_t** out_json, unsigned long* out_json_len);

// Exact retained request and independently admitted local checkpoint/trust inputs.
// Capsule is untrusted. Success returns native-authenticated FI snapshot JSON;
// it grants no signing authority, freshness decision or physical execution route.
// All inputs are bounded before reads; outputs are zeroed on failure (-511).
// Free the bridge-owned output using connect_norito_free.
int32_t connect_norito_verify_fi_context_assertion_v1(
    const uint8_t* capsule, unsigned long capsule_len,
    const uint8_t* original_request, unsigned long original_request_len,
    const uint8_t* checkpoint, unsigned long checkpoint_len,
    const uint8_t* local_trust_json, unsigned long local_trust_json_len,
    uint8_t** out_json, unsigned long* out_json_len);

// Advance an independently selected checkpoint through exact original proof frames.
// Requires 2..4096 frames, at most 16 MiB total, exact initial decision and
// consecutive Global successors under the independently admitted network/chain.
// Checkpoint input/output is at most 68 MiB; metadata output is at most 4096 bytes.
// All input/output storage must remain live and disjoint for the call. On failure
// (-512), both output pointers and lengths are cleared. Free both owned outputs
// independently with connect_norito_free. This call performs no persistence.
int32_t connect_norito_advance_fi_checkpoint_v1(
    const uint8_t* checkpoint, unsigned long checkpoint_len,
    const uint8_t* const* proof_frames,
    const unsigned long* proof_lengths, unsigned long proof_count,
    const uint8_t* network, unsigned long network_len,
    const uint8_t* chain, unsigned long chain_len,
    const uint8_t* sha256, unsigned long sha256_len,
    const uint8_t* decimal_height, unsigned long decimal_height_len,
    const uint8_t* context_id, unsigned long context_id_len,
    uint8_t** out_checkpoint, unsigned long* out_checkpoint_len,
    uint8_t** out_metadata, unsigned long* out_metadata_len);

// Admit the exact signed singleton assertion against its retained raw request and
// independently selected original checkpoint/trust. This checks signed shape and
// original selection only; it proves no execution, snapshot or freshness.
// Wire and request are each <=64 KiB, checkpoint <=68 MiB, trust <=32 KiB;
// their aggregate is <=71467008 bytes. Output is closed JSON <=2048 bytes.
// Input/output storage must be live and disjoint. Failure (-513) clears both
// output slots. Free successful output with connect_norito_free.
int32_t connect_norito_admit_fi_assertion_original_v1(
    const uint8_t* wire, unsigned long wire_len,
    const uint8_t* original_request, unsigned long original_request_len,
    const uint8_t* original_checkpoint, unsigned long original_checkpoint_len,
    const uint8_t* original_trust_json, unsigned long original_trust_json_len,
    uint8_t** out_json, unsigned long* out_json_len);

// Authenticate the exact retained signed assertion from a separately admitted
// Global proof cursor. Execution must be after the unchanged original floor;
// cursor may equal the carrier. The protected caller owns verified lineage,
// original runtime/root and current owner/PSP/branch-generation checks.
// Capsule <=512 KiB, request and retained wire each <=64 KiB, each checkpoint
// <=68 MiB, closed continuation trust <=36 KiB; aggregate <=143298560 bytes.
// Output uses the existing closed FI observation JSON schema, <=512 KiB.
// Input/output storage must be live and disjoint. Failure (-514) clears both
// output slots. Free successful output with connect_norito_free.
int32_t connect_norito_verify_fi_context_continuation_v1(
    const uint8_t* capsule, unsigned long capsule_len,
    const uint8_t* original_request, unsigned long original_request_len,
    const uint8_t* retained_wire, unsigned long retained_wire_len,
    const uint8_t* original_checkpoint, unsigned long original_checkpoint_len,
    const uint8_t* cursor_checkpoint, unsigned long cursor_checkpoint_len,
    const uint8_t* continuation_trust_json, unsigned long continuation_trust_json_len,
    uint8_t** out_json, unsigned long* out_json_len);

// Releases any bridge-owned byte buffer returned through an out pointer.
void connect_norito_free(uint8_t *ptr);

// Authenticate one selective current CommittedTransaction QueryResponse against
// an independently selected NetworkId, chain UTF-8 label (1..1024 bytes), canonical
// native checkpoint (at most 68 MiB), and exact requested transaction hash.
// The bounded JSON array contains 1..4096 consecutive SumeragiFinalityProof values,
// beginning at that checkpoint, at most 16 MiB. No scalar trust anchor is accepted.
// The verified native capability binds the original full wire and result before
// row inclusion. A genuine rejected execution returns success with result_ok=0.
// On success, free both the canonical row (at most 4 MiB) and promoted canonical
// checkpoint with connect_norito_free. All outputs are cleared on failure;
// output slots must be distinct and must not overlap input storage.
int32_t connect_norito_verify_committed_transaction_inclusion_v1(
    const uint8_t* response,
    unsigned long response_len,
    const uint8_t* native_finality_proof_chain_json,
    unsigned long native_finality_proof_chain_json_len,
    const uint8_t* expected_network_id,
    unsigned long expected_network_id_len,
    const uint8_t* expected_chain_utf8,
    unsigned long expected_chain_utf8_len,
    const uint8_t* trusted_checkpoint,
    unsigned long trusted_checkpoint_len,
    const uint8_t* expected_transaction_hash,
    unsigned long expected_transaction_hash_len,
    uint8_t** out_row,
    unsigned long* out_row_len,
    uint8_t* out_output_hash_32,
    uint8_t* out_block_hash_32,
    uint64_t* out_block_height,
    uint8_t* out_result_ok,
    uint8_t** out_checkpoint,
    unsigned long* out_checkpoint_len);

// Same independent trust and output ownership contract as the general verifier.
// Requires canonical versioned original SignedTransaction (1..4 MiB), including
// its exact signature; returns success only for certified successful execution.
int32_t connect_norito_verify_exact_successful_committed_transaction_v1(
    const uint8_t* response,
    unsigned long response_len,
    const uint8_t* native_finality_proof_chain_json,
    unsigned long native_finality_proof_chain_json_len,
    const uint8_t* expected_network_id,
    unsigned long expected_network_id_len,
    const uint8_t* expected_chain_utf8,
    unsigned long expected_chain_utf8_len,
    const uint8_t* trusted_checkpoint,
    unsigned long trusted_checkpoint_len,
    const uint8_t* original_signed_transaction,
    unsigned long original_signed_transaction_len,
    uint8_t** out_row,
    unsigned long* out_row_len,
    uint8_t* out_output_hash_32,
    uint8_t* out_block_hash_32,
    uint64_t* out_block_height,
    uint8_t* out_result_ok,
    uint8_t** out_checkpoint,
    unsigned long* out_checkpoint_len);

// Exact committed-row decoder returning an *untrusted routing hint* for locating
// the carrier among consecutive native finality proofs. Status 0 means one matching
// row and writes its block hash; status 1 means a canonical empty committed-row
// page and leaves output zeroed; -508 rejects malformed, foreign, multirow or
// wrong-transaction evidence. A status-0 hint never authenticates the block or
// output: verify it with connect_norito_verify_committed_transaction_inclusion_v1.
int32_t connect_norito_committed_transaction_candidate_block_hash_v1(
    const uint8_t* response,
    unsigned long response_len,
    const uint8_t* expected_transaction_hash,
    unsigned long expected_transaction_hash_len,
    uint8_t* out_block_hash_32);

// Build the sole current wallet-self committed-transaction read: signed
// FindTransactions with canonical AND(authority_eq, entry_eq), default selector
// and params, a caller-supplied unique 32-byte nonce, and fixed 100-second TTL.
// The external Ed25519 signer signs the returned exact 32-byte payload hash.
// Both calls must receive identical arguments. Finalization also takes the
// authority's 32-byte Ed25519 public key, which the signed query carries as its
// single-key witness: it must control the authority, and the signature is
// verified under it. The signed query is versioned Norito for one
// POST /v1/query; Torii nonce replay rules prohibit retry.
int32_t connect_norito_committed_transaction_query_payload_hash_v1(
    const uint8_t* network_id,
    unsigned long network_id_len,
    const uint8_t* authority_utf8,
    unsigned long authority_utf8_len,
    const uint8_t* transaction_hash,
    unsigned long transaction_hash_len,
    uint64_t creation_time_ms,
    const uint8_t* nonce_32,
    unsigned long nonce_len,
    uint8_t* out_payload_hash_32);

int32_t connect_norito_committed_transaction_query_finalize_with_authority_key_v1(
    const uint8_t* network_id,
    unsigned long network_id_len,
    const uint8_t* authority_utf8,
    unsigned long authority_utf8_len,
    const uint8_t* transaction_hash,
    unsigned long transaction_hash_len,
    uint64_t creation_time_ms,
    const uint8_t* nonce_32,
    unsigned long nonce_len,
    const uint8_t* authority_public_key_32,
    unsigned long authority_public_key_len,
    const uint8_t* signature_64,
    unsigned long signature_len,
    uint8_t** out_signed_query,
    unsigned long* out_signed_query_len);

// ---------------- Detached transaction verification ----------------

// Accepts only exact canonical versioned SignedTransaction bytes with a
// single-key Ed25519 authority, one primary signature slot, no nonce, no proof
// attachments, no multisig bundle, and exactly one supported executable:
// ContractCall or one numeric asset Transfer instruction. Returns compact,
// key-sorted JSON using schema iroha.detached_transaction_scaffold.v1.
int32_t connect_norito_detached_transaction_scaffold_inspect_v1(
    const uint8_t* tx,
    unsigned long tx_len,
    uint8_t** out_json,
    unsigned long* out_json_len);

// Re-validates the exact scaffold, binds the canonical 32-byte Ed25519 public
// key to its authority, admits and verifies the exact 64-byte signature over
// the payload signing hash, and returns canonical versioned signed transaction
// bytes plus iroha.detached_transaction_finalization.v1 JSON. All outputs are
// cleared on failure and must be released with connect_norito_free on success.
int32_t connect_norito_detached_transaction_scaffold_finalize_ed25519_v1(
    const uint8_t* tx,
    unsigned long tx_len,
    const uint8_t* public_key,
    unsigned long public_key_len,
    const uint8_t* signature,
    unsigned long signature_len,
    uint8_t** out_signed_tx,
    unsigned long* out_signed_tx_len,
    uint8_t** out_json,
    unsigned long* out_json_len);

// Parses the exact typed sponsored-onboarding plan-body JSON and returns its
// bare canonical Norito V1 bytes. The output is cleared on failure and must be
// released with connect_norito_free on success.
int32_t connect_norito_encode_account_onboarding_plan_body_v1(
    const uint8_t* json,
    unsigned long json_len,
    uint8_t** out_body,
    unsigned long* out_body_len);

// Decodes one alias instruction through the Rust instruction registry under
// its exact stable wire ID, then returns the complete canonical Norito frame
// and a typed JSON envelope. Both outputs are cleared on failure and must be
// released with connect_norito_free on success.
int32_t connect_norito_alias_instruction_round_trip_v1(
    const uint8_t* wire_id,
    unsigned long wire_id_len,
    const uint8_t* framed_payload,
    unsigned long framed_payload_len,
    uint8_t** out_framed_payload,
    unsigned long* out_framed_payload_len,
    uint8_t** out_json,
    unsigned long* out_json_len);

// Strictly parses one complete JSON value (duplicates and trailing input are
// rejected), returns compact key-sorted Norito JSON, and writes its 32-byte
// BLAKE3 digest. A zero-length input intentionally maps to empty canonical
// bytes and BLAKE3(empty). out_hash_len must be exactly 32.
int32_t connect_norito_canonical_json_blake3_v1(
    const uint8_t* json,
    unsigned long json_len,
    uint8_t** out_canonical_json,
    unsigned long* out_canonical_json_len,
    uint8_t* out_hash,
    unsigned long out_hash_len);

// Encodes POST /v1/validation-fee/policy/current/proof from one independently
// selected complete canonical native checkpoint. Its height is derived locally.
int32_t connect_norito_validation_fee_current_policy_proof_request_v1(
    const uint8_t* trusted_checkpoint,
    unsigned long trusted_checkpoint_len,
    uint8_t** out_request,
    unsigned long* out_request_len);

// Verifies native finality, ordinary writes, registry and immutable network/policy
// bindings. Returns projection JSON and the promoted canonical native checkpoint.
// Persist the pair atomically before paging. Outputs must be distinct, are both
// cleared on failure, and each must be freed with connect_norito_free on success.
int32_t connect_norito_validation_fee_current_policy_proof_verify_v1(
    const uint8_t* proof_norito,
    unsigned long proof_norito_len,
    const uint8_t* network_id,
    unsigned long network_id_len,
    const uint8_t* policy_chain_genesis_hash,
    unsigned long policy_chain_genesis_hash_len,
    const uint8_t* trusted_checkpoint,
    unsigned long trusted_checkpoint_len,
    uint8_t** out_projection_json,
    unsigned long* out_projection_json_len,
    uint8_t** out_promoted_checkpoint,
    unsigned long* out_promoted_checkpoint_len);

// Native retail fee codec. Output is cleared on failure; release successful
// output with connect_norito_free. Invalid input returns -506. These codecs do
// not replace policy finality verification or ledger assessment admission.
// Typed request JSON -> 32 raw intent hash bytes (at most 262144 input bytes).
/* Derive native multisig occurrence from exact network/account/nonce JSON. */
int32_t connect_norito_multisig_proposal_id(
    const uint8_t *input_ptr, unsigned long input_len,
    uint8_t **out_ptr, unsigned long *out_len);

int32_t connect_norito_retail_fee_intent_hash_v1(
    const uint8_t* input, unsigned long input_len,
    uint8_t** output, unsigned long* output_len);

// Typed assessment JSON -> canonical TRACE marker UTF-8 (4096-byte input/output bounds).
int32_t connect_norito_retail_fee_assessment_marker_v1(
    const uint8_t* input, unsigned long input_len,
    uint8_t** output, unsigned long* output_len);

// Canonical marker UTF-8 -> typed assessment JSON (4096-byte input/output bounds).
int32_t connect_norito_retail_fee_assessment_decode_v1(
    const uint8_t* input, unsigned long input_len,
    uint8_t** output, unsigned long* output_len);

// Verifies the complete typed committee proof view, including all manifest,
// statement, delta, approval, availability, roster-PoP, and network bindings.
// expected_network_id and requested_payload_digest must each contain exactly
// 32 bytes. The response is bounded to 32 MiB and no restricted bytes are
// returned. Zero means success; failures use the single redacted -507 code.
int32_t connect_norito_private_settlement_committee_proof_response_verify_v1(
    const uint8_t* response_json,
    unsigned long response_json_len,
    const uint8_t* expected_network_id,
    unsigned long expected_network_id_len,
    const uint8_t* requested_payload_digest,
    unsigned long requested_payload_digest_len);

// Verify a retained proof against its exact POST request, network and leg digest.
// Request JSON is bounded to 12 MiB, response JSON to 32 MiB. Returns 0 or -507.
int32_t connect_norito_private_settlement_retained_proof_response_verify_v1(
    const uint8_t* response_json, unsigned long response_json_len,
    const uint8_t* request_json, unsigned long request_json_len,
    const uint8_t* expected_network_id, unsigned long expected_network_id_len,
    const uint8_t* requested_payload_digest, unsigned long requested_payload_digest_len);

// Verify a retained capsule against its exact POST request, network and leg digest.
// Request JSON is bounded to 12 MiB, response JSON to 32 MiB. Returns 0 or -507.
int32_t connect_norito_private_settlement_retained_capsule_response_verify_v1(
    const uint8_t* response_json, unsigned long response_json_len,
    const uint8_t* request_json, unsigned long request_json_len,
    const uint8_t* expected_network_id, unsigned long expected_network_id_len,
    const uint8_t* requested_payload_digest, unsigned long requested_payload_digest_len);

// Verifies one exact policy-bearing auditor capsule POST request and its
// response, including responder attestation, governed auditor signing-key
// membership, request-policy equality, and consensus/auditor key separation.
// The request is bounded to 1 MiB and the response to 32 MiB. No plaintext is
// decrypted or returned by this verifier.
int32_t connect_norito_private_settlement_auditor_capsule_response_verify_with_request_v1(
    const uint8_t* response_json,
    unsigned long response_json_len,
    const uint8_t* request_json,
    unsigned long request_json_len,
    const uint8_t* expected_network_id,
    unsigned long expected_network_id_len,
    const uint8_t* requested_payload_digest,
    unsigned long requested_payload_digest_len,
    const char* auditor_signing_key,
    unsigned long auditor_signing_key_len);

// Verifies the exact signed auditor approval request and its typed responder
// acknowledgement. The request is bounded to 1 MiB and the response to
// 32 MiB; no request, response, or restricted capsule bytes are returned.
int32_t connect_norito_private_settlement_audit_approval_response_verify_v1(
    const uint8_t* response_json,
    unsigned long response_json_len,
    const uint8_t* request_json,
    unsigned long request_json_len,
    const uint8_t* expected_network_id,
    unsigned long expected_network_id_len,
    const uint8_t* requested_payload_digest,
    unsigned long requested_payload_digest_len,
    const char* auditor_signing_key,
    unsigned long auditor_signing_key_len);

// Writes the exact purpose-domain bytes that begin every approval signing
// preimage this bridge verifies and returns their length (59). Returns -507
// without writing when `out` is null or `out_capacity` is too small. Wrappers
// compare the bytes with their own constant and refuse a bridge that lacks
// this export or reports other bytes.
int32_t connect_norito_private_settlement_audit_approval_signature_domain_v1(
    uint8_t* out,
    unsigned long out_capacity);

// ---------------- Chain discriminant helpers ----------------
// Thread-scoped overrides must be exited on the same thread and in LIFO order.
// enter returns zero on failure; exit returns zero on success and -1 on misuse.
uint64_t connect_norito_chain_discriminant_scope_enter(uint16_t discriminant);
int32_t connect_norito_chain_discriminant_scope_exit(uint64_t token);

// ---------------- Canonical domain identity ----------------
// Require exact native-canonical ASCII domain.dataspace text (maximum 127 bytes).
// No normalization is performed. Returns 0 when valid, 1 when invalid, -1 for
// null input, -2 for invalid UTF-8, and -3 for a native panic. Lengths outside
// 1..127 are rejected before input is read. No output allocation is returned.
int32_t connect_norito_domain_id_validate_v1(const char* input, unsigned long input_len);

// ---------------- Canonical Name identity ----------------
// Require exact native-canonical UTF-8 Name text under the pinned NFC profile.
// No normalization is performed. Returns 0 when valid, 1 when invalid, -1 for
// null input, -2 for invalid UTF-8, and -3 for a native panic. Lengths outside
// 1..255 are rejected before input is read. No output allocation is returned.
// Native consumers must admit this export explicitly, not by ABI version alone.
int32_t connect_norito_name_validate_v1(const char* input, unsigned long input_len);

// ---------------- Account address helpers ----------------
int32_t connect_norito_account_address_parse(
    const char* input,
    unsigned long input_len,
    uint16_t expected_prefix,
    uint8_t expected_prefix_present,
    uint8_t** out_canonical_ptr,
    unsigned long* out_canonical_len,
    uint16_t* out_network_prefix,
    uint8_t** out_error_json_ptr,
    unsigned long* out_error_json_len);

int32_t connect_norito_account_address_render(
    const uint8_t* canonical_ptr,
    unsigned long canonical_len,
    uint16_t network_prefix,
    uint8_t** out_canonical_hex_ptr,
    unsigned long* out_canonical_hex_len,
    uint8_t** out_i105_ptr,
    unsigned long* out_i105_len,
    uint8_t** out_error_json_ptr,
    unsigned long* out_error_json_len);

// Admit one account controller key without building an account: curve_id is
// the account curve identifier, key the algorithm's canonical public-key bytes.
// Returns 0 when admitted, -1 for a null key, and otherwise -200 with the
// account-address error JSON object in out_error_json (free it with
// connect_norito_free). This replaces validating a key by building an account.
int32_t connect_norito_account_public_key_admit_v1(uint8_t curve_id, const uint8_t* key, unsigned long key_len, uint8_t** out_error_json_ptr, unsigned long* out_error_json_len);

// ---------------- Ciphertext frame ----------------
int32_t connect_norito_encode_ciphertext_frame(
    const uint8_t* sid, uint8_t dir, uint64_t seq,
    const uint8_t* aead, unsigned long aead_len,
    uint8_t** out_ptr, unsigned long* out_len);

int32_t connect_norito_decode_ciphertext_frame(
    const uint8_t* inp, unsigned long inp_len,
    uint8_t* out_sid, uint8_t* out_dir, uint64_t* out_seq,
    uint8_t** out_aead_ptr, unsigned long* out_aead_len);

// ---------------- Privacy compiled-profile native FFI ----------------
// Output buffers are Norito V1 archives allocated by the bridge and must be
// released with `iroha_privacy_free_buffer`, which zeroizes privacy output
// memory before release.
// The catalog describes only profiles compiled into this binary. It contains
// no committed height, consensus policy, or protocol policy. Fetch a fresh
// PrivacyExact12CapabilityManifestV1 from live Torii before checking whether
// the selected protocol/profile and effective limits permit proof submission.
typedef enum iroha_privacy_compiled_profile_catalog_validation_status_v1 {
    IROHA_PRIVACY_COMPILED_PROFILE_CATALOG_VALID_V1 = 0,
    IROHA_PRIVACY_COMPILED_PROFILE_CATALOG_NULL_POINTER_V1 = 1,
    IROHA_PRIVACY_COMPILED_PROFILE_CATALOG_EMPTY_V1 = 2,
    IROHA_PRIVACY_COMPILED_PROFILE_CATALOG_ARCHIVE_TOO_LARGE_V1 = 3,
    IROHA_PRIVACY_COMPILED_PROFILE_CATALOG_DECODE_RESOURCE_LIMIT_V1 = 4,
    IROHA_PRIVACY_COMPILED_PROFILE_CATALOG_SCHEMA_MISMATCH_V1 = 5,
    IROHA_PRIVACY_COMPILED_PROFILE_CATALOG_NON_CANONICAL_V1 = 6,
    IROHA_PRIVACY_COMPILED_PROFILE_CATALOG_MALFORMED_ARCHIVE_V1 = 7,
    IROHA_PRIVACY_COMPILED_PROFILE_CATALOG_INVALID_CATALOG_V1 = 8
} iroha_privacy_compiled_profile_catalog_validation_status_v1;

int32_t iroha_privacy_compiled_profile_catalog_v1(
    uint8_t** out_ptr,
    unsigned long* out_len);

int32_t iroha_privacy_validate_compiled_profile_catalog_v1(
    const uint8_t* archive_ptr,
    unsigned long archive_len);

// Authoritative canonical profile/policy validation. Only zero accepts.
// The caller separately authenticates Torii and the exact selected network/profile.
// Release, audit, registration and activation records do not enable an implementation.
typedef enum iroha_privacy_exact12_capability_validation_status_v1 {
    IROHA_PRIVACY_EXACT12_CAPABILITY_VALID_V1 = 0,
    IROHA_PRIVACY_EXACT12_CAPABILITY_NULL_POINTER_V1 = 1,
    IROHA_PRIVACY_EXACT12_CAPABILITY_EMPTY_V1 = 2,
    IROHA_PRIVACY_EXACT12_CAPABILITY_ARCHIVE_TOO_LARGE_V1 = 3,
    IROHA_PRIVACY_EXACT12_CAPABILITY_DECODE_RESOURCE_LIMIT_V1 = 4,
    IROHA_PRIVACY_EXACT12_CAPABILITY_SCHEMA_MISMATCH_V1 = 5,
    IROHA_PRIVACY_EXACT12_CAPABILITY_NON_CANONICAL_V1 = 6,
    IROHA_PRIVACY_EXACT12_CAPABILITY_MALFORMED_ARCHIVE_V1 = 7,
    IROHA_PRIVACY_EXACT12_CAPABILITY_INVALID_MANIFEST_V1 = 8
} iroha_privacy_exact12_capability_validation_status_v1;

int32_t iroha_privacy_validate_exact12_capability_manifest_v1(
    const uint8_t* archive_ptr,
    unsigned long archive_len);

// Canonical construction-time profile, expected-network and effective resource-limit
// validation shared with JNI. Zero accepts construction; proof cryptography and execution
// authorization remain separate obligations. Pointers are borrowed only for this call.
int32_t iroha_privacy_validate_exact12_submit_proof_construction_v1(
    const uint8_t* manifest_ptr,
    unsigned long manifest_len,
    uint32_t protocol_index,
    const uint8_t* instruction_ptr,
    unsigned long instruction_len,
    const uint8_t* expected_network_ptr,
    unsigned long expected_network_len);

// Complete Rust-derived canonical bytes through signed-transaction and hash
// layers for all twelve first-release rows. The archive is accepted only when
// it is byte-identical to the bundle compiled from the typed Rust fixtures.
typedef enum iroha_privacy_exact12_fixture_validation_status_v1 {
    IROHA_PRIVACY_EXACT12_FIXTURE_VALID_V1 = 0,
    IROHA_PRIVACY_EXACT12_FIXTURE_NULL_POINTER_V1 = 1,
    IROHA_PRIVACY_EXACT12_FIXTURE_EMPTY_V1 = 2,
    IROHA_PRIVACY_EXACT12_FIXTURE_ARCHIVE_TOO_LARGE_V1 = 3,
    IROHA_PRIVACY_EXACT12_FIXTURE_DECODE_RESOURCE_LIMIT_V1 = 4,
    IROHA_PRIVACY_EXACT12_FIXTURE_SCHEMA_MISMATCH_V1 = 5,
    IROHA_PRIVACY_EXACT12_FIXTURE_NON_CANONICAL_V1 = 6,
    IROHA_PRIVACY_EXACT12_FIXTURE_MALFORMED_ARCHIVE_V1 = 7,
    IROHA_PRIVACY_EXACT12_FIXTURE_INVALID_BUNDLE_V1 = 8
} iroha_privacy_exact12_fixture_validation_status_v1;

int32_t iroha_privacy_exact12_fixture_bundle_v1(
    uint8_t** out_ptr,
    unsigned long* out_len);

int32_t iroha_privacy_validate_exact12_fixture_bundle_v1(
    const uint8_t* archive_ptr,
    unsigned long archive_len);

void iroha_privacy_free_buffer(uint8_t* ptr);

// ---------------- X.509 public ownership-signing preparation ----------------
// Input is canonical Norito PrivacyStatementV1 with the X.509 variant, <=262144 bytes.
// Success returns the exact public message and its 32-byte SHA-256 digest. Message
// signers hash the message once; prehash signers use the digest. Normalize the
// resulting P-256 signature to low-s fixed 64-byte r || s for witness construction.
// No subject key enters this API. This does not authenticate State, prove, pair
// a host, submit a transaction, or establish network readiness.
// Free BOTH output buffers with iroha_privacy_free_buffer. Every failure sets
// both outputs to null/zero. Output destinations must be writable and disjoint.
// Status: 0 success; -1 null pointer; -2 empty; -3 oversized; -4 noncanonical,
// malformed or wrong-schema frame; -5 wrong protocol; -6 preparation failure;
// -10 allocation failure; -100 internal failure.
#define IROHA_ZK_X509_SIGNING_STATEMENT_MAX_BYTES_V1 262144UL
int32_t connect_norito_zk_x509_prepare_ownership_signing_v1(
    const uint8_t* statement_ptr,
    unsigned long statement_len,
    uint8_t** out_message,
    unsigned long* out_message_len,
    uint8_t** out_digest,
    unsigned long* out_digest_len);


// ---------------- Opaque direct X509 transaction owner ----------------
// Revision 1 in ABI 31. Manifest, empty ordinary TransactionPayload and dedicated
// SubmitPrivacyZkX509CertificateV1 are canonical Norito frames; network is 32 bytes.
// Caller must authenticate manifest origin separately (for example sealed HTTPS
// admission). Native code enforces current selected local profile, exact network,
// governed context, original authority and one Proof/ActionProof occurrence.
// The handle never repeats. Close prevents new calls; accepted calls retain ownership.
// Projections: 0 ordered-intent digest, 1 action digest, 2 canonical ActionStatementV1,
// 3 canonical tagged PrivacyStatementV1. They cannot replace retained source.
// Sign takes only handle, 32-byte Ed25519 seed and raw credential-proof container.
// Output is canonical versioned SignedTransaction. Free every output with
// iroha_privacy_free_buffer. Errors clear writable outputs; pointers must be valid
// for their lengths and output destinations must be writable and disjoint.
// Status: 0 success; -1 invalid input; -2 invalid/stale handle; -3 resource;
// -4 canonical archive; -5 network; -6 authority; -7 original source; -8 policy;
// -9 proof container; -11 local tuple; -20 engine unavailable; -21 initialization;
// -22 conflicting schema id; -23 missing schema reference;
// -24 JointSecurityReductionIncomplete; -100 internal error.
int32_t connect_norito_zk_x509_transaction_prepare_v1(
    const uint8_t* network, unsigned long network_len,
    const uint8_t* manifest, unsigned long manifest_len,
    const uint8_t* payload, unsigned long payload_len,
    const uint8_t* request, unsigned long request_len, uint64_t* out_handle);
int32_t connect_norito_zk_x509_transaction_projection_v1(uint64_t handle, uint32_t kind,
    uint8_t** out, unsigned long* out_len);
int32_t connect_norito_zk_x509_transaction_sign_v1(uint64_t handle,
    const uint8_t* seed, unsigned long seed_len, const uint8_t* proof, unsigned long proof_len,
    uint8_t** out, unsigned long* out_len);
int32_t connect_norito_zk_x509_transaction_close_v1(uint64_t handle);

// ---------------- Envelope helpers ----------------
int32_t connect_norito_encode_envelope_sign_request_tx(
    uint64_t seq,
    const uint8_t* tx, unsigned long tx_len,
    uint8_t** out_ptr, unsigned long* out_len);

int32_t connect_norito_encode_envelope_sign_request_raw(
    uint64_t seq,
    const uint8_t* tag, unsigned long tag_len,
    const uint8_t* bytes, unsigned long bytes_len,
    uint8_t** out_ptr, unsigned long* out_len);

// Encode the current signature algorithm and its exact signature bytes.
int32_t connect_norito_encode_envelope_sign_result_ok_with_alg(
    uint64_t seq,
    const char* alg_ptr, unsigned long alg_len,
    const uint8_t* sig_ptr, unsigned long sig_len,
    uint8_t** out_ptr, unsigned long* out_len);

int32_t connect_norito_encode_envelope_sign_result_err(
    uint64_t seq,
    const uint8_t* code, unsigned long code_len,
    const uint8_t* message, unsigned long message_len,
    uint8_t** out_ptr, unsigned long* out_len);

// ---------------- Signing helpers ----------------
int32_t connect_norito_public_key_from_private(
    uint8_t algorithm_code,
    const uint8_t* private_key_ptr,
    unsigned long private_key_len,
    uint8_t** out_public_key_ptr,
    unsigned long* out_public_key_len);

// connect_norito_free does not clear memory. Before you free *out_private_key_ptr,
// overwrite its *out_private_key_len bytes with a call that the compiler cannot
// remove, such as memset_s or explicit_bzero.
int32_t connect_norito_keypair_from_seed(
    uint8_t algorithm_code,
    const uint8_t* seed_ptr,
    unsigned long seed_len,
    uint8_t** out_private_key_ptr,
    unsigned long* out_private_key_len,
    uint8_t** out_public_key_ptr,
    unsigned long* out_public_key_len);

int32_t connect_norito_sign_detached(
    uint8_t algorithm_code,
    const uint8_t* private_key_ptr,
    unsigned long private_key_len,
    const uint8_t* message_ptr,
    unsigned long message_len,
    uint8_t** out_signature_ptr,
    unsigned long* out_signature_len);

int32_t connect_norito_verify_detached(
    uint8_t algorithm_code,
    const uint8_t* public_key_ptr,
    unsigned long public_key_len,
    const uint8_t* message_ptr,
    unsigned long message_len,
    const uint8_t* signature_ptr,
    unsigned long signature_len,
    uint8_t* out_valid);

// ---------------- Secp256k1 helpers ----------------
int32_t connect_norito_secp256k1_public_key(
    const uint8_t* private_key,
    unsigned long private_key_len,
    uint8_t* out_public_key,
    unsigned long out_public_key_len);

int32_t connect_norito_secp256k1_sign(
    const uint8_t* private_key,
    unsigned long private_key_len,
    const uint8_t* message,
    unsigned long message_len,
    uint8_t* out_signature,
    unsigned long out_signature_len);

int32_t connect_norito_secp256k1_verify(
    const uint8_t* public_key,
    unsigned long public_key_len,
    const uint8_t* message,
    unsigned long message_len,
    const uint8_t* signature,
    unsigned long signature_len);

// ---------------- SM2 helpers ----------------
int32_t connect_norito_sm2_default_distid(
    uint8_t** out_ptr,
    unsigned long* out_len);

int32_t connect_norito_sm2_keypair_from_seed(
    const char* distid,
    unsigned long distid_len,
    const uint8_t* seed,
    unsigned long seed_len,
    uint8_t* out_private,
    unsigned long out_private_len,
    uint8_t* out_public,
    unsigned long out_public_len);

int32_t connect_norito_sm2_sign(
    const char* distid,
    unsigned long distid_len,
    const uint8_t* private_key,
    unsigned long private_key_len,
    const uint8_t* message,
    unsigned long message_len,
    uint8_t* out_signature,
    unsigned long out_signature_len);

int32_t connect_norito_sm2_verify(
    const char* distid,
    unsigned long distid_len,
    const uint8_t* public_key,
    unsigned long public_key_len,
    const uint8_t* message,
    unsigned long message_len,
    const uint8_t* signature,
    unsigned long signature_len);

int32_t connect_norito_sm2_public_key_prefixed(
    const char* distid,
    unsigned long distid_len,
    const uint8_t* public_key,
    unsigned long public_key_len,
    uint8_t** out_ptr,
    unsigned long* out_len);

int32_t connect_norito_sm2_public_key_multihash(
    const char* distid,
    unsigned long distid_len,
    const uint8_t* public_key,
    unsigned long public_key_len,
    uint8_t** out_ptr,
    unsigned long* out_len);

int32_t connect_norito_sm2_compute_za(
    const char* distid,
    unsigned long distid_len,
    const uint8_t* public_key,
    unsigned long public_key_len,
    uint8_t* out_za,
    unsigned long out_za_len);

// ---------------- SoraFS helpers ----------------
int32_t connect_norito_sorafs_reference_validate_orderbook_json(
    uint32_t kind,
    const uint8_t* bytes_ptr,
    unsigned long bytes_len,
    const uint8_t* label_ptr,
    unsigned long label_len,
    uint64_t generated_at,
    uint8_t** out_json_ptr,
    unsigned long* out_json_len);

int32_t connect_norito_sorafs_reference_validate_pop_json(
    uint32_t kind,
    const uint8_t* bytes_ptr,
    unsigned long bytes_len,
    const uint8_t* label_ptr,
    unsigned long label_len,
    uint64_t generated_at,
    uint8_t** out_json_ptr,
    unsigned long* out_json_len);

int32_t connect_norito_sorafs_reference_validate_hedging_json(
    uint32_t kind,
    const uint8_t* bytes_ptr,
    unsigned long bytes_len,
    const uint8_t* label_ptr,
    unsigned long label_len,
    uint64_t generated_at,
    uint8_t** out_json_ptr,
    unsigned long* out_json_len);

// Validates one canonical appeal-finance CancelAssetLock V1 payload and
// returns ValidationOutcomeV1 JSON. The output must be released with
// connect_norito_free.
int32_t connect_norito_sorafs_reference_validate_appeal_finance_cancel_asset_lock_json(
    const uint8_t* bytes_ptr,
    unsigned long bytes_len,
    const uint8_t* label_ptr,
    unsigned long label_len,
    uint64_t generated_at,
    uint8_t** out_json_ptr,
    unsigned long* out_json_len);

// Validates a bounded heterogeneous fixture bundle and all supported
// manifest/provider/proof/orderbook cross-links. The output must be released
// with connect_norito_free.
int32_t connect_norito_sorafs_reference_validate_bundle_json(
    const ConnectNoritoSorafsReferenceBundlePayload* payloads_ptr,
    size_t payloads_len,
    uint64_t now,
    uint64_t generated_at,
    uint8_t** out_json_ptr,
    size_t* out_json_len);

// Validates one GovernanceLogNodeV1 against its required exact 32-byte CID and
// returns ValidationOutcomeV1 JSON. The output must be released with
// connect_norito_free.
int32_t connect_norito_sorafs_reference_validate_governance_json(
    const uint8_t* bytes_ptr,
    size_t bytes_len,
    const uint8_t* label_ptr,
    size_t label_len,
    const uint8_t* expected_node_cid_ptr,
    size_t expected_node_cid_len,
    uint64_t generated_at,
    uint8_t** out_json_ptr,
    size_t* out_json_len);

// Validates one GovernanceDagBlockV1 and returns ValidationOutcomeV1 JSON.
// expected_block_cid must be empty or exactly 32 bytes.
// The output must be released with connect_norito_free.
int32_t connect_norito_sorafs_reference_validate_governance_dag_block_json(
    const uint8_t* bytes_ptr,
    size_t bytes_len,
    const uint8_t* label_ptr,
    size_t label_len,
    const uint8_t* expected_block_cid_ptr,
    size_t expected_block_cid_len,
    uint64_t generated_at,
    uint8_t** out_json_ptr,
    size_t* out_json_len);

// Validates a signed GovernanceDagHeadV1 against an ordered root history or
// exact checkpoint-anchored tail (at most 64 supplied blocks).
// The output must be released with connect_norito_free.
int32_t connect_norito_sorafs_reference_validate_governance_dag_head_chain_json(
    const uint8_t* head_ptr,
    size_t head_len,
    const uint8_t* head_label_ptr,
    size_t head_label_len,
    const ConnectNoritoSorafsReferenceInput* blocks_ptr,
    size_t blocks_len,
    uint64_t generated_at,
    uint8_t** out_json_ptr,
    size_t* out_json_len);

int32_t connect_norito_sorafs_reference_sign_orderbook_payload(
    uint32_t kind,
    const uint8_t* bytes_ptr,
    unsigned long bytes_len,
    const uint8_t* private_key_ptr,
    unsigned long private_key_len,
    uint8_t** out_signed_ptr,
    unsigned long* out_signed_len);

int32_t connect_norito_sorafs_reference_derive_orderbook_order_id(
    const uint8_t* owner_account_ptr,
    unsigned long owner_account_len,
    uint64_t nonce,
    uint8_t* out_order_id_ptr,
    unsigned long out_order_id_len);

int32_t connect_norito_sorafs_reference_build_signed_orderbook_order_request(
    const uint8_t* order_id_ptr,
    unsigned long order_id_len,
    uint32_t side,
    uint32_t tier,
    const uint8_t* price_per_gib_ptr,
    unsigned long price_per_gib_len,
    uint64_t quantity_gib,
    uint64_t remaining_gib,
    const uint8_t* owner_account_ptr,
    unsigned long owner_account_len,
    const uint8_t* provider_id_ptr,
    unsigned long provider_id_len,
    uint64_t expiry_unix,
    uint64_t nonce,
    uint32_t maker_fee_bps,
    uint32_t taker_fee_bps,
    const uint8_t* private_key_ptr,
    unsigned long private_key_len,
    uint8_t** out_signed_ptr,
    unsigned long* out_signed_len);

int32_t connect_norito_sorafs_reference_build_signed_orderbook_order_cancel(
    const uint8_t* order_id_ptr,
    unsigned long order_id_len,
    const uint8_t* owner_account_ptr,
    unsigned long owner_account_len,
    uint32_t reason,
    uint64_t nonce,
    const uint8_t* private_key_ptr,
    unsigned long private_key_len,
    uint8_t** out_signed_ptr,
    unsigned long* out_signed_len);

int32_t connect_norito_sorafs_reference_build_signed_orderbook_settlement_receipt(
    const uint8_t* receipt_id_ptr,
    unsigned long receipt_id_len,
    const uint8_t* channel_id_ptr,
    unsigned long channel_id_len,
    const uint8_t* trade_id_ptr,
    unsigned long trade_id_len,
    uint64_t range_start,
    uint64_t range_end,
    const uint8_t* chunk_hash_ptr,
    unsigned long chunk_hash_len,
    uint64_t bytes_delivered,
    const uint8_t* xor_debited_ptr,
    unsigned long xor_debited_len,
    const uint8_t* provider_credit_ptr,
    unsigned long provider_credit_len,
    const uint8_t* fee_amount_ptr,
    unsigned long fee_amount_len,
    uint64_t issued_at_unix,
    const uint8_t* private_key_ptr,
    unsigned long private_key_len,
    uint8_t** out_signed_ptr,
    unsigned long* out_signed_len);

int32_t connect_norito_sorafs_reference_validate_pdp_payload_json(
    uint32_t kind,
    const uint8_t* bytes_ptr,
    unsigned long bytes_len,
    const uint8_t* label_ptr,
    unsigned long label_len,
    uint64_t generated_at,
    uint8_t** out_json_ptr,
    unsigned long* out_json_len);

int32_t connect_norito_sorafs_reference_validate_pdp_commitment_challenge_json(
    const uint8_t* commitment_ptr,
    unsigned long commitment_len,
    const uint8_t* commitment_label_ptr,
    unsigned long commitment_label_len,
    const uint8_t* challenge_ptr,
    unsigned long challenge_len,
    const uint8_t* challenge_label_ptr,
    unsigned long challenge_label_len,
    uint64_t generated_at,
    uint8_t** out_json_ptr,
    unsigned long* out_json_len);

int32_t connect_norito_sorafs_reference_validate_pdp_challenge_proof_json(
    const uint8_t* challenge_ptr,
    unsigned long challenge_len,
    const uint8_t* challenge_label_ptr,
    unsigned long challenge_label_len,
    const uint8_t* proof_ptr,
    unsigned long proof_len,
    const uint8_t* proof_label_ptr,
    unsigned long proof_label_len,
    uint64_t generated_at,
    uint8_t** out_json_ptr,
    unsigned long* out_json_len);

int32_t connect_norito_sorafs_reference_validate_pdp_bundle_json(
    const uint8_t* commitment_ptr,
    unsigned long commitment_len,
    const uint8_t* commitment_label_ptr,
    unsigned long commitment_label_len,
    const uint8_t* challenge_ptr,
    unsigned long challenge_len,
    const uint8_t* challenge_label_ptr,
    unsigned long challenge_label_len,
    const uint8_t* proof_ptr,
    unsigned long proof_len,
    const uint8_t* proof_label_ptr,
    unsigned long proof_label_len,
    uint64_t generated_at,
    uint8_t** out_json_ptr,
    unsigned long* out_json_len);

int32_t connect_norito_sorafs_local_fetch(
    const char* plan_json,
    unsigned long plan_len,
    const char* providers_json,
    unsigned long providers_len,
    const char* options_json,
    unsigned long options_len,
    uint8_t** out_payload_ptr,
    unsigned long* out_payload_len,
    uint8_t** out_report_ptr,
    unsigned long* out_report_len);

// ---------------- DA proof helpers ----------------
int32_t connect_norito_da_proof_summary(
    const uint8_t* manifest_ptr,
    unsigned long manifest_len,
    const uint8_t* payload_ptr,
    unsigned long payload_len,
    unsigned long sample_count,
    uint64_t sample_seed,
    const unsigned long* leaf_indexes_ptr,
    unsigned long leaf_indexes_len,
    uint8_t** out_json_ptr,
    unsigned long* out_json_len);

int32_t connect_norito_encode_envelope_control_close(
    uint64_t seq, uint8_t who, uint16_t code,
    const uint8_t* reason, unsigned long reason_len,
    uint8_t retryable,
    uint8_t** out_ptr, unsigned long* out_len);

// ---------------- Hash helpers ----------------
int32_t connect_norito_blake3_hash(
    const uint8_t* payload_ptr,
    unsigned long payload_len,
    uint8_t** out_digest_ptr,
    unsigned long* out_digest_len);

// ---------------- Confidential-note derivation ----------------
// Confidential wallet prover: local proof generation, never ledger authorization.
// Revision 1; handles never repeat. At most 64 open provers and 64 prepared jobs.
// Status: 0 success; -1 malformed ABI/operation/state; -2 closed/consumed handle;
// -3 resource limit; -10 invalid key; -11 input count; -12 tree capacity;
// -13 path count; -14 path shape; -15 input index; -16 path/index mismatch;
// -17 duplicate input; -18 output count; -19 transfer amounts; -20 input amounts;
// -21 public amount; -22 change; -23 key preparation; -24 proof; -100 internal.
// Create/job_create zero the output handle on failure. Set inputs and outputs
// before exactly one tree-evidence call. Only actual inputs need paths.
// Amounts are unsigned (high << 64) | low. close blocks future job creation;
// existing jobs retain the native key until consumed or job_close. job_prove
// consumes its job on success/error and returns public Norito JSON with keys:
// relation, backend, proof_hex, root_hex, nullifiers_hex, output_commitments_hex.
// Public JSON is capped at 16 MiB, checked before native hexadecimal allocation.
// Relation is confidential_transfer, confidential_full_unshield, or
// confidential_change_unshield. Free JSON output with connect_norito_free.
uint32_t connect_norito_confidential_prover_revision_v1(void);
int32_t connect_norito_confidential_prover_create_v1(const uint8_t* network, unsigned long network_len, const uint8_t* asset, unsigned long asset_len, const uint8_t* key, unsigned long key_len, uint64_t* out_handle);
int32_t connect_norito_confidential_prover_close_v1(uint64_t handle);
int32_t connect_norito_confidential_prover_job_create_v1(uint64_t handle, uint8_t operation, const uint8_t* root, unsigned long root_len, uint64_t amount_low, uint64_t amount_high, uint64_t* out_job);
int32_t connect_norito_confidential_prover_job_input_v1(uint64_t job, uint64_t amount_low, uint64_t amount_high, const uint8_t* rho, unsigned long rho_len, const uint8_t* diversifier, unsigned long diversifier_len, uint64_t leaf_index);
int32_t connect_norito_confidential_prover_job_output_v1(uint64_t job, uint64_t amount_low, uint64_t amount_high, const uint8_t* rho, unsigned long rho_len, const uint8_t* owner, unsigned long owner_len);
int32_t connect_norito_confidential_prover_job_commitments_v1(uint64_t job, const uint8_t* leaves, unsigned long leaves_len);
int32_t connect_norito_confidential_prover_job_paths_v1(uint64_t job, const uint8_t* siblings, unsigned long siblings_len, const uint8_t* directions, unsigned long directions_len);
int32_t connect_norito_confidential_prover_job_prove_v1(uint64_t job, uint8_t** out_json, unsigned long* out_len);
int32_t connect_norito_confidential_prover_job_close_v1(uint64_t job);


// All digests are canonical 32-byte Pasta scalar encodings. Every derivation
// is owned by iroha_core's complete V3 Poseidon permutation; SDK-local
// substitutes are not part of the first-release contract. Caller-owned output
// buffers must be exactly 32 bytes. Zero is success; failures use the common
// bridge codes (-1 null pointer, -2 UTF-8, -11 output length, -15 invalid
// confidential derivation).

uint32_t connect_norito_confidential_note_derivation_revision_v3(void);
int32_t connect_norito_confidential_default_diversifier_v3(
    uint8_t* out_digest_ptr, unsigned long out_digest_len);
int32_t connect_norito_confidential_diversifier_derive_v3(
    const uint8_t* seed_ptr, unsigned long seed_len,
    uint8_t* out_digest_ptr, unsigned long out_digest_len);
int32_t connect_norito_confidential_owner_tag_derive_v3(
    const uint8_t* spend_key_ptr, unsigned long spend_key_len,
    const uint8_t* diversifier_ptr, unsigned long diversifier_len,
    uint8_t* out_digest_ptr, unsigned long out_digest_len);
int32_t connect_norito_confidential_asset_tag_derive_v3(
    const uint8_t* asset_ptr, unsigned long asset_len,
    uint8_t* out_digest_ptr, unsigned long out_digest_len);
int32_t connect_norito_confidential_network_tag_derive_v3(
    const uint8_t* network_id_ptr, unsigned long network_id_len,
    uint8_t* out_digest_ptr, unsigned long out_digest_len);
int32_t connect_norito_confidential_note_commitment_derive_v3(
    const uint8_t* asset_ptr, unsigned long asset_len,
    const uint8_t* amount_ptr, unsigned long amount_len,
    const uint8_t* rho_ptr, unsigned long rho_len,
    const uint8_t* owner_tag_ptr, unsigned long owner_tag_len,
    uint8_t* out_digest_ptr, unsigned long out_digest_len);
int32_t connect_norito_confidential_nullifier_derive_v3(
    const uint8_t* network_id_ptr, unsigned long network_id_len,
    const uint8_t* asset_ptr, unsigned long asset_len,
    const uint8_t* spend_key_ptr, unsigned long spend_key_len,
    const uint8_t* rho_ptr, unsigned long rho_len,
    uint8_t* out_digest_ptr, unsigned long out_digest_len);
// Merkle-path output is root[32] || siblings[16][32] || directions[16].
int32_t connect_norito_confidential_merkle_path_derive_v3(
    const uint8_t* commitments_ptr, unsigned long commitments_len,
    uint64_t leaf_index,
    uint8_t* out_path_ptr, unsigned long out_path_len);
int32_t connect_norito_confidential_merkle_path_verify_v3(
    const uint8_t* commitment_ptr, unsigned long commitment_len,
    uint64_t leaf_index,
    const uint8_t* siblings_ptr, unsigned long siblings_len,
    const uint8_t* directions_ptr, unsigned long directions_len,
    const uint8_t* root_ptr, unsigned long root_len);
// Advance output is final_root[32] || next_zero_root[32] ||
// next_zero_siblings[16][32] || next_zero_directions[16].
int32_t connect_norito_confidential_merkle_path_advance_v3(
    uint64_t leaf_index,
    const uint8_t* siblings_ptr, unsigned long siblings_len,
    const uint8_t* directions_ptr, unsigned long directions_len,
    const uint8_t* root_ptr, unsigned long root_len,
    const uint8_t* commitment_ptr, unsigned long commitment_len,
    uint8_t* out_ptr, unsigned long out_len);

int32_t connect_norito_encode_envelope_control_reject(
    uint64_t seq, uint16_t code,
    const uint8_t* code_id, unsigned long code_id_len,
    const uint8_t* reason, unsigned long reason_len,
    uint8_t** out_ptr, unsigned long* out_len);

int32_t connect_norito_decode_envelope_kind(
    const uint8_t* inp, unsigned long inp_len,
    uint64_t* out_seq, uint16_t* out_kind);

int32_t connect_norito_decode_envelope_json(
    const uint8_t* inp, unsigned long inp_len,
    uint8_t** out_ptr, unsigned long* out_len);

// ---------------- Control decode helpers ----------------
int32_t connect_norito_decode_control_kind(
    const uint8_t* inp, unsigned long inp_len,
    uint8_t* out_sid, uint8_t* out_dir, uint64_t* out_seq, uint16_t* out_kind);

int32_t connect_norito_decode_control_mlkem768_open_key(
    const uint8_t* inp, unsigned long inp_len,
    uint8_t* out_pk, unsigned long out_len);

int32_t connect_norito_decode_control_mlkem768_wallet_ciphertext(
    const uint8_t* inp, unsigned long inp_len,
    uint8_t* out_pk, unsigned long out_len);

int32_t connect_norito_decode_control_approve_account(
    const uint8_t* inp, unsigned long inp_len,
    uint8_t** out_ptr, unsigned long* out_len);

// Return the Approve frame's account public key as one canonical Norito
// PublicKey frame (free with connect_norito_free). The Connect approval exports
// take that key in the same form after account_id; it must control the
// single-key account, and is checked before any signature.
int32_t connect_norito_decode_control_approve_public_key(
    const uint8_t* inp, unsigned long inp_len,
    uint8_t** out_ptr, unsigned long* out_len);

int32_t connect_norito_decode_control_approve_signature_bytes(
    const uint8_t* inp, unsigned long inp_len,
    uint8_t** out_ptr, unsigned long* out_len);

// Return the current wallet signature algorithm label from an Approve frame.
int32_t connect_norito_decode_control_approve_sig_alg(
    const uint8_t* inp_ptr, unsigned long inp_len,
    char** out_alg_ptr, unsigned long* out_alg_len);

int32_t connect_norito_decode_control_approve_account_json(
    const uint8_t* inp, unsigned long inp_len,
    uint8_t** out_ptr, unsigned long* out_len);

int32_t connect_norito_decode_control_close(
    const uint8_t* inp, unsigned long inp_len,
    uint8_t* out_who, uint16_t* out_code, uint8_t* out_retryable,
    uint8_t** out_reason_ptr, unsigned long* out_reason_len);

int32_t connect_norito_decode_control_reject(
    const uint8_t* inp, unsigned long inp_len,
    uint16_t* out_code,
    uint8_t** out_code_id_ptr, unsigned long* out_code_id_len,
    uint8_t** out_reason_ptr, unsigned long* out_reason_len);

int32_t connect_norito_decode_control_ping(
    const uint8_t* inp, unsigned long inp_len,
    uint64_t* out_nonce);

int32_t connect_norito_decode_control_pong(
    const uint8_t* inp, unsigned long inp_len,
    uint64_t* out_nonce);

// ---------------- Permissions/Proof JSON ----------------
int32_t connect_norito_decode_control_open_app_metadata_json(
    const uint8_t* inp, unsigned long inp_len,
    uint8_t** out_ptr, unsigned long* out_len);

int32_t connect_norito_decode_control_open_permissions_json(
    const uint8_t* inp, unsigned long inp_len,
    uint8_t** out_ptr, unsigned long* out_len);

int32_t connect_norito_decode_control_open_network_id(
    const uint8_t* inp, unsigned long inp_len,
    uint8_t** out_ptr, unsigned long* out_len);

int32_t connect_norito_decode_control_approve_permissions_json(
    const uint8_t* inp, unsigned long inp_len,
    uint8_t** out_ptr, unsigned long* out_len);

int32_t connect_norito_decode_control_approve_proof_json(
    const uint8_t* inp, unsigned long inp_len,
    uint8_t** out_ptr, unsigned long* out_len);

// ---------------- Exact Connect identity and approval crypto ----------------
int32_t connect_norito_connect_derive_session_id(
    const uint8_t* network_id, unsigned long network_id_len,
    const uint8_t* app_pk, unsigned long app_pk_len,
    const uint8_t* nonce, unsigned long nonce_len,
    uint8_t* out_sid, unsigned long out_sid_len);

int32_t connect_norito_connect_relay_auth_hash(
    const uint8_t* sid, unsigned long sid_len,
    const char* relay_token, unsigned long relay_token_len,
    uint8_t* out_hash, unsigned long out_hash_len);

int32_t connect_norito_connect_approval_preimage(
    const uint8_t* network_id, unsigned long network_id_len,
    const uint8_t* sid, unsigned long sid_len,
    const uint8_t* app_pk, unsigned long app_pk_len,
    const uint8_t* nonce, unsigned long nonce_len,
    const uint8_t* wallet_ct, unsigned long wallet_ct_len,
    const char* account_id, unsigned long account_id_len,
    const uint8_t* account_public_key, unsigned long account_public_key_len,
    const uint8_t* permissions_json, unsigned long permissions_len,
    const uint8_t* proof_json, unsigned long proof_len,
    const char* relay_token, unsigned long relay_token_len,
    uint8_t** out_ptr, unsigned long* out_len);

int32_t connect_norito_connect_verify_approval(
    const uint8_t* network_id, unsigned long network_id_len,
    const uint8_t* sid, unsigned long sid_len,
    const uint8_t* app_pk, unsigned long app_pk_len,
    const uint8_t* nonce, unsigned long nonce_len,
    const uint8_t* wallet_ct, unsigned long wallet_ct_len,
    const char* account_id, unsigned long account_id_len,
    const uint8_t* account_public_key, unsigned long account_public_key_len,
    const uint8_t* permissions_json, unsigned long permissions_len,
    const uint8_t* proof_json, unsigned long proof_len,
    const char* relay_token, unsigned long relay_token_len,
    const char* algorithm, unsigned long algorithm_len,
    const uint8_t* signature, unsigned long signature_len);

int32_t connect_norito_connect_mlkem768_keypair(
    uint8_t* out_pk, unsigned long out_pk_len,
    uint8_t* out_sk, unsigned long out_sk_len);
int32_t connect_norito_connect_mlkem768_public_from_private(
    const uint8_t* sk, unsigned long sk_len,
    uint8_t* out_pk, unsigned long out_pk_len);
int32_t connect_norito_connect_mlkem768_encapsulate(
    const uint8_t* pk, unsigned long pk_len,
    const uint8_t* sid, unsigned long sid_len,
    uint8_t* out_ct, unsigned long out_ct_len,
    uint8_t* out_app, unsigned long out_app_len,
    uint8_t* out_wallet, unsigned long out_wallet_len);
int32_t connect_norito_connect_mlkem768_decapsulate(
    const uint8_t* sk, unsigned long sk_len,
    const uint8_t* ct, unsigned long ct_len,
    const uint8_t* sid, unsigned long sid_len,
    uint8_t* out_app, unsigned long out_app_len,
    uint8_t* out_wallet, unsigned long out_wallet_len);
int32_t connect_norito_connect_encrypt_envelope(
    const uint8_t* key,
    const uint8_t* sid,
    uint8_t dir,
    const uint8_t* envelope, unsigned long envelope_len,
    uint8_t** out_ptr, unsigned long* out_len);
int32_t connect_norito_connect_decrypt_ciphertext(
    const uint8_t* key,
    const uint8_t* frame, unsigned long frame_len,
    uint8_t** out_ptr, unsigned long* out_len);

// ---------------- Extended control encoders ----------------
int32_t connect_norito_encode_control_open_ext(
    const uint8_t* sid,
    uint8_t dir,
    uint64_t seq,
    const uint8_t* app_pk, unsigned long app_pk_len,
    const uint8_t* nonce, unsigned long nonce_len,
    const uint8_t* app_meta_json, unsigned long app_meta_len,
    const uint8_t* network_id, unsigned long network_id_len,
    const uint8_t* permissions_json, unsigned long permissions_len,
    uint8_t** out_ptr, unsigned long* out_len);

// account_public_key is one canonical Norito PublicKey frame (-3 if malformed).
// A key that does not control account_id, or whose algorithm is not alg, is
// refused (-411) before any frame is produced.
int32_t connect_norito_encode_control_mlkem768_approve_with_alg(
    const uint8_t* sid,
    uint8_t dir,
    uint64_t seq,
    const uint8_t* wallet_ct, unsigned long wallet_ct_len,
    const char* account_id,
    unsigned long account_len,
    const uint8_t* account_public_key,
    unsigned long account_public_key_len,
    const char* permissions_json,
    unsigned long permissions_json_len,
    const char* proof_json,
    unsigned long proof_json_len,
    const char* alg,
    unsigned long alg_len,
    const uint8_t* sig,
    unsigned long sig_len,
    uint8_t** out_ptr,
    unsigned long* out_len);

int32_t connect_norito_encode_control_reject(
    const uint8_t* sid,
    uint8_t dir,
    uint64_t seq,
    uint16_t code,
    const char* code_id, unsigned long code_id_len,
    const char* reason, unsigned long reason_len,
    uint8_t** out_ptr, unsigned long* out_len);

int32_t connect_norito_encode_control_close(
    const uint8_t* sid,
    uint8_t dir,
    uint64_t seq,
    uint8_t who,
    uint16_t code,
    const char* reason, unsigned long reason_len,
    uint8_t retryable,
    uint8_t** out_ptr, unsigned long* out_len);

int32_t connect_norito_encode_control_ping(
    const uint8_t* sid,
    uint8_t dir,
    uint64_t seq,
    uint64_t nonce,
    uint8_t** out_ptr, unsigned long* out_len);

int32_t connect_norito_encode_control_pong(
    const uint8_t* sid,
    uint8_t dir,
    uint64_t seq,
    uint64_t nonce,
    uint8_t** out_ptr, unsigned long* out_len);

// Validate and canonicalize one bare ConfidentialMemoEnvelopeV1 wire.
// Returns -1 for null pointers, -2 when the capped wire is too large, and -3
// for any malformed, non-canonical, legacy, truncated, or trailing bytes.
int32_t connect_norito_validate_confidential_memo_envelope_v1(
    const uint8_t* envelope,
    unsigned long envelope_len,
    uint8_t** out_ptr, unsigned long* out_len);

// Generate one ML-KEM-768 (suite 0) or ML-KEM-1024 (suite 1) memo keypair.
int32_t connect_norito_generate_confidential_memo_keypair_v1(
    uint8_t suite_tag,
    uint8_t** public_key_out, unsigned long* public_key_len_out,
    uint8_t** secret_key_out, unsigned long* secret_key_len_out);

// Zeroizes and releases a secret-key or opened-plaintext output from the memo
// functions. The original returned length is mandatory.
void connect_norito_confidential_memo_secret_free_v1(
    uint8_t* secret_key, unsigned long secret_key_len);

// Seal plaintext for 1..8 same-suite recipient public keys. The packed key
// length must equal recipient_count times the suite's exact public-key length.
int32_t connect_norito_seal_confidential_memo_v1(
    uint8_t suite_tag,
    const uint8_t* recipient_public_keys,
    unsigned long recipient_public_keys_len,
    uint8_t recipient_count,
    const uint8_t* plaintext,
    unsigned long plaintext_len,
    uint8_t** out_ptr, unsigned long* out_len);

// Open one canonical bare memo wire for an exact-suite recipient secret key.
int32_t connect_norito_open_confidential_memo_v1(
    uint8_t suite_tag,
    const uint8_t* recipient_secret_key,
    unsigned long recipient_secret_key_len,
    const uint8_t* envelope,
    unsigned long envelope_len,
    uint8_t** out_ptr, unsigned long* out_len);

// Transaction encoder error codes:
//   0  success
//  -1  null pointer provided for input/output
//  -2  invalid UTF-8 in input strings
//  -3  network_id parse failure (requires one exact canonical checksummed
//      `hash:<64 uppercase hex>#<CRC16>` genesis-hash literal)
//  -4  authority account id parse failure
//  -5  asset definition id parse failure
//  -6  destination account id parse failure
//  -7  quantity parse failure
//  -8  invalid TTL (zero when present)
//  -9  private key parse failure
// -10  allocation failure while writing output
// -11  provided hash buffer shorter than 32 bytes
// -31  invalid nonce (zero when present)
// -34  missing or invalid typed fee-payment JSON
/* One wallet-signed CanReadAccountData(authority) grant (change=1) or revoke
 * (change=2) to an exact reporting account. The authority must be a 1-of-1
 * multisig account. authority_policy is its MultisigPolicy as one exact
 * canonical Norito frame (at most 4096 bytes; malformed or not 1-of-1: -4); a
 * policy that is not the authority's own is refused (-32) before any signature
 * is read. The signer is the policy's member at index 0, an Ed25519 key; the
 * signing exports refuse a private key whose public key is not that member
 * (-32), as the single-key exports refuse a key that does not control the
 * authority. The output is a
 * canonical versioned SignedTransaction and its 32-byte transaction hash.
 * fee_payment_json is required and must contain explicit signed charge limits;
 * the reviewed release policy selects the exact authority or sponsor payer. */
int32_t connect_norito_account_read_permission_multisig_payload_hash(
    const char* network_id, unsigned long network_id_len,
    const char* authority, unsigned long authority_len,
    const uint8_t* authority_policy, unsigned long authority_policy_len,
    const char* reporting_account, unsigned long reporting_account_len,
    uint8_t change, uint64_t creation_time_ms,
    const uint8_t* fee_payment_json, unsigned long fee_payment_json_len,
    uint8_t* out_hash_ptr, unsigned long out_hash_len);

int32_t connect_norito_account_read_permission_multisig_finalize(
    const char* network_id, unsigned long network_id_len,
    const char* authority, unsigned long authority_len,
    const uint8_t* authority_policy, unsigned long authority_policy_len,
    const char* reporting_account, unsigned long reporting_account_len,
    uint8_t change, uint64_t creation_time_ms,
    const uint8_t* fee_payment_json, unsigned long fee_payment_json_len,
    const uint8_t* signature, unsigned long signature_len,
    uint8_t** out_signed_ptr, unsigned long* out_signed_len,
    uint8_t* out_hash_ptr, unsigned long out_hash_len);

int32_t connect_norito_encode_account_read_permission_multisig_signed_transaction(
    const char* network_id, unsigned long network_id_len,
    const char* authority, unsigned long authority_len,
    const uint8_t* authority_policy, unsigned long authority_policy_len,
    const char* reporting_account, unsigned long reporting_account_len,
    uint8_t change, uint64_t creation_time_ms,
    const uint8_t* fee_payment_json, unsigned long fee_payment_json_len,
    const uint8_t* private_key, unsigned long private_key_len,
    uint8_t** out_signed_ptr, unsigned long* out_signed_len,
    uint8_t* out_hash_ptr, unsigned long out_hash_len);

int32_t connect_norito_encode_account_read_permission_multisig_signed_transaction_alg(
    const char* network_id, unsigned long network_id_len,
    const char* authority, unsigned long authority_len,
    const uint8_t* authority_policy, unsigned long authority_policy_len,
    const char* reporting_account, unsigned long reporting_account_len,
    uint8_t change, uint64_t creation_time_ms,
    const uint8_t* fee_payment_json, unsigned long fee_payment_json_len,
    const uint8_t* private_key, unsigned long private_key_len,
    uint8_t algorithm,
    uint8_t** out_signed_ptr, unsigned long* out_signed_len,
    uint8_t* out_hash_ptr, unsigned long out_hash_len);

int32_t connect_norito_encode_transfer_signed_transaction(
    const char* network_id, unsigned long network_id_len,
    const char* authority, unsigned long authority_len,
    uint64_t creation_time_ms,
    uint64_t ttl_ms,
    uint8_t ttl_present,
    uint32_t nonce,
    uint8_t nonce_present,
    const char* asset_definition, unsigned long asset_definition_len,
    const char* quantity, unsigned long quantity_len,
    const char* destination, unsigned long destination_len,
    const uint8_t* fee_payment_json, unsigned long fee_payment_json_len,
    const uint8_t* private_key, unsigned long private_key_len,
    uint8_t** out_signed_ptr, unsigned long* out_signed_len,
    uint8_t* out_hash_ptr, unsigned long out_hash_len);

int32_t connect_norito_encode_transfer_signed_transaction_alg(
    const char* network_id, unsigned long network_id_len,
    const char* authority, unsigned long authority_len,
    uint64_t creation_time_ms,
    uint64_t ttl_ms,
    uint8_t ttl_present,
    uint32_t nonce,
    uint8_t nonce_present,
    const char* asset_definition, unsigned long asset_definition_len,
    const char* quantity, unsigned long quantity_len,
    const char* destination, unsigned long destination_len,
    const uint8_t* fee_payment_json, unsigned long fee_payment_json_len,
    const uint8_t* private_key, unsigned long private_key_len,
    uint8_t algorithm,
    uint8_t** out_signed_ptr, unsigned long* out_signed_len,
    uint8_t* out_hash_ptr, unsigned long out_hash_len);

int32_t connect_norito_encode_transfer_instruction_box(
    const char* authority, unsigned long authority_len,
    const char* asset_definition, unsigned long asset_definition_len,
    const char* quantity, unsigned long quantity_len,
    const char* destination, unsigned long destination_len,
    uint8_t** out_instruction_ptr, unsigned long* out_instruction_len);

/* Current native registry frame for an asset transfer; output is bounded JSON. */
int32_t connect_norito_encode_transfer_instruction_frame_v1(
    const char* authority, unsigned long authority_len,
    const char* asset_definition, unsigned long asset_definition_len,
    const char* quantity, unsigned long quantity_len,
    const char* destination, unsigned long destination_len,
    uint8_t** out_instruction_ptr, unsigned long* out_instruction_len);

int32_t connect_norito_encode_register_zk_asset_signed_transaction(
    const char* network_id, unsigned long network_id_len,
    const char* authority, unsigned long authority_len,
    uint64_t creation_time_ms,
    uint64_t ttl_ms,
    uint8_t ttl_present,
    const char* asset_definition, unsigned long asset_definition_len,
    const char* vk_unshield, unsigned long vk_unshield_len, uint8_t vk_unshield_present,
    const uint8_t* fee_payment_json, unsigned long fee_payment_json_len,
    const uint8_t* private_key, unsigned long private_key_len,
    uint8_t** out_signed_ptr, unsigned long* out_signed_len,
    uint8_t* out_hash_ptr, unsigned long out_hash_len);

int32_t connect_norito_encode_register_zk_asset_signed_transaction_alg(
    const char* network_id, unsigned long network_id_len,
    const char* authority, unsigned long authority_len,
    uint64_t creation_time_ms,
    uint64_t ttl_ms,
    uint8_t ttl_present,
    const char* asset_definition, unsigned long asset_definition_len,
    const char* vk_unshield, unsigned long vk_unshield_len, uint8_t vk_unshield_present,
    const uint8_t* fee_payment_json, unsigned long fee_payment_json_len,
    const uint8_t* private_key, unsigned long private_key_len,
    uint8_t algorithm,
    uint8_t** out_signed_ptr, unsigned long* out_signed_len,
    uint8_t* out_hash_ptr, unsigned long out_hash_len);

int32_t connect_norito_encode_multisig_register_signed_transaction(
    const char* network_id, unsigned long network_id_len,
    const char* authority, unsigned long authority_len,
    uint64_t creation_time_ms,
    uint64_t ttl_ms,
    uint8_t ttl_present,
    const char* spec_json, unsigned long spec_json_len,
    const char* account_id, unsigned long account_id_len,
    const uint8_t* fee_payment_json, unsigned long fee_payment_json_len,
    const uint8_t* private_key, unsigned long private_key_len,
    uint8_t** out_signed_ptr, unsigned long* out_signed_len,
    uint8_t* out_hash_ptr, unsigned long out_hash_len);

int32_t connect_norito_encode_multisig_register_signed_transaction_alg(
    const char* network_id, unsigned long network_id_len,
    const char* authority, unsigned long authority_len,
    uint64_t creation_time_ms,
    uint64_t ttl_ms,
    uint8_t ttl_present,
    const char* spec_json, unsigned long spec_json_len,
    const char* account_id, unsigned long account_id_len,
    const uint8_t* fee_payment_json, unsigned long fee_payment_json_len,
    const uint8_t* private_key, unsigned long private_key_len,
    uint8_t algorithm,
    uint8_t** out_signed_ptr, unsigned long* out_signed_len,
    uint8_t* out_hash_ptr, unsigned long out_hash_len);

int32_t connect_norito_encode_claim_identifier_signed_transaction(
    const char* network_id, unsigned long network_id_len,
    const char* authority, unsigned long authority_len,
    uint64_t creation_time_ms,
    uint64_t ttl_ms,
    uint8_t ttl_present,
    const char* account_id, unsigned long account_id_len,
    const char* receipt_json, unsigned long receipt_json_len,
    const uint8_t* fee_payment_json, unsigned long fee_payment_json_len,
    const uint8_t* private_key, unsigned long private_key_len,
    uint8_t** out_signed_ptr, unsigned long* out_signed_len,
    uint8_t* out_hash_ptr, unsigned long out_hash_len);

int32_t connect_norito_encode_claim_identifier_signed_transaction_alg(
    const char* network_id, unsigned long network_id_len,
    const char* authority, unsigned long authority_len,
    uint64_t creation_time_ms,
    uint64_t ttl_ms,
    uint8_t ttl_present,
    const char* account_id, unsigned long account_id_len,
    const char* receipt_json, unsigned long receipt_json_len,
    const uint8_t* fee_payment_json, unsigned long fee_payment_json_len,
    const uint8_t* private_key, unsigned long private_key_len,
    uint8_t algorithm,
    uint8_t** out_signed_ptr, unsigned long* out_signed_len,
    uint8_t* out_hash_ptr, unsigned long out_hash_len);

int32_t connect_norito_encode_set_key_value_signed_transaction(
    const char* network_id, unsigned long network_id_len,
    const char* authority, unsigned long authority_len,
    uint64_t creation_time_ms,
    uint64_t ttl_ms,
    uint8_t ttl_present,
    uint8_t target_kind,
    const char* object_id, unsigned long object_len,
    const char* key, unsigned long key_len,
    const uint8_t* value_json, unsigned long value_json_len,
    const uint8_t* fee_payment_json, unsigned long fee_payment_json_len,
    const uint8_t* private_key, unsigned long private_key_len,
    uint8_t** out_signed_ptr, unsigned long* out_signed_len,
    uint8_t* out_hash_ptr, unsigned long out_hash_len);

int32_t connect_norito_encode_set_key_value_signed_transaction_alg(
    const char* network_id, unsigned long network_id_len,
    const char* authority, unsigned long authority_len,
    uint64_t creation_time_ms,
    uint64_t ttl_ms,
    uint8_t ttl_present,
    uint8_t target_kind,
    const char* object_id, unsigned long object_len,
    const char* key, unsigned long key_len,
    const uint8_t* value_json, unsigned long value_json_len,
    const uint8_t* fee_payment_json, unsigned long fee_payment_json_len,
    const uint8_t* private_key, unsigned long private_key_len,
    uint8_t algorithm,
    uint8_t** out_signed_ptr, unsigned long* out_signed_len,
    uint8_t* out_hash_ptr, unsigned long out_hash_len);

int32_t connect_norito_encode_remove_key_value_signed_transaction(
    const char* network_id, unsigned long network_id_len,
    const char* authority, unsigned long authority_len,
    uint64_t creation_time_ms,
    uint64_t ttl_ms,
    uint8_t ttl_present,
    uint8_t target_kind,
    const char* object_id, unsigned long object_len,
    const char* key, unsigned long key_len,
    const uint8_t* fee_payment_json, unsigned long fee_payment_json_len,
    const uint8_t* private_key, unsigned long private_key_len,
    uint8_t** out_signed_ptr, unsigned long* out_signed_len,
    uint8_t* out_hash_ptr, unsigned long out_hash_len);

int32_t connect_norito_encode_remove_key_value_signed_transaction_alg(
    const char* network_id, unsigned long network_id_len,
    const char* authority, unsigned long authority_len,
    uint64_t creation_time_ms,
    uint64_t ttl_ms,
    uint8_t ttl_present,
    uint8_t target_kind,
    const char* object_id, unsigned long object_len,
    const char* key, unsigned long key_len,
    const uint8_t* fee_payment_json, unsigned long fee_payment_json_len,
    const uint8_t* private_key, unsigned long private_key_len,
    uint8_t algorithm,
    uint8_t** out_signed_ptr, unsigned long* out_signed_len,
    uint8_t* out_hash_ptr, unsigned long out_hash_len);

/* Canonical first-release deploy proposal signer. Both hash lengths must be 32,
 * abi_version must be 1, and provenance_present selects exactly either both
 * provenance strings or neither. Provenance is never synthesized from the
 * transaction signing key. */
int32_t connect_norito_encode_governance_propose_deploy_v1_signed_transaction(
    const char* network_id, unsigned long network_id_len,
    const char* authority, unsigned long authority_len,
    uint64_t creation_time_ms,
    uint64_t ttl_ms,
    uint8_t ttl_present,
    const char* contract_address, unsigned long contract_address_len,
    const uint8_t* code_hash, unsigned long code_hash_len,
    const uint8_t* abi_hash, unsigned long abi_hash_len,
    uint16_t abi_version,
    const char* provenance_signer, unsigned long provenance_signer_len,
    const char* provenance_signature, unsigned long provenance_signature_len,
    uint8_t provenance_present,
    const uint8_t* fee_payment_json, unsigned long fee_payment_json_len,
    const uint8_t* private_key, unsigned long private_key_len,
    uint8_t** out_signed_ptr, unsigned long* out_signed_len,
    uint8_t* out_hash_ptr, unsigned long out_hash_len);

int32_t connect_norito_encode_governance_propose_deploy_v1_signed_transaction_alg(
    const char* network_id, unsigned long network_id_len,
    const char* authority, unsigned long authority_len,
    uint64_t creation_time_ms,
    uint64_t ttl_ms,
    uint8_t ttl_present,
    const char* contract_address, unsigned long contract_address_len,
    const uint8_t* code_hash, unsigned long code_hash_len,
    const uint8_t* abi_hash, unsigned long abi_hash_len,
    uint16_t abi_version,
    const char* provenance_signer, unsigned long provenance_signer_len,
    const char* provenance_signature, unsigned long provenance_signature_len,
    uint8_t provenance_present,
    const uint8_t* fee_payment_json, unsigned long fee_payment_json_len,
    const uint8_t* private_key, unsigned long private_key_len,
    uint8_t algorithm,
    uint8_t** out_signed_ptr, unsigned long* out_signed_len,
    uint8_t* out_hash_ptr, unsigned long out_hash_len);

int32_t connect_norito_encode_governance_cast_plain_ballot_signed_transaction(
    const char* network_id, unsigned long network_id_len,
    const char* authority, unsigned long authority_len,
    uint64_t creation_time_ms,
    uint64_t ttl_ms,
    uint8_t ttl_present,
    const char* referendum_id, unsigned long referendum_id_len,
    const char* owner, unsigned long owner_len,
    const char* amount, unsigned long amount_len,
    uint64_t duration_blocks,
    uint8_t direction,
    const uint8_t* fee_payment_json, unsigned long fee_payment_json_len,
    const uint8_t* private_key, unsigned long private_key_len,
    uint8_t** out_signed_ptr, unsigned long* out_signed_len,
    uint8_t* out_hash_ptr, unsigned long out_hash_len);

int32_t connect_norito_encode_governance_cast_plain_ballot_signed_transaction_alg(
    const char* network_id, unsigned long network_id_len,
    const char* authority, unsigned long authority_len,
    uint64_t creation_time_ms,
    uint64_t ttl_ms,
    uint8_t ttl_present,
    const char* referendum_id, unsigned long referendum_id_len,
    const char* owner, unsigned long owner_len,
    const char* amount, unsigned long amount_len,
    uint64_t duration_blocks,
    uint8_t direction,
    const uint8_t* fee_payment_json, unsigned long fee_payment_json_len,
    const uint8_t* private_key, unsigned long private_key_len,
    uint8_t algorithm,
    uint8_t** out_signed_ptr, unsigned long* out_signed_len,
    uint8_t* out_hash_ptr, unsigned long out_hash_len);

int32_t connect_norito_encode_governance_update_plain_conviction_signed_transaction_alg(
    const char* network_id, unsigned long network_id_len,
    const char* authority, unsigned long authority_len,
    uint64_t creation_time_ms,
    uint64_t ttl_ms,
    uint8_t ttl_present,
    const char* referendum_id, unsigned long referendum_id_len,
    const char* owner, unsigned long owner_len,
    const char* amount, unsigned long amount_len,
    uint64_t duration_blocks,
    const uint8_t* fee_payment_json, unsigned long fee_payment_json_len,
    const uint8_t* private_key, unsigned long private_key_len,
    uint8_t algorithm,
    uint8_t** out_signed_ptr, unsigned long* out_signed_len,
    uint8_t* out_hash_ptr, unsigned long out_hash_len);

int32_t connect_norito_encode_governance_cast_zk_ballot_signed_transaction(
    const char* network_id, unsigned long network_id_len,
    const char* authority, unsigned long authority_len,
    uint64_t creation_time_ms,
    uint64_t ttl_ms,
    uint8_t ttl_present,
    const char* election_id, unsigned long election_id_len,
    const char* proof_b64, unsigned long proof_b64_len,
    const uint8_t* public_inputs_json, unsigned long public_inputs_len,
    const uint8_t* fee_payment_json, unsigned long fee_payment_json_len,
    const uint8_t* private_key, unsigned long private_key_len,
    uint8_t** out_signed_ptr, unsigned long* out_signed_len,
    uint8_t* out_hash_ptr, unsigned long out_hash_len);

int32_t connect_norito_encode_governance_cast_zk_ballot_signed_transaction_alg(
    const char* network_id, unsigned long network_id_len,
    const char* authority, unsigned long authority_len,
    uint64_t creation_time_ms,
    uint64_t ttl_ms,
    uint8_t ttl_present,
    const char* election_id, unsigned long election_id_len,
    const char* proof_b64, unsigned long proof_b64_len,
    const uint8_t* public_inputs_json, unsigned long public_inputs_len,
    const uint8_t* fee_payment_json, unsigned long fee_payment_json_len,
    const uint8_t* private_key, unsigned long private_key_len,
    uint8_t algorithm,
    uint8_t** out_signed_ptr, unsigned long* out_signed_len,
    uint8_t* out_hash_ptr, unsigned long out_hash_len);

int32_t connect_norito_encode_mint_signed_transaction(
    const char* network_id, unsigned long network_id_len,
    const char* authority, unsigned long authority_len,
    uint64_t creation_time_ms,
    uint64_t ttl_ms,
    uint8_t ttl_present,
    uint32_t nonce,
    uint8_t nonce_present,
    const char* asset_definition, unsigned long asset_definition_len,
    const char* quantity, unsigned long quantity_len,
    const char* destination, unsigned long destination_len,
    const uint8_t* fee_payment_json, unsigned long fee_payment_json_len,
    const uint8_t* private_key, unsigned long private_key_len,
    uint8_t** out_signed_ptr, unsigned long* out_signed_len,
    uint8_t* out_hash_ptr, unsigned long out_hash_len);

int32_t connect_norito_encode_mint_signed_transaction_alg(
    const char* network_id, unsigned long network_id_len,
    const char* authority, unsigned long authority_len,
    uint64_t creation_time_ms,
    uint64_t ttl_ms,
    uint8_t ttl_present,
    uint32_t nonce,
    uint8_t nonce_present,
    const char* asset_definition, unsigned long asset_definition_len,
    const char* quantity, unsigned long quantity_len,
    const char* destination, unsigned long destination_len,
    const uint8_t* fee_payment_json, unsigned long fee_payment_json_len,
    const uint8_t* private_key, unsigned long private_key_len,
    uint8_t algorithm,
    uint8_t** out_signed_ptr, unsigned long* out_signed_len,
    uint8_t* out_hash_ptr, unsigned long out_hash_len);

int32_t connect_norito_encode_burn_signed_transaction(
    const char* network_id, unsigned long network_id_len,
    const char* authority, unsigned long authority_len,
    uint64_t creation_time_ms,
    uint64_t ttl_ms,
    uint8_t ttl_present,
    uint32_t nonce,
    uint8_t nonce_present,
    const char* asset_definition, unsigned long asset_definition_len,
    const char* quantity, unsigned long quantity_len,
    const char* destination, unsigned long destination_len,
    const uint8_t* fee_payment_json, unsigned long fee_payment_json_len,
    const uint8_t* private_key, unsigned long private_key_len,
    uint8_t** out_signed_ptr, unsigned long* out_signed_len,
    uint8_t* out_hash_ptr, unsigned long out_hash_len);

int32_t connect_norito_encode_burn_signed_transaction_alg(
    const char* network_id, unsigned long network_id_len,
    const char* authority, unsigned long authority_len,
    uint64_t creation_time_ms,
    uint64_t ttl_ms,
    uint8_t ttl_present,
    uint32_t nonce,
    uint8_t nonce_present,
    const char* asset_definition, unsigned long asset_definition_len,
    const char* quantity, unsigned long quantity_len,
    const char* destination, unsigned long destination_len,
    const uint8_t* fee_payment_json, unsigned long fee_payment_json_len,
    const uint8_t* private_key, unsigned long private_key_len,
    uint8_t algorithm,
    uint8_t** out_signed_ptr, unsigned long* out_signed_len,
    uint8_t* out_hash_ptr, unsigned long out_hash_len);

/* Decode one canonical signed transaction in an explicit layout and framing into typed JSON.
 * Signatures are not authenticated. */
int32_t connect_norito_decode_signed_transaction_json_v1(
    const uint8_t* signed_bytes, unsigned long signed_len,
    uint8_t layout,
    uint8_t format,
    uint8_t** out_json_ptr, unsigned long* out_json_len);

/* Transcode one typed instruction envelope payload between layouts, keyed by its wire ID:
 * the current layout carries the Norito frame, the dense layout the bare dense payload.
 * CONNECT_NORITO_ERR_INSTRUCTION_UNREGISTERED leaves an unregistered envelope opaque. */
int32_t connect_norito_transcode_instruction_v1(
    const char* wire_id, unsigned long wire_id_len,
    const uint8_t* payload, unsigned long payload_len,
    uint8_t from_layout,
    uint8_t to_layout,
    uint8_t** out_payload_ptr, unsigned long* out_payload_len);

/* Sign one exact bare or framed transaction payload in an explicit layout after binding its
 * network; the signed transaction keeps the same selection. */
int32_t connect_norito_sign_transaction_payload_v1(
    const char* network_id, unsigned long network_id_len,
    const uint8_t* payload, unsigned long payload_len,
    uint8_t layout,
    uint8_t format,
    const uint8_t* private_key, unsigned long private_key_len,
    uint8_t algorithm,
    uint8_t** out_signed_ptr, unsigned long* out_signed_len);

int32_t connect_norito_decode_asset_id_json(
    const char* asset_literal, unsigned long asset_len,
    uint8_t** out_json_ptr, unsigned long* out_json_len);

int32_t connect_norito_decode_transaction_receipt_json(
    const uint8_t* receipt_bytes, unsigned long receipt_len,
    uint8_t** out_json_ptr, unsigned long* out_json_len);

// ---------------- Acceleration configuration ----------------
// Process attempt storage is separate from caller-owned State execution leases.
// Every field is a finite ceiling; zero denies admission of that resource.
typedef struct {
    uint64_t host_bytes;
    uint64_t pinned_bytes;
    uint64_t device_bytes;
    uint64_t in_flight;
    uint64_t metadata_bytes;
    uint64_t observed_devices;
    uint64_t discovery_ordinals;
    uint64_t modules;
    uint64_t streams;
    uint64_t artifact_bytes;
} connect_norito_acceleration_resource_limits;

typedef struct {
    uint8_t enable_simd;
    uint8_t enable_metal;
    uint8_t enable_cuda;
    uint64_t max_gpus;
    uint8_t max_gpus_present;
    uint64_t merkle_min_leaves_gpu;
    uint8_t merkle_min_leaves_gpu_present;
    uint64_t merkle_min_leaves_metal;
    uint8_t merkle_min_leaves_metal_present;
    uint64_t merkle_min_leaves_cuda;
    uint8_t merkle_min_leaves_cuda_present;
    uint64_t prefer_cpu_sha2_max_leaves_aarch64;
    uint8_t prefer_cpu_sha2_max_leaves_aarch64_present;
    uint64_t prefer_cpu_sha2_max_leaves_x86;
    uint8_t prefer_cpu_sha2_max_leaves_x86_present;
    connect_norito_acceleration_resource_limits resource_limits;
} connect_norito_acceleration_config;

// Exact current record lengths only: -3 is returned before pointer access for any
// other size. Returns 0 on requested-policy application or -2 for malformed data.
// Null cfg with cfg_len == 0 restores ordinary enabled defaults and finite limits.
// These V1 symbols replace the retired size-less exports; no aliases are shipped.
int32_t connect_norito_acceleration_config_set_v1(const connect_norito_acceleration_config* cfg, size_t cfg_len);
int32_t connect_norito_acceleration_config_get_v1(connect_norito_acceleration_config* out_cfg, size_t out_len);

typedef struct {
    uint8_t supported;
    uint8_t configured;
    uint8_t available;
    uint8_t parity_ok;
    // Optional UTF-8 error/disable message owned by the bridge.
    // Call `connect_norito_free(last_error_ptr)` after copying the bytes.
    uint8_t* last_error_ptr;
    unsigned long last_error_len;
} connect_norito_acceleration_backend_status;

typedef struct {
    connect_norito_acceleration_config config;
    connect_norito_acceleration_backend_status simd;
    connect_norito_acceleration_backend_status metal;
    connect_norito_acceleration_backend_status cuda;
} connect_norito_acceleration_state;

int32_t connect_norito_acceleration_state_get_v1(connect_norito_acceleration_state* out_state, size_t out_len);

/* KAGEMUSHA wallet V1: opaque exclusive owner. No arbitrary-sign entry point.
 * Open requires an authenticated native runtime; unprovisioned runtimes return -4 (ArtifactsUnavailable).
 * Callback contexts must be thread-safe and remain valid from retain through release.
 * Outputs own canonical Norito/exact retained bytes; free them with connect_norito_free.
 * Failure: -1 input, -2 closed, -3 capacity, -4 artifacts, -5 unavailable, -6 uncertain,
 * -7 custody lost, -8 fold required, -9 proof rejected, -10 cancelled, -11 conflict,
 * -12 not enough storage, -13 terminal/key lost, -14 not enough memory,
 * -15 blocked by the wallet's local blacklist (nothing debited, issued or credited),
 * -100 internal (outcome must be reconciled).
 */
/* Design §5.3 runtime capacity results, checked on this phone before proving and before
 * commit against bounds derived from the installed relations: the operation is refused before
 * commit, nothing is debited or credited, the receipt or Payment stays deliverable, and the
 * holder retries after freeing storage or memory. Never a device verdict. */
#define CONNECT_NORITO_KAGEMUSHA_WALLET_NOT_ENOUGH_STORAGE -12
#define CONNECT_NORITO_KAGEMUSHA_WALLET_NOT_ENOUGH_MEMORY -14
/* The wallet's locally installed blacklist lists the counterparty: a payer refusing to pay a
 * listed receiver, or a receiver refusing to request or accept money from a listed payer.
 * Refused before any mutation. */
#define CONNECT_NORITO_KAGEMUSHA_WALLET_BLOCKED -15
typedef struct {
    uint32_t tag; /* 0 success, 1 absent, 2 unavailable/not performed, 3 exists,
                     4 uncertain, 5 destination absent; interpreted per operation. */
    uint32_t reason; /* 0 locked, 1 first unlock, 2 busy, 3 I/O, 4 platform,
                       5 unusable key, 6 permanently invalidated. */
    int32_t code;
    size_t length;
} connect_norito_kagemusha_platform_reply_v1;
typedef struct {
    uint32_t version; /* exactly 1 */
    uint32_t anchor_policy; /* exactly 1: Apple Keychain; Android uses JNI */
    void* context;
    void (*retain)(void* context);
    void (*release)(void* context);
    /* op: 0 key probe, 1 generate (input32/aux profile1/2/3 (3 Android TEE-only; Apple refuses)), 2 sign (input32),
       3 key delete, 4 anchor read, 5 anchor create, 6 update, 7 storage state,
       8 boot UUID UTF8, 9 prepare non-backup custody root UTF8,
       10 complete ascending unique nonzero32 key slots (at most4096, no truncation).
       13 readback only of this owner's retained successful generation return (input32/aux profile1/2):
       tag0 original SEC1 key, tag3 no held successful return (not key absence), tag2 unavailable.
       14 read only the generation binding the slot's existing key item records (no input, aux0):
       tag0 challenge32 then profile1 (33 bytes), tag1 no known binding (no key, or a key that
       records none; never a statement about another challenge), tag2 unavailable.
       slot32 is required for operations0..6,13 and14, null for operations7..10.
       Never retain or exceed borrowed buffers. */
    void (*invoke)(void* context, uint32_t operation, const uint8_t* slot32,
                   const uint8_t* input, size_t input_len, uint32_t auxiliary,
                   uint8_t* output, size_t output_capacity,
                   connect_norito_kagemusha_platform_reply_v1* reply);
} connect_norito_kagemusha_platform_v1;
typedef struct {
    int32_t status; /* 0 unknown,1 complete,2 pending,3 not performed,4 archived,
                      5 delivery loss,6 idle,7 caught up,8 checkpoint,9 folded,
                      10 CreditStatus,11 preparing; setup only:12 original,
                      13 owned time challenge,14 time exchange retained;
                      open only:15 account challenge,16 admitted handle;17 activation transport; negative failure. */
    /* Failure reason, scoped by negative status. For -5/-6: platform reason 0-6.
       For -7: 100 key without marker, 101 journal without marker, 102 anchor missing,
       103 rollback, 104 anchor mismatch, 105 completion lost;
       110 unavailable custody data (unspecified kind), 111 enrollment intent,
       112 enrollment phase, 113 committed enrollment marker,
       114 abandoned-slot custody conflict, 120 unexpected custody entry;
       130 state witness refusal (unspecified predicate),
       131 canonical archive record, 132 provider archive authentication,
       133 archive manifest digest, 134 archive manifest binding,
       135 archive manifest publication, 136 manifest before Bootstrap,
       137 manifest ahead of custody, 138 manifest head conflict,
       139 indexed boundary, 140 indexed boundary head, 141 capsule chain,
       142 duplicate committed operation, 143 duplicate committed Send,
       144 duplicate committed Receive, 145 Bootstrap boundary,
       146 selected capsule missing, 147 capsule binding,
       148 released completion missing, 149 completion binding,
       150 step metadata, 151 indexed sequence, 152 step index missing,
       153 selected preparation source snapshot missing, 154 changed source custody,
       155 index object missing, 156 index object digest, 157 index node hash,
       158 index leaf size, 159 index branch, 160 index publication digest,
       161 duplicate committed fee claim, 162 fee Request original missing,
       163 earned fee originals size, 164 earned fee originals binding,
       165 fold head binding, 166 fold index gap, 167 recorded Omega missing,
       168 source-bound Omega identity.
       For -1: 200 ledger activation unconfirmed, 201 invalid Load request,
       202 changed Load amount, 203 inactive Load lifecycle, 204 G1 validation,
       205 archive encoding, 206 index object/value size, 207 poisoned provider handle,
       208 no monetary head, 209 collected witness;
       220 archive manifest size, 221 archive head not released,
       222 stale archive checkpoint, 223 immutable archive record conflict,
       224 failed archive call, 225 marker archive checkpoint,
       226 marker generation, 227 marker state, 228 marker phase,
       229 marker frame, 230 marker selected generation, 231 marker completion digest,
       232 marker slot, 233 marker anchor kind, 234 marker superseded,
       235 marker retired generation, 236 atomic no-replace publication unsupported,
       237 archive slot, 238 missing archive call, 239 pending archive records,
       240 archive record/envelope size, 241 current source,
       242 incoming lineage verdict (Receive admission: the fold would burn this Payment).
       -1 means no more specific cause. Diagnostic only: no recovery permission,
       actor/key data, or change to the refusal. platform_code stays zero for -1/-7. */
    int32_t reason;
    int32_t platform_code;
    uint64_t sequence_low;
    uint64_t sequence_high;
    uint32_t detail; /* checkpoint ordinal or not-performed reason: 0 stale head, 2 invalid */
    uint8_t* bytes;
    size_t length;
} connect_norito_kagemusha_wallet_result_v1;
/* Source-selected snapshot. All amounts are Native projections, never operation permission.
   An unfolded head owns value subject to P4; only bit1 admits folded_balance. Failure clears
   all projection fields. Optional field storage is meaningful only under its explicit bit. */
typedef struct { uint64_t low; uint64_t high; } connect_norito_kagemusha_wallet_u128_v1;
typedef struct {
    int32_t status;
    int32_t reason;
    int32_t platform_code;
    uint32_t lifecycle; /* Active1, Retiring2; Retiring can Send/Unload remaining value */
    uint32_t flags; /* bit0 verified fold exists; bit1 exact current head folded */
    uint8_t scheme[32];
    uint8_t wallet[32];
    uint8_t head[32];
    uint8_t credential[32];
    uint8_t folded_head[32];
    uint8_t folded_credential[32];
    connect_norito_kagemusha_wallet_u128_v1 sequence;
    connect_norito_kagemusha_wallet_u128_v1 balance;
    connect_norito_kagemusha_wallet_u128_v1 core_burned_total;
    connect_norito_kagemusha_wallet_u128_v1 known_burned_total;
    connect_norito_kagemusha_wallet_u128_v1 owned_balance;
    connect_norito_kagemusha_wallet_u128_v1 folded_balance;
    connect_norito_kagemusha_wallet_u128_v1 fold_backlog;
    connect_norito_kagemusha_wallet_u128_v1 folded_sequence;
    connect_norito_kagemusha_wallet_u128_v1 folded_burned_total;
} connect_norito_kagemusha_wallet_snapshot_v1_t;
/* Fixed writable output, no allocated bytes to free. Call on a worker; it may verify Ω. */
int32_t connect_norito_kagemusha_wallet_snapshot_v1(uint64_t handle, connect_norito_kagemusha_wallet_snapshot_v1_t* out);
uint32_t connect_norito_kagemusha_wallet_revision_v1(void);

/* Canonical Load transport DATA only. Does not verify finality/proofs or change value.
 * Three selectors are exactly32 bytes; payer is strict canonical I105 UTF-8<=1024;
 * unsigned canonical receipt<=512, canonical native LoadFinality original<=1064960.
 * Zero means exact canonical data/selection/payer/receipt-digest binding only.
 * out_height is a writable untrusted DATA locator, zeroed on failure.
 * No pointer is retained. Native wallet Load independently authorizes all value. */
int32_t connect_norito_kagemusha_wallet_load_original_validate_v1(
    const uint8_t *scheme, const uint8_t *wallet, const uint8_t *request,
    const uint8_t *payer, size_t payer_length,
    const uint8_t *receipt, size_t receipt_length,
    const uint8_t *finality, size_t finality_length, uint64_t *out_height);

/* Native startup supplies the runtime handle. Foreign originals do not select trust pins.
 * account_public_key is the account's 32-byte Ed25519 key (length exactly 32, else -1): Native
 * requires a single-key account, clear curve 0x01, a canonical Ed25519 key and
 * AccountId::new(key) == account before it retains or uses the key. */
typedef struct {
    const uint8_t* credential;
    size_t credential_length;
    const uint8_t* certificates;
    size_t certificates_length;
    const uint8_t* account;
    size_t account_length;
    const uint8_t* account_public_key;
    size_t account_public_key_length;
    const uint8_t* asset;
    size_t asset_length;
} connect_norito_kagemusha_wallet_open_request_with_account_key_v1;
/* Kind15: fresh account challenge32; kind16: admitted wallet handle in sequence_low. */
/** Experimental Spartan owner. Installation consumes the same authenticated runtime,
 * never foreign root/genesis authority. 81 installed, 82 reviewed (291-byte projection),
 * 83 verified Payment projection (514 bytes), 84 discarded volatile preparation.
 * execute/output: 0 unknown, 1 exact retained output, 2 pending, 3 not performed,
 * 4 archived, 5 delivery-data loss. Existing free/close ownership applies. */
/** Account begin: status15 challenge32. Authorize: 85 ordinary or 87 retained outputs only, both parameter32 + native slot32.
 * Begin has two argument forms. All four originals present are the exact credential (596 bytes),
 * signer certificate (172 bytes), account and asset. With certificates and asset both null with
 * zero length, credential carries one complete E6 enrollment result and account the existing
 * account original: the signed selected owner supplies its own asset and Enrollment certificate
 * and verifies the result against its retained E5, hardware key and evidence before retaining
 * the admission. A partial tuple, or a non-null pointer with zero length, is invalid (-1). */
int32_t connect_norito_kagemusha_spartan_begin_account_with_account_key_v1(uint64_t handle, const connect_norito_kagemusha_wallet_open_request_with_account_key_v1* request, connect_norito_kagemusha_wallet_result_v1* out);
/* Both begin forms carry the account key; a retry must present the same key. Authorize takes
 * the account's 32-byte key (length exactly 32, else -1) before the signature: Native refuses
 * an unbound key or one other than the key begin retained (-1) before verifying the signature. */
int32_t connect_norito_kagemusha_spartan_authorize_account_with_account_key_v1(uint64_t handle, const uint8_t* account_public_key, size_t account_public_key_length, const uint8_t* signature, size_t length, connect_norito_kagemusha_wallet_result_v1* out);
/* Install has two argument forms. Bundle, manifest and signature all null with zero length
 * open the programs the owner authenticated from its installed carrier: only an owner of the
 * signed Spartan profile answers 81 with its parameter32, and every other owner refuses.
 * All three present (signature exactly 64 bytes) are compared with those installed originals.
 * A partial tuple, or a non-null pointer with zero length, is invalid (-1). */
int32_t connect_norito_kagemusha_spartan_install_v1(uint64_t handle, const uint8_t* bundle, size_t bundle_length, const uint8_t* manifest, size_t manifest_length, const uint8_t* signature, size_t signature_length, connect_norito_kagemusha_wallet_result_v1* out);
/* Authenticate a complete signed local blacklist and its regulatory certificate set.
 * 95 returns its 32-byte digest. Existing or selected monetary results remain retrievable. */
int32_t connect_norito_kagemusha_spartan_install_blacklist_v1(uint64_t handle, const uint8_t* slot32, const uint8_t* original, size_t original_length, const uint8_t* certificates, size_t certificates_length, connect_norito_kagemusha_wallet_result_v1* out);
/* Issues a durable open receiver Request; status 96 returns the complete schema-3 wire. */
/* Verify or read one retained account-signed Unload outcome. A zero-length proof reads custody. */
int32_t connect_norito_kagemusha_spartan_unload_settlement_v1(uint64_t handle, const uint8_t* slot32, const uint8_t* operation32, const uint8_t* signed_original, size_t signed_length, const uint8_t* proof, size_t proof_length, connect_norito_kagemusha_wallet_result_v1* out);
#define CONNECT_NORITO_KAGEMUSHA_SPARTAN_LEDGER_LOAD_PLAN_V1 1
/* Status 109. Selector 1 reserves a positive amount before signing. Selector 0 with zero
 * amount only observes the retained original and returns empty data for an absent request. */
int32_t connect_norito_kagemusha_spartan_prepare_ledger_load_v1(uint64_t handle, const uint8_t* slot32, const uint8_t* request32, uint32_t selector, uint64_t amount_low, uint64_t amount_high, connect_norito_kagemusha_wallet_result_v1* out);
/* Verify the signed activation transaction and its checkpoint-rooted outcome, or read
 * the retained result with an empty proof. Status 108 uses the status 102 layout with
 * the activated flag in place of paid. Each wallet incarnation has one activation. */
int32_t connect_norito_kagemusha_spartan_activation_settlement_v1(uint64_t handle, const uint8_t* slot32, const uint8_t* signed_original, size_t signed_length, const uint8_t* proof, size_t proof_length, connect_norito_kagemusha_wallet_result_v1* out);
/* Query the protected epoch with (0, empty) or ingest the next certified boundary. */
int32_t connect_norito_kagemusha_spartan_epoch_v1(uint64_t handle, const uint8_t* slot32, uint64_t expected_epoch, const uint8_t* boundary, size_t boundary_length, connect_norito_kagemusha_wallet_result_v1* out);
/* Selector 1 reads a released Receive and its 32-byte hosted Request id, returning exact peer bytes (104).
 * Selector 2 verifies an acknowledgement against a released Send and its exact open Request. An
 * empty Request selects the original retained for that Send. Returns one byte (105), 1 for
 * Credited or 0 for Burned. Selector 3 requires the hosted Request id and the complete
 * incoming Payment in the status buffer. The released Receive must have consumed those
 * exact bytes before it returns the receiver's acknowledgement (104). All three are read-only. */
int32_t connect_norito_kagemusha_spartan_credit_status_v1(uint64_t handle, const uint8_t* slot32, uint32_t selector, const uint8_t* operation32, const uint8_t* request, size_t request_length, const uint8_t* status, size_t status_length, connect_norito_kagemusha_wallet_result_v1* out);
int32_t connect_norito_kagemusha_spartan_issue_open_request_v1(uint64_t handle, const uint8_t* slot32, const uint8_t* request_id32, const uint8_t* amount_le16, const uint8_t* fee, size_t fee_length, const uint8_t* issuer, size_t issuer_length, connect_norito_kagemusha_wallet_result_v1* out);
int32_t connect_norito_kagemusha_spartan_prepare_v1(uint64_t handle, const uint8_t* slot32, const uint8_t* witness, size_t witness_length, const uint8_t* head, size_t head_length, connect_norito_kagemusha_wallet_result_v1* out);
int32_t connect_norito_kagemusha_spartan_execute_v1(uint64_t handle, uint64_t token, connect_norito_kagemusha_wallet_result_v1* out);
/* On iOS empty message plus [1] provisions the marker-pinned Secure Enclave key (93).
 * With empty inputs begin a fresh prompt (88, 32-byte challenge). To cancel, send its
 * challenge and empty signature (84). On iOS send the challenge and one zero byte
 * to open Native's own Secure Enclave prompt. Android accepts the SDK-confirmed
 * signature. Acknowledged exact evidence returns 89, including on delivery retry. */
int32_t connect_norito_kagemusha_spartan_confirm_v1(uint64_t handle, uint64_t token, const uint8_t* message, size_t message_length, const uint8_t* der, size_t der_length, connect_norito_kagemusha_wallet_result_v1* out);
/* 0 begin (returns token and 32-byte nonce), 1 finish (anchor, certificate), 2 cancel,
 * 3 capture (32-byte operation -> two little-endian u64 interval endpoints), 4 abandon capture. */
int32_t connect_norito_kagemusha_spartan_time_v1(uint64_t handle, const uint8_t* slot32, uint32_t selector, uint64_t token, const uint8_t* first, size_t first_length, const uint8_t* second, size_t second_length, connect_norito_kagemusha_wallet_result_v1* out);
/* For a zero operation, part 3 returns the snapshot (101); part 4 returns the Released head's
 * 16-byte LE next Load ordinal (106). Part 5 issues/recovers signed Bootstrap activation (107):
 * scheme32 || asset32 || manifest_digest32 || wallet32 || exact original (1..32768 bytes). */
int32_t connect_norito_kagemusha_spartan_output_v1(uint64_t handle, const uint8_t* slot32, const uint8_t* operation32, uint32_t part, connect_norito_kagemusha_wallet_result_v1* out);
int32_t connect_norito_kagemusha_spartan_verify_payment_v1(uint64_t handle, const uint8_t* payment, size_t length, connect_norito_kagemusha_wallet_result_v1* out);
int32_t connect_norito_kagemusha_spartan_discard_v1(uint64_t handle, uint64_t token, connect_norito_kagemusha_wallet_result_v1* out);

int32_t connect_norito_kagemusha_wallet_open_begin_with_account_key_v1(uint64_t runtime, const connect_norito_kagemusha_wallet_open_request_with_account_key_v1* request, connect_norito_kagemusha_wallet_result_v1* out);
/* Finish takes the account's 32-byte key (length exactly 32, else -1 without touching the
 * challenge) before the signature. Native refuses an unbound key or one other than the key begin
 * retained (-1) before verifying the signature, and keeps the same pending challenge. */
int32_t connect_norito_kagemusha_wallet_open_finish_with_account_key_v1(uint64_t runtime, const uint8_t* account_public_key, size_t account_public_key_length, const uint8_t* signature, size_t length, connect_norito_kagemusha_wallet_result_v1* out);
int32_t connect_norito_kagemusha_wallet_open_cancel_v1(uint64_t runtime);
int32_t connect_norito_kagemusha_wallet_close_v1(uint64_t handle);
int32_t connect_norito_kagemusha_wallet_activity_v1(uint64_t handle, uint8_t foreground, uint8_t charging);
/* Synchronous controls: begin before worker/UI queueing. Kind60: sequence_low=exchange ID,
 * high/detail/bytes empty. End kind61: detail0 Ended,1 Ending,2 AlreadyEnded; other fields empty.
 * Ending fences new children while already accepted calls retain their exact owner. */
int32_t connect_norito_kagemusha_wallet_begin_exchange_v1(uint64_t handle, connect_norito_kagemusha_wallet_result_v1* out);
int32_t connect_norito_kagemusha_wallet_end_exchange_v1(uint64_t handle, uint64_t exchange_id, connect_norito_kagemusha_wallet_result_v1* out);
// Native lifecycle intent; no caller state, roots, proof, time or nonce. Selector meanings:
// Load0(receipt,finality), Send1(open Request; Native completes it for this payer),
// Receive2(Payment,credential,certificates),
// Credential3/SchemePolicy4/TimeAnchor6/QuotaShare7(update,certificates),
// BlacklistInstall5(list,certificates): local install only, no operation, proof or retry
// identity (request_id all zero); kind1 carries the held list's 32-byte object digest,
// Unload8(optional quote+certificates, positive amount), Retire9(no originals),
// ReceiveWithCompanion10(Payment, payer companion <=2048). Native binds the companion to the
// Payment's Omega(pred) credential and Request payer, then forwards its credential and certificates.
// Unused slots/amount are zero. request_id is otherwise a nonzero local retry identity.
// Original bounds are selector-specific; Payment remains <=10,034 bytes.
typedef struct {
    const uint8_t* request_id;
    uint32_t selector;
    connect_norito_kagemusha_wallet_u128_v1 amount;
    const uint8_t* first;
    size_t first_length;
    const uint8_t* second;
    size_t second_length;
    const uint8_t* third;
    size_t third_length;
} connect_norito_kagemusha_wallet_operation_request_v1;
// Setup through the same exclusive Native owner. Selectors:
// Bootstrap0(no originals), Request2(positive amount, no first original, optional second fee
// schedule+third signer certificate) returns kind12 open Request (payer fields zero),
// BeginTime4(no originals), FinishTime5(TimeAnchor, certificate, owned token),
// CancelTime6(owned token); envelope wrap8..10 / unwrap12..14 in Request,Payment,Credited order.
// Offer selectors1/7/11 and direct Archive selectors3/41 and nonretaining delivery54 are retired and rejected.
// PaymentCompanion55(first this wallet's own Payment <=10034, zero setup_id/amount/token) returns
// kind12 canonical payer companion <=2048: the current credential, which must be the Payment's
// Omega(pred) credential, and exactly its issuer certificate. DATA only; nothing is signed or written.
// BackgroundStatus18(no inputs) returns kind29: detail bits0..1 phase (0 not started,
// 1 parked,2 running), bit2 eligible,bit3 backlog known; sequence is last observed durable
// backlog. No bytes or proof readiness. Terminal worker errors are returned unchanged and
// remain parked until observed, followed by a later activity/payment/maintenance wake. Activity starts
// at most one native worker; close cancels and joins it before releasing custody.
// FeeClaim20(nonzero credit id in setup_id, no originals): kind31 canonical retained pair <=21,092, or kind32 no pending claim.
// ClaimPayment21/ClaimRequest22(first canonical pair <=21,092) return kind12 exact original DATA, not an admission verdict.
// LedgerFinality23(first original SumeragiFinalityProof <=36MiB) verifies one contiguous native-rooted step;
// LedgerStatus24(no inputs): kind33 sequence_low=u64 height, sequence_high/detail=0, bytes32 block hash, or kind34 absent.
// FeePayout25(nonzero credit id, first selected State evidence <=32MiB, second payout record <=1024,
// third canonical (RootSelectionV1, Vec<DefinitionDescriptorV1>) <=16MiB) returns kind35 only after
// native selected-tip authentication and durable exact payout acknowledgement. No caller checkpoints/verdicts accepted.
// FeeClaimTransport26(first retained pair <=21,092, second canonical beneficiary AccountId <=16,384)
// returns kind36 canonical FeeClaim <=16,384 after exact schedule/beneficiary binding; DATA only, not payout confirmation.
// HeldFeeClaimTransport60 takes a caller-held canonical Payment and completed Request
// (first and second <=10,034 each) plus a canonical beneficiary AccountId (third <=16,384).
// All three are mandatory. It returns the same kind36 DATA after native binding checks.
// It never extracts a private Payment, signs, submits or acknowledges a payout.
// LedgerLoad27(nonzero setup_id, positive amount, no originals) returns kind40 canonical instruction <=65536.
// Native freezes its selected next ordinal and returns the same original on exact request retries.
// Retired selectors28/31/32 and result kinds41/43 are not reused. Wallets verify received Load
// terminal proofs; server finality PKs are neither required nor read by wallet installation.
// LedgerInstruction29(token=1 Activate/2 Unload/3 CloseLoads, first original <=65536) returns kind40;
// conversion does not confirm execution. Kind40 has zero sequence/detail and nonempty bytes.
// LedgerFinality23 atomically retains the genuinely verified native checkpoint under the same manifest.
// Activate and Unload attempts confirm by direct ledger finality: one bounded original per attempt,
// verified under the manifest-selected epoch, with no block walk, cursor or imported checkpoint.
// RetainActivationAttempt46(first exact signed Activate transaction <=65536) durably registers
// a same-account/network/inner-Activation outer attempt before its first POST. New intake after
// family confirmation is rejected; exact registered intake is idempotent. No clock or non-inclusion
// authority is inferred. Unsupported earlier DATA layouts are preserved and rejected, never reset.
// ActivationOutcome37 (same input) reads that attempt's retained outcome and never writes.
// ActivationFinality36(first exact signed Activate <=65536, second KagemushaWalletLedgerFinalityV1
// original <=2,113,536) verifies the inclusion block's CommitQC certificate, the exact entrypoint's
// network-input membership and its joined Network output, and retains the first authenticated
// outcome of the attempt with its exact original.
// UnloadOutcome33(zero setup_id, first exact Unload claim <=16,384, second exact signed transaction
// <=65536) reads, and UnloadFinality34(third ledger finality original <=2,113,536) ingests, one
// envelope's outcome. Any account may relay the exact claim; the claim itself binds the paid account.
// Results: kind46 Awaiting (zero sequence/detail; bytes32 = the entrypoint hash Native derived from the
// retained wire, which only selects the attempt's finality route), kind70 Confirmed and kind69 Rejected
// (sequence_low = height >=2, sequence_high/detail=0, bytes32 = certified native commit hash, not the Iroha
// header hash), and from 36/34 only kind68 EpochRequired (sequence_low = untrusted target height, no bytes):
// synchronize epochs (Setup52/53) through the attempt's ledger epoch route, then offer the same original.
// Kind70 for Activate is the wallet's activation, not success of every attempt. Kind69 closes only that
// attempt: it never unlocks first Load, restores offline value or releases, replaces or retargets a claim.
// Absence, HTTP status and expiry are never verdicts. A different original that verifies to the same
// entrypoint, height, commit hash and result is idempotent; a differing verified outcome is an error.
// Selectors30/35 and result kinds42/44/45/49 are retired and not reused; kinds33/34 remain the global tip
// of 23/24. The walk's Confirmed44/Rejected49 carried this height-and-hash shape with the Iroha header hash,
// so an SDK and a Native from opposite sides of direct finality refuse each other's outcome.
// Setup33/34/36/37/46 use zero setup_id/amount/token and no unused originals. No HTTP receipt is authority.
// RequestFeeSelection38(no inputs) returns kind12 bytes64 = asset digest32 || selected fee digest32.
// Zero fee digest means Native-selected zero fee; this projection is DATA, never Request authority.
// RequestWithFeePolicy39(nonzero setup_id, positive amount, optional paired first FeeSchedule
// PolicyData envelope and second Certificates PolicyData envelope <=10034 each, no third) invokes
// ordinary Native open Request with authenticated exact originals. No pair is accepted only by the
// zero-fee rule.
// ValidateRequestFeePolicy40(first FeeSchedule envelope, second Certificates envelope, each <=10034)
// verifies signatures, scheme, asset, signer role and selected fee digest; returns the same bytes64.
// Intake/cache validation does not refresh policy. Exact Request retries retain the original pair.
// CreditedForSendStatus42 takes nonzero selected Send identity and first exact Credited <=10034;
// other inputs are zero. It only queries the exact bound Archive outcome, never dispatches it.
// UnloadClaim45(nonzero completed Unload request id in setup_id; optional first canonical charge beneficiary <=16,384;
// no other inputs) returns kind48 canonical UnloadClaim <=16,384 from exact selected originals and native-admitted account.
// Pending remains an error requiring the existing retry flow; this projection never signs, debits or acknowledges settlement.
// CloseLoads19(nonzero setup_id retry identity, no originals) returns kind30, exact durable signed closure frame <=16,384 bytes;
// Reuse an id for exact retries; a fresh id selects current native source after a preissued Load.
// It does not confirm ledger closure or authorize key retirement.
// Activation15(no inputs) returns kind17, exact durable Activate frame <=16,384 bytes.
// CreditedReceive16(first=Receive package), CreditedStatus17(first=CreditStatus) return
// kind12 canonical Credited data after native shape/scheme/full-envelope bounds; no proof verdict.
// CreditProjection43 takes only the nonzero Receive request id; DeliveryProjection44 takes
// nonzero Send request id and first exact completed-Archive Credited anchor <=10034, no second original.
// ObserveCredited56 takes nonzero Send request id and first exact Credited <=10034. Native durably
// selects these exact bytes before verification; interrupted verification is discoverable on reopen.
// The typed payer evidence is independent of Archive completion and may report authenticated burned.
// ResumeDeferredReceipt57(no inputs) verifies at most one selected intake; kind47 or empty kind62.
// Unused originals/amount/token are zero. Projections use kind47, <=10126:
// LE16 version1; evidence byte1=unfolded/2=credited/3=burned; archive byte0=receiver,
// 1=awaiting fold/2=removed/3=retained/4=verified, not archived; core-pending byte; three zeros; credit32;
// Payment digest32; LE128amount; LE32original length; exact receiver Credited <=10034.
// Payer original length is zero. Projection is display evidence, never permission to mutate.
// CollectRetained47 takes only the historical u128 sequence in amount (zero is allowed).
// setup_id/token/all original inputs must be zero/empty. Native verifies the selected newer
// covering fold and derives the exact Send nonmembership path from retained native custody.
// Results50 idle (zero sequence),51 progress,52 collected (exact requested sequence) have
// empty bytes/detail0. Repeat the same sequence after interruption. Required fee/activation
// originals, permanent replay records and all keys remain; this never destroys custody.
// ReviewCustodyDeletion48(no inputs) returns kind53: sequence_low is a positive owner-local
// one-use token<=INT64_MAX; high/detail0; exact254-byte display DATA. Magic8 "KWCDV1\0\0";
// phase1Pending/2Released, lifecycle1Active/2Retiring, selected operation kind1..8, then three
// bool bytes for nonempty pending-outgoing, fee-claim and Load/Unload-recovery maps; slot32,
// marker32, scheme32, asset32, wallet32, head32; LE128sequence, gross balance, core burns.
// These are retained values, NOT fully folded spendable balance; unfinished proofs can reveal burns.
// ConfirmCustodyDeletion49(token only) consumes that exact native review after explicit warning
// and user confirmation: permanent key/offline-value recovery, pending delivery and unpaid/late
// claim loss. No marker, path, amount, approval flag or projection DATA is accepted as authority.
// ResumeCustodyDeletion50(no inputs) reconciles an attempted deletion without newly publishing one.
// Result54 has exact nonzero terminal marker32, all scalar fields0; money calls remain terminal.
// Result56 has empty bytes/all scalars0: definite noncommit; fresh review/confirmation required.
// Any uncertain attempt freezes money calls until actual reconciliation. Durable terminal cleanup
// is idempotent, including after restart; it never re-creates a key or wallet incarnation.
// DiscardCustodyDeletion51(token only) drops an unused review; kind55 empty/all scalars0.
// Discard never undoes an attempted deletion. Review tokens cannot alias owners or purposes.
// EpochProgress52(no inputs) returns kind57: sequence_low=epoch, sequence_high/detail=0,
// bytes16=LE64first_height || LE64boundary_height. These heights select transport, not value.
// EpochBoundary53 takes expected u64 epoch in amount (high64 zero; epoch0 is valid), first
// canonical commit certificate <=1048576, all other inputs zero/empty. Native authenticates
// its incumbent from protected custody, verifies the exact boundary and atomically retains
// the successor. Exact retries reconcile publication uncertainty and never regress progress.
// Older epoch checkpoints remain available for delayed Load receipts. Both return kind57.
// DrainDeferredArchive58(no inputs) recovers/reconciles before idle gates and attempts at most one
// source-selected Archive. Kind62 no work: empty/all scalars0. Kind63 blocked: detail1 SelectedPending,
// 2 ArchiveFold,3 FoldBacklog,4 ExchangeOpen,5 NotDue,6 Busy; sequence0/empty bytes.
// Kind64 outcome: sequence0,detail1 Reconciled/2 Executed; bytes <=10062 contain LEu32 inner completion
// kind, LEu32 inner detail, LEu128 inner sequence, LEu32 inner length, then <=10034 exact inner bytes.
// Inner kinds are1 Complete/2 Pending/3 NotPerformed/4 Archived/5 DeliveryDataLoss/10 CreditStatus;
// each keeps its existing closed geometry. Only exact Complete acknowledges Archive and dequeues.
// Kind65 reviewed execution retained: the SAME positive original token in sequence_low, high0,
// detail1 SelectedPending/2 ArchiveFold/6 Busy, empty bytes. No generic failure means review retained.
// setup_id is exactly32 bytes: nonzero only for selectors2/19/20/25/27/39/42/43/44/45/56; all zero otherwise.
// Unused originals/amount/token are empty/zero. Original bounds are selected by Native;
// signer certificate frames are <=512 bytes. No caller clock, nonce, proof verdict or arbitrary signing body.
// Transport uses first only and returns canonical bytes; it grants no monetary verdict.
typedef struct {
    const uint8_t* setup_id;
    uint32_t selector;
    connect_norito_kagemusha_wallet_u128_v1 amount;
    uint64_t token;
    const uint8_t* first;
    size_t first_length;
    const uint8_t* second;
    size_t second_length;
    const uint8_t* third;
    size_t third_length;
} connect_norito_kagemusha_wallet_setup_request_v1;
// exchange_id is mandatory and separate from setup_id/time/review tokens. It must be zero only for
// selectors8..10/12..14/16..18/20..22/24/26/29/33/37/38/40/42..45/47/50/52/55/57/58/60.
// All other live setup routes require an actual exchange. Cleanup6/51 checks the issuing exchange
// of its genuine capability and remains callable after end; it cannot execute fresh work.
// Setup results: Bootstrap preserves completion statuses; CancelTime returns idle6.
// 12=exact original bytes;13=Native-owned one-use time challenge (token in sequence_low);
// 14=direct time exchange retained. Token is valid only for the same exact Native owner and exchange.
// Neither 12,13,14 nor17 is monetary completion;17 is not ledger activation confirmation. Result bytes use connect_norito_free.
int32_t connect_norito_kagemusha_wallet_setup_v1(uint64_t handle, uint64_t exchange_id, const connect_norito_kagemusha_wallet_setup_request_v1* request, connect_norito_kagemusha_wallet_result_v1* out);

// Read-only same-owner DATA, always generic original kind12 with zero sequence/detail.
// Selector0 metadata (empty identity): exact KWMDV1\0\0 frame <=5268 bytes.
// Selector1 released request /2 operation: exact KWROV1\0\0 frame <=20134 bytes.
// Selector3 exact prepared Load request: KWLPV1\0\0 frame <=65756 bytes, or exactly
// KWLNV1\0\0 (8 bytes) for absent selected plan only. Selectors1..3 use nonzero32.
// Selector4 fold metrics (empty identity): UTF-8 JSON <=131072 bytes with schema
// iroha.kagemusha.fold-metrics.v4. In-memory public counts/timings only, no custody
// acquisition, fold cancellation or authority; unknown/closing handles fail closed.
// startedNativeMicros/endedNativeMicros and sampledNativeMicros share a process-local
// monotonic origin. They are observation-only, not wall time or completion authority.
// running is the selected fold turn running now, or null: its start, head, ordinal, and
// once read its operation and schedule; its record ends it.
// Domain-specific frames are never general result kinds or monetary/custody verdicts.
// Unload claims use canonical setup45/status48; an attempt's certified rejection is status61.
int32_t connect_norito_kagemusha_wallet_observe_v1(uint64_t handle, uint32_t selector, const uint8_t* identity, size_t identity_length, connect_norito_kagemusha_wallet_result_v1* out);
// Pure full AccountId codecs, no ownership or signing authority. Bounds4096, response12.
int32_t connect_norito_kagemusha_wallet_account_original_v1(const uint8_t* literal, size_t length, connect_norito_kagemusha_wallet_result_v1* out);
int32_t connect_norito_kagemusha_wallet_account_display_v1(const uint8_t* original, size_t length, uint16_t prefix, connect_norito_kagemusha_wallet_result_v1* out);

/* Enrollment originals only. Native startup selects approved policy/root and owns custody.
 * Actions:0 requestId32/account/asset,1 account signature,2 progress,3 Android(leaf-first KeyMint DER chain only; first/second/third empty),
 * 4 Apple(keyid32/attestation/assertion),5 E5 account signature,6 exact E6 result,7 load runtime,8 begin original open from retained E5/E6,9 signed pre-key permit<=2048,10 permanently abandon unused enrollment,11 installed-session JWT<=16384/DPoP<=4096/rootDER<=16384 (Apple: the selected App Attestation root; Android: empty),12 persisted E6<=262144/account<=4096 (Native-selected asset, ordinary original open),
 * 13 retained Apple vendor originals,14 consume stage1..3 one-dispatch authorization,
 * 15 retain actual stage1..3 vendor return,16 read retained E5,17 final Apple collection live check,
 * 18 read/adopt exact durable E6 (25 original or20 verified absence),
 * 19 renew the same owner's authenticated session(JWT/DPoP/root bounds as11):39 empty ack.
 * Renewal preserves provider/platform/slot/attempt dates/evidence/E5/E6 and invalidates
 * pending dispatch/challenges. A new0 with the same request ID precedes new live effects.
 * Selectors13/16/17/18 have no inputs; unavailable, lost or malformed custody remains an error.
 * Apple originals result38 is three u32-BE length-prefixed DATA originals (keyID UTF8<=4096,
 * attestation<=65536, assertion<=4096); result39 acknowledges custody, never monetary success.
 * Unused buffers/count must be zero. Android chain2..8, each item1..16384 bytes, total<=65536.
 * Output:18 local challenge32,19 fixed FFI target161(slot32,key65,challenge32,binding32),
 * 20 pending,21 abandoned,22 Bootstrap selected,23 E5 challenge32,24 exact E5<=524288,
 * 25 exact E6<=262144,26 complete-source runtime ready,27 issuer dispatch DATA<=16384,28 exact signed Abandon<=1024,37 authenticated selection(scale:u32BE + asset original<=1024). All carry the same handle in sequence.
 * Selector20 permanently abandons and returns 59 with the exact canonical Abandon ledger
 * instruction (<=65536 bytes, same handle in sequence), or58 empty for the local form.
 * Abandon10 returns 58 (empty) for the local no-marker form, which has nothing to submit, or 28
 * with the exact retained signed Abandonment frame (marker form) for the holder's account to submit.
 * E6 is not ledger activation. Payment bounds remain10034. */
typedef struct connect_norito_kagemusha_wallet_enrollment_item_v1 {
    const uint8_t* bytes;
    size_t length;
} connect_norito_kagemusha_wallet_enrollment_item_v1;
/* account_public_key: the account's 32-byte Ed25519 key, exactly 32 bytes for selectors
 * 0/1/5/8/12 (after the account original of 0 and 12) and null with zero length for every other
 * selector (-1 otherwise). Native refuses a key that does not bind the account, or that differs
 * from the key the pending dispatch retained, before records or signatures are used. */
typedef struct connect_norito_kagemusha_wallet_enrollment_request_with_account_key_v1 {
    uint32_t selector;
    const uint8_t* first;
    size_t first_length;
    const uint8_t* second;
    size_t second_length;
    const uint8_t* account_public_key;
    size_t account_public_key_length;
    const uint8_t* third;
    size_t third_length;
    const connect_norito_kagemusha_wallet_enrollment_item_v1* certificates;
    size_t certificate_count;
} connect_norito_kagemusha_wallet_enrollment_request_with_account_key_v1;
int32_t connect_norito_kagemusha_wallet_enrollment_with_account_key_v1(uint64_t runtime, const connect_norito_kagemusha_wallet_enrollment_request_with_account_key_v1* request, connect_norito_kagemusha_wallet_result_v1* out);
/* Closed E1 refusal table (design 2.4). Returns the holder class of a relayed issuer code:
 * 1 Phone, 2 App, 3 Attempt, 4 Account. android is 1 (Android) or 0 (Apple). Zero, unknown and
 * platform-inapplicable codes, and any other android value, return -1. Pure: no handle or state. */
int32_t connect_norito_kagemusha_wallet_enrollment_refusal_v1(uint16_t code, uint8_t android);

int32_t connect_norito_kagemusha_wallet_execute_v1(uint64_t handle, uint64_t exchange_id, const connect_norito_kagemusha_wallet_operation_request_v1* request, connect_norito_kagemusha_wallet_result_v1* out);
// Result11=preparing (no Advance selected); result2=pending (irreversible Advance selected).
int32_t connect_norito_kagemusha_wallet_request_status_v1(uint64_t handle, const uint8_t* request_id32, connect_norito_kagemusha_wallet_result_v1* out);
int32_t connect_norito_kagemusha_wallet_retry_v1(uint64_t handle, const uint8_t* operation32, connect_norito_kagemusha_wallet_result_v1* out);
int32_t connect_norito_kagemusha_wallet_resume_v1(uint64_t handle, connect_norito_kagemusha_wallet_result_v1* out);
int32_t connect_norito_kagemusha_wallet_fold_v1(uint64_t handle, connect_norito_kagemusha_wallet_result_v1* out);
int32_t connect_norito_kagemusha_wallet_credit_status_v1(uint64_t handle, const uint8_t* credit32, const uint8_t* payment32, connect_norito_kagemusha_wallet_result_v1* out);

/** Request-bound Send/Unload Native intake: selector1/8; no foreign source authority.
 * request_id32 is required/nonzero and becomes private capability state at issuance.
 * expectation0 Fresh requires empty expected_projection; expectation1 OriginalUnstarted
 * requires the exact prior KWORV1 projection495..4591, plus unchanged original action inputs.
 * expectation2 RetainedPreparing requires empty expected_projection and an exact retained
 * unselected preparation; absence refuses, selected outcomes remain observations. Native
 * authenticates the whole source and selected Entry before renewed hardware approval.
 * Projection DATA grants no authority; retained plan choices and source never change.
 * Send: amount0, first signed Request1..10034, second canonical AccountId1..4096.
 * Native authenticates the complete Request, then canonical-decodes the singleEd25519
 * account original and binds its Role::Account digest to that signed destination.
 * Unload: nonzero amount, first optional quote1..1024; second is the exact closed DATA
 * carrier KWUCV1\0\0 || LE32 certificates_length || certificates1..10034 ||
 * LE32 beneficiary_length || canonical beneficiary AccountId1..4096 (maximum14146).
 * Both carriers are absent for uncharged Unload. Native verifies the quote/certificates,
 * binds the beneficiary before review, and retains/rechecks it before execution.
 * Raw certificate-only charged review is rejected; monetary intent/wire is unchanged. */
typedef struct connect_norito_kagemusha_wallet_review_request_v1 {
  uint32_t selector;
  uint32_t expectation;
  connect_norito_kagemusha_wallet_u128_v1 amount;
  const uint8_t *request_id32;
  const uint8_t *expected_projection;
  size_t expected_projection_length;
  const uint8_t *first;
  size_t first_length;
  const uint8_t *second;
  size_t second_length;
} connect_norito_kagemusha_wallet_review_request_v1;
/** Authenticate only: separate result18, positive owner-local one-use token in sequence_low,
 * sequence_high/detail zero; KWORV1\0\0, operation1/8,
 * four LE UInt128 amount/fee/grossDebit/netDestination; receiverPresence byte+receiver32;
 * destinationAccount/request/charge/scheme/wallet/currentHead/sourceState/sourceCapsule/
 * credential/artifactManifest32 each, then canonical SEC1 paymentKey65 (491-byte prefix),
 * mandatory LE UInt32 destinationAccountOriginalLength, then those exact AccountId bytes.
 * Send length1..4096, Unload length0; exact total495+length. No491-byte fallback.
 * The original is authenticated display DATA, not an I105 literal or chain discriminator.
 * Copyable DATA cannot reconstruct the actual retained Native review. Free with connect_norito_free.
 * Review may instead return66 existing request: outer sequence/detail0, exact LE header
 * {u32 innerKind,u32 innerDetail,u128 innerSequence,u32 innerLength} and <=10034 inner bytes.
 * Inner kinds1/2/3/4/5/10 retain Completion geometry;11 Preparing has all scalars0/empty bytes.
 * Unknown0, nested/control/capability kinds refuse. Total28..10062;66 carries no review token.
 * Review67 is tokenless maintenance: sequence0, detail1 SelectedPending/2 ArchiveFold/6 Busy,
 * empty bytes. Review never returns65 or an unwrapped monetary Completion. */
int32_t connect_norito_kagemusha_wallet_review_v1(uint64_t handle, uint64_t exchange_id,
    const connect_norito_kagemusha_wallet_review_request_v1 *request,
    connect_norito_kagemusha_wallet_result_v1 *out);
/** Consume actual review after fresh hardware approval; current source and ordinary proofs
 * remain mandatory before Advance. The privately bound request ID cannot be replaced.
 * Fresh reviews observe existing binding as66. A retained-preparation review may continue
 * only the exact Entry authenticated at issuance, never bind a new request or replan an
 * existing Send/Unload. Authenticated absence or the same retained Entry can return65
 * with the same live token for typed maintenance. Ordinary execution returns
 * Completion1/2/3/4/5/10; execution never returns18/67. No projection reconstructs authority. */
int32_t connect_norito_kagemusha_wallet_execute_reviewed_v1(uint64_t handle, uint64_t exchange_id,
    uint64_t token, connect_norito_kagemusha_wallet_result_v1 *out);
/** Cancel an in-memory review only; same issuing exchange even after end, no durable custody mutation. */
int32_t connect_norito_kagemusha_wallet_discard_review_v1(uint64_t handle, uint64_t exchange_id, uint64_t token);

/** Additive suffix Unload request. The nonzero request ID is exactly32 bytes and the amount
 * is positive. Charge quote<=1024, certificates<=10034, beneficiary AccountId<=4096:
 * all three are absent (NULL,length0) together or present together. Inputs are borrowed only
 * for the call. Native selects source, anchor, nonce, witness paths and proof originals. */
typedef struct {
    const uint8_t* request_id32;
    connect_norito_kagemusha_wallet_u128_v1 amount;
    const uint8_t* charge_quote; size_t charge_quote_length;
    const uint8_t* charge_certificates; size_t charge_certificates_length;
    const uint8_t* charge_beneficiary; size_t charge_beneficiary_length;
} connect_norito_kagemusha_wallet_suffix_unload_request_v1;

/** Suffix result kinds use the unchanged wallet_result_v1 layout and existing byte free owner.
 * Unless explicitly specified below, sequence/detail are zero. Canonical DATA cannot recreate
 * the actual Native review or claim proof acceptance.
 * 71 NotApplicable: detail1 NoAnchor/2 UnsupportedStep/3 NoSuffix, empty bytes.
 * 72 Verifying: canonical SuffixUnloadProgressV1 frame<=256; no review token.
 * 73 Ready: positive one-use origin-bound review token in sequence_low<=INT64_MAX, high0,
 *    canonical SuffixUnloadReviewProjectionV1 display frame<=12288; detail0.
 * 74 Released: canonical SuffixUnloadReleasedV1 frame<=512; local debit completed,
 *    no online credit/finality verdict. A retry returns the same retained monetary outcome.
 * 75 Instruction: exact registered KagemushaWalletLedgerV1 frame<=544800.
 * 76 StageConfirmed: certified Begin/Append height in sequence_low, high0, commit hash32.
 *    This never means payout. Only70 confirms the Finalize Unload at its certified height.
 * 77 Status: canonical SuffixUnloadStatusV1 frame<=512; scheduling DATA, never a proof verdict.
 * Named resume alone may return77/state7 RequestAbsent: exact queried request32, currentSome,
 * optional folded<=current, reason0 and zero counters. Only a selected index miss permits it;
 * malformed/missing referenced originals remain errors. Global status never returns state7.
 * 78 SignedWire: exact retained signed transaction<=593952; empty means positive index absence.
 *    Corruption, unavailable custody and malformed/foreign records return errors, not absence.
 * Prepare/resume may also return2 Pending (zero scalars/empty bytes) or67 tokenless maintenance
 * (sequence0, empty bytes, detail1 SelectedPending/6 Busy). Execute may return65 only with the
 * SAME live token and detail1 SelectedPending/6 Busy; retry that token in its issuing exchange.
 * Wrong-kind tokens are consumed/rejected. Use discard_review_v1 to drop a suffix review.
 * Attempt/finality may return46 Awaiting (entrypoint32, zero scalars),69 Rejected or70
 * UnloadConfirmed (height in sequence_low, high0/detail0, commit hash32); finality may return68
 * EpochRequired (target height in sequence_low, high0/detail0, empty bytes).
 * These larger caps apply only to named suffix APIs; ordinary API bounds are unchanged. */
int32_t connect_norito_kagemusha_wallet_suffix_unload_status_v1(uint64_t handle,
    connect_norito_kagemusha_wallet_result_v1 *out);
/** One bounded preparation pass; the actual review is bound to this issuing exchange. */
int32_t connect_norito_kagemusha_wallet_suffix_unload_prepare_v1(uint64_t handle, uint64_t exchange_id,
    const connect_norito_kagemusha_wallet_suffix_unload_request_v1 *request,
    connect_norito_kagemusha_wallet_result_v1 *out);
/** Resume retained work or selected Advance; never initiates a fresh unreviewed debit. */
int32_t connect_norito_kagemusha_wallet_suffix_unload_resume_v1(uint64_t handle, uint64_t exchange_id,
    const uint8_t *request_id32, connect_norito_kagemusha_wallet_result_v1 *out);
/** Consume the exact review after fresh hardware approval. No caller financial terms. */
int32_t connect_norito_kagemusha_wallet_suffix_unload_execute_reviewed_v1(uint64_t handle,
    uint64_t exchange_id, uint64_t token, connect_norito_kagemusha_wallet_result_v1 *out);
/** Ordinals are u128 low/high:0 Begin,1..chunk_count Append,chunk_count+1 Finalize; at most513.
 * Begin may be available before Advance; later stages require the retained local release. */
int32_t connect_norito_kagemusha_wallet_suffix_unload_instruction_v1(uint64_t handle,
    const uint8_t *request_id32, uint64_t ordinal_low, uint64_t ordinal_high,
    connect_norito_kagemusha_wallet_result_v1 *out);
/** Read exact retained wire by its monotonic u64 index within this request/stage; never re-sign. */
int32_t connect_norito_kagemusha_wallet_suffix_unload_signed_wire_v1(uint64_t handle,
    const uint8_t *request_id32, uint64_t ordinal_low, uint64_t ordinal_high,
    uint64_t attempt_index, connect_norito_kagemusha_wallet_result_v1 *out);
/** Validate and durably retain the nonempty exact signed wire before any application POST. */
int32_t connect_norito_kagemusha_wallet_suffix_unload_attempt_outcome_v1(uint64_t handle,
    const uint8_t *request_id32, uint64_t ordinal_low, uint64_t ordinal_high,
    const uint8_t *signed_wire, size_t signed_wire_length,
    connect_norito_kagemusha_wallet_result_v1 *out);
/** Nonempty ledger finality<=2113536 is checked against the signed validators. A Core submission
 * is not finality. Confirm Begin before Advance, all Appends before Finalize, and credit only70. */
int32_t connect_norito_kagemusha_wallet_suffix_unload_ingest_finality_v1(uint64_t handle,
    uint64_t exchange_id, const uint8_t *request_id32, uint64_t ordinal_low, uint64_t ordinal_high,
    const uint8_t *signed_wire, size_t signed_wire_length,
    const uint8_t *finality, size_t finality_length,
    connect_norito_kagemusha_wallet_result_v1 *out);

// Mandatory original base authenticated under public build-selected Ed25519 trust.
// Whole app manifest <=8MiB; envelope <=2048; wallet runtime <=128KiB;
// signed genesis <=64MiB; root UTF-8 <=4096. Verifier pack/catalog retain Native caps.
// Four signed base originals are mandatory. BOI signed financialOriginals:null
// with an absent financial trio returns -4/no attempt after authenticating that base.
// Partial offers or signed full selections without all originals return -1.
typedef struct {
    const uint8_t* app_manifest; size_t app_manifest_length;
    const uint8_t* envelope; size_t envelope_length;
    const uint8_t* wallet_runtime; size_t wallet_runtime_length;
    const uint8_t* verifier_pack; size_t verifier_pack_length;
    const uint8_t* producer_inventory; size_t producer_inventory_length;
    const uint8_t* signed_genesis; size_t signed_genesis_length;
    const uint8_t* originals_root; size_t originals_root_length;
    /* Generic signed application release requires canonical registration source DATA (8192 max). */
    const uint8_t* registration_source; size_t registration_source_length;
} connect_norito_kagemusha_wallet_runtime_originals_v1;
// Uses the existing platform custody_root callback and retains the actual provider and
// authenticated originals together before registry admission. No reservation or permission.
/* Move-only opaque actual Runtime+authenticated BoundOriginals; no registry ID or reservation.
 * Native alone constructs it after the exact eight-role originals and full financial graph qualification.
 * Caller owns exact pointer once; serialize registration/close, never copy/dereference/forge.
 * Zero begin creates the owner; failure clears output. Ordinary register refusal preserves it.
 * Register zero transfers once to existing runtime ID and clears pointer. Close zero alone
 * acknowledges custody join and clears pointer; failure retains exact closing owner.
 * New first-release symbols; install_runtime_v1 is retired with no alias. */
typedef struct connect_norito_kagemusha_wallet_installation_attempt_v1 connect_norito_kagemusha_wallet_installation_attempt_v1;
int32_t connect_norito_kagemusha_wallet_installation_begin_v1(
    const connect_norito_kagemusha_wallet_runtime_originals_v1* originals,
    const connect_norito_kagemusha_platform_v1* platform,
    connect_norito_kagemusha_wallet_installation_attempt_v1** out_attempt);
int32_t connect_norito_kagemusha_wallet_installation_register_v1(
    connect_norito_kagemusha_wallet_installation_attempt_v1** attempt, uint64_t* out_runtime);
int32_t connect_norito_kagemusha_wallet_installation_close_v1(
    connect_norito_kagemusha_wallet_installation_attempt_v1** attempt);
/* Rebind only the registration locator's DATA path after copying originals into private storage.
 * source<=8192 and UTF-8 root<=4096; status12 canonical DATA, never proof/admission/copy success.
 * Native validates private no-follow root custody; installation still verifies all originals. */
int32_t connect_norito_kagemusha_wallet_registration_source_relocate_v1(
    const uint8_t* source, size_t source_length, const uint8_t* root, size_t root_length,
    connect_norito_kagemusha_wallet_result_v1* out);

/* First-release C/JNI payment ownership contract. Original Rust workflow ownership.
 * All spans must remain readable and immutable for the synchronous call.
 * All output handles are reset to zero before admission. Handles are positive,
 * type checked, bounded and never reused; each returned owner must be closed.
 * 0=success, -1=invalid, -2=closed/wrong owner, -3=local resource refusal,
 * -4=already consumed/busy, -100=internal. Never infer payment success from status.
 */

uint32_t connect_norito_native_payment_revision_v1(void);
/* Config contains explicit network, chain, authority, endpoint, key algorithm,
 * journal/checkpoint paths, original byte-pool size, retained decisions,
 * max accepted calls and max blocking workers. Key, token and the independent 32-byte finality key stay separate runtime
 * secrets; canonical JSON contains no key and is never persisted by the bridge.
 */
int32_t connect_norito_native_payment_session_open_v1(
    const uint8_t *config, unsigned long config_len,
    const uint8_t *genesis, unsigned long genesis_len,
    const uint8_t *pins, unsigned long pins_len,
    const uint8_t *key, unsigned long key_len,
    const uint8_t *token, unsigned long token_len,
    const uint8_t *finality_key, unsigned long finality_key_len, uint64_t *session);
int32_t connect_norito_native_payment_session_close_v1(uint64_t session);
int32_t connect_norito_native_payment_operation_create_v1(uint64_t session,
    const uint8_t *intent, unsigned long intent_len,
    const uint8_t *fees, unsigned long fees_len, uint64_t *operation);
int32_t connect_norito_native_payment_operation_id_v1(uint64_t operation, uint64_t *bytes);
int32_t connect_norito_native_payment_operation_close_v1(uint64_t operation);
/* Construct one original future; no paid action occurs until wait starts.
 * Only submit may authorize a replacement attempt after authenticated rejection.
 */
int32_t connect_norito_native_payment_start_submit_v1(uint64_t operation,
    const uint8_t *options, unsigned long options_len, uint64_t *call);
int32_t connect_norito_native_payment_start_resume_v1(uint64_t operation,
    const uint8_t *options, unsigned long options_len, uint64_t *call);
int32_t connect_norito_native_payment_start_recover_v1(uint64_t operation,
    const uint8_t *options, unsigned long options_len, uint64_t *call);
/* wait blocks only the caller-supplied executor thread. cancel requests observation
 * cancellation; wait may continue joining already accepted blocking workers.
 * Admission and original pool custody survive close/cancel until actual completion.
 */
int32_t connect_norito_native_payment_call_wait_v1(uint64_t call, uint64_t *outcome);
int32_t connect_norito_native_payment_call_cancel_v1(uint64_t call);
int32_t connect_norito_native_payment_call_close_v1(uint64_t call);
int32_t connect_norito_native_payment_outcome_info_v1(uint64_t outcome, uint64_t *bytes);
/* Absent receipt is zero and is not an error. Only successful native verification
 * can yield a nonzero receipt. Original typed failures stay in outcome until close.
 */
int32_t connect_norito_native_payment_outcome_receipt_v1(uint64_t outcome, uint64_t *receipt);
int32_t connect_norito_native_payment_outcome_close_v1(uint64_t outcome);
/* projection: 0=transaction hash, 1=settlement JSON, 2=fee JSON, 3=execution Norito.
 * Every projection is informational and cannot reconstitute a receipt capability.
 */
int32_t connect_norito_native_payment_receipt_bytes_v1(uint64_t receipt, uint8_t projection, uint64_t *bytes);
int32_t connect_norito_native_payment_receipt_close_v1(uint64_t receipt);
/* Receiver options contain exact expected hash (optional), byte budget and account
 * discriminant. Pins/complete expected intent are independently caller selected.
 */
int32_t connect_norito_native_payment_receiver_open_v1(
    const uint8_t *options, unsigned long options_len,
    const uint8_t *genesis, unsigned long genesis_len,
    const uint8_t *pins, unsigned long pins_len,
    const uint8_t *intent, unsigned long intent_len, uint64_t *receiver);
int32_t connect_norito_native_payment_receiver_verify_next_v1(uint64_t receiver,
    const uint8_t *proof, unsigned long proof_len, uint64_t *outcome);
int32_t connect_norito_native_payment_receiver_receipt_v1(uint64_t receiver,
    const uint8_t *evidence, unsigned long evidence_len, uint64_t *outcome);
int32_t connect_norito_native_payment_receiver_close_v1(uint64_t receiver);
int32_t connect_norito_native_payment_inbox_open_v1(
    const uint8_t *options, unsigned long options_len, uint64_t *inbox);
int32_t connect_norito_native_payment_inbox_credit_v1(uint64_t inbox, uint64_t receipt,
    const uint8_t *customer, unsigned long customer_len,
    const uint8_t *destination, unsigned long destination_len, uint8_t *credit_status);
int32_t connect_norito_native_payment_inbox_notification_v1(uint64_t inbox, uint64_t receipt,
    const uint8_t *customer, unsigned long customer_len,
    const uint8_t *destination, unsigned long destination_len, uint64_t *bytes);
int32_t connect_norito_native_payment_inbox_acknowledge_v1(uint64_t inbox, uint64_t receipt,
    const uint8_t *customer, unsigned long customer_len,
    const uint8_t *destination, unsigned long destination_len);
int32_t connect_norito_native_payment_inbox_close_v1(uint64_t inbox);
/* Output snapshots retain their original WorkflowBytes pool. Read never allocates
 * a second Rust backing. A short caller buffer reports required length without copy.
 */
int32_t connect_norito_native_payment_bytes_read_v1(uint64_t bytes,
    uint8_t *destination, unsigned long capacity, unsigned long *required);
int32_t connect_norito_native_payment_bytes_close_v1(uint64_t bytes);

/* Canonical full returns retain the original successful payment unchanged. */
int32_t connect_norito_native_payment_full_return_create_v1(uint64_t id, uint64_t original, const uint8_t* expiry, unsigned long expiry_len, const uint8_t* fees, unsigned long fees_len, uint64_t* out);
int32_t connect_norito_native_payment_operation_return_terms_v1(uint64_t id, uint64_t* out);
int32_t connect_norito_native_payment_outcome_linked_return_v1(uint64_t id, uint64_t* out);
int32_t connect_norito_native_payment_linked_return_original_v1(uint64_t id, uint64_t* out);
int32_t connect_norito_native_payment_linked_return_reverse_v1(uint64_t id, uint64_t* out);
int32_t connect_norito_native_payment_linked_return_link_v1(uint64_t id, uint64_t* out);
int32_t connect_norito_native_payment_full_return_verify_v1(uint64_t original, uint64_t reverse, const uint8_t* expiry, unsigned long expiry_len, const uint8_t* fees, unsigned long fees_len, uint64_t* out);
int32_t connect_norito_native_payment_linked_return_close_v1(uint64_t id);

#ifdef __cplusplus
} // extern "C"
#endif

#endif // CONNECT_NORITO_BRIDGE_H
