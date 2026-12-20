import test from "node:test";
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";

import {
  ConnectDirection,
  ConnectJournalRecord,
  ConnectJournalError,
} from "../src/connectJournalRecord.js";
import { crc64Xz } from "../src/crc64Xz.js";

test("ConnectJournalRecord matches the shared BLAKE3 journal frame byte for byte", () => {
  const fixture = new URL("../../../fixtures/sdk/connect_journal_record_v1.hex", import.meta.url);
  const frame = Buffer.from(readFileSync(fixture, "utf8").trim(), "hex");
  const ciphertext = new TextEncoder().encode("payload-hash");
  const record = ConnectJournalRecord.fromCiphertext({
    direction: ConnectDirection.APP_TO_WALLET,
    sequence: 1,
    receivedAtMs: 0,
    retentionMs: 60_000,
    ciphertext,
  });
  ciphertext.fill(0);
  assert.deepEqual(Buffer.from(record.encode()), frame);
  const { record: decoded, bytesConsumed } = ConnectJournalRecord.decode(frame);
  assert.equal(bytesConsumed, frame.length);
  assert.deepEqual([...decoded.payloadHash], [...record.payloadHash]);
  assert.deepEqual([...decoded.ciphertext], [...record.ciphertext]);
  const wrongFlags = Buffer.from(frame);
  wrongFlags[39] = 0x02;
  assert.throws(() => ConnectJournalRecord.decode(wrongFlags), /unsupported flags/u);
  frame.fill(0);
  assert.deepEqual(Buffer.from(decoded.encode()), Buffer.from(record.encode()));
});

test("journal decode consumes exactly one frame and its entire declared ciphertext", () => {
  const fixture = new URL("../../../fixtures/sdk/connect_journal_record_v1.hex", import.meta.url);
  const frame = Buffer.from(readFileSync(fixture, "utf8").trim(), "hex");
  const pair = Buffer.concat([frame, frame]);
  const first = ConnectJournalRecord.decode(pair);
  const second = ConnectJournalRecord.decode(pair, first.bytesConsumed);
  assert.equal(first.bytesConsumed + second.bytesConsumed, pair.length);
  assert.deepEqual(first.record, second.record);
  for (const offset of [-1, "0", 0.5, null]) {
    assert.throws(() => ConnectJournalRecord.decode(pair, offset), ConnectJournalError);
  }
  for (const length of [11, 13]) {
    const invalid = Buffer.from(frame);
    invalid.writeUInt32LE(length, 40 + 1 + 8 * 3);
    invalid.writeBigUInt64LE(crc64Xz(invalid.subarray(40)), 31);
    assert.throws(() => ConnectJournalRecord.decode(invalid), /ciphertext length/u);
  }
});

test("ConnectJournalRecord encode/decode roundtrip", () => {
  const ciphertext = new Uint8Array([0xde, 0xad, 0xbe, 0xef]);
  const record = new ConnectJournalRecord({
    direction: ConnectDirection.APP_TO_WALLET,
    sequence: 42n,
    ciphertext,
    receivedAtMs: 1_700_000_000_000,
    expiresAtMs: 1_700_000_100_000,
  });
  const encoded = record.encode();
  assert.equal(encoded.length, record.encodedLength);
  const { record: decoded, bytesConsumed } = ConnectJournalRecord.decode(encoded);
  assert.equal(bytesConsumed, encoded.length);
  assert.equal(decoded.direction, record.direction);
  assert.equal(decoded.sequence, record.sequence);
  assert.equal(decoded.receivedAtMs, record.receivedAtMs);
  assert.equal(decoded.expiresAtMs, record.expiresAtMs);
  assert.deepEqual(new Uint8Array(decoded.ciphertext), ciphertext);
  assert.equal(decoded.payloadHash.length, 32);
});

