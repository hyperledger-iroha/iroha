// Copyright 2026 Hyperledger Iroha Contributors
// SPDX-License-Identifier: Apache-2.0

/** Browser requester. The wallet independently verifies finalized state and signs at most once. */
import {
  NetworkId, NumericV1, ToriiBrowserClient, normalizeAssetDefinitionId,
} from "@iroha/iroha-js/browser";
import {
  createConnectAppSession, createConnectSessionPreview, registerConnectSession,
} from "@iroha/iroha-js/connect-browser";
import { buildGameInstructionV1, gameHashLiteralV1, gameMessageHashV1 } from "@iroha/iroha-js/game";
import { STOCK_REPLAY_PROFILE_ID_V1, stockReplayProofBytesV1 } from "@iroha/iroha-js/stock-settlement";
import {
  browserSignedTransactionHashHex, browserTransactionPayloadHashHex,
  buildBrowserInstructionTransactionPayload, finalizeBrowserInstructionTransaction,
  validateBrowserInstructionTransactionSignable,
} from "@iroha/iroha-js/transaction-codec";

function hashLiteral(hex) {
  return gameHashLiteralV1(Uint8Array.from(hex.match(/../gu), pair => Number.parseInt(pair, 16)));
}
const PROFILE = hashLiteral(STOCK_REPLAY_PROFILE_ID_V1);
const TTL_MS = 120_000;

function positive(value) {
  return typeof value === "string" && value.length <= 160 && NumericV1.decodeQuantityJson(value).mantissa > 0n;
}

// Torii performs the canonical account decoding and controller binding.
function accountText(value) {
  return typeof value === "string" && value.length > 0 && value.length <= 16_384 && !/[\p{C}\p{Z}]/u.test(value);
}

function validSlot(slot) {
  return Number.isInteger(slot) && slot >= 0 && slot < 8;
}

/** Bind a native-derived SCP1 candidate to the exact selected archive before pairing. */
export async function connectStockSettlementV1({ settlement, sessionRecordBytes, ...pins }) {
  if (!(sessionRecordBytes instanceof Uint8Array)
      || sessionRecordBytes.length === 0 || sessionRecordBytes.length > 4 * 1024 * 1024) {
    throw new TypeError("Stock settlement requires a bounded canonical session archive");
  }
  const expected = stockReplayProofBytesV1(sessionRecordBytes);
  // Canonical round-trip takes ownership of all nested proof and outcome data.
  const instruction = buildGameInstructionV1("SettleStockSessionV1", settlement);
  const { session_id, proof, outcome } = instruction.SettleStockSessionV1;
  if (session_id !== pins.sessionId || proof.statement.session_id !== pins.sessionId
      || proof.statement.network_id !== pins.networkId || proof.version !== 1 || proof.profile_id !== PROFILE
      || proof.proof_bytes.length !== expected.length
      || !expected.every((byte, i) => proof.proof_bytes[i] === byte)
      || outcome.terminal_tick > 8100
      || !outcome.winner_slots.every((slot, i, slots) => validSlot(slot) && (!i || slot > slots[i - 1]))
      || proof.statement.outcome_hash !== gameHashLiteralV1(gameMessageHashV1(pins.networkId, "session-outcome", outcome))) {
    throw new Error("Stock SCP1 candidate differs from the selected network, session, archive or outcome");
  }
  return pair(pins, instruction, {
    operation: "SettleStockSessionV1", terminalTick: outcome.terminal_tick,
    winnerSlots: Object.freeze([...outcome.winner_slots]), outcomeHash: proof.statement.outcome_hash,
  });
}

/** The connected fee payer can be different from the immutable payout owner. */
export async function connectStockClaimV1({ owner, amount, slot, ...pins }) {
  if (!accountText(owner) || !validSlot(slot) || !positive(amount)) {
    throw new TypeError("Stock claim requires an exact owner, slot and positive unpaid amount");
  }
  const claim = { session_id: pins.sessionId, destination: owner, amount, slot };
  return pair(pins, { ClaimGamePayoutV1: claim }, { operation: "ClaimGamePayoutV1", owner, amount, slot });
}

