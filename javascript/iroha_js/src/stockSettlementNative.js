// Copyright 2026 Hyperledger Iroha Contributors
// SPDX-License-Identifier: Apache-2.0

/** Native Stock archive and receipt boundary. Only bound methods are public. */
import { Buffer } from "buffer";
import { NetworkId, networkIdBytes } from "./networkId.js";
import { decodeGameValueV1, gameHashLiteralV1, gameMessageHashV1 } from "./game.js";
import { defaultNativeRuntime, resolveNativeRuntimeBinding } from "./nativeRuntime.js";
import { STOCK_REPLAY_PROFILE_ID_V1 } from "./noritoGameRegistry.js";
import { stockReplayProofBytesV1 } from "./stockReplay.js";

export const PROFILE = gameHashLiteralV1(Buffer.from(STOCK_REPLAY_PROFILE_ID_V1, "hex"));
export const MAX_SESSION_BYTES = 4 * 1024 * 1024;
// Match the Stock-specific bounds enforced in iroha_js_host.
const MAX_PROOF_BYTES = 1024;
const MAX_OUTCOME_BYTES = 65_536;
export const RECEIPT_FIELDS = Object.freeze([
  "verified", "network_id", "application_id", "profile_id", "session_id", "manifest_hash",
  "roster_hash", "dispute_root", "transcript_root", "outcome_hash", "source_digest_hex",
  "revision", "next_tick", "terminal_tick", "winner_slots", "payout_policy", "asset_definition",
  "stake", "payout_scale", "liability", "entrants",
]);
export const CLAIM_FIELDS = Object.freeze([
  "verified", "network_id", "application_id", "session_id", "profile_id", "revision",
  "source_digest_hex", "asset_definition", "payout_scale", "liability", "slot", "owner",
  "award", "remaining", "terminal_height",
]);

export function requireStock(condition, message) {
  if (!condition) throw new Error(`Stock settlement ${message}`);
}

export function copyBytes(input, max, field) {
  requireStock(input instanceof Uint8Array && input.byteLength > 0 && input.byteLength <= max,
    `requires bounded ${field} bytes`);
  return Buffer.from(input);
}

export function exactRecord(value, names) {
  requireStock(value !== null && typeof value === "object"
    && [Object.prototype, null].includes(Object.getPrototypeOf(value))
    && Reflect.ownKeys(value).length === names.length
    && names.every(name => Object.hasOwn(Object.getOwnPropertyDescriptor(value, name) ?? {}, "value")),
    "requires a complete native receipt");
}

function checkPrefix(prefix) {
  requireStock(Number.isInteger(prefix) && prefix >= 0 && prefix <= 65535, "network prefix must be a u16");
}

