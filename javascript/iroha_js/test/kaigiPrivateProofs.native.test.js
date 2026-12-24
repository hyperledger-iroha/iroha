import assert from "node:assert/strict";
import { readFileSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import test from "node:test";

import {
  buildCreateKaigiInstruction,
  buildEndKaigiInstruction,
  buildJoinKaigiInstruction,
  buildLeaveKaigiInstruction,
  buildRecordKaigiUsageInstruction,
  NetworkId,
  noritoEncodeInstruction,
} from "@iroha/iroha-js";
import {
  buildKaigiAuthorizationProofV1,
  buildKaigiUsageProofV1,
  verifyKaigiProofV1,
} from "@iroha/iroha-js/crypto";
import { makeNativeTest, nativeBinding } from "./helpers/native.js";

/** Private Kaigi proving over the fixture that every SDK shares. */
const nativeTest = makeNativeTest(test, {
  require: ["buildKaigiAuthorizationProofV1", "buildKaigiUsageProofV1", "verifyKaigiProofV1"],
});
const fixture = JSON.parse(readFileSync(new URL(
  "../../../fixtures/kaigi/private_proofs_v1.json", import.meta.url,
), "utf8"));
const hex = (value) => Buffer.from(value, "hex");
const base64 = (value) => Buffer.from(value, "base64");
const cases = new Map(fixture.cases.map((item) => [item.name, item]));
const callId = { domainId: fixture.domain_id, callName: fixture.call_name };
const rosterRoot = hex(cases.get("end").pre_roster_root);
const outputs = (item) => Buffer.concat(
  [item.commitment, item.nullifier, item.pre_roster_root].map(hex),
);
const keyHash = (name) => hex(name === "usage" ? fixture.usage_key_hash : fixture.authorization_key_hash);

/** The public verification input of one case with the given proof and key. */
function verification(name, proof, verifyingKeyHash = keyHash(name)) {
  const item = cases.get(name);
  const member = name === "join" || name === "leave";
  return {
    networkId: NetworkId.fromBytes(hex(fixture.network_id)), callId, hostId: fixture.host_id,
    preRosterRoot: hex(item.pre_roster_root), proof, verifyingKeyHash,
    ...(name === "usage"
      ? {
          action: "usage", segmentIndex: fixture.segment_index, durationMs: BigInt(fixture.duration_ms),
          billedGas: BigInt(fixture.billed_gas), hostCommitment: hex(item.commitment),
          usageCommitment: hex(item.nullifier),
        }
      : {
          action: { create: "hostCreate", join: "join", leave: "leave", end: "hostEnd" }[name],
          subjectId: member ? fixture.participant_id : fixture.host_id,
          participationSequence: member ? BigInt(fixture.participation_sequence) : 0n,
          commitment: hex(item.commitment), nullifier: hex(item.nullifier),
        }),
  };
}

function prove(name) {
  const context = { networkId: NetworkId.fromBytes(hex(fixture.network_id)), callId, hostId: fixture.host_id };
  const blinding = hex(name === "join" || name === "leave" ? fixture.participant_blinding : fixture.host_blinding);
  const member = {
    ...context, blinding, subjectId: fixture.participant_id,
    participationSequence: BigInt(fixture.participation_sequence),
  };
  const host = { ...context, blinding, subjectId: fixture.host_id, participationSequence: 0n };
  const hostCommitment = hex(cases.get("create").commitment);
  switch (name) {
    case "create":
      return buildKaigiAuthorizationProofV1({
        ...host, action: "hostCreate", preRosterRoot: hex(cases.get("create").pre_roster_root),
      });
    case "join":
      return buildKaigiAuthorizationProofV1({ ...member, action: "join" });
    case "leave":
      return buildKaigiAuthorizationProofV1({
        ...member, action: "leave", activeCommitment: hex(cases.get("join").commitment),
      });
    case "end":
      return buildKaigiAuthorizationProofV1({
        ...host, action: "hostEnd", preRosterRoot: rosterRoot, hostCommitment,
      });
    default:
      return buildKaigiUsageProofV1({
        ...context, blinding, preRosterRoot: rosterRoot, segmentIndex: fixture.segment_index,
        durationMs: BigInt(fixture.duration_ms), billedGas: BigInt(fixture.billed_gas), hostCommitment,
      });
  }
}

function instruction(name, proof) {
  const item = cases.get(name);
  const authorization = {
    commitment: { commitment: hex(item.commitment) }, nullifier: { digest: hex(item.nullifier) },
    rosterRoot: hex(item.pre_roster_root), proof,
  };
  switch (name) {
    case "create":
      return buildCreateKaigiInstruction({
        call: { id: callId, host: fixture.host_id, privacyMode: "ZkRosterV1", roomPolicy: "authenticated" },
        ...authorization,
      });
    case "join":
      return buildJoinKaigiInstruction({ callId, participant: fixture.participant_id, ...authorization });
    case "leave":
      return buildLeaveKaigiInstruction({ callId, participant: fixture.successor_id, ...authorization });
    case "end":
      return buildEndKaigiInstruction({ callId, endedAtMs: fixture.ended_at_ms, ...authorization });
    default:
      return buildRecordKaigiUsageInstruction({
        callId, durationMs: fixture.duration_ms, billedGas: fixture.billed_gas,
        usageCommitment: hex(item.nullifier), proof,
      });
  }
}

/** The numeric codes of the shared fixture by the name that JavaScript errors carry. */
const CODES = new Map([
  ["INVALID_INPUT", -701], ["INVALID_STATEMENT", -702], ["BLINDING_MISMATCH", -703],
  ["PROOF_REJECTED", -704], ["KEY_MISMATCH", -705], ["UNAVAILABLE", -706], ["INTERNAL", -707],
]);
const encode = (value) => noritoEncodeInstruction(value, fixture.chain_discriminant);

nativeTest("JavaScript proofs and instructions match the shared private Kaigi fixture", {
  timeout: 20 * 60 * 1000,
}, () => {
  const directory = process.env.IROHA_KAIGI_PROOF_OUTPUT_DIR;
  for (const [name, item] of cases) {
    const statement = base64(item.statement);
    nativeBinding.verifyKaigiProofV1(
      statement, Buffer.concat([outputs(item), base64(item.proof)]), keyHash(name),
    );
    const proven = prove(name);
    assert.deepEqual(proven.commitment ?? proven.hostCommitment, hex(item.commitment), name);
    assert.deepEqual(proven.nullifier ?? proven.usageCommitment, hex(item.nullifier), name);
    assert.deepEqual(proven.preRosterRoot, hex(item.pre_roster_root), name);
    assert.notDeepEqual(proven.proof, base64(item.proof), name);
    nativeBinding.verifyKaigiProofV1(
      statement, Buffer.concat([outputs(item), proven.proof]), keyHash(name),
    );
    verifyKaigiProofV1(verification(name, proven.proof));
    assert.throws(() => verifyKaigiProofV1(verification(name, proven.proof, Buffer.alloc(32, 1))), /key/u, name);
    // The proof is randomized; every other byte is fixed.
    assert.deepEqual(encode(instruction(name, base64(item.proof))), base64(item.instruction), name);
    if (directory) {
      writeFileSync(join(directory, `js-${name}.norito`), encode(instruction(name, proven.proof)));
    }
  }
});

nativeTest("every shared private Kaigi negative is refused", () => {
  assert.ok(fixture.negatives.length >= 40);
  for (const negative of fixture.negatives) {
    const item = cases.get(negative.case);
    const part = (name, original) => (negative[name] === undefined ? original : base64(negative[name]));
    assert.throws(() => nativeBinding.verifyKaigiProofV1(
      part("statement", base64(item.statement)),
      Buffer.concat([part("outputs", outputs(item)), part("proof", base64(item.proof))]),
      part("key_hash", keyHash(negative.case)),
    ), (error) => error instanceof Error && CODES.get(error.code) === negative.code, `${negative.case}/${negative.name}`);
  }
});
