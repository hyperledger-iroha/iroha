import assert from "node:assert/strict";
import fs from "node:fs";
import test from "node:test";
import { fileURLToPath } from "node:url";
import { ed25519 } from "@noble/curves/ed25519.js";

import {
  CANONICAL_REQUEST_MAX_PUBLIC_KEY_BYTES_V1,
  CANONICAL_REQUEST_MAX_PUBLIC_KEY_HEADER_CHARS_V1,
  CANONICAL_REQUEST_PUBLIC_KEY_HEADER,
  canonicalRequestPublicKeyHeaderValue,
} from "../src/canonicalPublicKeyHeader.js";
import {
  buildCanonicalJsonRequest,
  buildCanonicalRequestHeaders,
  canonicalRequestSignatureMessage,
} from "../src/canonicalRequest.js";
import { NetworkId } from "../src/networkId.js";
import { requireIsoOperatorSigningContext } from "../src/operatorRequest.js";
import {
  OperatorSigningContext as BrowserOperatorSigningContext,
  applyOperatorGetHeaders as applyBrowserOperatorGetHeaders,
} from "../src/operatorRequest.browser.js";
import { ToriiBrowserClient } from "../src/toriiBrowserClient.js";
import { LocalSigningContext, ToriiClient } from "../src/toriiClient.js";

const NETWORK = NetworkId.fromBytes(Buffer.alloc(32, 0xa5));
const ACCOUNT = "operator-1@banka.retailnet";
// RFC 8032 section 7.1, TEST 1.
const SEED = Buffer.from("9d61b19deffd5a60ba844af492ec2cc44449c5697b326919703bac031cae7f60", "hex");
const PUBLIC_KEY = Buffer.from("d75a980182b10ab7d54bfed3c964073a0ee172f3daa62325af021a68f707511a", "hex");
const PUBLIC_KEY_HEADER = "11qYAYKxCrfVS/7TyWQHOg7hcvPapiMlrwIaaPcHURo=";
const FIXTURE = JSON.parse(
  fs.readFileSync(
    fileURLToPath(new URL("../../../fixtures/account/id_commitment_vectors.json", import.meta.url)),
    "utf8",
  ),
);

function fixtureKey(caseId) {
  const entry = FIXTURE.positive.find((item) => item.case_id === caseId);
  return Buffer.from(entry.controller.public_key_hex, "hex");
}

function headerNames(headers) {
  return Object.keys(headers).map((name) => name.toLowerCase()).sort();
}

const SIGNED_HEADERS = ["x-iroha-account", "x-iroha-nonce", "x-iroha-signature", "x-iroha-timestamp-ms"];

test("the header value is strict padded base64 of the untagged key, as in Rust", () => {
  assert.equal(CANONICAL_REQUEST_PUBLIC_KEY_HEADER, "X-Iroha-Public-Key");
  // The Ed25519 vector of Rust's canonical_request_public_key_header_value test.
  assert.equal(
    canonicalRequestPublicKeyHeaderValue(
      Buffer.from("CE7FA46C9DCE7EA4B125E2E36BDB63EA33073E7590AC92816AE1E861B7048B03", "hex"),
    ),
    "zn+kbJ3OfqSxJeLja9tj6jMHPnWQrJKBauHoYbcEiwM=",
  );
  assert.equal(canonicalRequestPublicKeyHeaderValue(new Uint8Array(PUBLIC_KEY)), PUBLIC_KEY_HEADER);
  assert.equal(canonicalRequestPublicKeyHeaderValue(Uint8Array.from(PUBLIC_KEY).buffer), PUBLIC_KEY_HEADER);
  // ML-DSA-65 keys (1,952 bytes) need 2,604 characters and ML-DSA-87 keys 3,456.
  for (const [caseId, length] of [["V3", 2_604], ["V4", 3_456]]) {
    const key = fixtureKey(caseId);
    const header = canonicalRequestPublicKeyHeaderValue(key);
    assert.equal(header.length, length, caseId);
    assert.match(header, /^[A-Za-z0-9+/]+={0,2}$/u, caseId);
    assert.deepEqual(Buffer.from(header, "base64"), key, caseId);
  }
});

test("the header value is bounded at 8,258 key bytes, 11,012 characters", () => {
  assert.equal(CANONICAL_REQUEST_MAX_PUBLIC_KEY_BYTES_V1, 8_258);
  assert.equal(CANONICAL_REQUEST_MAX_PUBLIC_KEY_HEADER_CHARS_V1, 11_012);
  const longest = canonicalRequestPublicKeyHeaderValue(Buffer.alloc(8_258, 0xa7));
  assert.equal(longest.length, 11_012);
  assert.doesNotMatch(longest, /[\r\n]/u);
  assert.throws(() => canonicalRequestPublicKeyHeaderValue(Buffer.alloc(8_259, 1)), RangeError);
  assert.throws(() => canonicalRequestPublicKeyHeaderValue(Buffer.alloc(0)), RangeError);
  assert.throws(() => canonicalRequestPublicKeyHeaderValue(PUBLIC_KEY.toString("hex")), TypeError);
  assert.throws(() => canonicalRequestPublicKeyHeaderValue(undefined), TypeError);
});

