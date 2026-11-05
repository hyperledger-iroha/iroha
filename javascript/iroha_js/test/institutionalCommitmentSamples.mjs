import assert from "node:assert/strict";
import { createHash } from "node:crypto";
import { readFileSync } from "node:fs";
import { registerHooks } from "node:module";

const sdk = new URL("../src/", import.meta.url);
registerHooks({ resolve(specifier, context, next) {
  const result = next(specifier, context);
  return result.url === new URL("native.js", sdk).href
    ? { ...result, url: new URL("native.browser.js", sdk).href } : result;
} });
const codec = await import("../src/public/transactionCodec.js");
const { NetworkId } = await import("../src/networkId.js");
const inspect = codec.inspectInstitutionalCommitmentPreimagesV1;
const from64 = (value) => Buffer.from(value, "base64");
const hash = (bytes) => createHash("sha256").update(bytes).digest("hex");
function fixture(name, digest) {
  const raw = readFileSync(new URL(`./fixtures/institutional-${name}-cold-recovery-coherent7.json`, import.meta.url));
  assert.equal(hash(raw), digest);
  return JSON.parse(raw);
}
const maker = fixture("maker", "1d03861e2602958285863b1cf27d30716083e247ef77885c54d332417c6641a9");
const maxima = fixture("sponsored-maxima", "7665007c7113955471cc8bff26dc1f20fa94e4f6eee7602f6099b2a8cf9a785a");
const actions = fixture("actions", "4e395954c611e7d67fdec48a66b7801f8e5a7ff8dd7bc80ac1ac7ef9d1ea63ff");
function frames(carrier) {
  const b = carrier.commitment_preimages;
  assert.equal(b.schema, "iroha.institutional_payment.commitment_preimages.v1");
  return { institutionalOccurrenceFrame: from64(b.institutional_occurrence_frame_base64),
    cancellationOccurrenceFrame: b.cancellation_occurrence_frame_base64 === null ? null : from64(b.cancellation_occurrence_frame_base64),
    cancellationInstructionsFrame: b.cancellation_instructions_frame_base64 === null ? null : from64(b.cancellation_instructions_frame_base64) };
}
function signingScope(carrier) {
  const p = carrier.receipt.payload;
  return { networkId: NetworkId.parse(p.network_id), networkPrefix: Number(p.chain_discriminant),
    signingPublicKey: p.owner.context.actorPublicKeyHex, termsNativeBytes: from64(carrier.terms_native_base64) };
}
function original(carrier) {
  return codec.inspectInstitutionalTransactionOriginalV1(from64(carrier.payload_base64), signingScope(carrier)).operation;
}
// All three action fixtures carry the identical native proposal and its independently pinned nonce.
const first = actions.cases.find((c) => c.operation === "approve").carrier;
const actualProposal = from64(first.original_proposal_native_base64);
assert.equal(hash(actualProposal), "00bd239a7ba1a99e47ae61f2228d8044df48f0dfa3e4662a43ccfaa369e8304c");
// Native InstitutionalFeeProposalV1 starts with schema, occurrence and fixed byte-array nonce.
assert.equal(actualProposal.subarray(6, 22).toString("hex"), "54b967a714f943b6dab1ba55aa9367d8");
assert.equal(actualProposal[76], 64);
const retainedNonce = Buffer.from(Array.from({ length: 32 }, (_, n) => {
  assert.equal(actualProposal[77 + 2*n], 1);
  return actualProposal[78 + 2*n];
})).toString("hex");
const payer = original(first).terms.payerAccountArchiveHex;
function inputs(operation, carrier) {
  const p = carrier.receipt.payload;
  const { networkId, networkPrefix, signingPublicKey } = signingScope(carrier);
  if (operation === "propose") {
    const op = original(carrier);
    return { operation, networkId, payerAccountArchiveHex: op.terms.payerAccountArchiveHex,
      institutionalProposalNonceHex: op.proposalNonceHex, institutionalProposalIdHex: p.proposal_id_hex };
  }
  assert.deepEqual(from64(carrier.original_proposal_native_base64), actualProposal);
  const common = { operation, networkId, payerAccountArchiveHex: payer,
    institutionalProposalNonceHex: retainedNonce, institutionalProposalIdHex: p.request.proposal_id_hex };
  if (operation === "approve") return common;
  const args = { operation, networkId, networkPrefix, signingPublicKey, payerAccountArchiveHex: payer,
    payerAccountId: p.request.payer_account_id, proposalIdHex: p.request.proposal_id_hex,
    termsHashHex: p.request.terms_hash_hex, cancellationProposalIdHex: p.cancellation_proposal_id,
    instructionsHashHex: p.cancellation_instructions_hash_hex };
  const projected = codec.inspectInstitutionalCancellationTransactionOriginalV1(from64(carrier.payload_base64), {
    ...args, ...(operation === "cancel_propose" ? {wrapperNonceHex: p.request.cancellation_proposal_nonce_hex}
      : {cancellationNativeBytes: from64(carrier.cancellation_wrapper_native_base64)}) }).operation;
  return { ...common, termsHashHex: args.termsHashHex, cancellationProposalIdHex: args.cancellationProposalIdHex,
    instructionsHashHex: args.instructionsHashHex, ...(operation === "cancel_propose" ? {
      cancellationProposalNonceHex: projected.proposalNonceHex, cancellationInstructionArchiveHex: projected.target.instructionArchiveHex,
    } : { cancellationProposalNonceHex: projected.wrapper.proposalNonceHex, cancellationInstructionsArchiveHex: projected.wrapper.instructionsArchiveHex }) };
}
const samples = [["maker", "propose", maker.carrier], ["maxima", "propose", maxima.carrier], ...actions.cases.map(c => [c.operation, c.operation, c.carrier])];
export { actions, samples, inputs, frames, inspect, NetworkId };
