// Copyright 2026 Hyperledger Iroha Contributors
// SPDX-License-Identifier: Apache-2.0

import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { sign } from "../../src/crypto.browser.js";
import { inspectToriiAccountIdentityViaNativeTransport } from "../../src/nativeAccountInspection.js";
import { buildGameInstructionV1, encodeGameValueV1, gameHashLiteralV1, gameMessageHashV1 } from "../../src/game.js";
import {
  buildBrowserInstructionTransactionPayload,
} from "../../src/transactionCodec.js";
import {
  stockReplayProofBytesV1,
  STOCK_REPLAY_PROFILE_ID_V1, STOCK_APPLICATION_ID_V1,
} from "../../src/stockSettlement.js";
import { stockAuthority } from "./stockAuthority.js";

const { publicKey, privateKey, ...identity } = await stockAuthority();
const { networkId, networkPrefix, baseUrl } = identity;
const addresses = JSON.parse(readFileSync(
  new URL("../../../../fixtures/account/address_vectors.json", import.meta.url),
)).cases.positive;
const accounts = addresses.slice(0, 3).map(({ encodings }) => encodings.i105.string);
const hash = byte => gameHashLiteralV1(Buffer.alloc(32, byte));
const asset = "62Fk4FPcMuLvW5QjDGNF2a4jAmjM";
const sessionId = hash(3);
const profile = gameHashLiteralV1(Buffer.from(STOCK_REPLAY_PROFILE_ID_V1, "hex"));
const application = gameHashLiteralV1(Buffer.from(STOCK_APPLICATION_ID_V1, "hex"));

// An independent account sponsors fees. The browser learns its canonical ID from Torii.
const sponsorAccount = addresses[0];
const sponsorIdentity = await inspectToriiAccountIdentityViaNativeTransport(
  { accountId: sponsorAccount.encodings.i105.string, networkId, baseUrl }, async ({ body }) => ({
    ...JSON.parse(body), account_id_hex: sponsorAccount.encodings.canonical_hex,
    kind: "single_key", curve_id: 1, algorithm: "ed25519", controller: { status: "absent" },
  }),
);
const sponsorProgram = Object.freeze({
  sponsorIdentity, programId: sponsorAccount.encodings.i105.string + "/sora_cars",
});