async function pair({
  baseUrl, networkId: network, networkPrefix, sessionId, xorAssetDefinition, maxFee, expectedAuthority,
  signal, fetchImpl = globalThis.fetch, webSocketImpl,
}, instruction, terms) {
  const networkId = NetworkId.parse(network);
  const origin = new URL(baseUrl);
  if (origin.protocol !== "https:" || origin.origin !== baseUrl
      || typeof sessionId !== "string" || !/^hash:[0-9A-F]{64}#[0-9A-F]{4}$/u.test(sessionId)
      || hashLiteral(sessionId.slice(5, 69)) !== sessionId
      || !Number.isInteger(networkPrefix) || networkPrefix < 0 || networkPrefix > 65535
      || normalizeAssetDefinitionId(xorAssetDefinition) !== xorAssetDefinition || !positive(maxFee)
      || (expectedAuthority !== undefined && !accountText(expectedAuthority))) {
    throw new TypeError("Stock requires a canonical HTTPS origin, session, authority and fee cap");
  }
  const controller = new AbortController();
  const signals = [controller.signal, AbortSignal.timeout(5 * 60_000)];
  if (signal !== undefined) signals.push(signal);
  const active = AbortSignal.any(signals);
  active.throwIfAborted();
  const fetchPublic = (url, init) => fetchImpl(url, {
    ...init, redirect: "error", credentials: "omit", cache: "no-store",
    signal: init.signal ? AbortSignal.any([active, init.signal]) : active,
  });
  const client = new ToriiBrowserClient(baseUrl, { networkId, networkPrefix, fetchImpl: fetchPublic });
  const preview = createConnectSessionPreview({ networkId, node: baseUrl });
  let registration;
  let session;
  try {
    registration = await registerConnectSession(baseUrl, preview, { node: baseUrl, fetchImpl: fetchPublic });
    active.throwIfAborted();
    session = createConnectAppSession({
      baseUrl, preview, session: registration, webSocketImpl, fetchImpl: fetchPublic,
      permissions: { methods: ["sign_transaction"], events: [], resources: [] },
      inspectAccountIdentity: (id, options) => client.inspectAccountIdentity(id, options),
    });
  } finally {
    preview.appKeyPair.privateKey.fill(0);
  }
  active.addEventListener("abort", () => { void session.close(); }, { once: true });
  let used = false;
  function close() {
    controller.abort();
  }
  async function sign() {
    if (used) throw new Error("Stock wallet request is single use");
    used = true;
    let deadline;
    try {
      active.throwIfAborted();
      const { accountId, nativeIdentity, signingPublicKey, networkId: accepted } = await session.waitForApproval();
      active.throwIfAborted();
      if (accepted.toString() !== network || !nativeIdentity || signingPublicKey.length !== 1952
          || (expectedAuthority !== undefined && accountId !== expectedAuthority)) {
        throw new Error("Stock requires the selected direct ML-DSA-65 authority and network");
      }
      const binding = { networkId, networkPrefix, authority: accountId, nativeIdentity, baseUrl };
      if (terms.operation === "ClaimGamePayoutV1") {
        binding.payoutIdentity = await client.inspectAccountIdentity(terms.owner, { signal: active });
        active.throwIfAborted();
      }
      const creationTimeMs = Date.now();
      deadline = setTimeout(close, TTL_MS);
      const payloadBytes = buildBrowserInstructionTransactionPayload({
        ...binding, instructions: [instruction], creationTimeMs, ttlMs: TTL_MS,
        feePayment: {
          payer: "authority", chargeLimits: [{ kind: "nexus", assetDefinitionId: xorAssetDefinition, maxAmount: maxFee }],
        },
      });
      const payloadHashHex = browserTransactionPayloadHashHex(payloadBytes, networkPrefix);
      const signable = validateBrowserInstructionTransactionSignable({
        ...binding, payloadBytes, payloadHashHex, signingPublicKey,
      });
      if (signable.signatureAlgorithm !== "ml-dsa") throw new Error("Stock requires ML-DSA-65");
      const signature = await session.signTransaction(payloadBytes);
      active.throwIfAborted();
      const finalized = finalizeBrowserInstructionTransaction(signable, signature, signingPublicKey);
      if (browserSignedTransactionHashHex(finalized.signedTransaction, networkPrefix) !== finalized.hashHex) {
        throw new Error("Stock transaction hash mismatch");
      }
      const now = Date.now();
      if (now < creationTimeMs || now >= creationTimeMs + TTL_MS) throw new Error("Stock transaction expired");
      return Object.freeze({ ...finalized, authority: accountId, expiresAtMs: creationTimeMs + TTL_MS });
    } finally {
      clearTimeout(deadline);
      close();
    }
  }
  return Object.freeze({
    walletUri: registration.wallet_uri,
    terms: Object.freeze({ ...terms, networkId: network, networkPrefix, sessionId, xorAssetDefinition, maxFee, expectedAuthority }),
    sign, close,
  });
}
