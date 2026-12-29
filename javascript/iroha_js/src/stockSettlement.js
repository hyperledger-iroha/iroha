// Copyright 2026 Hyperledger Iroha Contributors
// SPDX-License-Identifier: Apache-2.0

/** Wallet-owned Stock settlement review. The only requester input is unsigned Norito bytes. */
import { Buffer } from "buffer";
import { isStructurallyValidPublicKey } from "./authorityWitness.js";
import { CONNECT_SIGN_REQUEST_TX_FRAME_OVERHEAD_V1 } from "./connect.browser.js";
import { connectSignatureLength, MAX_ACCOUNT_PUBLIC_KEY_BYTES } from "./connectApproval.js";
import { encodeGameValueV1, gameHashLiteralV1, gameMessageHashV1 } from "./game.js";
import { NetworkId, networkIdBytes } from "./networkId.js";
import { STOCK_APPLICATION_ID_V1 } from "./noritoGameRegistry.js";
import { KotodamaQuantity, NumericV1 } from "./numericV1.js";
import { stockReplayProofBytesV1 } from "./stockReplay.js";
import {
  CLAIM_FIELDS, MAX_SESSION_BYTES, PROFILE, RECEIPT_FIELDS, copyBytes, exactRecord, requireStock,
} from "./stockSettlementNative.js";
import { requestStockConsent } from "./stockSettlementPrompt.js";
import {
  _inspectStockWalletPayloadV1,
  browserTransactionPayloadHashHex,
  finalizeBrowserInstructionTransaction,
  validateBrowserInstructionTransactionSignable,
} from "./transactionCodec.js";

export { STOCK_APPLICATION_ID_V1, STOCK_REPLAY_PROFILE_ID_V1 } from "./noritoGameRegistry.js";
export { stockCheckpointDigestV1, stockReplayProofBytesV1 } from "./stockReplay.js";
export { canonicalStockSessionV1 } from "./stockSession.js";
export { createNativeStockHistoryV1, splitNativeStockEvidenceV1, deriveStockSettlementV1, inspectNativeStockLobbyV1, inspectNativeStockRecoveryV1, verifyNativeStockOpenReceiptV1, verifyNativeStockFinalityV1, verifyNativeStockReceiptV1, verifyNativeStockClaimV1, verifyNativeStockSettlementV1 } from "./stockSettlementNative.js";

const APPLICATION = gameHashLiteralV1(Buffer.from(STOCK_APPLICATION_ID_V1, "hex"));
const MAX_WALLET_PAYLOAD = 524_288 - CONNECT_SIGN_REQUEST_TX_FRAME_OVERHEAD_V1;
const MAX_TTL_MS = 120_000n;
const MAX_TICKS = 8100;
const BATCH_TICKS = 6;

/** Decode a wallet-validated signable with exactly one entry operation. The signer pays unless `feeSponsor` is set. */
export function inspectStockEntryPayloadV1(signable, assetDefinitionId, maxAmount, operation, feeSponsor) {
  requireStock(["OpenGameSessionV1", "JoinGameSessionV1", "StartGameSessionV1", "CommitStockCheckpointV1",
    "AdvanceGameDeadlineV1", "ExpireGameSessionV1", "ChallengeGameSessionV1", "CommitGameInputsV1", "RevealGameInputsV1"].includes(operation),
    "unsupported entry operation");
  const verified = validateBrowserInstructionTransactionSignable(signable);
  requireStock(verified.signatureAlgorithm === "ml-dsa", "entry requires ML-DSA-65");
  return _inspectStockWalletPayloadV1(verified, assetDefinitionId, maxAmount, operation, undefined, feeSponsor);
}

function quantity(value) {
  requireStock(typeof value === "string" && value.length <= 160, "requires a bounded quantity");
  return NumericV1.decodeQuantityJson(value);
}

function positiveU64(value) {
  return typeof value === "string" && /^[1-9][0-9]{0,19}$/u.test(value)
    && BigInt(value) <= 0xffff_ffff_ffff_ffffn;
}

