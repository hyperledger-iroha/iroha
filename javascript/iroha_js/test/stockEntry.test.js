// Copyright 2026 Hyperledger Iroha Contributors
// SPDX-License-Identifier: Apache-2.0

import assert from "node:assert/strict";
import test from "node:test";
import { buildGameInstructionV1, encodeGameValueV1, gameMessageHashV1, gameHashLiteralV1 } from "../src/game.js";
import { createNativeRuntime } from "../src/nativeRuntime.js";
import { createStockNativeBridgeV1 } from "../src/stockSettlementNative.js";
import {
  inspectStockEntryPayloadV1, STOCK_APPLICATION_ID_V1, STOCK_REPLAY_PROFILE_ID_V1,
} from "../src/stockSettlement.js";
import { browserTransactionPayloadHashHex, validateBrowserInstructionTransactionSignable } from "../src/transactionCodec.js";
import { fixture, identity, sessionId, publicKey, sponsorProgram } from "./helpers/stockWallet.js";

const { networkId, networkPrefix } = identity;
const manifest = {
  version: 1, application_id: gameHashLiteralV1(Buffer.from(STOCK_APPLICATION_ID_V1, "hex")),
  profile_id: gameHashLiteralV1(Buffer.from(STOCK_REPLAY_PROFILE_ID_V1, "hex")),
  application_parameters: [0, 0, 0, 0], min_participants: 2, max_participants: 2,
  batch_ticks: 6, max_ticks: 8100, max_input_bytes: 12, max_participant_data_bytes: 1,
  access: { kind: "public", public_key: null },
  payout_policy: { kind: "equal_winners_or_refund", value: null },
};
const manifestHash = gameHashLiteralV1(gameMessageHashV1(networkId, "session-manifest", manifest));

test("paid Stock entry selects one exact native operation and fee cap", () => {
  const f = fixture();
  const { xorAssetDefinition: asset, maxFee } = f.pins;
  const bodies = {
    OpenGameSessionV1: { session_id: sessionId, manifest, asset_definition: asset, stake: "3", join_deadline_height: 200 },
    JoinGameSessionV1: {
      session_id: sessionId, expected_manifest_hash: manifestHash,
      expected_asset_definition: asset, expected_stake: "3", application_data: [4],
      input_key: "ee01a00f" + Buffer.from(publicKey).toString("hex").toUpperCase(),
      invitation: null, resources: [],
    },
    StartGameSessionV1: { session_id: sessionId },
    CommitStockCheckpointV1: {
      session_id: sessionId,
      checkpoint: {
        checkpoint: {
          session_id: sessionId, epoch: "0", tick: 6,
          transcript_root: sessionId, state_root: sessionId, terminal: true,
        },
        signatures: [{ slot: 0, signature: "01".repeat(3309) }],
        replay: Array(12).fill(0),
      },
      frontier: null,
    },
    ExpireGameSessionV1: { session_id: sessionId },
    AdvanceGameDeadlineV1: { session_id: sessionId },
    ChallengeGameSessionV1: { session_id: sessionId, epoch: "0", slot: 0, signature: "01".repeat(3309) },
    CommitGameInputsV1: { input: {session_id: sessionId, epoch: "0", start_tick: 0, slot: 0,
      commitment: sessionId, signature: "01".repeat(3309)} },
    RevealGameInputsV1: { reveal: {session_id: sessionId, epoch: "0", start_tick: 0, slot: 0,
      payload: Array(12).fill(0), salt: sessionId} },
  };
  for (const [operation, body] of Object.entries(bodies)) {
    const instruction = buildGameInstructionV1(operation, body);
    const signable = (instructions) => {
      const payloadBytes = f.payload({ instructions });
      return validateBrowserInstructionTransactionSignable({
        ...identity, signingPublicKey: publicKey, payloadBytes,
        payloadHashHex: browserTransactionPayloadHashHex(payloadBytes, networkPrefix),
      });
    };
    const tx = signable([instruction]);
    const inspected = inspectStockEntryPayloadV1(tx, asset, maxFee, operation);
    assert.equal(inspected.ttlMs, 120000n);
    assert.deepEqual(encodeGameValueV1(operation, inspected.body), encodeGameValueV1(operation, body));
    assert.throws(() => inspectStockEntryPayloadV1(tx, asset, "1", operation));
    assert.throws(() => inspectStockEntryPayloadV1(tx, asset, maxFee, "SettleGameSessionV1"));
    assert.throws(() => inspectStockEntryPayloadV1(tx, asset, maxFee, "SettleStockSessionV1"));
    assert.throws(() => inspectStockEntryPayloadV1(tx, asset, maxFee, "CommitGameCheckpointV1"));
    if (operation !== "CommitStockCheckpointV1") {
      assert.throws(() => inspectStockEntryPayloadV1(tx, asset, maxFee, "CommitStockCheckpointV1"));
    }
    assert.throws(() => inspectStockEntryPayloadV1(signable([instruction, instruction]), asset, maxFee, operation));
  }
});

