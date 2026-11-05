import assert from "node:assert/strict";
import test from "node:test";
import { actions, samples, inputs, frames, inspect, NetworkId } from "./institutionalCommitmentSamples.mjs";
import { crc64Xz } from "../src/crc64Xz.js";
import { blake2b256 } from "../src/blake2b.js";

for (const [name, operation, carrier] of samples) {
  const args = inputs(operation, carrier);
  test(`${name} derives selected native commitments and detaches results`, () => {
    const f = frames(carrier), out = inspect(f, args);
    assert.equal(out.status, "structural-only"); assert.ok(Object.isFrozen(out));
    assert.equal(out.institutionalProposalIdHex, args.institutionalProposalIdHex);
    assert.equal(out.cancellationProposalIdHex, args.cancellationProposalIdHex ?? null);
    assert.equal(out.instructionsHashHex, args.instructionsHashHex ?? null);
    f.institutionalOccurrenceFrame.fill(0);assert.equal(out.institutionalProposalNonceHex, args.institutionalProposalNonceHex);
  });
  for (const field of Object.keys(frames(carrier))) {
    test(`${name} requires frame field ${field}`, () => { const f = frames(carrier); delete f[field]; assert.throws(() => inspect(f, args)); });
    if (frames(carrier)[field] === null) {
      test(`${name} refuses extra ${field}`, () => assert.throws(() => inspect({ ...frames(carrier), [field]: Buffer.alloc(1) }, args)));
      continue;
    }
    for (const [label, change] of [
      ["noncanonical magic", b => { b[0] |= 128; }], ["version", b => { b[4] = 1; }], ["schema", b => { b[6] ^= 4; }],
      ["reserved", b => { b[22] = 1; }], ["length", b => { b[23] ^= 1; }], ["CRC", b => { b[31] ^= 1; }], ["flags", b => { b[39] = 0; }],
    ]) test(`${name} rejects ${field} ${label}`, () => { const f = frames(carrier); change(f[field]); assert.throws(() => inspect(f, args)); });
    test(`${name} rejects oversized ${field}`, () => assert.throws(() => inspect({ ...frames(carrier), [field]: Buffer.alloc(8193) }, args)));
  }
  for (const field of Object.keys(args)) {
    test(`${name} rejects missing ${field}`, () => { const a = { ...args }; delete a[field]; assert.throws(() => inspect(frames(carrier), a)); });
    if (field === "operation" || field === "networkId") continue;
    test(`${name} rejects different ${field}`, () => assert.throws(() => inspect(frames(carrier), { ...args, [field]: "11".repeat(32) })));
  }
  test(`${name} rejects an unknown operation, network or extra field`, () => {
    for (const addition of [{ operation: "cancel" }, { networkId: NetworkId.fromBytes(Buffer.alloc(32, 17)) }, { additional: true }]) {
      assert.throws(() => inspect(frames(carrier), { ...args, ...addition }));
    }
  });
}
const cancel = actions.cases.find(c => c.operation === "cancel_propose");
const cancelArgs = inputs(cancel.operation, cancel.carrier);
function reframe(frame, payload) {
  const result = Buffer.concat([frame.subarray(0, 40), payload]);
  result.writeBigUInt64LE(BigInt(payload.length), 23);
  result.writeBigUInt64LE(crc64Xz(payload), 31);
  return result;
}
for (const [name, field, change] of [
  ["noncanonical tuple length", "institutionalOccurrenceFrame", b => Buffer.concat([Buffer.of(160,0), b.subarray(1)])],
  ["changed nonce scalar width", "institutionalOccurrenceFrame", b => { b[b.length-2]=2; return b; }],
  ["wrong generic domain", "cancellationOccurrenceFrame", b => { b[2]^=1;return b; }],
  ["zero generic nonce", "cancellationOccurrenceFrame", b => { b.fill(0,b.length-32);return b; }],
  ["trailing generic bytes", "cancellationOccurrenceFrame", b => Buffer.concat([b,Buffer.of(0)])],
  ["extra Cancel", "cancellationInstructionsFrame", b => { b.writeBigUInt64LE(2n);return b; }],
  ["trailing instruction bytes", "cancellationInstructionsFrame", b => Buffer.concat([b,Buffer.of(0)])],
]) test(`rejects valid-CRC ${name}`, () => {
  const f=frames(cancel.carrier);f[field]=reframe(f[field],change(Buffer.from(f[field].subarray(40))));assert.throws(() => inspect(f,cancelArgs));
});
test("rejects accessors before invocation", () => {
  let invoked=false;const f=frames(cancel.carrier);
  Object.defineProperty(f,"cancellationOccurrenceFrame",{ get(){invoked=true;throw new Error();},enumerable:true });
  assert.throws(() => inspect(f,cancelArgs));assert.equal(invoked,false);
});