test("ConnectJournalRecord header declares fixed-width Norito v1", () => {
  const record = new ConnectJournalRecord({
    direction: ConnectDirection.APP_TO_WALLET,
    sequence: 1n,
    ciphertext: new Uint8Array([0x01]),
    receivedAtMs: 0,
    expiresAtMs: 1,
  });
  const encoded = record.encode();
  assert.equal(encoded[4], 0);
  assert.equal(encoded[5], 0);
  assert.equal(encoded[39], 0);
  const schemaHex = Buffer.from(encoded.subarray(6, 22)).toString("hex");
  assert.equal(schemaHex, "94edb5aca5951d6089a2a6305326429e");
});

test("fromCiphertext applies retention automatically", () => {
  const start = Date.now();
  const record = ConnectJournalRecord.fromCiphertext({
    direction: ConnectDirection.WALLET_TO_APP,
    sequence: "123",
    ciphertext: new Uint8Array([1, 2, 3]),
    receivedAtMs: start,
    retentionMs: 5_000,
  });
  assert.equal(record.direction, ConnectDirection.WALLET_TO_APP);
  assert.equal(record.sequence, 123n);
  assert.equal(record.receivedAtMs, start);
  assert.equal(record.expiresAtMs, start + 5_000);
});

test("ConnectJournalRecord accepts array-like ciphertext and payload hash", () => {
  const payloadHash = Array.from({ length: 32 }, () => 7);
  const record = new ConnectJournalRecord({
    direction: ConnectDirection.APP_TO_WALLET,
    sequence: 5,
    ciphertext: [9, 8, 7],
    payloadHash,
    receivedAtMs: 10,
    expiresAtMs: 20,
  });
  assert.deepEqual(Array.from(record.ciphertext), [9, 8, 7]);
  assert.equal(record.payloadHash.length, 32);
});

test("ConnectJournalRecord rejects non-byte array payloads", () => {
  for (const ciphertext of [[256], ["1"], [true], [null]]) {
    assert.throws(
      () =>
        new ConnectJournalRecord({
          direction: ConnectDirection.APP_TO_WALLET,
          sequence: 5,
          ciphertext,
          receivedAtMs: 10,
          expiresAtMs: 20,
        }),
      (error) =>
        error instanceof ConnectJournalError &&
        /must be a byte/i.test(error.message),
    );
  }
});

test("decode accepts array-like payloads", () => {
  const encoded = new ConnectJournalRecord({
    direction: ConnectDirection.APP_TO_WALLET,
    sequence: 2n,
    ciphertext: new Uint8Array([1, 2, 3]),
    receivedAtMs: 100,
    expiresAtMs: 200,
  }).encode();
  const { record } = ConnectJournalRecord.decode(Array.from(encoded));
  assert.equal(record.sequence, 2n);
  assert.deepEqual(Array.from(record.ciphertext), [1, 2, 3]);
});

test("ConnectJournalRecord rejects non-integer inputs", () => {
  assert.throws(
    () =>
      new ConnectJournalRecord({
        direction: ConnectDirection.APP_TO_WALLET,
        sequence: 1.25,
        ciphertext: new Uint8Array([0x01]),
        receivedAtMs: 10,
        expiresAtMs: 20,
      }),
    (error) =>
      error instanceof ConnectJournalError &&
      /sequence must be a non-negative integer/i.test(error.message),
  );
  assert.throws(
    () =>
      new ConnectJournalRecord({
        direction: ConnectDirection.APP_TO_WALLET,
        sequence: 1n,
        ciphertext: new Uint8Array([0x01]),
        receivedAtMs: 10.5,
        expiresAtMs: 20,
      }),
    (error) =>
      error instanceof ConnectJournalError &&
      /receivedAtMs must be a non-negative integer/i.test(error.message),
  );
  assert.throws(
    () =>
      new ConnectJournalRecord({
        direction: ConnectDirection.APP_TO_WALLET,
        sequence: 1n,
        ciphertext: new Uint8Array([0x01]),
        receivedAtMs: 10,
        expiresAtMs: 20.5,
      }),
    (error) =>
      error instanceof ConnectJournalError &&
      /expiresAtMs must be a non-negative integer/i.test(error.message),
  );
});