/** @internal SDK source tests can bind a fixed test runtime. */
export function createStockNativeBridgeV1(runtime) {
  /** Authenticate the complete prefix, exact State row and Stock witness quorum. */
  function verifyNativeStockFinalityV1(input) {
    return verifySource(input);
  }

  /** Verify the original approved source, the exact transaction and the resulting State. */
  function verifyNativeStockReceiptV1(input) {
    const { approvedEvidenceBytes, transactionHashHex, previous } = input;
    requireStock(previous !== undefined && typeof transactionHashHex === "string"
      && /^[0-9a-f]{63}[13579bdf]$/u.test(transactionHashHex), "missing approval position or transaction hash");
    return verifySource(input, [
      copyBytes(approvedEvidenceBytes, 64 * 1024 * 1024, "approval evidence"),
      Buffer.from(transactionHashHex, "hex"),
    ]);
  }

  function verifySource({
    policyBytes, evidenceBytes, networkId, networkPrefix, sessionId, previous,
  }, receipt) {
    checkPrefix(networkPrefix);
    const network = NetworkId.fromBytes(networkIdBytes(networkId));
    const validHeight = height => typeof height === "string" && /^[1-9][0-9]{0,19}$/u.test(height)
      && BigInt(height) >= 2n && BigInt(height) < (1n << 64n);
    const validDigest = digest => typeof digest === "string" && /^[a-f0-9]{96}$/u.test(digest);
    requireStock(typeof sessionId === "string" && /^hash:[0-9A-F]{63}[13579BDF]#[0-9A-F]{4}$/u.test(sessionId)
      && gameHashLiteralV1(Buffer.from(sessionId.slice(5, 69), "hex")) === sessionId, "invalid session selection");
    if (previous !== undefined) {
      exactRecord(previous, ["height", "digestHex"]);
      requireStock(validHeight(previous.height) && validDigest(previous.digestHex), "invalid prior position");
    }
    const policy = copyBytes(policyBytes, 34 * 1024 * 1024, "finality policy");
    const proof = copyBytes(evidenceBytes, 64 * 1024 * 1024, "finality evidence");
    const native = resolveNativeRuntimeBinding(runtime);
    const method = receipt ? native.verifyStockReceiptV1 : native.verifyStockFinalityV1;
    requireStock(typeof method === "function", "native finality verifier is unavailable");
    const serialized = method(policy, proof, network.toBytes(), sessionId, networkPrefix,
      previous?.height ?? "", Buffer.from(previous?.digestHex ?? "", "hex"), ...(receipt ?? []));
    requireStock(typeof serialized === "string" && serialized.length <= 2 * MAX_SESSION_BYTES + 1024,
      "invalid finality response size");
    const result = JSON.parse(serialized);
    exactRecord(result, ["network_id", "session_id", "height", "digest_hex", "creation_time_ms", "record_hex"]);
    const { height, digest_hex: digestHex, creation_time_ms: creationTimeMs, record_hex: record } = result;
    requireStock(result.session_id === sessionId && result.network_id === network.toString()
      && validHeight(height) && validDigest(digestHex)
      && typeof creationTimeMs === "string" && /^[1-9][0-9]{0,19}$/u.test(creationTimeMs)
      && BigInt(creationTimeMs) < (1n << 64n)
      && typeof record === "string" && record.length > 0 && record.length <= 2 * MAX_SESSION_BYTES
      && record.length % 2 === 0 && !/[^0-9a-f]/u.test(record)
      && (previous === undefined || BigInt(height) > BigInt(previous.height)
        || (!receipt && height === previous.height && digestHex === previous.digestHex)),
    "invalid authenticated finality position or source");
    return Object.freeze({
      position: Object.freeze({ height, digestHex }), creationTimeMs, sessionRecordBytes: Buffer.from(record, "hex"),
    });
  }

  /** Derive the sole native settlement from a canonical finalized session. No signing or submission. */
  function deriveStockSettlementV1(sessionRecordBytes, networkPrefix) {
    checkPrefix(networkPrefix);
    const record = copyBytes(sessionRecordBytes, MAX_SESSION_BYTES, "source");
    const native = resolveNativeRuntimeBinding(runtime);
    requireStock(typeof native.deriveStockSettlementV1 === "function", "native builder is unavailable");
    const serialized = native.deriveStockSettlementV1(record, networkPrefix);
    requireStock(typeof serialized === "string" && serialized.length <= 2 * (MAX_PROOF_BYTES + MAX_OUTCOME_BYTES) + 128,
      "native proof response exceeds its bound");
    const response = JSON.parse(serialized);
    exactRecord(response, ["proof_envelope_hex", "outcome_hex"]);
    function decode(name, hex, max) {
      requireStock(typeof hex === "string" && hex.length <= max * 2 && /^(?:[0-9a-f]{2})+$/u.test(hex),
        "native builder returned invalid hex");
      return decodeGameValueV1(name, Buffer.from(hex, "hex"));
    }
    const proof = decode("ExecutionProofEnvelopeV1", response.proof_envelope_hex, MAX_PROOF_BYTES);
    const outcome = decode("GameOutcomeV1", response.outcome_hex, MAX_OUTCOME_BYTES);
    requireStock(proof.profile_id === PROFILE
      && Buffer.from(proof.proof_bytes).equals(Buffer.from(stockReplayProofBytesV1(record)))
      && proof.statement.outcome_hash === gameHashLiteralV1(
        gameMessageHashV1(proof.statement.network_id, "session-outcome", outcome),
      ), "native builder returned an inconsistent settlement");
    return { session_id: proof.statement.session_id, proof, outcome };
  }

  /**
   * Node wallet bridge to the sealed Rust verifier. Browser wallets must call an
   * equivalently trusted native verifier through their own authenticated bridge.
   */
  function verifyNativeStockSettlementV1({
    sessionRecordBytes, proofEnvelopeBytes, outcomeBytes, networkPrefix,
  }) {
    checkPrefix(networkPrefix);
    const record = copyBytes(sessionRecordBytes, MAX_SESSION_BYTES, "source");
    const envelope = copyBytes(proofEnvelopeBytes, MAX_PROOF_BYTES, "proof");
    const outcome = copyBytes(outcomeBytes, MAX_OUTCOME_BYTES, "outcome");
    const native = resolveNativeRuntimeBinding(runtime);
    requireStock(typeof native.verifyStockSettlementV1 === "function", "native verifier is unavailable");
    const serialized = native.verifyStockSettlementV1(record, envelope, outcome, networkPrefix);
    requireStock(typeof serialized === "string" && serialized.length <= 256 * 1024,
      "native receipt exceeds its bound");
    const receipt = JSON.parse(serialized);
    exactRecord(receipt, RECEIPT_FIELDS);
    requireStock(receipt.verified === true, "did not pass native verification");
    return receipt;
  }

  /** Inspect the unpaid balance only after authenticating the settled Stock record. */
  function verifyNativeStockClaimV1({ sessionRecordBytes, slot, networkPrefix }) {
    checkPrefix(networkPrefix);
    requireStock(Number.isInteger(slot) && slot >= 0 && slot < 8, "claim requires an original slot");
    const record = copyBytes(sessionRecordBytes, MAX_SESSION_BYTES, "source");
    const native = resolveNativeRuntimeBinding(runtime);
    requireStock(typeof native.verifyStockClaimV1 === "function", "native claim verifier is unavailable");
    const serialized = native.verifyStockClaimV1(record, slot, networkPrefix);
    requireStock(typeof serialized === "string" && serialized.length <= 32 * 1024,
      "native claim receipt exceeds its bound");
    const receipt = JSON.parse(serialized);
    exactRecord(receipt, CLAIM_FIELDS);
    requireStock(receipt.verified === true && receipt.slot === slot, "did not pass native claim verification");
    return receipt;
  }
  return Object.freeze({ deriveStockSettlementV1, verifyNativeStockFinalityV1, verifyNativeStockReceiptV1, verifyNativeStockSettlementV1, verifyNativeStockClaimV1 });
}

export const { deriveStockSettlementV1, verifyNativeStockFinalityV1, verifyNativeStockReceiptV1, verifyNativeStockSettlementV1, verifyNativeStockClaimV1 } =
  /* @__PURE__ */ createStockNativeBridgeV1(defaultNativeRuntime);
