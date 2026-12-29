import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { fileURLToPath } from "node:url";
import test from "node:test";
import { build } from "esbuild";
import { ed25519 } from "@noble/curves/ed25519.js";

const VECTORS = JSON.parse(readFileSync(new URL("../../../fixtures/account/address_vectors.json", import.meta.url), "utf8"));
const single = VECTORS.cases.positive.find(row => row.case_id === "addr-single-treasury-ed25519");
const ACCOUNT_ID = single.encodings.i105.string;
const CANONICAL_HEX = single.encodings.canonical_hex.toLowerCase();
const PRIVATE_KEY = Buffer.alloc(32, single.input.seed_byte);
const PUBLIC_KEY = ed25519.getPublicKey(PRIVATE_KEY);
assert.equal(Buffer.from(PUBLIC_KEY).toString("hex"), single.controller.public_key_hex.toLowerCase());
// The account's separate off-chain signing key; its controller signs only transactions.
const SIGNING_PRIVATE_KEY = Buffer.alloc(32, 9);
const SIGNING_KEY = Object.freeze({ publicKey: ed25519.getPublicKey(SIGNING_PRIVATE_KEY), generation: 1 });
const bundle = await build({
  stdin: {
    contents: [
      'export { ToriiBrowserClient } from "@iroha/iroha-js/torii-browser";',
      'export { AccountAddress } from "@iroha/iroha-js/address";',
      'export { NetworkId, canonicalRequestSignatureMessage } from "@iroha/iroha-js/canonical-request";',
      'export { createConnectCanonicalRequestAuth, buildOffchainSigningMessageV1, OffchainSignaturePurposeV1 } from "@iroha/iroha-js/connect-browser";',
    ].join("\n"),
    resolveDir: fileURLToPath(new URL("..", import.meta.url)),
  }, platform: "browser", format: "esm", bundle: true, write: false, metafile: true,
});
const browser = await import(`data:text/javascript;base64,${Buffer.from(`${bundle.outputFiles[0].text}\n//# sourceURL=iroha-browser-native-inspection-test.mjs`).toString("base64")}`);
const NETWORK = browser.NetworkId.fromBytes(Buffer.alloc(32, 0xa5));
/** The envelope the signing key signs for a canonical request of `address`. */
function envelope(message, canonicalHex = CANONICAL_HEX, generation = SIGNING_KEY.generation) {
  return browser.buildOffchainSigningMessageV1({
    purpose: browser.OffchainSignaturePurposeV1.TORII_CANONICAL_REQUEST,
    networkId: NETWORK,
    accountCanonicalBytes: Buffer.from(canonicalHex.slice(2), "hex"),
    generation,
    domainTag: "iroha:torii:canonical-request:v1",
    bytes: message,
  });
}
const BASE = "https://localhost:8080/proxy";
// The controller's `PublicKey` JSON: its multihash string.
const PUBLIC_KEY_MULTIHASH = `ed0120${Buffer.from(PUBLIC_KEY).toString("hex").toUpperCase()}`;
function inspection(body) {
  return { ...JSON.parse(body), account_id_hex: CANONICAL_HEX, kind: "single_key", curve_id: 1, algorithm: "ed25519",
    controller: { status: "recorded", record: { kind: "Single", payload: PUBLIC_KEY_MULTIHASH } } };
}
async function inspect(fetchImpl = async (_url, init) => new Response(JSON.stringify(inspection(init.body)), {
  headers: { "content-type": "application/json" },
})) {
  return new browser.ToriiBrowserClient(BASE, { networkId: NETWORK, fetchImpl }).inspectAccountIdentity(ACCOUNT_ID);
}

test("Torii inspection binds the ML-DSA-65 testnet literal, prefix, bytes and class to one response", async () => {
  const vectors = JSON.parse(readFileSync(new URL("../../../fixtures/account/id_commitment_vectors.json", import.meta.url)));
  const id = vectors.positive.find(row => row.name === "single-ml-dsa-65");
  const literal = id.i105.test;
  const check = (accountId, change = {}) => new browser.ToriiBrowserClient(BASE, {
    networkId: NETWORK, networkPrefix: 369,
    async fetchImpl(_url, init) {
      return Response.json({
        ...JSON.parse(init.body), account_id_hex: id.canonical_hex, kind: "single_key",
        curve_id: 2, algorithm: "ml-dsa", controller: { status: "absent" }, ...change,
      });
    },
  }).inspectAccountIdentity(accountId);
  for (const vector of vectors.positive) {
    const inspected = await check(vector.i105.test, {
      account_id_hex: vector.canonical_hex,
      kind: vector.class === "single" ? "single_key" : vector.class,
      curve_id: vector.controller?.curve_id ?? null,
      algorithm: vector.controller?.algorithm ?? null,
    });
    assert.equal(inspected.accountId, vector.i105.test);
  }
  await assert.rejects(check(id.i105.sora));
  await assert.rejects(check("driver@alias"));
  for (const change of [
    { account_id_hex: "0x0402" },
    { account_id_hex: id.canonical_hex.slice(0, -2) + "00" },
    { kind: "protocol", curve_id: null, algorithm: null },
    { curve_id: 1, algorithm: "ed25519" },
  ]) await assert.rejects(check(literal, change));
});

test("browser request auth reports unavailable I105 admission before signing", () => {
  const client = (accountId) => new browser.ToriiBrowserClient(BASE, {
    networkId: NETWORK,
    canonicalRequestAuth: {
      accountId,
      publicKey: SIGNING_KEY.publicKey,
      sign() { assert.fail("unverified accounts must never sign"); },
    },
    fetchImpl() { assert.fail("unverified accounts must never send"); },
  });
  assert.throws(() => client(ACCOUNT_ID), {
    code: "ERR_IROHA_NATIVE_BINDING", nativeStatus: "browser_unavailable",
  });
  assert.throws(() => client(` ${ACCOUNT_ID}`), TypeError);
  assert.doesNotThrow(() => client("reader@example.public"));
});

test("browser keeps native admission mandatory and authenticates reads with exact native-inspected identity", async () => {
  assert.ok(Object.keys(bundle.metafile.inputs).some((path) => /native\.browser\.js$/u.test(path)));
  assert.throws(() => browser.AccountAddress.fromI105(ACCOUNT_ID), {
    code: "ERR_IROHA_NATIVE_BINDING", nativeStatus: "browser_unavailable",
  });
  const nativeIdentity = await inspect();
  const approved = { accountId: ACCOUNT_ID, nativeIdentity, networkId: NETWORK };
  const signed = [];
  const connected = await browser.createConnectCanonicalRequestAuth({
    async waitForApproval() { return approved; },
    async accountSigningKey() { return SIGNING_KEY; },
    async signRaw(domain, message) {
      signed.push({ domain, message: Buffer.from(message) });
      return ed25519.sign(envelope(message), SIGNING_PRIVATE_KEY);
    },
  });
  approved.accountId = "other@example.public";
  assert.equal(connected.authAccountId, ACCOUNT_ID);
  assert.equal(connected.nativeIdentity, nativeIdentity);
  // Canonical requests name the off-chain signing key, never the controller.
  assert.deepEqual(Buffer.from(connected.publicKey), Buffer.from(SIGNING_KEY.publicKey));
  const captured = [];
  const client = new browser.ToriiBrowserClient(BASE, {
    networkId: NETWORK,
    canonicalRequestAuth: {
      accountId: connected.authAccountId, sign: connected.sign, publicKey: connected.publicKey, nativeIdentity,
    },
    fetchImpl: async (url, init) => {
      captured.push({ url, init });
      const body = String(url).endsWith("/query") ? '{"items":[],"next_cursor":null}'
        : String(url).endsWith("/v1/multisig/spec") ? JSON.stringify({ resolved_multisig_account_id: ACCOUNT_ID, spec: {
          policy: { version: 1, threshold: 1, members: [{ public_key: PUBLIC_KEY_MULTIHASH, weight: 1 }] },
          transaction_ttl_ms: 60000,
        } }) : "{}";
      return new Response(body, { headers: { "content-type": "application/json" } });
    },
  });
  await client.getExplorerTransaction("transaction");
  await client.getExplorerTransaction("transaction");
  await client.transactions.list({ limit: 1 });
  await client.getMultisigSpec({ multisigAccountAlias: "council@example.public" }, {
    authAccountId: connected.authAccountId, sign: connected.sign, publicKey: connected.publicKey, nativeIdentity,
  });
  for (const [index, { url, init }] of captured.entries()) {
    assert.equal(init.headers["X-Iroha-Account"], CANONICAL_HEX);
    const target = new URL(url);
    const message = browser.canonicalRequestSignatureMessage({
      networkId: NETWORK, method: init.method, path: target.pathname, query: target.search.slice(1), body: init.body ?? "",
      timestampMs: Number(init.headers["X-Iroha-Timestamp-Ms"]), nonce: init.headers["X-Iroha-Nonce"],
    });
    assert.deepEqual(signed[index].message, Buffer.from(message));
    const header = Buffer.from(init.headers["X-Iroha-Signature"], "base64");
    assert.equal(ed25519.verify(header, envelope(message), SIGNING_KEY.publicKey), true);
    assert.equal(ed25519.verify(header, message, PUBLIC_KEY), false, "the controller never signs the request");
    assert.equal(init.redirect, "error");
  }
  assert.equal(captured.length, 4);
  assert.notEqual(captured[0].init.headers["X-Iroha-Nonce"], captured[1].init.headers["X-Iroha-Nonce"]);
});

test("browser identity inspection is unsigned, bounded, and fails closed on native refusal", async () => {
  const client = new browser.ToriiBrowserClient(BASE, {
    networkId: NETWORK, defaultHeaders: { Authorization: "secret" },
    canonicalRequestAuth: {
      accountId: "reader@example.public", publicKey: SIGNING_KEY.publicKey, sign() { assert.fail("inspection must not sign"); },
    },
    fetchImpl: async (url, init) => {
      assert.equal(String(url), `${BASE}/v1/accounts/inspect`);
      assert.equal(init.headers.Authorization, undefined);
      assert.equal(init.headers["X-Iroha-Account"], undefined);
      assert.equal(init.credentials, "omit");
      assert.equal(init.redirect, "error");
      assert.equal(init.cache, "no-store");
      return new Response("invalid identity", { status: 400 });
    },
  });
  await assert.rejects(client.inspectAccountIdentity(ACCOUNT_ID), error => error.status === 400);
  let canceled = false;
  await assert.rejects(inspect(async () => new Response(new ReadableStream({ cancel() { canceled = true; } }), {
    headers: { "content-type": "application/json", "content-length": String(65537) },
  })), /limit|exceed/u);
  assert.equal(canceled, true);
});

test("browser native inspection rejects changed bindings, malformed headers/controllers and unknown fields", async () => {
  for (const change of [
    value => { value.network_id = "wrong"; }, value => { value.account_id = "other"; },
    value => { value.request_id = "wrong"; }, value => { value.nonce = "b1".repeat(32); },
    value => { value.account_id_hex = "0xA1"; }, value => { value.account_id_hex = "0x01\r\nX-Injected: x"; },
    value => { delete value.account_id_hex; value.canonical_hex = CANONICAL_HEX; },
    value => { value.kind = "single"; }, value => { value.curve_id = 2; }, value => { value.curve_id = null; },
    value => { value.algorithm = "unknown"; }, value => { value.algorithm = null; },
    value => { value.controller = null; }, value => { value.controller.status = "unknown"; },
    value => { value.controller = { status: "absent", record: value.controller.record }; },
    value => { value.controller = { status: "too_large", extra: 1 }; },
    value => { value.controller.record.kind = "Multisig"; }, value => { value.controller.record.payload = ""; },
    value => { value.controller.extra = true; }, value => { value.extra = true; },
  ]) {
    await assert.rejects(inspect(async (_url, init) => {
      const value = inspection(init.body); change(value);
      return new Response(JSON.stringify(value), { headers: { "content-type": "application/json" } });
    }));
  }
  await assert.rejects(inspect(async (_url, init) => new Response(JSON.stringify(inspection(init.body)).replace('"version":1', '"version":1,"version":1'), {
    headers: { "content-type": "application/json" },
  })), /duplicate/u);
});

test("native inspection bounds declared and streamed error bodies", async () => {
  for (const declaredLength of [true, false]) {
    let canceled = false;
    await assert.rejects(inspect(async () => {
      const response = new Response(new ReadableStream({
        pull(controller) {
          if (!declaredLength) controller.enqueue(new Uint8Array(65537));
        },
        cancel() { canceled = true; },
      }), { status: 503, headers: declaredLength ? { "content-length": "65537" } : {} });
      response.text = () => assert.fail("inspection errors must use the bounded reader");
      response.json = () => assert.fail("inspection errors must use the bounded reader");
      return response;
    }), /65536-byte response limit/u);
    assert.equal(canceled, true);
  }
});

test("native inspection abort cancels a stalled error body", async () => {
  const abort = new AbortController();
  const expected = new Error("inspection error body aborted");
  let canceled = false;
  const client = new browser.ToriiBrowserClient(BASE, {
    networkId: NETWORK,
    fetchImpl: async () => new Response(new ReadableStream({
      pull() { abort.abort(expected); },
      cancel() { canceled = true; },
    }), { status: 503 }),
  });
  await assert.rejects(client.inspectAccountIdentity(ACCOUNT_ID, { signal: abort.signal }), error => error === expected);
  assert.equal(canceled, true);
});

test("browser rejects forged or cross-context identity before signing and preserves approved-key binding", async () => {
  const nativeIdentity = await inspect();
  let signs = 0;
  for (const [baseUrl, networkId, accountId, identity] of [
    [BASE, NETWORK, ACCOUNT_ID, { ...nativeIdentity }],
    ["https://other.example", NETWORK, ACCOUNT_ID, nativeIdentity],
    [BASE, browser.NetworkId.fromBytes(Buffer.alloc(32, 0x33)), ACCOUNT_ID, nativeIdentity],
    [BASE, NETWORK, "other@example.public", nativeIdentity],
  ]) {
    assert.throws(() => new browser.ToriiBrowserClient(baseUrl, {
      networkId, canonicalRequestAuth: { accountId, nativeIdentity: identity, publicKey: SIGNING_KEY.publicKey, sign() { signs++; } },
    }), /exact account, network and Torii URL/u);
  }
  assert.equal(signs, 0);
  const connected = await browser.createConnectCanonicalRequestAuth({
    async waitForApproval() { return { accountId: ACCOUNT_ID, nativeIdentity, networkId: NETWORK }; },
    async accountSigningKey() { return SIGNING_KEY; },
    async signRaw(_domain, message) { return ed25519.sign(envelope(message), Buffer.alloc(32, 8)); },
  });
  await assert.rejects(connected.sign({ message: Uint8Array.of(1, 2, 3) }), /signature/iu);
  const controllerSigned = await browser.createConnectCanonicalRequestAuth({
    async waitForApproval() { return { accountId: ACCOUNT_ID, nativeIdentity, networkId: NETWORK }; },
    async accountSigningKey() { return SIGNING_KEY; },
    async signRaw(_domain, message) { return ed25519.sign(envelope(message), PRIVATE_KEY); },
  });
  await assert.rejects(controllerSigned.sign({ message: Uint8Array.of(1, 2, 3) }), /signature/iu);
  const multisig = VECTORS.cases.positive.find((row) => row.category === "multisig");
  const multiIdentity = await new browser.ToriiBrowserClient(BASE, {
    networkId: NETWORK, fetchImpl: async (_url, init) => new Response(JSON.stringify({
      ...JSON.parse(init.body), account_id_hex: multisig.encodings.canonical_hex.toLowerCase(),
      kind: "multisig", curve_id: null, algorithm: null, controller: { status: "too_large" },
    }), { headers: { "content-type": "application/json" } }),
  }).inspectAccountIdentity(multisig.encodings.i105.string);
  // A multisig account authenticates off chain through its own Ed25519 signing key.
  const multisigHex = multisig.encodings.canonical_hex.toLowerCase();
  const multisigAuth = await browser.createConnectCanonicalRequestAuth({
    async waitForApproval() { return { accountId: multiIdentity.accountId, nativeIdentity: multiIdentity, networkId: NETWORK }; },
    async accountSigningKey() { return SIGNING_KEY; },
    async signRaw(_domain, message) { return ed25519.sign(envelope(message, multisigHex), SIGNING_PRIVATE_KEY); },
  });
  const multisigMessage = Uint8Array.of(4, 5, 6);
  assert.deepEqual(
    Buffer.from(await multisigAuth.sign({ message: multisigMessage })),
    Buffer.from(ed25519.sign(envelope(multisigMessage, multisigHex), SIGNING_PRIVATE_KEY)),
  );
});

test("native inspection rejects redirects, wrong media type, replay and canceled reads", async () => {
  await assert.rejects(inspect(async () => new Response("", { status: 302, headers: { Location: "https://other.example" } })), error => error.status === 302);
  let canceled = false;
  await assert.rejects(inspect(async () => new Response(new ReadableStream({ cancel() { canceled = true; } }), {
    headers: { "content-type": "text/html" },
  })), /application\/json/u);
  assert.equal(canceled, true);
  let prior;
  await inspect(async (_url, init) => {
    prior = inspection(init.body);
    return new Response(JSON.stringify(prior), { headers: { "content-type": "application/json" } });
  });
  await assert.rejects(inspect(async () => new Response(JSON.stringify(prior), {
    headers: { "content-type": "application/json" },
  })), /request binding/u);
  const abort = new AbortController();
  const expected = new Error("inspection aborted");
  const client = new browser.ToriiBrowserClient(BASE, {
    networkId: NETWORK,
    fetchImpl: async (_url, init) => new Promise((_resolve, reject) => {
      init.signal.addEventListener("abort", () => reject(init.signal.reason), { once: true });
      abort.abort(expected);
    }),
  });
  await assert.rejects(client.inspectAccountIdentity(ACCOUNT_ID, { signal: abort.signal }), error => error === expected);
});
