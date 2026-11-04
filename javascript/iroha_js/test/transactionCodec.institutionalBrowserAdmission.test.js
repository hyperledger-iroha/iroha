import test from "node:test";
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { spawnSync } from "node:child_process";
import { pathToFileURL, fileURLToPath } from "node:url";
import path from "node:path";
import { crc64Xz } from "../src/crc64Xz.js";
import { browserSignedTransactionHashHex } from "../src/transactionCodec.js";

// Produced by the Rust example, including native encode_wire_v1 and pipeline
// hashes. Codec evidence only: no governed quote or executed payment is claimed.
const vectors = JSON.parse(readFileSync(new URL("./fixtures/institutional_payment_native_vectors_v1.json", import.meta.url), "utf8"));
const signed = vectors.vectors.filter((row) => row.standalone_member_signature);
const src = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "../src");
const browserHook = `
import { registerHooks } from "node:module";
const native = ${JSON.stringify(pathToFileURL(path.join(src, "native.js")).href)};
const browser = ${JSON.stringify(pathToFileURL(path.join(src, "native.browser.js")).href)};
registerHooks({ resolve(specifier, context, next) {
  const result = next(specifier, context);
  return result.url === native ? { ...result, url: browser } : result;
} });`;

function wire(row) {
  assert.equal(typeof row.signed_transaction_wire_hex, "string", "native wire capture must be supplied");
  return Buffer.from(row.signed_transaction_wire_hex, "hex");
}

function innerFrame(row) {
  const archive = Buffer.from(row.instruction_archive_hex, "hex");
  function field(offset) {
    let length = 0; let scale = 1; let next = offset;
    while (true) {
      const byte = archive[next++]; length += (byte & 127) * scale;
      if ((byte & 128) === 0) break;
      scale *= 128;
    }
    return { start: next, end: next + length };
  }
  const id = field(0); const container = field(id.end);
  return archive.subarray(container.start + 8, container.end);
}

function corruptFrame(row, change, repairChecksum = false) {
  const result = wire(row);
  const original = innerFrame(row);
  const start = result.indexOf(original);
  assert.notEqual(start, -1);
  const frame = result.subarray(start, start + original.length);
  change(frame, result, start);
  if (repairChecksum) frame.writeBigUInt64LE(crc64Xz(frame.subarray(40)), 31);
  return result;
}

// This test reader locates fields inside an existing native fixture for negative
// mutations. It does not generate accepted instruction or transaction originals.
function fields(bytes, offset, count) {
  const out = [];
  while (out.length < count) {
    let length = 0; let scale = 1;
    while (true) {
      const byte = bytes[offset++]; length += (byte & 127) * scale;
      if ((byte & 128) === 0) break;
      scale *= 128;
    }
    out.push(bytes.subarray(offset, offset + length)); offset += length;
  }
  return out;
}

for (const row of signed) {
  test(`browser admits exact native ${row.name} original without native bindings`, () => {
    const bytes = wire(row);
    assert.equal(browserSignedTransactionHashHex(bytes, vectors.network_prefix), row.pipeline_hash_hex);
    const script = `
      const { browserSignedTransactionHashHex } = await import(${JSON.stringify(pathToFileURL(path.join(src, "transactionCodec.js")).href)});
      process.stdout.write(browserSignedTransactionHashHex(Buffer.from(${JSON.stringify(bytes.toString("hex"))}, "hex"), ${vectors.network_prefix}));`;
    const child = spawnSync(process.execPath, ["--import", `data:text/javascript,${encodeURIComponent(browserHook)}`,
      "--input-type=module", "--eval", script], { encoding: "utf8" });
    assert.equal(child.status, 0, child.stderr);
    assert.equal(child.stdout, row.pipeline_hash_hex);
  });

  test(`${row.name} refuses wrong inner schema, flags, checksum and exact frame extent`, () => {
    for (const change of [
      (frame) => { frame[6] ^= 1; },
      (frame) => { frame[4] = 1; },
      (frame) => { frame[22] = 1; },
      (frame) => { frame[39] = 0; },
      (frame) => { frame[31] ^= 1; },
      (frame) => { frame.writeBigUInt64LE(BigInt(frame.length - 41), 23); },
      (_frame, transaction, start) => { transaction.writeBigUInt64LE(0n, start - 8); },
    ]) assert.throws(() => browserSignedTransactionHashHex(corruptFrame(row, change), vectors.network_prefix));
  });
}

test("institutional payment terms refuse mismatched network and nonpositive amounts after valid CRC", () => {
  const row = signed.find((value) => value.name === "ProposeInstitutionalPaymentV1");
  for (const mutate of [
    (terms) => { terms[0].writeUInt16LE(2); },
    (terms) => { terms[1][0] ^= 1; },
    (terms) => { terms[9].fill(0); },
    (terms) => { terms[13].fill(0); },
    (terms) => { terms[15].fill(0); },
    (terms) => { terms[16].fill(0); },
    (terms) => { terms[5].writeUInt32LE(3); },
  ]) {
    const bytes = corruptFrame(row, (frame) => {
      const proposal = fields(frame, 40, 2);
      mutate(fields(proposal[1], 0, 17));
    }, true);
    assert.throws(() => browserSignedTransactionHashHex(bytes, vectors.network_prefix));
  }
});