// The browser test doubles only the two wallet-owned native services. The
// transaction, commitments, account binding, signature and finalization are real.
function fixture({ winners = [0, 2], amounts = ["0.02", "0", "0.01"], signer = identity } = {}) {
  const record = Uint8Array.of(7, 9, 3, 1);
  const outcome = { terminal_tick: 4, winner_slots: winners, result: [3, 21] };
  const statement = {
    network_id: networkId.toString(), session_id: sessionId, manifest_hash: hash(5), roster_hash: hash(7),
    transcript_root: hash(9), dispute_root: hash(11),
    outcome_hash: gameHashLiteralV1(gameMessageHashV1(networkId, "session-outcome", outcome)),
  };
  const proofBytes = stockReplayProofBytesV1(record);
  const proof = { version: 1, profile_id: profile, statement, proof_bytes: [...proofBytes] };
  const settlement = { session_id: sessionId, proof, outcome };
  const feePayment = {
    payer: "authority", chargeLimits: [{ kind: "nexus", assetDefinitionId: asset, maxAmount: "0.25" }],
  };
  const creationTimeMs = Date.now();
  const instruction = () => buildGameInstructionV1("SettleStockSessionV1", settlement);
  const payload = overrides => buildBrowserInstructionTransactionPayload({
    ...signer, instructions: [instruction()], creationTimeMs, ttlMs: 120_000, feePayment, ...overrides,
  });
  const pins = { ...signer, signingPublicKey: publicKey, sessionId, xorAssetDefinition: asset, maxFee: "0.25" };
  const receipt = {
    verified: true, ...statement, profile_id: profile, application_id: application,
    source_digest_hex: Buffer.from(proofBytes).subarray(4).toString("hex"), revision: "9007199254740997",
    next_tick: 8100, terminal_tick: outcome.terminal_tick, winner_slots: [...winners],
    payout_policy: "equal_winners_or_refund", asset_definition: asset, payout_scale: 2,
    liability: "0.03", stake: "0.01", entrants: accounts.map((account, i) => ({ account, amount: amounts[i] })),
  };
  const calls = [];
  const wallet = {
    isCurrent: () => true,
    async readFinalizedSession(query) {
      assert.deepEqual(query, { networkId: networkId.toString(), sessionId });
      calls.push("read");
      return record;
    },
    async verifySettlement(request) {
      calls.push("verify");
      assert.equal(request.networkPrefix, networkPrefix);
      assert.deepEqual(request.sessionRecordBytes, record);
      assert.deepEqual(request.proofEnvelopeBytes, Uint8Array.from(encodeGameValueV1("ExecutionProofEnvelopeV1", proof)));
      assert.deepEqual(request.outcomeBytes, Uint8Array.from(encodeGameValueV1("GameOutcomeV1", outcome)));
      return receipt;
    },
    async confirm(review) {
      calls.push("confirm");
      assert.equal(review.authority, signer.authority);
      assert.equal(review.signatureAlgorithm, "ml-dsa");
      assert.equal(review.maxFee, pins.maxFee);
      assert.ok(Object.isFrozen(review));
      if (review.operation === "SettleStockSessionV1") {
        assert.ok(Object.isFrozen(review.entrants) && Object.isFrozen(review.entrants[0]));
      } else {
        assert.equal(review.operation, "ClaimGamePayoutV1");
        assert.ok(review.owner && review.amount);
      }
      return true;
    },
    async signTransactionHash({ review, payloadHash }) {
      calls.push("sign");
      assert.equal(review.payloadHashHex, Buffer.from(payloadHash).toString("hex"));
      return sign(payloadHash, privateKey, { algorithm: review.signatureAlgorithm });
    },
  };
  return { wallet, receipt, pins, record, settlement, payload, instruction, calls, feePayment, creationTimeMs };
}

export { accounts, addresses, fixture, hash, identity, publicKey, sessionId, sponsorProgram };

/** An unrelated fee payer sends the whole unpaid balance to the original participant. */
export async function claimFixture() {
  const f = fixture();
  const id = JSON.parse(readFileSync(
    new URL("../../../../fixtures/account/id_commitment_vectors.json", import.meta.url),
  )).positive.find(entry => entry.name === "single-ml-dsa-65");
  const owner = id.i105.sora;
  const payoutIdentity = await inspectToriiAccountIdentityViaNativeTransport({
    networkId, baseUrl, accountId: owner,
  }, async ({ body }) => ({
    ...JSON.parse(body), account_id_hex: id.canonical_hex, kind: "single_key",
    curve_id: 2, algorithm: "ml-dsa", controller: { status: "absent" },
  }));
  const amount = "0.03";
  const slot = 1;
  const revision = "18446744073709551600";
  const pins = { ...f.pins, owner, payoutIdentity, amount, slot, revision };
  const receipt = {
    verified: true, network_id: networkId.toString(), session_id: sessionId, application_id: application,
    profile_id: profile, source_digest_hex: f.receipt.source_digest_hex, asset_definition: asset,
    owner, slot, revision, terminal_height: "12345", payout_scale: 2, liability: "0.07",
    award: "0.05", remaining: amount,
  };
  const claim = { destination: owner, slot, amount, session_id: sessionId };
  const payload = (changes = {}, overrides = {}) => f.payload({
    payoutIdentity, instructions: [{ ClaimGamePayoutV1: { ...claim, ...changes } }], ...overrides,
  });
  const wallet = {
    ...f.wallet,
    verifyClaim(input) {
      f.calls.push("claim");
      assert.deepEqual(input, { slot, sessionRecordBytes: f.record, networkPrefix });
      return receipt;
    },
  };
  delete wallet.verifySettlement;
  return { ...f, pins, receipt, payload, wallet, ownerHex: id.canonical_hex };
}