function inspectAwards(receipt, winners) {
  const { entrants, stake, payout_scale: scale, liability, payout_policy: policy } = receipt;
  requireStock(Array.isArray(entrants) && entrants.length >= 2 && entrants.length <= 8
    && Number.isInteger(scale) && scale >= 0 && scale <= 28, "has invalid entrants or payout scale");
  const wager = quantity(stake);
  requireStock(wager.scale <= scale && (wager.mantissa !== 0n || scale === 0)
    && (policy === "equal_winners_or_refund"
      || (policy === "no_payout" && wager.mantissa === 0n)), "has inconsistent stake or payout policy");
  const units = wager.mantissa * 10n ** BigInt(scale - wager.scale);
  const pool = units * BigInt(entrants.length);
  requireStock(new KotodamaQuantity(pool.toString(), scale).toString() === liability,
    "liability differs from the original stake pool");

  const count = winners.length;
  for (let index = 0; index < count; ++index) {
    requireStock(winners[index] < entrants.length && (index === 0 || winners[index - 1] < winners[index]),
      "requires distinct ordered winning slots");
  }
  const accounts = new Set();
  const awards = [];
  for (let slot = 0; slot < entrants.length; ++slot) {
    const entrant = entrants[slot];
    exactRecord(entrant, ["account", "amount"]);
    const { account, amount } = entrant;
    // Rust rendered the I105 literals with the wallet's deployment prefix.
    requireStock(typeof account === "string" && account.length > 0 && account.length <= 16_384
      && !/[\p{C}\p{Z}]/u.test(account) && !accounts.has(account),
    "has invalid or duplicate entrant accounts");
    accounts.add(account);
    const rank = winners.indexOf(slot);
    let award = 0n;
    if (count === 0) award = units;
    else if (rank >= 0) {
      // Consensus assigns the indivisible remainder in ascending slot order.
      award = pool / BigInt(count) + (BigInt(rank) < pool % BigInt(count) ? 1n : 0n);
    }
    requireStock(new KotodamaQuantity(award.toString(), scale).toString() === amount,
      "native award differs from the verified split");
    awards.push(Object.freeze({ slot, account, amount, winner: rank >= 0 }));
  }
  return Object.freeze(awards);
}

function reviewReceipt(receipt, statement, outcome, sourceDigestHex, assetDefinition) {
  exactRecord(receipt, RECEIPT_FIELDS);
  requireStock(receipt.verified === true && receipt.application_id === APPLICATION
    && receipt.profile_id === PROFILE && receipt.source_digest_hex === sourceDigestHex
    && receipt.asset_definition === assetDefinition
    && Object.entries(statement).every(([field, value]) => receipt[field] === value),
  "native verification does not match this session, statement or asset");
  requireStock(positiveU64(receipt.revision) && Number.isInteger(receipt.next_tick)
    && receipt.next_tick % BATCH_TICKS === 0 && receipt.next_tick >= outcome.terminal_tick
    && receipt.next_tick <= MAX_TICKS
    && receipt.terminal_tick === outcome.terminal_tick && Array.isArray(receipt.winner_slots)
    && receipt.winner_slots.length === outcome.winner_slots.length
    && outcome.winner_slots.every((slot, index) => receipt.winner_slots[index] === slot),
  "native verification differs from the proposed result or history");
  return Object.freeze({
    applicationId: APPLICATION, profileId: PROFILE, sessionId: statement.session_id,
    revision: receipt.revision, sourceDigestHex, manifestHash: statement.manifest_hash,
    rosterHash: statement.roster_hash, disputeRoot: statement.dispute_root,
    transcriptRoot: statement.transcript_root, outcomeHash: statement.outcome_hash,
    terminalTick: outcome.terminal_tick, acceptedThroughTick: receipt.next_tick,
    payoutPolicy: receipt.payout_policy, assetDefinitionId: assetDefinition,
    payoutScale: receipt.payout_scale, stake: receipt.stake, pool: receipt.liability,
    refund: outcome.winner_slots.length === 0 && receipt.payout_policy === "equal_winners_or_refund",
    entrants: inspectAwards(receipt, outcome.winner_slots),
  });
}

function reviewClaim(receipt, expected) {
  exactRecord(receipt, CLAIM_FIELDS);
  const { network, sessionId, sourceDigestHex, xorAssetDefinition, slot, owner, amount, revision } = expected;
  requireStock(receipt.verified === true && receipt.application_id === APPLICATION
    && receipt.network_id === network && receipt.profile_id === PROFILE
    && receipt.session_id === sessionId && receipt.source_digest_hex === sourceDigestHex
    && receipt.revision === revision && positiveU64(receipt.terminal_height)
    && receipt.asset_definition === xorAssetDefinition && receipt.slot === slot
    && receipt.owner === owner && receipt.remaining === amount,
    "claim differs from the verified owner, balance or settled revision");
  const scale = receipt.payout_scale;
  requireStock(Number.isInteger(scale) && scale >= 0 && scale <= 28, "claim has invalid payout scale");
  function units(value) {
    const numeric = quantity(value);
    requireStock(numeric.scale <= scale, "claim is below the payout quantum");
    return numeric.mantissa * 10n ** BigInt(scale - numeric.scale);
  }
  const unpaid = units(amount);
  requireStock(unpaid > 0n && unpaid <= units(receipt.award) && unpaid <= units(receipt.liability),
    "claim exceeds the award or unpaid liability");
  return {
    applicationId: APPLICATION, profileId: PROFILE, sessionId, sourceDigestHex, revision,
    terminalHeight: receipt.terminal_height, slot, owner, amount, award: receipt.award,
    assetDefinitionId: xorAssetDefinition, liability: receipt.liability, payoutScale: scale,
  };
}

