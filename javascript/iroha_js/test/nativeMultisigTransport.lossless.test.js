// Synthetic transport boundary tests, not native proof or monetary admission.
import test from "node:test";
import assert from "node:assert/strict";
import { createHash } from "node:crypto";
import { readFileSync } from "node:fs";
import { NetworkId } from "../src/networkId.js";
import { parseStrictLosslessIntegerJson } from "../src/strictLosslessJson.js";
import {
  requestNativeMultisigViaTransport as requestNative,
  inspectNativeMultisigPrepareViaTransport as prepareNative,
  inspectNativeMultisigSignedViaTransport as signedNative,
} from "../src/nativeMultisigTransport.js";

const sha = bytes => createHash("sha256").update(bytes).digest("hex");
const b64 = text => Buffer.from(text).toString("base64");
const parse = text => parseStrictLosslessIntegerJson(text, "test transport");
const correlation = {requestId: "aaaaaaaa-aaaa-aaaa-aaaa-aaaaaaaaaaaa", nonce: "a1".repeat(32)};
const contract = {requestSchema: "native.request.v1", prepareSchema: "native.prepare.v1", signedSchema: "native.signed.v1"};
const context = {
  networkId: NetworkId.fromBytes(new Uint8Array(32).fill(1)), actorAccountId: "test-only-actor",
  actorPublicKeyHex: "a2".repeat(32), deviceId: "test-only-device", portalOrigin: "https://portal.example",
  operatorBaseUrl: "https://core.example", toriiBaseUrl: "https://torii.example", physicalDataspaceId: "0", laneId: 0,
};
const intentText = '{"action":"propose","operation":{"height":9007199254740993,"label":"9007199254740993","runtime":{"root_scope":{"content":18446744073709551615,"kind":"DataSpace"}}}}';
const requestText = '{"fee_payment":{"payer":"authority"},"metadata":{"height":9007199254740993,"quoted":"9007199254740993","root":18446744073709551615}}';
const input = intent => ({...correlation, actionId: "bbbbbbbb-bbbb-bbbb-bbbb-bbbbbbbbbbbb", context, intent});

function transportFixture(expectedIntent = intentText, original = requestText) {
  const now = Date.now() - 1;
  const expiry = String(now + 90000);
  const calls = [];
  const transport = async request => {
    calls.push(request);
    const body = parse(request.body);
    const result = request.stage === "request" ? {
      stage: "request", path: "/v1/multisig/propose", requestBytesBase64: b64(original), requestBytesSha256: sha(original),
      proposalId: "b3".repeat(32), instructionsHash: "a3".repeat(32), expiresAtMs: expiry,
    } : request.stage === "prepare" ? {
      stage: "prepared", admissionId: body.actionId, path: "/v1/multisig/propose", requestBytesSha256: sha(original),
      prepareBytesSha256: sha(Buffer.from(body.prepareBytesBase64, "base64")), payloadBase64: b64("synthetic-payload"),
      payloadSha256: sha("synthetic-payload"), signingMessageBase64: b64(new Uint8Array(32).fill(2)),
      signingMessageSha256: sha(new Uint8Array(32).fill(2)), proposalId: "b3".repeat(32), instructionsHash: "a3".repeat(32),
      creationTimeMs: String(now), payloadExpiresAtMs: String(now + 100000), expiresAtMs: expiry, feePayment: {payer: "authority"},
    } : {
      stage: "signed", admissionId: body.actionId, path: "/v1/multisig/propose", submitBytesBase64: body.signedRequestBytesBase64,
      submitBytesSha256: sha(Buffer.from(body.signedRequestBytesBase64, "base64")), signedTransactionBytesBase64: b64("synthetic-signed-original"),
      transactionHashHex: "a4".repeat(32), expiresAtMs: expiry,
    };
    return {schema: contract[`${request.stage}Schema`], requestId: body.requestId, nonce: body.nonce, actionId: body.actionId,
      requestSha256: sha(request.body), context: body.context, intentSha256: sha(expectedIntent + "\n"), result};
  };
  return {transport, calls};
}

test("preserves exact raw u64 tokens and quoted strings through all transport stages", async () => {
  const fixture = transportFixture();
  const request = await requestNative(input(parse(intentText)), fixture.transport, contract);
  const prepared = await prepareNative(request, {...correlation, prepareBytes: new TextEncoder().encode("synthetic prepare")});
  const signed = await signedNative(prepared, {...correlation, signature: new Uint8Array(64).fill(7)});
  assert.equal(fixture.calls.length, 3);
  for (const call of fixture.calls.slice(0, 2)) assert.ok(call.body.includes(intentText));
  const submittedRaw = Buffer.from(signed.submitBytesBase64, "base64").toString();
  assert.ok(submittedRaw.includes('"height":9007199254740993'));
  assert.ok(submittedRaw.includes('"root":18446744073709551615'));
  const submitted = parse(submittedRaw);
  assert.equal(submitted.metadata.height, 9007199254740993n);
  assert.equal(submitted.metadata.root, 18446744073709551615n);
  assert.equal(submitted.metadata.quoted, "9007199254740993");
  assert.equal(typeof submitted.creation_time_ms, "number");
});

