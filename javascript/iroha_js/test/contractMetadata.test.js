import assert from "node:assert/strict";
import { readFile } from "node:fs/promises";
import test from "node:test";
import {
  decodeContractMetadataValueV1,
  encodeContractMetadataValueV1,
} from "../src/noritoContractMetadata.js";
import { noritoEncodeContractManifestSignaturePayload, validateNoritoFrame } from "../src/norito.js";
import { readCompactField, visitEmbeddedVector } from "../src/kotodamaCompiler/embeddedNorito.js";

const fixtureUrl = new URL("./fixtures/contract_manifest_v1.json", import.meta.url);

test("metadata operations reject unknown and inherited codec names", () => {
  for (const kind of ["missing", "constructor", "__proto__"]) {
    assert.throws(() => encodeContractMetadataValueV1(kind, {}), /unknown contract metadata value/);
    assert.throws(() => decodeContractMetadataValueV1(kind, Buffer.alloc(0)), /unknown contract metadata value/);
  }
});

function presentOption(bytes, label) {
  assert.equal(bytes[0], 1, `${label} must be present in the Rust fixture`);
  const state = { offset: 1 };
  const value = readCompactField(bytes, state, label);
  assert.equal(state.offset, bytes.length);
  return value;
}

test("shared metadata codecs match exact declaration bytes from the Rust manifest", async () => {
  const fixture = JSON.parse(await readFile(fixtureUrl, "utf8"));
  const bytes = Buffer.from(fixture.manifest_compact_hex, "hex");
  const state = { offset: 0 };
  const fields = Array.from({ length: 15 }, (_, index) => readCompactField(bytes, state, `manifest[${index}]`));
  assert.equal(state.offset, bytes.length);
  for (const [kind, index] of [["permissions", 6], ["events", 7], ["enum_types", 11]]) {
    assert.deepEqual(encodeContractMetadataValueV1(kind, fixture.manifest[kind]), fields[index]);
    assert.deepEqual(decodeContractMetadataValueV1(kind, fields[index]), fixture.manifest[kind]);
  }
  const errors = presentOption(fields[10], "error_types");
  assert.deepEqual(encodeContractMetadataValueV1("error_types", fixture.manifest.error_types), errors);
  assert.deepEqual(decodeContractMetadataValueV1("error_types", errors), fixture.manifest.error_types);
  let ordinal = 0;
  visitEmbeddedVector(presentOption(fields[8], "entrypoints"), "entrypoints", 256, (entry) => {
    assert.deepEqual(encodeContractMetadataValueV1("entrypoint", fixture.manifest.entrypoints[ordinal]), entry);
    assert.deepEqual(decodeContractMetadataValueV1("entrypoint", entry), fixture.manifest.entrypoints[ordinal]);
    ordinal += 1;
  });
  assert.equal(ordinal, fixture.manifest.entrypoints.length);
});

test("metadata rejection leaves subsequent manifest serialization byte-exact", async () => {
  const fixture = JSON.parse(await readFile(fixtureUrl, "utf8"));
  const expected = noritoEncodeContractManifestSignaturePayload(fixture.manifest);
  const entry = encodeContractMetadataValueV1("entrypoint", fixture.manifest.entrypoints[0]);
  for (const malformed of [entry.subarray(0, entry.length - 1), Buffer.concat([entry, Buffer.of(0)])]) {
    assert.throws(() => decodeContractMetadataValueV1("entrypoint", malformed));
    assert.deepEqual(noritoEncodeContractManifestSignaturePayload(fixture.manifest), expected);
    assert.deepEqual(encodeContractMetadataValueV1("entrypoint", fixture.manifest.entrypoints[0]), entry);
  }
});

test("manifest hints, states and translations keep their compact field order", async () => {
  const { manifest } = JSON.parse(await readFile(fixtureUrl, "utf8"));
  manifest.access_set_hints = {
    read_keys: ["ledger"],
    dynamic_writes: [{ base_key: "items", key_type: "u32", bound_kind: "exact", max_keys: 257 }],
  };
  manifest.states = [{ name: "amount", type_name: "quantity" }];
  manifest.kotoba = [{ msg_id: "ok", translations: [{ lang: "ja", text: "はい" }] }];
  const { payload } = validateNoritoFrame(noritoEncodeContractManifestSignaturePayload(manifest));
  const state = { offset: 0 };
  const fields = Array.from({ length: 14 }, (_, i) => readCompactField(payload, state, `manifest[${i}]`));
  assert.equal(state.offset, payload.length);
  assert.equal(fields[5].toString("hex"),
    "014510010000000000000007066c6564676572080000000000000000080000000000000000" +
    "2101000000000000001806056974656d730403753332060565786163740401010000");
  assert.equal(fields[9].toString("hex"), "011b0100000000000000120706616d6f756e7409087175616e74697479");
  assert.equal(fields[13].toString("hex"), "012301000000000000001a03026f6b1501000000000000000c03026a610706e381afe38184");

  manifest.kotoba[0].translations[0].extra = true;
  assert.throws(() => noritoEncodeContractManifestSignaturePayload(manifest),
    /kotoba\[0\]\.translations\[0\] contains unknown field extra/);
});