test("the shared signer sends the key only when switched on and signs the same preimage", () => {
  const input = {
    accountId: ACCOUNT,
    networkId: NETWORK,
    method: "POST",
    path: "/v1/test",
    query: "b=2&a=1",
    body: Buffer.from('{"x":1}'),
    privateKey: SEED,
    timestampMs: 1_700_000_000_000,
    nonce: "a1".repeat(16),
  };
  const unchanged = buildCanonicalRequestHeaders(input);
  assert.deepEqual(headerNames(unchanged), SIGNED_HEADERS);
  assert.deepEqual(buildCanonicalRequestHeaders({ ...input, includePublicKeyHeader: false }), unchanged);

  const named = buildCanonicalRequestHeaders({ ...input, includePublicKeyHeader: true });
  assert.equal(named["X-Iroha-Public-Key"], PUBLIC_KEY_HEADER);
  const { "X-Iroha-Public-Key": _key, ...rest } = named;
  assert.deepEqual(rest, unchanged, "the header does not enter the signed message");
  const message = canonicalRequestSignatureMessage({ ...input, query: "b=2&a=1" });
  assert.equal(message.includes(PUBLIC_KEY), false);
  assert.equal(message.includes(Buffer.from(PUBLIC_KEY_HEADER)), false);
  assert.equal(ed25519.verify(Buffer.from(named["X-Iroha-Signature"], "base64"), message, PUBLIC_KEY), true);

  // A 64-byte seed and public key names the same key.
  const expanded = buildCanonicalRequestHeaders({
    ...input,
    privateKey: Buffer.concat([SEED, PUBLIC_KEY]),
    includePublicKeyHeader: true,
  });
  assert.equal(expanded["X-Iroha-Public-Key"], PUBLIC_KEY_HEADER);
  for (const value of ["true", 1, null]) {
    assert.throws(() => buildCanonicalRequestHeaders({ ...input, includePublicKeyHeader: value }), TypeError);
  }
});

// The browser signers take the key (required beside a callback from series
// step 6) and send it once Taira's CORS allow-lists name the header (section
// 6.7, item 3).
test("the browser JSON signer never sends the key", async () => {
  const input = {
    accountId: ACCOUNT,
    networkId: NETWORK,
    path: "/v1/test",
    body: { x: 1 },
    timestampMs: 1_700_000_000_000,
    nonce: "b2".repeat(16),
    includePublicKeyHeader: true,
  };
  const withKey = await buildCanonicalJsonRequest({ ...input, privateKey: SEED });
  const withCallback = await buildCanonicalJsonRequest({
    ...input,
    sign: ({ message }) => ed25519.sign(message, SEED),
    publicKey: PUBLIC_KEY,
  });
  for (const request of [withKey, withCallback]) {
    assert.equal(
      Object.keys(request.headers).some((name) => name.toLowerCase() === "x-iroha-public-key"),
      false,
    );
  }
  assert.deepEqual(withKey.headers, withCallback.headers);
});