test("quoted numeric intent cannot reuse a numeric commitment", async () => {
  const altered = parse(intentText); altered.operation.height = "9007199254740993";
  await assert.rejects(requestNative(input(altered), transportFixture().transport, contract), /reviewed intent/);
});

test("native request originals reject duplicate keys and noncanonical integers after digest join", async () => {
  for (const original of ['{"height":1,"height":2}', '{"height":1e3}', '{"height":-0}', '{"height":18446744073709551616}', '{"height": 1}']) {
    await assert.rejects(requestNative(input(parse(intentText)), transportFixture(intentText, original).transport, contract));
  }
});

test("rejects authenticated originals with a leading BOM or non-object shape", async () => {
  for (const original of ["\ufeff" + requestText, "null", "[]", "123", '\"request\"']) {
    await assert.rejects(requestNative(input(parse(intentText)), transportFixture(intentText, original).transport, contract));
  }
});

test("canonical key order matches Unicode scalars and lexicographic integer-looking keys", async () => {
  const expected = '{"action":"propose","operation":{"10":1,"2":2,"\ue000":3,"\ud800\udc00":4}}';
  const operation = {"\ud800\udc00": 4, "2": 2, "\ue000": 3, "10": 1};
  const fixture = transportFixture(expected);
  await requestNative(input({action: "propose", operation}), fixture.transport, contract);
  assert.ok(fixture.calls[0].body.includes(expected));
});

test("rejects lossy, unsupported, sparse, hidden and accessor values before transport", async () => {
  let getters = 0;
  const getterObject = Object.defineProperty({}, "x", {enumerable: true, get() {getters++; return 1;}});
  const getterArray = Object.defineProperty([], "0", {enumerable: true, get() {getters++; return 1;}});
  const hidden = Object.defineProperty({}, "x", {value: 1});
  const extra = [1]; extra.x = 2;
  const symbol = {[Symbol("hidden")]: 1};
  const cyclic = {}; cyclic.self = cyclic;
  const deep = {}; let cursor = deep; for (let i = 0; i < 33; i++) cursor = cursor.next = {};
  const cases = [2 ** 53, -0, 1.1, NaN, undefined, 1n << 64n, -(1n << 63n) - 1n, "\ud800", getterObject, getterArray, hidden, extra, symbol, Array(1), new Date(), cyclic, deep, Array(17000).fill(1), "x".repeat(16 * 1024 * 1024)];
  for (const value of cases) await assert.rejects(requestNative(input({action: "propose", operation: {value}}), async () => assert.fail("transport called"), contract));
  assert.equal(getters, 0);
});

test("plain null-prototype snapshots detach bigint-bearing caller input", async () => {
  const intent = parse(intentText); const fixture = transportFixture();
  await requestNative(input(intent), async call => {intent.operation.height = 3n; return fixture.transport(call);}, contract);
  assert.ok(fixture.calls[0].body.includes('"height":9007199254740993'));
});

test("actual Rust typed V2 capture preserves u64 identities through synthetic transport", async () => {
  const captureBytes = readFileSync(new URL("./fixtures/validation_fee_typed_large_u64_capture_v2.json", import.meta.url));
  assert.equal(sha(captureBytes), "6dc6110116494f33e1669a45e8bd684aafe850fa01bd9f55ffb7e5033a89437b");
  const nativeProjection = parse(captureBytes.toString()).page_terminal.projection;
  // Independent Python integer-preserving canonical projection of that exact
  // capture. This is transport formatting, not a reconstructed native proof.
  const canonicalProjection = readFileSync(new URL("./fixtures/validation_fee_typed_large_u64_projection_canonical.json", import.meta.url), "utf8");
  assert.deepEqual(parse(canonicalProjection), nativeProjection);
  const expected = `{"action":"propose","operation":{"native_projection":${canonicalProjection}}}`;
  const fixture = transportFixture(expected, canonicalProjection);
  const request = await requestNative(input({action: "propose", operation: {native_projection: nativeProjection}}), fixture.transport, contract);
  const prepared = await prepareNative(request, {...correlation, prepareBytes: new TextEncoder().encode("synthetic prepare")});
  const signed = await signedNative(prepared, {...correlation, signature: new Uint8Array(64).fill(7)});
  const roundtrip = parse(Buffer.from(signed.submitBytesBase64, "base64").toString());
  assert.equal(roundtrip.runtime.root_scope.content, 18446744073709551615n);
  assert.equal(roundtrip.trusted_checkpoint_height, 9007199254740993n);
  assert.equal(roundtrip.evaluated_block_height, 9007199254740994n);
  assert.equal(roundtrip.head_policy_version, 18446744073709551615n);
  assert.equal(typeof roundtrip.schema, "string");
  for (const call of fixture.calls.slice(0, 2)) assert.ok(call.body.includes(expected));
});