test("ConnectJournalRecord rejects uint64 overflow sequences", () => {
  assert.throws(
    () =>
      new ConnectJournalRecord({
        direction: ConnectDirection.APP_TO_WALLET,
        sequence: 1n << 64n,
        ciphertext: new Uint8Array([0x01]),
        receivedAtMs: 10,
        expiresAtMs: 20,
      }),
    (error) =>
      error instanceof ConnectJournalError &&
      /uint64/i.test(error.message),
  );
});

test("fromCiphertext rejects coercible or non-positive timing inputs", () => {
  const defaultRetention = ConnectJournalRecord.fromCiphertext({
    direction: ConnectDirection.APP_TO_WALLET,
    sequence: 1n,
    ciphertext: new Uint8Array([0x01]),
    receivedAtMs: 10,
  });
  assert.equal(defaultRetention.expiresAtMs, 11);

  for (const retentionMs of [0, -1, "5", true]) {
    assert.throws(
      () =>
        ConnectJournalRecord.fromCiphertext({
          direction: ConnectDirection.APP_TO_WALLET,
          sequence: 1n,
          ciphertext: new Uint8Array([0x01]),
          receivedAtMs: 10,
          retentionMs,
        }),
      (error) =>
        error instanceof ConnectJournalError &&
        /retentionMs must be a positive safe integer/i.test(error.message),
    );
  }

  assert.throws(
    () =>
      ConnectJournalRecord.fromCiphertext({
        direction: ConnectDirection.APP_TO_WALLET,
        sequence: 1n,
        ciphertext: new Uint8Array([0x01]),
        receivedAtMs: "10",
        retentionMs: 5,
      }),
    (error) =>
      error instanceof ConnectJournalError &&
      /receivedAtMs must be a non-negative integer/i.test(error.message),
  );
});

test("decode rejects tampered payloads", () => {
  const ciphertext = new Uint8Array([0x01, 0x02]);
  const encoded = new ConnectJournalRecord({
    direction: ConnectDirection.APP_TO_WALLET,
    sequence: 1n,
    ciphertext,
    receivedAtMs: 100,
    expiresAtMs: 200,
  }).encode();
  encoded[encoded.length - 1] ^= 0xff;
  assert.throws(
    () => ConnectJournalRecord.decode(encoded),
    (error) =>
      error instanceof ConnectJournalError &&
      /checksum mismatch/i.test(error.message),
  );
});

test("decode accepts header padding", () => {
  const record = new ConnectJournalRecord({
    direction: ConnectDirection.WALLET_TO_APP,
    sequence: 7n,
    ciphertext: new Uint8Array([0x11, 0x22]),
    receivedAtMs: 100,
    expiresAtMs: 200,
  });
  const encoded = record.encode();
  const padding = new Uint8Array(8);
  const headerLen = 40;
  const padded = new Uint8Array(encoded.length + padding.length);
  padded.set(encoded.subarray(0, headerLen), 0);
  padded.set(padding, headerLen);
  padded.set(encoded.subarray(headerLen), headerLen + padding.length);
  const decoded = ConnectJournalRecord.decode(padded);
  assert.equal(decoded.bytesConsumed, padded.length);
  assert.equal(decoded.record.sequence, record.sequence);
});

test("decode rejects schema mismatch", () => {
  const ciphertext = new Uint8Array([0xaa, 0xbb]);
  const record = new ConnectJournalRecord({
    direction: ConnectDirection.APP_TO_WALLET,
    sequence: 9n,
    ciphertext,
    receivedAtMs: 10,
    expiresAtMs: 20,
  }).encode();
  record[10] ^= 0xff;
  assert.throws(
    () => ConnectJournalRecord.decode(record),
    (error) =>
      error instanceof ConnectJournalError &&
      /schema hash mismatch/i.test(error.message),
  );
});