test("the Node client names its signing key and the browser client does not", async () => {
  const nodeCaptured = [];
  const node = new ToriiClient("https://localhost:8080", {
    localSigningContext: new LocalSigningContext(NETWORK, 753),
    canonicalRequestAuth: { accountId: ACCOUNT, privateKey: SEED },
    fetchImpl: async (url, init) => {
      nodeCaptured.push({ url: new URL(url), init });
      return new Response(JSON.stringify({ items: [], next_cursor: null }), {
        status: 200,
        headers: { "content-type": "application/json" },
      });
    },
  });
  await node.accountAssets("target-1@banka.retailnet").list();
  assert.equal(nodeCaptured.length, 1);
  const { url, init } = nodeCaptured[0];
  assert.deepEqual(headerNames(init.headers).filter((name) => name.startsWith("x-iroha-")), [
    ...SIGNED_HEADERS.slice(0, 2),
    "x-iroha-public-key",
    ...SIGNED_HEADERS.slice(2),
  ]);
  assert.equal(init.headers["X-Iroha-Public-Key"], PUBLIC_KEY_HEADER);
  const message = canonicalRequestSignatureMessage({
    networkId: NETWORK,
    method: init.method,
    path: url.pathname,
    query: url.search.slice(1),
    body: init.body ?? "",
    timestampMs: Number(init.headers["X-Iroha-Timestamp-Ms"]),
    nonce: init.headers["X-Iroha-Nonce"],
  });
  assert.equal(ed25519.verify(Buffer.from(init.headers["X-Iroha-Signature"], "base64"), message, PUBLIC_KEY), true);

  const browserCaptured = [];
  const browser = new ToriiBrowserClient("https://localhost:8080", {
    networkId: NETWORK,
    canonicalRequestAuth: { accountId: ACCOUNT, sign: ({ message: bytes }) => ed25519.sign(bytes, SEED), publicKey: PUBLIC_KEY },
    fetchImpl: async (requestUrl, requestInit) => {
      browserCaptured.push(requestInit);
      return new Response("{}", { status: 404 });
    },
  });
  await assert.rejects(browser.getExplorerTransactionProof(NetworkId.fromBytes(Buffer.alloc(32, 0x3b)).toString()));
  assert.ok(browserCaptured.length >= 1);
  for (const requestInit of browserCaptured) {
    assert.equal(requestInit.headers["X-Iroha-Account"], ACCOUNT);
    assert.ok(requestInit.headers["X-Iroha-Signature"]);
    assert.equal(
      Object.keys(requestInit.headers).some((name) => name.toLowerCase() === "x-iroha-public-key"),
      false,
    );
  }
});

test("a multisig witness request and an operator request carry no signing key", async () => {
  const fetched = [];
  const client = new ToriiClient("https://localhost:8080", {
    localSigningContext: new LocalSigningContext(NETWORK, 753),
    fetchImpl: async (url, init) => {
      fetched.push({ url, init });
      return new Response("{}", { status: 404 });
    },
  });
  const witness = Buffer.from("canonical-witness", "utf8").toString("base64");
  await assert.rejects(
    () =>
      client.getSorafsReputationLatest({
        headers: { "X-Iroha-Witness": witness, "x-iroha-public-key": PUBLIC_KEY_HEADER },
      }),
    /cannot supply signature proof fields directly/u,
  );
  await assert.rejects(
    () =>
      client.getSorafsReputationLatest({
        canonicalAuth: { accountId: ACCOUNT, privateKey: SEED },
        headers: { "X-Iroha-Public-Key": PUBLIC_KEY_HEADER },
      }),
    /exactly one canonical authentication mode/u,
  );
  assert.equal(fetched.length, 0);
  assert.throws(
    () => requireIsoOperatorSigningContext(null, { "X-Iroha-Public-Key": PUBLIC_KEY_HEADER }),
    /header X-Iroha-Public-Key is not accepted/u,
  );
});

test("the key header is classed with X-Iroha-Account in every caller-header check", async () => {
  const fetchImpl = async () => {
    throw new Error("no request may be sent");
  };
  for (const name of ["X-Iroha-Account", "X-Iroha-Public-Key"]) {
    const defaultHeaders = { [name]: PUBLIC_KEY_HEADER };
    // Credential headers require HTTPS on the Node client and mark it as credentialed.
    assert.throws(
      () => new ToriiClient("http://localhost:8080", { defaultHeaders, fetchImpl }),
      /require an https base URL/u,
      name,
    );
    const insecure = new ToriiClient("http://localhost:8080", { allowInsecure: true, defaultHeaders, fetchImpl });
    assert.equal(insecure._hasClientCredentials(), true, name);
    // A canonical request refuses a precomputed copy instead of sending it.
    const signed = new ToriiClient("https://localhost:8080", {
      localSigningContext: new LocalSigningContext(NETWORK, 753),
      canonicalRequestAuth: { accountId: ACCOUNT, privateKey: SEED },
      defaultHeaders,
      fetchImpl,
    });
    await assert.rejects(() => signed.accountAssets("target-1@banka.retailnet").list(), /cannot be precomputed/u, name);
    // The browser client and the browser operator signer refuse it the same way.
    for (const baseUrl of ["https://localhost:8080", "http://localhost:8080"]) {
      assert.throws(
        () => new ToriiBrowserClient(baseUrl, { networkId: NETWORK, defaultHeaders, fetchImpl }),
        /cannot be precomputed/u,
        `${name} ${baseUrl}`,
      );
    }
    const operator = new BrowserOperatorSigningContext(NETWORK, {
      publicKey: `ed0120${PUBLIC_KEY.toString("hex").toUpperCase()}`,
      sign: (message) => ed25519.sign(message, SEED),
    });
    await assert.rejects(
      () => applyBrowserOperatorGetHeaders({ ...defaultHeaders }, operator, new URL("https://localhost:8080/v1/x")),
      new RegExp(`header ${name} is not accepted`, "u"),
      name,
    );
  }
});
