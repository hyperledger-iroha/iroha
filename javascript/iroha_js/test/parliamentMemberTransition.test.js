// SPDX-License-Identifier: Apache-2.0

import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { readFileSync } from "node:fs";
import test from "node:test";
import { fileURLToPath } from "node:url";

import {
  PARLIAMENT_PUBLIC_TRANSITIONS_V1,
  PARLIAMENT_TRANSITION_SUBMIT_WIRE_ID_V1,
  buildParliamentTransitionInstruction,
} from "../src/index.js";
import { noritoDecodeInstruction, noritoEncodeInstruction } from "../src/norito.js";
import { makeNativeTest, nativeBinding } from "./helpers/native.js";

// The native codec and Torii check the same instructions against the same frames.
const FIXTURE = JSON.parse(readFileSync(new URL(
  "../../../fixtures/governance/parliament_member_transitions_v1.json", import.meta.url,
), "utf8"));
const ID = (byte) => byte.toString(16).padStart(2, "0").repeat(32);
const ATTEMPT_ID = ID(0xab);
const OTHER_PAYLOADS = {
  EscalateRisk: { target: { tier: "Standard" } },
  RegisterSortitionRequest: { requests: [{ sequence: 0, request: {} }] },
  ConsumeSortitionPulseBatch: {
    request_ids: [ID(1)], beacon_session_id: ID(1), pulse_height: 1, pulse_id: ID(2),
  },
  BeginInvitationAcceptance: { election_attempt_id: ID(1) },
  FailBodyElectionNoRoster: { election_attempt_id: ID(1) },
  SealBodyRoster: { election_attempt_id: ID(1) },
  AdvanceBodyPhase: { body_instance_id: ID(1), target: { phase: "Evidence" } },
  FailPublicFindingNoResult: { body_instance_id: ID(1) },
};

test("member transitions build the instruction whose native frame Torii drafts", () => {
  assert.equal(FIXTURE.wire_id, PARLIAMENT_TRANSITION_SUBMIT_WIRE_ID_V1);
  for (const { name, governance_attempt_id, transition, instruction } of FIXTURE.cases) {
    const before = structuredClone(transition);
    assert.deepEqual(
      buildParliamentTransitionInstruction({ governanceAttemptId: governance_attempt_id, transition }),
      instruction,
      name,
    );
    assert.deepEqual(transition, before, name);
  }
  // The builder writes the canonical JSON for the shorter spellings that a draft request admits.
  const [accept] = FIXTURE.cases;
  const endorse = FIXTURE.cases.at(-1);
  const short = structuredClone(accept.transition);
  delete short.payload.decision.details;
  assert.deepEqual(
    buildParliamentTransitionInstruction({
      governanceAttemptId: accept.governance_attempt_id, transition: short,
    }),
    accept.instruction,
  );
  const buffered = structuredClone(endorse.transition);
  buffered.payload.result_root = Buffer.from(buffered.payload.result_root);
  assert.deepEqual(
    buildParliamentTransitionInstruction({
      governanceAttemptId: endorse.governance_attempt_id, transition: buffered,
    }),
    endorse.instruction,
  );
});

const nativeTest = makeNativeTest(test, {
  require: ["instructionJsonFromWirePair", "noritoDecodeInstruction", "noritoEncodeInstruction"],
});

nativeTest("the native codec frames every built member transition exactly as Torii drafts it", () => {
  const prefix = 753;
  for (const { name, governance_attempt_id, transition, payload_hex } of FIXTURE.cases) {
    const built = buildParliamentTransitionInstruction({
      governanceAttemptId: governance_attempt_id, transition,
    });
    const drafted = Buffer.from(payload_hex, "hex");
    const frame = Buffer.from(noritoEncodeInstruction(built, prefix));
    assert.ok(frame.includes(drafted), `${name}: the frame holds the drafted payload`);
    assert.deepEqual(
      JSON.parse(noritoDecodeInstruction(frame, prefix, { parseJson: false })), built, name,
    );
    assert.deepEqual(
      JSON.parse(nativeBinding.instructionJsonFromWirePair(FIXTURE.wire_id, drafted, prefix)),
      built,
      name,
    );
  }
});

test("the member transition builder refuses every other transition and malformed input", () => {
  const member = new Set(FIXTURE.cases.map(({ transition }) => transition.transition));
  for (const { jsonTag, jsonPayloadRequired } of PARLIAMENT_PUBLIC_TRANSITIONS_V1) {
    if (member.has(jsonTag)) continue;
    const transition = jsonPayloadRequired
      ? { transition: jsonTag, payload: OTHER_PAYLOADS[jsonTag] }
      : { transition: jsonTag };
    assert.throws(() => buildParliamentTransitionInstruction({
      governanceAttemptId: ATTEMPT_ID, transition,
    }), /not a member's own/u, jsonTag);
  }
  for (const tag of ["RecordBallotDropout", "RegisterBallotParticipant", "MarkEnacted"]) {
    assert.throws(() => buildParliamentTransitionInstruction({
      governanceAttemptId: ATTEMPT_ID,
      transition: { transition: tag, payload: { ballot_attempt_id: ID(1) } },
    }), /unknown, removed, or automatic-only/u, tag);
  }
  const [{ transition: answer }] = FIXTURE.cases;
  for (const changed of [
    { body: "senate" }, { decision: "Accept" }, { decision: null }, { decision: { decision: "Abstain" } },
    { decision: { decision: "Accept", details: {} } }, { decision: { decision: "Accept", extra: null } },
    { election_attempt_id: ID(0) },
  ]) {
    assert.throws(() => buildParliamentTransitionInstruction({
      governanceAttemptId: ATTEMPT_ID,
      transition: { ...answer, payload: { ...answer.payload, ...changed } },
    }), TypeError, JSON.stringify(changed));
  }
  for (const options of [
    undefined, {}, { transition: answer }, { governanceAttemptId: ID(0), transition: answer },
    { governanceAttemptId: ATTEMPT_ID, transition: answer, expectedTransitionDigest: Array(32).fill(1) },
  ]) {
    assert.throws(() => buildParliamentTransitionInstruction(options), TypeError);
  }
});

test("the member transition types admit only the member actions", () => {
  const result = spawnSync(process.execPath, [
    fileURLToPath(new URL("../node_modules/typescript/bin/tsc", import.meta.url)),
    "--ignoreConfig", "--noEmit", "--strict", "--target", "ES2022", "--module", "NodeNext",
    "--moduleResolution", "NodeNext", "--types", "node",
    fileURLToPath(new URL("./fixtures/typescript/parliamentMemberTransition.types.ts", import.meta.url)),
  ], { encoding: "utf8" });
  assert.equal(result.status, 0, result.stdout + result.stderr);
});