test("a Stock step binds the exact sponsor that the wallet selected", () => {
  const f = fixture();
  const { xorAssetDefinition: asset, maxFee } = f.pins;
  const operation = "StartGameSessionV1";
  const instructions = [buildGameInstructionV1(operation, { session_id: sessionId })];
  const chargeLimits = [{ kind: "nexus", assetDefinitionId: asset, maxAmount: maxFee }];
  const { sponsorIdentity, programId } = sponsorProgram;
  const sponsor = { programId, programRevision: "3" };
  const signable = (feePayment) => {
    const payloadBytes = f.payload({ instructions, feePayment, sponsorIdentity });
    return validateBrowserInstructionTransactionSignable({
      ...identity, sponsorIdentity, signingPublicKey: publicKey, payloadBytes,
      payloadHashHex: browserTransactionPayloadHashHex(payloadBytes, networkPrefix),
    });
  };
  const paid = signable({ payer: "sponsor", ...sponsor, chargeLimits });
  const own = signable({ payer: "authority", chargeLimits });
  assert.equal(inspectStockEntryPayloadV1(paid, asset, maxFee, operation, sponsor).ttlMs, 120000n);
  assert.equal(inspectStockEntryPayloadV1(own, asset, maxFee, operation).ttlMs, 120000n);
  for (const [tx, selected] of [
    [paid, undefined], [own, sponsor],
    [paid, { ...sponsor, programRevision: "4" }], [paid, { ...sponsor, programId: programId + "2" }],
    [paid, { ...sponsor, programRevision: "0" }], [paid, { ...sponsor, payer: "authority" }],
    [paid, { ...sponsor, gasLimit: "1" }], [paid, {}], [paid, null],
  ]) {
    assert.throws(() => inspectStockEntryPayloadV1(tx, asset, maxFee, operation, selected));
  }
  assert.throws(() => inspectStockEntryPayloadV1(paid, asset, "1", operation, sponsor));
  const extra = signable({ payer: "sponsor", ...sponsor, chargeLimits, gasLimit: "5" });
  assert.throws(() => inspectStockEntryPayloadV1(extra, asset, maxFee, operation, sponsor));
});

test("Stock lobby projection checks manifest binding and ordered checkpoint results", () => {
  const f = fixture();
  const lobby = {
    network_id: networkId.toString(), session_id: sessionId, manifest_hash: manifestHash,
    manifest_hex: Buffer.from(encodeGameValueV1("GameManifestV1", manifest)).toString("hex"),
    asset_definition_id: f.pins.xorAssetDefinition, stake: "3", revision: "1",
    deadline_height: "200", phase: "lobby", entrants: [],
  };
  const recovery = { lobby, epoch: "0", next_tick: 0, missing_slots: [], certificate: null };
  const sdk = createStockNativeBridgeV1(createNativeRuntime({
    inspectStockLobbyV1: () => JSON.stringify(lobby),
    inspectStockRecoveryV1: () => JSON.stringify(recovery),
  }));
  assert.equal(sdk.inspectNativeStockLobbyV1(f.record, networkPrefix).manifestHash, manifestHash);
  const recover = (op, height = "200") => sdk.inspectNativeStockRecoveryV1(f.record, op,
    encodeGameValueV1("ExpireGameSessionV1", {session_id: sessionId}), height, networkPrefix);
  assert.equal(recover("ExpireGameSessionV1").phase, "lobby");
  assert.throws(() => recover("AdvanceGameDeadlineV1"));
  assert.throws(() => recover("ExpireGameSessionV1", "0"));
  assert.throws(() => recover("JoinGameSessionV1"));
  assert.equal(recover("ExpireGameSessionV1").certificate, null);

  const publish = (change = {}) => {
    Object.assign(lobby, { phase: "playing", entrants: [0, 1].map((car) => ({
      account: `driver-${car}`, input_key_hex: "00".repeat(1952), car })) });
    recovery.certificate = { tick: 60, terminal: false, winner_slots: [], ...change };
    return sdk.inspectNativeStockRecoveryV1(f.record, "CommitStockCheckpointV1", Buffer.alloc(9000),
      "200", networkPrefix).certificate;
  };
  assert.deepEqual(publish(), { tick: 60, terminal: false, winnerSlots: [] });
  assert.deepEqual(publish({ tick: 5413, terminal: true, winner_slots: [0, 1] }),
    { tick: 5413, terminal: true, winnerSlots: [0, 1] });
  for (const change of [{ tick: 0 }, { tick: 61 }, { tick: 8101, terminal: true }, { terminal: 1 },
    { winner_slots: [0] }, { terminal: true, winner_slots: [1, 1] },
    { terminal: true, winner_slots: [2] }, { extra: 1 }]) {
    assert.throws(() => publish(change), JSON.stringify(change));
  }
  recovery.certificate = null;
  assert.throws(() => sdk.inspectNativeStockRecoveryV1(f.record, "CommitStockCheckpointV1",
    Buffer.of(1), "200", networkPrefix));
  recovery.certificate = { tick: 60, terminal: false, winner_slots: [] };
  assert.throws(() => recover("AdvanceGameDeadlineV1"));

  // A finish inside a batch stays reviewable until its challenge window closes.
  Object.assign(recovery, { next_tick: 5413, certificate: null });
  assert.throws(() => recover("AdvanceGameDeadlineV1"));
  lobby.phase = "selecting_checkpoint";
  assert.equal(recover("AdvanceGameDeadlineV1").nextTick, 5413);

  Object.assign(lobby, { phase: "lobby", entrants: [], manifest_hash: sessionId });
  assert.throws(() => sdk.inspectNativeStockLobbyV1(f.record, networkPrefix));
});