// Operation is fixed by the wallet entrypoint. Never choose the review path
// from a requester-supplied flag or downgrade a refused settlement to a claim.
async function prepareStockRequest(operation, payload, pins, wallet) {
  // Retain only owned byte snapshots and the wallet's original callbacks across awaits.
  const { networkId, networkPrefix, authority, sessionId, xorAssetDefinition, maxFee,
    nativeIdentity, baseUrl } = pins;
  const claim = operation === "ClaimGamePayoutV1";
  const { owner, slot, amount, revision, payoutIdentity } = claim ? pins : {};
  // The wallet selects the payer. A request cannot add, drop or replace it.
  const feeSponsor = pins.feeSponsor === undefined ? undefined : Object.freeze({
    programId: pins.feeSponsor.programId, programRevision: pins.feeSponsor.programRevision,
  });
  const { readFinalizedSession, isCurrent } = wallet;
  const verify = claim ? wallet.verifyClaim : wallet.verifySettlement;
  requireStock(typeof readFinalizedSession === "function" && typeof verify === "function"
    && typeof isCurrent === "function", "requires an independent session reader and native verifier");
  const network = NetworkId.fromBytes(networkIdBytes(networkId)).toString();
  const payloadBytes = copyBytes(payload, MAX_WALLET_PAYLOAD, "transaction");
  const signingPublicKey = copyBytes(pins.signingPublicKey, MAX_ACCOUNT_PUBLIC_KEY_BYTES, "signing key");
  const payloadHashHex = browserTransactionPayloadHashHex(payloadBytes, networkPrefix);
  const signable = validateBrowserInstructionTransactionSignable({
    networkId, networkPrefix, authority, signingPublicKey, payloadBytes, payloadHashHex,
    ...(nativeIdentity === undefined ? {} : { nativeIdentity, baseUrl }),
    ...(payoutIdentity === undefined ? {} : { payoutIdentity }),
    ...(pins.sponsorIdentity === undefined ? {} : { sponsorIdentity: pins.sponsorIdentity }),
  });
  const algorithm = signable.signatureAlgorithm;
  requireStock(algorithm === "ml-dsa" && isStructurallyValidPublicKey(algorithm, signingPublicKey),
    "requires an ML-DSA-65 authority");
  requireStock(quantity(maxFee).mantissa > 0n, "requires a positive fee cap");
  const { body, creationTimeMs, ttlMs } = _inspectStockWalletPayloadV1(
    signable, xorAssetDefinition, maxFee, operation, owner, feeSponsor,
  );
  requireStock(body.session_id === sessionId, "instruction differs from the selected session");
  if (claim) {
    requireStock(positiveU64(revision) && body.slot === slot && slot < 8
      && body.destination === owner && body.amount === amount && quantity(amount).mantissa > 0n,
      "claim differs from the approved owner, amount, slot or revision");
  } else {
    const { proof, outcome } = body;
    requireStock(proof.statement.session_id === sessionId && proof.profile_id === PROFILE
      && proof.version === 1 && proof.statement.network_id === network
      && proof.proof_bytes.length === 52 && outcome.terminal_tick <= MAX_TICKS
      && proof.statement.outcome_hash === gameHashLiteralV1(gameMessageHashV1(networkId, "session-outcome", outcome)),
      "instruction differs from the approved network, session, Stock profile or outcome");
  }
  requireStock(ttlMs !== null && ttlMs > 0n && ttlMs <= MAX_TTL_MS, "requires a bounded lifetime");
  const expires = creationTimeMs + ttlMs;

  function assertCurrent() {
    const now = BigInt(Date.now());
    requireStock(creationTimeMs <= now && now < expires, "is expired or not yet valid");
    requireStock(isCurrent() === true && payloadBytes.length === payload.byteLength
      && payloadBytes.every((byte, index) => byte === payload[index]),
      "request, account or wallet connection changed");
  }

  const lookup = Object.freeze({ networkId: network, sessionId });
  async function source() {
    assertCurrent();
    const value = await readFinalizedSession(lookup);
    assertCurrent();
    return copyBytes(value, MAX_SESSION_BYTES, "finalized session");
  }
  const record = await source();
  const proofBytes = Buffer.from(stockReplayProofBytesV1(record));
  const sourceDigestHex = proofBytes.subarray(4).toString("hex");
  const sessionRecordBytes = Uint8Array.from(record);
  let details;
  if (claim) {
    const receipt = await verify(Object.freeze({ sessionRecordBytes, networkPrefix, slot }));
    details = reviewClaim(receipt, {
      network, sessionId, sourceDigestHex, xorAssetDefinition, slot, owner, amount, revision,
    });
  } else {
    const { proof, outcome } = body;
    requireStock(proofBytes.equals(Buffer.from(proof.proof_bytes)), "proof is for a different finalized session");
    const receipt = await verify(Object.freeze({
      sessionRecordBytes, networkPrefix,
      proofEnvelopeBytes: Uint8Array.from(encodeGameValueV1("ExecutionProofEnvelopeV1", proof)),
      outcomeBytes: Uint8Array.from(encodeGameValueV1("GameOutcomeV1", outcome)),
    }));
    details = reviewReceipt(receipt, proof.statement, outcome, sourceDigestHex, xorAssetDefinition);
  }
  assertCurrent();
  const review = Object.freeze({
    ...details, operation,
    networkId: network, networkPrefix, authority, signatureAlgorithm: algorithm, maxFee,
    ...(feeSponsor === undefined ? {} : { feeSponsor }),
    feeAssetDefinitionId: xorAssetDefinition, creationTimeMs: creationTimeMs.toString(),
    expiresAtMs: expires.toString(), payloadHashHex, payloadByteLength: payloadBytes.length,
  });
  async function refresh() {
    requireStock(record.equals(await source()), "finalized session changed during approval");
    assertCurrent();
  }
  return { review, signable, refresh, assertCurrent };
}