function nativeDigest(...chunks) {
  const digest = Buffer.from(blake2b256(Buffer.concat(chunks)));
  digest[digest.length - 1] |= 1;
  return digest.toString("hex");
}

const canonicalFrames = frames(cancel.carrier);
const occurrenceDomain = Buffer.from("iroha.institutional_fee.occurrence.v1\0");
for (const [name, field, wrongDigest] of [
  ["institutional bare tuple", "institutionalProposalIdHex", nativeDigest(occurrenceDomain, canonicalFrames.institutionalOccurrenceFrame.subarray(40))],
  ["institutional domain without terminator", "institutionalProposalIdHex", nativeDigest(occurrenceDomain.subarray(0, -1), canonicalFrames.institutionalOccurrenceFrame)],
  ["generic framed identity", "cancellationProposalIdHex", nativeDigest(canonicalFrames.cancellationOccurrenceFrame)],
  ["framed instruction vector", "instructionsHashHex", nativeDigest(canonicalFrames.cancellationInstructionsFrame)],
  ["sole instruction", "instructionsHashHex", nativeDigest(Buffer.from(cancelArgs.cancellationInstructionArchiveHex, "hex"))],
]) {
  test("refuses digest from " + name, () => {
    assert.notEqual(wrongDigest, cancelArgs[field]);
    assert.throws(() => inspect(canonicalFrames, { ...cancelArgs, [field]: wrongDigest }));
  });
}

test("changed institutional nonce with coherent new frame and digest still differs from retained nonce", () => {
  const changed = frames(cancel.carrier);
  const payload = Buffer.from(changed.institutionalOccurrenceFrame.subarray(40));
  payload[payload.length - 1] ^= 1;
  changed.institutionalOccurrenceFrame = reframe(changed.institutionalOccurrenceFrame, payload);
  const changedId = nativeDigest(occurrenceDomain, changed.institutionalOccurrenceFrame);
  assert.throws(() => inspect(changed, { ...cancelArgs, institutionalProposalIdHex: changedId }), /nonce/);
});

test("changed generic nonce with coherent new frame and digest still differs from selected wrapper", () => {
  const changed = frames(cancel.carrier);
  const payload = Buffer.from(changed.cancellationOccurrenceFrame.subarray(40));
  payload[payload.length - 1] ^= 1;
  changed.cancellationOccurrenceFrame = reframe(changed.cancellationOccurrenceFrame, payload);
  assert.throws(() => inspect(changed, { ...cancelArgs, cancellationProposalIdHex: nativeDigest(payload) }), /nonce/);
});

test("uses intrinsic view bounds without invoking caller geometry", () => {
  const real = frames(cancel.carrier);
  const framed = real.institutionalOccurrenceFrame;
  const storage = new Uint8Array(framed.length + 10);
  storage.set(framed, 6);
  const slice = new DataView(storage.buffer, 6, framed.length);
  for (const key of ["buffer", "byteOffset", "byteLength"]) {
    Object.defineProperty(slice, key, { get() { throw new Error("caller geometry invoked"); } });
  }
  real.institutionalOccurrenceFrame = slice;
  assert.equal(inspect(real, cancelArgs).institutionalProposalIdHex, cancelArgs.institutionalProposalIdHex);
});

test("oversized bytes cannot alias a valid smaller caller-controlled window", () => {
  const real = frames(cancel.carrier);
  const oversized = new Uint8Array(8193);
  oversized.set(real.institutionalOccurrenceFrame);
  Object.defineProperty(oversized, "byteLength", { value: real.institutionalOccurrenceFrame.length });
  real.institutionalOccurrenceFrame = oversized;
  assert.throws(() => inspect(real, cancelArgs), /1\.\.8192/);
});

test("correct commitment bytes on shared storage are refused", () => {
  const real = frames(cancel.carrier);
  const shared = new Uint8Array(new SharedArrayBuffer(real.institutionalOccurrenceFrame.length));
  shared.set(real.institutionalOccurrenceFrame);
  real.institutionalOccurrenceFrame = shared;
  assert.throws(() => inspect(real, cancelArgs), /ordinary ArrayBuffer/);
});
