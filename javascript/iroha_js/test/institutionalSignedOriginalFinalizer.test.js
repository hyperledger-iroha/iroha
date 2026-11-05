import assert from "node:assert/strict";
import {readFileSync} from "node:fs";
import {createPrivateKey, sign} from "node:crypto";
import {test} from "node:test";
import {NetworkId} from "../src/networkId.js";
import {
  finalizeInstitutionalSignedOriginalV1, finalizeInstitutionalCancellationSignedOriginalV1,
  inspectInstitutionalSignedOriginalV1, inspectInstitutionalCancellationSignedOriginalV1,
} from "../src/public/transactionCodec.js";
import {crc64Xz} from "../src/crc64Xz.js";

const records = JSON.parse(readFileSync(new URL("./fixtures/institutionalSignedOriginalV1.json", import.meta.url)));
const b64 = value => Buffer.from(value, "base64");
function wireReader(frame, start) {
  let length = 0, shift = 0, cursor = start;
  do {
    const octet = frame[cursor++];
    length += (octet & 127) * (2 ** shift);
    if (octet < 128) return cursor + length;
    shift += 7;
  } while (cursor < frame.length && shift <= 28);
  throw new Error("Malformed fixture field");
}
function swappedFields(frame) {
  const body = frame.subarray(40), a = wireReader(body, 0), b = wireReader(body, a);
  const swapped = Buffer.concat([frame.subarray(0, 40), body.subarray(a, b), body.subarray(0, a), body.subarray(b)]);
  swapped.writeBigUInt64LE(crc64Xz(swapped.subarray(40)), 31);
  return swapped;
}

for (const r of records) {
  test(r.serviceFile + " " + r.operation, () => {
    const payload = b64(r.payload), expected = b64(r.signed), options = {...r.constraints, networkId:NetworkId.parse(r.constraints.networkId)};
    for (const key of ["termsNativeBytes","cancellationNativeBytes"]) if (key in options) options[key] = b64(options[key]);
    const cancellation = r.operation.startsWith("cancel_");
    const finalize = cancellation ? finalizeInstitutionalCancellationSignedOriginalV1 : finalizeInstitutionalSignedOriginalV1;
    const inspect = cancellation ? inspectInstitutionalCancellationSignedOriginalV1 : inspectInstitutionalSignedOriginalV1;
    const testSeed = Buffer.alloc(32, r.operation === "propose" ? 21 : 22);
    const testKey = createPrivateKey({format:"der",type:"pkcs8",key:Buffer.concat([Buffer.from("302e020100300506032b657004220420","hex"),testSeed])});
    const signature = sign(null,Buffer.from(r.signingMessage,"hex"),testKey);
    const result = finalize(payload, signature, options);
    assert.equal(result.signatureValid,true);
    assert.deepEqual(Buffer.from(result.signedNativeBytes), expected);
    assert.equal(result.signingMessageHex,r.signingMessage);
    const corrupted = Buffer.from(signature); corrupted[19] ^= 1;
    assert.throws(() => finalize(payload, corrupted, options));
    const changed = Buffer.from(payload); changed[changed.length-1] ^= 1;
    assert.throws(() => finalize(changed, signature, options));
    assert.throws(() => finalize(payload,signature,{...options,networkId:NetworkId.fromBytes(new Uint8Array(32).fill(8))}));
    assert.throws(() => finalize(payload,signature,{...options,signingPublicKey:"11".repeat(32)}));
    assert.throws(() => inspect(swappedFields(expected),payload,options));
    assert.throws(() => inspect(expected.subarray(1),payload,options));
    const shared = new Uint8Array(new SharedArrayBuffer(64)); shared.set(signature);
    assert.throws(() => finalize(payload, shared, options));
    assert.throws(() => finalize(new Uint8Array(262145), signature, options));
  });
}

for (const [operation, field] of [
  ["approve", "termsNativeBytes"],
  ["approve", "signingPublicKey"],
  ["cancel_approve", "cancellationNativeBytes"],
]) {
  test(`the ${operation} finalizer requires its own ${field} evidence`, () => {
    const record = records.find(row => row.operation === operation);
    const options = { ...record.constraints, networkId: NetworkId.parse(record.constraints.networkId) };
    for (const key of ["termsNativeBytes", "cancellationNativeBytes"]) {
      if (Object.hasOwn(options, key)) options[key] = b64(options[key]);
    }
    const seed = Buffer.alloc(32, 22);
    const privateKey = createPrivateKey({
      format: "der", type: "pkcs8",
      key: Buffer.concat([Buffer.from("302e020100300506032b657004220420", "hex"), seed]),
    });
    const signature = sign(null, Buffer.from(record.signingMessage, "hex"), privateKey);
    const finalize = operation === "approve" ? finalizeInstitutionalSignedOriginalV1 : finalizeInstitutionalCancellationSignedOriginalV1;
    const payload = b64(record.payload);
    assert.equal(finalize(payload, signature, options).signatureValid, true);
    const inherited = field === "signingPublicKey" ? Buffer.from(options[field], "hex") : options[field];
    delete options[field];
    assert.throws(() => finalize(payload, signature, options));
    const original = Object.getOwnPropertyDescriptor(Object.prototype, field);
    try {
      Object.defineProperty(Object.prototype, field, { value: inherited, writable: true, configurable: true });
      assert.throws(() => finalize(payload, signature, options));
    } finally {
      if (original) Object.defineProperty(Object.prototype, field, original);
      else delete Object.prototype[field];
    }
  });
}
