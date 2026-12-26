import test from "node:test";
import assert from "node:assert/strict";
import { createHash } from "node:crypto";
import { readFileSync } from "node:fs";
import {
  AccountAddress, NetworkId, ToriiBrowserClient, browserSignedTransactionHashHex,
  browserTransactionPayloadHashHex, finalizeBrowserExecutableBatchTransaction,
  finalizeBrowserInstructionTransaction, validateBrowserExecutableBatchSignable,
  validateBrowserInstructionTransactionSignable,
} from "../src/browser.js";
import { AccountIdBytes } from "../src/accountIdCommitment.js";
import { _browserSignedTransferTransactionHashHex } from "../src/transactionCodec.js";

// Exact signed bytes built by crates/iroha_data_model/tests/native_contract_call_fixture.rs, whose test
// javascript_contract_call_fixture_is_the_native_signed_transaction fails if the native layout changes.
// Pin the entire wire before using any offsets, including the signature and fourth field.
const fixture = JSON.parse(readFileSync(new URL(
  "./fixtures/native_contract_call_commitments_v1.json", import.meta.url,
), "utf8"));
const wire = Buffer.from(fixture.signedTransactionBytesBase64, "base64");
const expected = "dec23a701cfd4b734207e54b56bd7b30475847837006751f52172f9dd2d1c92d";
assert.equal(fixture.transactionHashHex, expected);
assert.equal(fixture.networkPrefix, 753);
assert.equal(wire.length, 855);
assert.equal(createHash("sha256").update(wire).digest("hex"),
  "7bfea35d31f93270cf6a9cd3c446431016fd76de540b6d34beca0b125e7ddb29");
const hash = (bytes, options) => browserSignedTransactionHashHex(bytes, 753, options);
const corrupt = (offset, byte) => Buffer.from(wire).fill(byte, offset, offset + 1);

test("standalone contract admission retains the signed current layout and the Rust hash", () => {
  assert.equal(hash(wire), expected);
  const bare = wire.subarray(1);
  assert.equal(hash(bare, { format: "bare" }), expected);
  assert.throws(() => hash(bare), /version-1/);
  assert.throws(() => hash(bare, { format: "bare", layout: "dense" }));
  assert.throws(() => _browserSignedTransferTransactionHashHex(wire, 753), /Executable::Instructions/);
});

test("standalone invocation, fees, metadata and signed envelope must be exact", () => {
  for (const [offset, byte, reason] of [
    [251, 2, /must use Executable::Instructions/],
    [258, 65, /contractAddress must use canonical/],
    [350, 0, /expectedCodeHash must be a canonical/],
    [353, 0, /entrypoint must not contain control/],
    [368, 2, /arguments uses invalid option tag 2/],
    [370, 4, /arguments.value.bytes is truncated/],
    [374, 1, /arguments exceeds 1048576 bytes/],
    [799, 1, /metadata\[4\] contains invalid JSON/],
    [803, 1, /not a supported single-signature/],
    [805, 2, /authorityWitness has unknown variant 2/],
  ]) {
    assert.throws(() => hash(corrupt(offset, byte)), reason);
  }
  assert.throws(() => hash(wire.subarray(0, 804)), /authorityWitness.length is truncated/);
  assert.throws(() => hash(Buffer.concat([wire, Buffer.of(0)])), /signed transaction contains 1 trailing/);
  // Shorten the argument vector and enclosing fields, leaving an extra byte in the executable.
  const extra = Buffer.from(wire);
  for (const offset of [255, 367, 369, 370]) extra[offset]--;
  assert.throws(() => hash(extra), /executable contains 1 trailing/);
  // Replace Some(1_000_000) with None and correct all enclosing lengths.
  const noGas = Buffer.concat([wire.subarray(0, 460), Buffer.of(1, 0), wire.subarray(471)]);
  for (const offset of [141, 394, 399]) noGas[offset] -= 9;
  assert.throws(() => hash(noGas), /feePayment.gasLimit is required for contract calls/);
});

test("Torii checks the witness commitment before handing the original bytes to transport", async () => {
  const calls = [];
  const client = new ToriiBrowserClient("https://torii.example", {
    networkPrefix: 753,
    fetchImpl: async (url, init) => {
      calls.push([new URL(url).pathname, init.method, Buffer.from(init.body)]);
      throw new Error("offline transport boundary");
    },
  });
  // Change the committed authority while retaining the complete valid witness.
  const mismatch = corrupt(195, 9);
  assert.throws(() => client.submitTransaction(mismatch), /witness does not bind its authority/);
  assert.equal(calls.length, 0);
  await assert.rejects(client.submitTransaction(wire), /offline transport boundary/);
  assert.deepEqual(calls, [["/v1/pipeline/transactions", "POST", wire]]);
});

test("instruction and batch APIs still refuse to sign or finalize standalone calls", (t) => {
  const publicKey = wire.subarray(823);
  const payload = wire.subarray(143, 802);
  const signature = wire.subarray(13, 141).filter((_, index) => index % 2 === 1);
  const id = AccountIdBytes.singleKey("ed25519", publicKey).bytes;
  // As in transactionCodec.dense.test.js, supply only the native literal lookup
  // for this negative test. Signed admission above uses the SDK without doubles.
  t.mock.method(AccountAddress, "parseEncoded", (literal, prefix) => {
    assert.equal(literal, "fixture-authority");
    assert.equal(prefix, 753);
    return { chainDiscriminant: prefix, address: { toI105: () => literal, canonicalBytes: () => id } };
  });
  const signable = {
    networkId: NetworkId.parse("hash:32C903E5B3497E34C2B844EBFE8A39C19E6CF8F95D44C1FFB8BA9DCB42F91149#A2F0"),
    networkPrefix: 753, authority: "fixture-authority", signingPublicKey: publicKey,
    signatureAlgorithm: "ed25519", payloadBytes: payload, payloadHashHex: browserTransactionPayloadHashHex(payload, 753),
  };
  for (const validate of [validateBrowserInstructionTransactionSignable, validateBrowserExecutableBatchSignable]) {
    assert.throws(() => validate(signable), /Executable::Instructions/);
  }
  for (const finalize of [finalizeBrowserInstructionTransaction, finalizeBrowserExecutableBatchTransaction]) {
    assert.throws(() => finalize(signable, { algorithm: "ed25519", signature }, publicKey), /Executable::Instructions/);
  }
});
