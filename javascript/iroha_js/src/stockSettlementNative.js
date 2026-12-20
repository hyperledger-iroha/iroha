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

const MAX_EVIDENCE_BYTES = 64 * 1024 * 1024;

function validHeight(height) {
  return typeof height === "string" && /^[1-9][0-9]{0,19}$/u.test(height)
    && BigInt(height) >= 2n && BigInt(height) < (1n << 64n);
}

function validDigest(value) {
  return typeof value === "string" && /^[a-f0-9]{96}$/u.test(value);
}

function checkSession(sessionId) {
  requireStock(typeof sessionId === "string" && /^hash:[0-9A-F]{63}[13579BDF]#[0-9A-F]{4}$/u.test(sessionId)
    && gameHashLiteralV1(Buffer.from(sessionId.slice(5, 69), "hex")) === sessionId, "invalid session selection");
}

function historyPins(policyBytes, networkId, networkPrefix, previous) {
  checkPrefix(networkPrefix);
  const network = NetworkId.fromBytes(networkIdBytes(networkId));
  let prior;
  if (previous !== undefined) {
    exactRecord(previous, ["height", "digestHex"]);
    const { height, digestHex } = previous;
    requireStock(validHeight(height) && validDigest(digestHex), "invalid prior position");
    prior = Object.freeze({ height, digestHex });
  }
  const policy = copyBytes(policyBytes, 34 * 1024 * 1024, "finality policy");
  return { policy, network, prior };
}

