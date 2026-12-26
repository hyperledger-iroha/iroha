import assert from "node:assert/strict";
import { Buffer } from "node:buffer";
import { test } from "node:test";

import {
  buildCancelConfidentialPolicyTransitionInstruction,
  buildCreateElectionInstruction,
  buildFinalizeElectionInstruction,
  buildRegisterZkAssetInstruction,
  buildScheduleConfidentialPolicyTransitionInstruction,
  buildSubmitBallotInstruction,
} from "../src/instructionBuilders.js";

const registration = { assetDefinitionId: "62Fk4FPcMuLvW5QjDGNF2a4jAmjM" };
const election = {
  electionId: "election-1",
  options: 2,
  eligibleRoot: Buffer.alloc(32, 0x09),
  startTs: 100,
  endTs: 200,
  ballotVerifyingKey: "pipa-r/pasta:vk_ballot",
  tallyVerifyingKey: { backend: "pipa-r/pasta", name: "vk_tally" },
};

test("registration accepts a string, an exact key ID or no unshield key", () => {
  const key = { backend: "pipa-r/pasta", name: "vk_unshield" };
  for (const unshieldVerifyingKey of [undefined, null, key, "pipa-r/pasta:vk_unshield"]) {
    const { zk } = buildRegisterZkAssetInstruction({ ...registration, unshieldVerifyingKey });
    assert.deepEqual(zk.RegisterZkAsset, {
      asset: registration.assetDefinitionId,
      vk_unshield: unshieldVerifyingKey == null ? null : key,
    });
  }
  for (const field of ["asset", "definitionId", "asset_definition_id", "vkUnshield", "vk_unshield"]) {
    assert.throws(
      () => buildRegisterZkAssetInstruction({ ...registration, [field]: key }),
      /is not supported/,
    );
  }
});

test("elections require both keys and reject substituted builder fields", () => {
  const payload = buildCreateElectionInstruction(election).zk.CreateElection;
  assert.deepEqual(payload.vk_ballot, { backend: "pipa-r/pasta", name: "vk_ballot" });
  assert.deepEqual(payload.vk_tally, election.tallyVerifyingKey);
  for (const field of ["ballotVerifyingKey", "tallyVerifyingKey"]) {
    for (const value of [undefined, null]) {
      assert.throws(
        () => buildCreateElectionInstruction({ ...election, [field]: value }),
        /plain object/,
      );
    }
  }
  for (const field of [
    "election_id", "eligible_root", "start_ts", "end_ts", "startTimestampMs",
    "endTimestampMs", "vkBallot", "vkTally", "domain_tag",
  ]) {
    assert.throws(
      () => buildCreateElectionInstruction({ ...election, [field]: 1 }),
      /is not supported/,
    );
  }
});

test("verifying key IDs reject alternate names alone and alongside canonical fields", () => {
  const { backend, name } = election.tallyVerifyingKey;
  for (const alternate of [{ backendId: backend, name }, { backend, id: name }, { backend, key: name }]) {
    for (const key of [alternate, { backend, name, ...alternate }]) {
      assert.throws(
        () => buildRegisterZkAssetInstruction({ ...registration, unshieldVerifyingKey: key }),
        /is not supported/,
      );
      assert.throws(
        () => buildCreateElectionInstruction({ ...election, ballotVerifyingKey: key }),
        /is not supported/,
      );
    }
  }
});

test("confidential transitions require an explicit mode and declared field names", () => {
  const cancellation = { ...registration, transitionId: Buffer.alloc(32, 0xbb) };
  const scheduled = { ...cancellation, newMode: "ShieldedOnly", effectiveHeight: 42 };
  const schedule = buildScheduleConfidentialPolicyTransitionInstruction;
  const cancel = buildCancelConfidentialPolicyTransitionInstruction;
  assert.equal(cancel(cancellation).zk.CancelConfidentialPolicyTransition.asset, registration.assetDefinitionId);
  for (const newMode of ["TransparentOnly", "ShieldedOnly", "Convertible"]) {
    const { zk } = schedule({ ...scheduled, newMode, conversionWindow: 10 });
    assert.equal(zk.ScheduleConfidentialPolicyTransition.new_mode, newMode);
    assert.equal(zk.ScheduleConfidentialPolicyTransition.conversion_window, 10);
  }
  for (const newMode of [undefined, null, "shielded_only", "shielded-only", "convertible", " Convertible "]) {
    assert.throws(() => schedule({ ...scheduled, newMode }), /newMode/);
  }
  for (const field of ["asset", "definitionId", "asset_definition_id", "transition_id"]) {
    assert.throws(() => schedule({ ...scheduled, [field]: 1 }), /is not supported/);
    assert.throws(() => cancel({ ...cancellation, [field]: 1 }), /is not supported/);
  }
  for (const field of ["window", "conversion_window", "new_mode", "mode", "effective_height"]) {
    assert.throws(() => schedule({ ...scheduled, [field]: 1 }), /is not supported/);
  }
});

test("ballot and finalization builders use distinct proof fields", () => {
  const { electionId } = election;
  const proof = {
    backend: "pipa-r/pasta",
    proof: Buffer.from("proof"),
    verifyingKeyRef: election.tallyVerifyingKey,
  };
  const ballot = {
    electionId,
    ciphertext: Buffer.from("encrypted"),
    ballotProof: { ...proof, verifyingKeyRef: { backend: proof.backend, name: "vk_ballot" } },
    nullifier: Buffer.alloc(32, 0x06),
  };
  const finalization = { electionId, tally: [1, 2], tallyProof: proof };
  assert.equal(buildSubmitBallotInstruction(ballot).zk.SubmitBallot.ballot_proof.vk_ref.name, "vk_ballot");
  assert.equal(
    buildFinalizeElectionInstruction(finalization).zk.FinalizeElection.tally_proof.vk_ref.name,
    "vk_tally",
  );
  for (const field of [
    "election_id", "proof", "ballot_proof", "ciphertextBytes", "ciphertextB64", "ciphertext_b64",
  ]) {
    assert.throws(() => buildSubmitBallotInstruction({ ...ballot, [field]: proof }), /is not supported/);
  }
  for (const field of ["election_id", "proof", "tally_proof"]) {
    assert.throws(
      () => buildFinalizeElectionInstruction({ ...finalization, [field]: proof }),
      /is not supported/,
    );
  }
});