test("institutional terms bind controller, assets, expectation and original month after valid CRC", () => {
  const row = signed.find((value) => value.name === "ProposeInstitutionalPaymentV1");
  const payerPolicy = (terms) => fields(fields(terms[5], 4, 1)[0], 0, 3);
  const expectation = (terms) => fields(terms[4], 0, 6);
  const cases = [
    [(terms) => { payerPolicy(terms)[0][0] = 2; }, /invalid multisig policy/u],
    [(terms) => { payerPolicy(terms)[1].writeUInt16LE(3); }, /invalid multisig policy/u],
    [(terms) => {
      const members = fields(payerPolicy(terms)[2], 8, 2);
      fields(members[0], 0, 2)[1].fill(0);
    }, /member weight must be positive/u],
    [(terms) => {
      const members = fields(payerPolicy(terms)[2], 8, 2);
      fields(members[0], 0, 2)[0].copy(fields(members[1], 0, 2)[0]);
    }, /members must be unique and ordered/u],
    [(terms) => { terms[10][5] ^= 1; }, /exact positive payer-owned payment/u],
    [(terms) => { fields(terms[11], 0, 3)[1][1] ^= 1; }, /exact positive payer-owned payment/u],
    [(terms) => { terms[14].writeBigUInt64LE(terms[14].readBigUInt64LE() + 1n); }, /Honiara month boundary/u],
    [(terms) => { terms[16].writeBigUInt64LE(terms[14].readBigUInt64LE()); }, /original month/u],
    [(terms) => { terms[3][31] &= 0xfe; }, /Iroha hash/u],
    [(terms) => { expectation(terms)[5][0] = 2; }, /exact_bindings must be boolean/u],
    [(terms) => { fields(expectation(terms)[1], 0, 1)[0].fill(0); }, /nonzero hash/u],
    [(terms) => {
      const bindings = expectation(terms)[0];
      bindings.writeBigUInt64LE(BigInt(bindings.length));
    }, /source geometry/u],
    [(terms) => {
      const definitions = expectation(terms)[4];
      definitions.writeBigUInt64LE(BigInt(definitions.length));
    }, /source geometry/u],
  ];
  for (const [mutate, reason] of cases) {
    const bytes = corruptFrame(row, (frame) => {
      mutate(fields(fields(frame, 40, 2)[1], 0, 17));
    }, true);
    // The public hash reader preserves its transfer-first bounds diagnostic when
    // both codecs reject. The mutation label identifies the institutional guard.
    assert.throws(() => browserSignedTransactionHashHex(bytes, vectors.network_prefix), String(reason));
  }
});

test("native expectation capture exercises bindings and rejects repeated definitions", () => {
  const row = signed.find((value) => value.name === "ProposeInstitutionalPaymentV1");
  const originalTerms = fields(fields(innerFrame(row), 40, 2)[1], 0, 17);
  const original = fields(originalTerms[4], 0, 6);
  assert(original[0].readBigUInt64LE() > 0n, "native capture must contain execution bindings");
  assert(original[4].readBigUInt64LE() > 1n, "native capture must contain ordered definitions");
  const bytes = corruptFrame(row, (frame) => {
    const terms = fields(fields(frame, 40, 2)[1], 0, 17);
    const definitions = fields(terms[4], 0, 6)[4];
    const firstTwo = fields(definitions, 8, 2);
    assert.equal(firstTwo[0].length, firstTwo[1].length);
    firstTwo[0].copy(firstTwo[1]);
  }, true);
  assert.throws(() => browserSignedTransactionHashHex(bytes, vectors.network_prefix));
});

test("institutional billing month cannot exceed the native calendar domain", () => {
  const row = signed.find((value) => value.name === "ProposeInstitutionalPaymentV1");
  // Mutations of the native original expose Date's wider domain. The native
  // time dependency has no large-dates feature and must construct both month bounds.
  for (const [year, month] of [[10000, 0], [9999, 11]]) {
    const start = BigInt(Date.UTC(year, month, 1) - 39_600_000);
    const bytes = corruptFrame(row, (frame) => {
      const terms = fields(fields(frame, 40, 2)[1], 0, 17);
      terms[14].writeBigUInt64LE(start);
      terms[16].writeBigUInt64LE(start + 1n);
    }, true);
    assert.throws(() => browserSignedTransactionHashHex(bytes, vectors.network_prefix),
      `native calendar must reject billing month ${year}-${month + 1}`);
  }
});

test("institutional assets require native UUIDv4 definitions even when every asset agrees", () => {
  const row = signed.find((value) => value.name === "ProposeInstitutionalPaymentV1");
  for (const [index, mask, replacement] of [[6, 0x0f, 0x50], [8, 0x3f, 0]]) {
    const bytes = corruptFrame(row, (frame) => {
      const terms = fields(fields(frame, 40, 2)[1], 0, 17);
      for (const assetIndex of [7, 10, 11]) {
        const definition = fields(terms[assetIndex], 0, 3)[1];
        const byte = fields(definition, 0, 16)[index];
        byte[0] = (byte[0] & mask) | replacement;
      }
    }, true);
    assert.throws(() => browserSignedTransactionHashHex(bytes, vectors.network_prefix),
      `native UUIDv4 constraint at byte ${index}`);
  }
});

test("quorum cancellation remains unsupported without the native verified wrapper carrier", () => {
  for (const row of [vectors.cancellation_quorum_corridor.propose, vectors.cancellation_quorum_corridor.approve]) {
    assert.throws(() => browserSignedTransactionHashHex(wire(row), vectors.network_prefix), /unsupported browser instruction iroha.custom/u);
  }
});