function finalizedSource(serialized, network, sessionId, previous, isReceipt) {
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
      || (!isReceipt && height === previous.height && digestHex === previous.digestHex)),
  "invalid authenticated finality position or source");
  return Object.freeze({
    position: Object.freeze({ height, digestHex }), creationTimeMs, sessionRecordBytes: Buffer.from(record, "hex"),
  });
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

  function verifyNativeStockOpenReceiptV1(input) {
    const { transactionHashHex } = input;
    requireStock(typeof transactionHashHex === "string" && /^[0-9a-f]{63}[13579bdf]$/u.test(transactionHashHex),
      "invalid opening transaction hash");
    return verifySource(input, [Buffer.from(transactionHashHex, "hex")]);
  }

  /** Local inspection only. Authenticate the source with verifyNativeStockFinalityV1 first. */
  function inspectNativeStockLobbyV1(sessionRecordBytes, networkPrefix) {
    checkPrefix(networkPrefix);
    const source = copyBytes(sessionRecordBytes, MAX_SESSION_BYTES, "lobby");
    const native = resolveNativeRuntimeBinding(runtime);
    requireStock(typeof native.inspectStockLobbyV1 === "function", "native lobby inspection is unavailable");
    const serialized = native.inspectStockLobbyV1(source, networkPrefix);
    requireStock(typeof serialized === "string" && serialized.length <= 256 * 1024, "invalid lobby size");
    const lobby = JSON.parse(serialized);
    return inspectTerms(lobby, ["lobby", "playing"]);
  }

  /** Review the exact recovery instruction against a separately authenticated row. */
  function inspectNativeStockRecoveryV1(sessionRecordBytes, operation, instructionBytes, height, networkPrefix) {
    checkPrefix(networkPrefix);
    const source = copyBytes(sessionRecordBytes, MAX_SESSION_BYTES, "dispute");
    const body = copyBytes(instructionBytes, 8192, "recovery instruction");
    const phases = {
      ChallengeGameSessionV1: ["playing"], ExpireGameSessionV1: ["lobby"],
      CommitGameInputsV1: ["forced_commit"], RevealGameInputsV1: ["forced_reveal"],
      AdvanceGameDeadlineV1: ["playing", "selecting_checkpoint", "forced_commit", "forced_reveal"],
    };
    requireStock(validHeight(height) && typeof operation === "string" && Object.hasOwn(phases, operation),
      "invalid recovery tip or action");
    const native = resolveNativeRuntimeBinding(runtime);
    requireStock(typeof native.inspectStockRecoveryV1 === "function", "native recovery inspection is unavailable");
    const serialized = native.inspectStockRecoveryV1(source, operation, body, height, networkPrefix);
    requireStock(typeof serialized === "string" && serialized.length <= 256 * 1024, "invalid recovery size");
    const result = JSON.parse(serialized);
    exactRecord(result, ["lobby", "epoch", "next_tick", "missing_slots"]);
    const terms = inspectTerms(result.lobby, phases[operation]);
    const { epoch, next_tick: nextTick, missing_slots: missingSlots } = result;
    requireStock(typeof epoch === "string" && /^(?:0|[1-9][0-9]{0,3})$/u.test(epoch)
      && Number.isInteger(nextTick) && nextTick >= Number(epoch) * 6 && nextTick <= 8100 && nextTick % 6 === 0
      && Array.isArray(missingSlots) && missingSlots.every((s, i) => Number.isInteger(s)
        && s >= 0 && s < terms.entrants.length && (i === 0 || s > missingSlots[i - 1])),
    "invalid recovery terms");
    return Object.freeze({ ...terms, epoch, nextTick, missingSlots: Object.freeze(missingSlots) });
  }

  function inspectTerms(lobby, phases) {
    exactRecord(lobby, ["network_id", "session_id", "manifest_hash", "manifest_hex", "asset_definition_id",
      "stake", "revision", "deadline_height", "phase", "entrants"]);
    const { manifest_hex: manifestHex, entrants, stake, revision, phase } = lobby;
    const row = { networkId: lobby.network_id, sessionId: lobby.session_id, manifestHash: lobby.manifest_hash,
      assetDefinitionId: lobby.asset_definition_id, deadlineHeight: lobby.deadline_height, stake, revision, phase };
    requireStock(typeof manifestHex === "string" && /^(?:[a-f0-9]{2})+$/u.test(manifestHex)
      && phases.includes(row.phase)
      && Array.isArray(entrants) && entrants.length <= 8, "invalid native lobby");
    const manifest = decodeGameValueV1("GameManifestV1", Buffer.from(manifestHex, "hex"));
    requireStock(manifest.profile_id === PROFILE && manifest.access.kind === "public"
      && row.manifestHash === gameHashLiteralV1(gameMessageHashV1(row.networkId, "session-manifest", manifest)),
    "invalid Stock lobby manifest");
    return Object.freeze({ ...row, manifest, entrants: Object.freeze(entrants.map(entry => {
      exactRecord(entry, ["account", "input_key_hex", "car"]);
      requireStock(typeof entry.input_key_hex === "string" && /^[0-9a-f]{3904}$/u.test(entry.input_key_hex)
        && Number.isInteger(entry.car) && entry.car >= 0 && entry.car <= 5
        && typeof entry.account === "string" && entry.account.length > 0, "invalid Stock entrant");
      return Object.freeze({account: entry.account, inputKeyHex: entry.input_key_hex, car: entry.car});
    })) });
  }

  function verifyNativeStockCheckpointV1(sessionRecordBytes, checkpointBytes, networkPrefix) {
    checkPrefix(networkPrefix);
    const source = copyBytes(sessionRecordBytes, MAX_SESSION_BYTES, "initial game");
    const checkpoint = copyBytes(checkpointBytes, 524288, "signed checkpoint");
    const native = resolveNativeRuntimeBinding(runtime);
    requireStock(typeof native.verifyStockCheckpointV1 === "function", "native checkpoint verification is unavailable");
    const serialized = native.verifyStockCheckpointV1(source, checkpoint, networkPrefix);
    requireStock(typeof serialized === "string" && serialized.length <= 1024, "invalid checkpoint receipt");
    const result = JSON.parse(serialized);
    exactRecord(result, ["terminal_tick", "winner_slots"]);
    const { terminal_tick: terminalTick, winner_slots: winnerSlots } = result;
    requireStock(Number.isInteger(terminalTick) && terminalTick > 0 && terminalTick <= 8100
      && Array.isArray(winnerSlots) && winnerSlots.length <= 8
      && winnerSlots.every((s, i) => Number.isInteger(s) && s >= 0 && s < 8 && (i === 0 || s > winnerSlots[i-1])),
    "invalid checkpoint outcome");
    return Object.freeze({terminalTick, winnerSlots: Object.freeze(winnerSlots)});
  }

  function verifySource({
    policyBytes, evidenceBytes, networkId, networkPrefix, sessionId, previous,
  }, receipt) {
    checkSession(sessionId);
    const { policy, network, prior } = historyPins(policyBytes, networkId, networkPrefix, previous);
    const proof = copyBytes(evidenceBytes, MAX_EVIDENCE_BYTES, "finality evidence");
    const native = resolveNativeRuntimeBinding(runtime);
    const method = receipt?.length === 1 ? native.verifyStockOpenReceiptV1
      : receipt ? native.verifyStockReceiptV1 : native.verifyStockFinalityV1;
    requireStock(typeof method === "function", "native finality verifier is unavailable");
    const serialized = method(policy, proof, network.toBytes(), sessionId, networkPrefix,
      prior?.height ?? "", Buffer.from(prior?.digestHex ?? "", "hex"), ...(receipt ?? []));
    return finalizedSource(serialized, network, sessionId, prior, Boolean(receipt));
  }

  /** Start from pinned policy bytes, never from a remote checkpoint or saved digest alone. */
  function createNativeStockHistoryV1({ policyBytes, networkId, networkPrefix, previous }) {
    const { policy, network, prior } = historyPins(policyBytes, networkId, networkPrefix, previous);
    const native = resolveNativeRuntimeBinding(runtime);
    const {
      createStockHistoryV1: create, advanceStockHistoryV1: advance,
      forkStockHistoryV1: fork, clearStockHistoryReviewV1: clear,
      reviewStockHistoryV1: review, receiptStockHistoryV1: receipt,
    } = native;
    requireStock([create, advance, fork, clear, review, receipt].every(fn => typeof fn === "function"),
      "native history verifier is unavailable");
    const started = create(policy, network.toBytes(), networkPrefix,
      prior?.height ?? "", Buffer.from(prior?.digestHex ?? "", "hex"));
    exactRecord(started, ["handle", "firstHeight", "lastHeight"]);
    const { handle, firstHeight, lastHeight } = started;
    requireStock(validHeight(firstHeight) && validHeight(lastHeight)
      && BigInt(firstHeight) <= BigInt(lastHeight)
      && (!prior || BigInt(prior.height) <= BigInt(lastHeight)), "invalid native witness interval");
    return reader(handle, "0", prior);

    function reader(owner, current, floor) {
      requireStock(owner !== null && typeof owner === "object", "invalid native history handle");
      function read({ observationBytes, sessionId }, payment) {
        checkSession(sessionId);
        requireStock(validHeight(current) && (floor === undefined || BigInt(current) >= BigInt(floor.height)),
          "history has not reached its required position");
        const frame = copyBytes(observationBytes, MAX_EVIDENCE_BYTES, "observation");
        const serialized = payment
          ? receipt(owner, frame, sessionId, payment.hash, payment.opening)
          : review(owner, frame, sessionId);
        const source = finalizedSource(serialized, network, sessionId, floor, Boolean(payment));
        requireStock(source.position.height === current, "observation does not match the verified history");
        floor = source.position;
        return source;
      }
      // Keep the capability inside the closure. A fork has its own native
      // verifier and approved row, so a rejected retry cannot move its parent.
      return Object.freeze({
        firstHeight, lastHeight,
        get height() { return current; },
        fork() { return reader(fork(owner), current, floor); },
        clearReview() { clear(owner); },
        advance({ pageBytes, through }) {
          requireStock(validHeight(through) && BigInt(through) > BigInt(current) && BigInt(through) <= BigInt(lastHeight),
            "invalid history target");
          const page = copyBytes(pageBytes, MAX_EVIDENCE_BYTES, "history page");
          const next = advance(owner, page, through);
          requireStock((next === "1" || validHeight(next)) && BigInt(next) <= BigInt(through)
            && BigInt(next) > BigInt(current) && BigInt(next) - BigInt(current) <= 256n,
          "invalid native history progress");
          current = next;
          return next;
        },
        review(input) { return read(input); },
        receipt({ observationBytes, sessionId, transactionHashHex, opening }) {
          requireStock(typeof opening === "boolean" && typeof transactionHashHex === "string"
            && /^[0-9a-f]{63}[13579bdf]$/u.test(transactionHashHex), "invalid history receipt selection");
          return read({ observationBytes, sessionId }, { hash: Buffer.from(transactionHashHex, "hex"), opening });
        },
      });
    }
  }

  /** Produce untrusted transport frames from a bounded archive. No finality is asserted. */
  function splitNativeStockEvidenceV1(evidenceBytes, maxDecisions) {
    requireStock(Number.isInteger(maxDecisions) && maxDecisions >= 1 && maxDecisions <= 256,
      "invalid history page limit");
    const evidence = copyBytes(evidenceBytes, MAX_EVIDENCE_BYTES, "finality evidence");
    const native = resolveNativeRuntimeBinding(runtime);
    requireStock(typeof native.splitStockEvidenceV1 === "function", "native history encoder is unavailable");
    const parts = native.splitStockEvidenceV1(evidence, maxDecisions);
    exactRecord(parts, ["height", "pages", "observationBytes"]);
    const { height, pages, observationBytes } = parts;
    requireStock(validHeight(height) && Array.isArray(pages) && pages.length > 0
      && BigInt(pages.length) <= BigInt(height) && BigInt(pages.length * maxDecisions) >= BigInt(height),
    "invalid history partition");
    const observation = copyBytes(observationBytes, MAX_EVIDENCE_BYTES, "observation");
    let size = observation.length;
    const frames = Array.from(pages, page => {
      const bytes = copyBytes(page, MAX_EVIDENCE_BYTES, "history page");
      size += bytes.length;
      requireStock(size <= 2 * MAX_EVIDENCE_BYTES, "oversized history partition");
      return bytes;
    });
    return Object.freeze({ height, observationBytes: observation, pages: Object.freeze(frames) });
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
  return Object.freeze({ createNativeStockHistoryV1, splitNativeStockEvidenceV1, deriveStockSettlementV1, inspectNativeStockLobbyV1, inspectNativeStockRecoveryV1, verifyNativeStockCheckpointV1, verifyNativeStockOpenReceiptV1, verifyNativeStockFinalityV1, verifyNativeStockReceiptV1, verifyNativeStockSettlementV1, verifyNativeStockClaimV1 });
}

export const { createNativeStockHistoryV1, splitNativeStockEvidenceV1, deriveStockSettlementV1, inspectNativeStockLobbyV1, inspectNativeStockRecoveryV1, verifyNativeStockCheckpointV1, verifyNativeStockOpenReceiptV1, verifyNativeStockFinalityV1, verifyNativeStockReceiptV1, verifyNativeStockSettlementV1, verifyNativeStockClaimV1 } =
  /* @__PURE__ */ createStockNativeBridgeV1(defaultNativeRuntime);