/** Verify and display only. No reusable approval or signing capability is returned. */
async function reviewRequest(operation, payloadBytes, pins, wallet) {
  const { review, refresh } = await prepareStockRequest(operation, payloadBytes, pins, wallet);
  await refresh();
  return review;
}

/**
 * Verify, prompt and sign one request in wallet custody. Never hand an opaque
 * requester-provided hash to the signer, or release an unchecked signature.
 */
async function approveRequest(operation, payloadBytes, pins, wallet) {
  const { confirm, signTransactionHash } = wallet;
  requireStock(typeof confirm === "function" && typeof signTransactionHash === "function",
    "requires wallet confirmation and signing");
  const { review, signable, refresh, assertCurrent } = await prepareStockRequest(operation, payloadBytes, pins, wallet);
  assertCurrent();
  requireStock(await confirm(review) === true, "was not approved");
  await refresh();
  assertCurrent();
  const signature = copyBytes(await signTransactionHash(Object.freeze({
    review, payloadHash: Uint8Array.from(Buffer.from(review.payloadHashHex, "hex")),
  })), connectSignatureLength(review.signatureAlgorithm), "signature");
  assertCurrent();
  const transaction = finalizeBrowserInstructionTransaction(signable, signature, signable.signingPublicKey);
  await refresh();
  assertCurrent();
  return Object.freeze({ ...transaction, signature, review });
}

/**
 * Wallet renderer entrypoint. Only the internally verified review reaches
 * this modal and only an explicit, current user approval reaches the signer.
 */
function approveInWallet(operation, payloadBytes, pins, wallet) {
  const { signal, isCurrent, readFinalizedSession, verifySettlement, verifyClaim, signTransactionHash } = wallet;
  const current = () => !signal?.aborted && isCurrent() === true;
  return approveRequest(operation, payloadBytes, pins, {
    readFinalizedSession, verifySettlement, verifyClaim, signTransactionHash, isCurrent: current,
    confirm: review => requestStockConsent(review, current, signal),
  });
}

/** Verify the ordered awards and the exact fee without signing. */
export function reviewStockSettlementV1(payloadBytes, pins, wallet) {
  return reviewRequest("SettleStockSessionV1", payloadBytes, pins, wallet);
}

/** Verify a full payment to the original owner without signing. */
export function reviewStockClaimV1(payloadBytes, pins, wallet) {
  return reviewRequest("ClaimGamePayoutV1", payloadBytes, pins, wallet);
}

export function approveStockSettlementV1(payloadBytes, pins, wallet) {
  return approveRequest("SettleStockSessionV1", payloadBytes, pins, wallet);
}

export function approveStockClaimV1(payloadBytes, pins, wallet) {
  return approveRequest("ClaimGamePayoutV1", payloadBytes, pins, wallet);
}

export function approveStockSettlementInWalletV1(payloadBytes, pins, wallet) {
  return approveInWallet("SettleStockSessionV1", payloadBytes, pins, wallet);
}

export function approveStockClaimInWalletV1(payloadBytes, pins, wallet) {
  return approveInWallet("ClaimGamePayoutV1", payloadBytes, pins, wallet);
}
