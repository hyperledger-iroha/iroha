import assert from "node:assert/strict";
import { createHash } from "node:crypto";
import { readFileSync } from "node:fs";
import test from "node:test";
import { actions, inputs, frames, NetworkId } from "./institutionalCommitmentSamples.mjs";
import { inspectInstitutionalCommitmentPreimagesV1 as inspect, inspectInstitutionalCancellationWrapperV1 as inspectWrapper } from "../src/public/transactionCodec.js";

function fixture(name, expected) {
  const raw = readFileSync(new URL(`./fixtures/${name}`, import.meta.url));
  assert.equal(createHash("sha256").update(raw).digest("hex"), expected);
  return JSON.parse(raw);
}
const ref = fixture("institutional_compiled_commitment_frames_v1.json", "f6c57e44c4846f1e5b0a875d3fbfc54d344b0b38854ca0f4679694fd869ea4b6");
const maker = fixture("institutional_payment_native_vectors_v1.json", ref.maker_fixture_sha256);
const checker = fixture("institutional_checker_native_vectors_v1.json", ref.checker_fixture_sha256);
const account = fixture("native_account_inspection_archive_capture_v1.json", "36d1edcc9951a690f12117819ee40cce9544feb83f2c223e38d519a63b093260");
function frame(name) {
  const captured = ref[name];
  const full = Buffer.from(captured.frame_base64, "base64");
  assert.equal(full.subarray(6, 22).toString("hex"), captured.schema_hex);
  assert.deepEqual(full.subarray(40), Buffer.from(captured.bare_base64, "base64"));
  return full;
}
test("compiled institution occurrence agrees with the independent native maker and checker instruction IDs", () => {
  const { proposal_nonce: nonce, terms } = maker.vectors[0].instruction.ProposeInstitutionalPaymentV1;
  const { proposal_id: occurrence } = maker.vectors[1].instruction.ApproveInstitutionalPaymentV1;
  assert.equal(terms.account_id, account.multisig.account_id);
  const args = { operation: "propose", networkId: NetworkId.parse(maker.network_id),
    payerAccountArchiveHex: Buffer.from(account.multisig.account_id_norito_base64, "base64").subarray(40).toString("hex"),
    institutionalProposalNonceHex: nonce, institutionalProposalIdHex: occurrence };
  const only = { institutionalOccurrenceFrame: frame("institutional_occurrence"), cancellationOccurrenceFrame: null, cancellationInstructionsFrame: null };
  assert.equal(inspect(only, args).institutionalProposalIdHex, occurrence);
  assert.throws(() => inspect({ ...only, institutionalOccurrenceFrame: Buffer.from(ref.institutional_occurrence.bare_base64, "base64") }, args));
});

test("both fresh compiled cancellation frames match the native checker wrapper, separate from maker terms", () => {
  // This independent Core carrier supplies only the original occurrence tuple.
  // Its terms differ. Read cancellation terms, vector and nonce from checker.json.
  const carrier = actions.cases.find(c => c.operation === "cancel_approve").carrier;
  const core = inputs("cancel_approve", carrier);
  const selected = checker.cases.find(c => c.operation === "cancel_approve");
  const observed = checker.original_response;
  const cancel = checker.cancellation_response.cancellation;
  assert.equal(core.networkId.toString(), observed.observation.network_id);
  assert.equal(core.institutionalProposalIdHex, observed.proposal.proposal_id);
  assert.equal(core.institutionalProposalNonceHex, observed.proposal.proposal_nonce);
  assert.notEqual(core.termsHashHex, selected.terms_hash_hex);
  const networkId = NetworkId.parse(observed.observation.network_id);
  const wrapper = inspectWrapper(Buffer.from(cancel.native_base64, "base64"), {
    networkId, payerAccountArchiveHex: core.payerAccountArchiveHex,
    proposalIdHex: observed.proposal.proposal_id, termsHashHex: selected.terms_hash_hex,
    cancellationProposalIdHex: cancel.proposal_id,
  });
  const args = { operation: "cancel_approve", networkId, payerAccountArchiveHex: core.payerAccountArchiveHex,
    institutionalProposalIdHex: observed.proposal.proposal_id, institutionalProposalNonceHex: observed.proposal.proposal_nonce,
    termsHashHex: selected.terms_hash_hex, cancellationProposalNonceHex: wrapper.proposalNonceHex,
    cancellationProposalIdHex: cancel.proposal_id, instructionsHashHex: cancel.instructions_hash_hex,
    cancellationInstructionsArchiveHex: wrapper.instructionsArchiveHex };
  const combined = { institutionalOccurrenceFrame: frames(carrier).institutionalOccurrenceFrame,
    cancellationOccurrenceFrame: frame("cancellation_occurrence"), cancellationInstructionsFrame: frame("cancellation_instructions") };
  const read = inspect(combined, args);
  assert.equal(read.cancellationProposalIdHex, cancel.proposal_id);
  assert.equal(read.instructionsHashHex, cancel.instructions_hash_hex);
  assert.throws(() => inspect({ ...combined, institutionalOccurrenceFrame: frame("institutional_occurrence") }, args));
  assert.throws(() => inspect(combined, { ...args, termsHashHex: core.termsHashHex }));
});
