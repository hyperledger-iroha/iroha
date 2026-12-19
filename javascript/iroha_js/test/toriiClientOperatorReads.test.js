import assert from "node:assert/strict";
import test from "node:test";

import { canonicalRequestMessage } from "../src/canonicalRequest.js";
import { signEd25519, verifyEd25519 } from "../src/crypto.js";
import { NetworkId, networkIdBytes } from "../src/networkId.js";
import { OperatorSigningContext, ToriiClient } from "../src/toriiClient.js";

const BASE_URL = "https://torii.example";
const NETWORK_ID = NetworkId.fromBytes(Buffer.alloc(32, 0xa5));
const FOREIGN_NETWORK_ID = NetworkId.fromBytes(Buffer.alloc(32, 0xa7));
const PRIVATE_KEY = Buffer.alloc(32, 0x0b);
const PUBLIC_KEY = Buffer.from(
  "66BE7E332C7A453332BD9D0A7F7DB055F5C5EF1A06ADA66D98B39FB6810C473A",
  "hex",
);
const PUBLIC_KEY_MULTIHASH = `ed0120${PUBLIC_KEY.toString("hex").toUpperCase()}`;

function signingContext() {
  return new OperatorSigningContext(NETWORK_ID, {
    publicKey: PUBLIC_KEY_MULTIHASH,
    sign: (message) => signEd25519(message, PRIVATE_KEY),
  });
}

function header(headers, name) {
  return Object.entries(headers).find(
    ([candidate]) => candidate.toLowerCase() === name.toLowerCase(),
  )?.[1];
}

const OPERATOR_READS = [
  ["/v1/peers", (client) => client.listPeers()],
  ["/v1/time/status", (client) => client.getNetworkTimeStatus()],
  ["/v1/pipeline/preflight", (client) => client.getPipelinePreflight()],
  ["/v1/pipeline/recovery/42", (client) => client.getPipelineRecovery(42)],
  ["/v1/sumeragi/status", (client) => client.getSumeragiStatus()],
  ["/v1/sumeragi/status", (client) => client.getSumeragiStatusTyped()],
  ["/v1/sumeragi/lanes", (client) => client.getSumeragiLanes()],
  ["/v1/sumeragi/bls-keys", (client) => client.getSumeragiBlsKeys()],
  ["/v1/sumeragi/params", (client) => client.getSumeragiParams()],
  [
    "/v1/sumeragi/evidence/count",
    (client) => client.getSumeragiEvidenceCount(),
  ],
  ["/v1/runtime/upgrades", (client) => client.listRuntimeUpgrades()],
];

test("operator abort skips signing and prevents dispatch after late signatures", {
  timeout: 5_000,
}, async () => {
  let signed = 0;
  let fetched = 0;
  let release;
  const signature = new Promise((resolve) => { release = resolve; });
  let start;
  const signing = new Promise((resolve) => { start = resolve; });
  const client = new ToriiClient(BASE_URL, {
    operatorSigningContext: new OperatorSigningContext(NETWORK_ID, {
      publicKey: PUBLIC_KEY_MULTIHASH,
      sign: () => {
        signed += 1;
        start();
        return signature;
      },
    }),
    fetchImpl: async () => { fetched += 1; return new Response("[]"); },
  });
  const reason = new Error("cancel operator read");
  const cancelled = new AbortController();
  cancelled.abort(reason);
  await assert.rejects(client.listPeers({ signal: cancelled.signal }), (error) => error === reason);
  assert.equal(signed, 0);

  const controller = new AbortController();
  const pending = client.listPeers({ signal: controller.signal });
  await Promise.race([signing, pending]);
  controller.abort(reason);
  await assert.rejects(pending, (error) => error === reason);
  release(Buffer.alloc(64, 0x42));
  await new Promise((resolve) => setImmediate(resolve));
  assert.equal(signed, 1);
  assert.equal(fetched, 0);
});

test("operator deadline bounds the signer and Fetch without a retry", {
  timeout: 5_000,
}, async () => {
  for (const stall of ["sign", "fetch"]) {
    let signed = 0;
    let fetched = 0;
    const client = new ToriiClient(BASE_URL, {
      timeoutMs: 15,
      maxRetries: 3,
      operatorSigningContext: new OperatorSigningContext(NETWORK_ID, {
        publicKey: PUBLIC_KEY_MULTIHASH,
        sign: () => {
          signed += 1;
          return stall === "sign" ? new Promise(() => {}) : Buffer.alloc(64, 0x42);
        },
      }),
      fetchImpl: () => { fetched += 1; return new Promise(() => {}); },
    });
    await assert.rejects(client.getSumeragiStatus(), /timed out/u);
    assert.equal(signed, 1);
    assert.equal(fetched, stall === "sign" ? 0 : 1);
  }
});

for (const [path, invoke] of OPERATOR_READS) {
  test(`${path} signs one exact-network empty-body GET`, async () => {
    const calls = [];
    const client = new ToriiClient(BASE_URL, {
      operatorSigningContext: signingContext(),
      maxRetries: 5,
      retryMethods: ["GET"],
      retryStatuses: [503],
      fetchImpl: async (url, init) => {
        calls.push({ url, init });
        return new Response(null, { status: 503 });
      },
    });

    await assert.rejects(() => invoke(client));
    assert.equal(calls.length, 1);
    const { url, init } = calls[0];
    assert.equal(url, `${BASE_URL}${path}`);
    assert.equal(init.method, "GET");
    assert.equal(init.body, undefined);
    assert.equal(init.redirect, "error");
    assert.equal(new URL(url).search, "");
    assert.equal(header(init.headers, "authorization"), undefined);
    assert.equal(header(init.headers, "x-api-token"), undefined);

    const timestamp = header(init.headers, "x-iroha-operator-timestamp-ms");
    const nonce = header(init.headers, "x-iroha-operator-nonce");
    const signature = Buffer.from(
      header(init.headers, "x-iroha-operator-signature"),
      "base64",
    );
    const canonical = canonicalRequestMessage({
      method: "GET",
      path,
      query: "",
      body: Buffer.alloc(0),
    });
    const freshness = Buffer.from(`\n${timestamp}\n${nonce}`);
    const localMessage = Buffer.concat([
      Buffer.from("iroha.operator.http-request.network.v1\0"),
      Buffer.from(networkIdBytes(NETWORK_ID)),
      canonical,
      freshness,
    ]);
    const foreignMessage = Buffer.concat([
      Buffer.from("iroha.operator.http-request.network.v1\0"),
      Buffer.from(networkIdBytes(FOREIGN_NETWORK_ID)),
      canonical,
      freshness,
    ]);
    assert.equal(verifyEd25519(localMessage, signature, PUBLIC_KEY), true);
    assert.equal(verifyEd25519(foreignMessage, signature, PUBLIC_KEY), false);
  });

  test(`${path} fails before dispatch without operator context`, async () => {
    let calls = 0;
    const client = new ToriiClient(BASE_URL, {
      fetchImpl: async () => {
        calls += 1;
        return new Response(null, { status: 200 });
      },
    });
    await assert.rejects(
      () => invoke(client),
      /requires an immutable OperatorSigningContext/u,
    );
    assert.equal(calls, 0);
  });
}

test("Sumeragi evidence signs the final query target exactly once", async () => {
  const calls = [];
  const client = new ToriiClient(BASE_URL, {
    operatorSigningContext: signingContext(),
    maxRetries: 5,
    fetchImpl: async (url, init) => {
      calls.push({ url, init });
      return new Response(null, { status: 503 });
    },
  });

  await assert.rejects(() => client.listSumeragiEvidence({
    limit: 2,
    offset: 1,
    kind: "NativeSumeragiEvidence",
  }));

  assert.equal(calls.length, 1);
  const { url, init } = calls[0];
  assert.equal(
    url,
    `${BASE_URL}/v1/sumeragi/evidence?limit=2&offset=1&kind=NativeSumeragiEvidence`,
  );
  assert.equal(init.method, "GET");
  assert.equal(init.body, undefined);
  assert.equal(init.redirect, "error");
  assert.ok(header(init.headers, "x-iroha-operator-signature"));

  let missingContextCalls = 0;
  const missingContext = new ToriiClient(BASE_URL, {
    fetchImpl: async () => {
      missingContextCalls += 1;
      return new Response(null, { status: 200 });
    },
  });
  await assert.rejects(
    () => missingContext.listSumeragiEvidence({ limit: 2 }),
    /requires an immutable OperatorSigningContext/u,
  );
  assert.equal(missingContextCalls, 0);
});

test("runtime change-set drafts sign the exact POST target and body once", async () => {
  const changeSet = {
    network: NETWORK_ID.toString(),
    root: { kind: "Universal", content: null },
    predecessor: "01".repeat(32),
    successor: "02".repeat(32),
    effective_height: 120,
    publish: [],
    transitions: [{ kind: "Activate", content: "0a".repeat(32) }],
    qualification: "03".repeat(32),
  };
  const cancelPath = `/v1/runtime/upgrades/cancel/0x${"ab".repeat(32)}`;
  for (const [path, invoke, body] of [
    [
      "/v1/runtime/upgrades/propose",
      (client) => client.proposeRuntimeUpgrade(changeSet),
      Buffer.from(JSON.stringify({ change_set: changeSet, provenance: [] })),
    ],
    [cancelPath, (client) => client.cancelRuntimeUpgrade("ab".repeat(32)), Buffer.alloc(0)],
  ]) {
    const calls = [];
    const client = new ToriiClient(BASE_URL, {
      operatorSigningContext: signingContext(),
      maxRetries: 5,
      retryStatuses: [503],
      fetchImpl: async (url, init) => {
        calls.push({ url, init });
        return new Response(null, { status: 503 });
      },
    });
    // eslint-disable-next-line no-await-in-loop
    await assert.rejects(() => invoke(client));
    assert.equal(calls.length, 1, path);
    const { url, init } = calls[0];
    assert.equal(url, `${BASE_URL}${path}`);
    assert.equal(init.method, "POST");
    assert.equal(init.redirect, "error");
    assert.deepEqual(Buffer.from(init.body ?? ""), body, path);
    const canonical = canonicalRequestMessage({ method: "POST", path, query: "", body });
    const message = Buffer.concat([
      Buffer.from("iroha.operator.http-request.network.v1\0"),
      Buffer.from(networkIdBytes(NETWORK_ID)),
      canonical,
      Buffer.from(
        `\n${header(init.headers, "x-iroha-operator-timestamp-ms")}\n${header(init.headers, "x-iroha-operator-nonce")}`,
      ),
    ]);
    assert.equal(
      verifyEd25519(
        message,
        Buffer.from(header(init.headers, "x-iroha-operator-signature"), "base64"),
        PUBLIC_KEY,
      ),
      true,
      path,
    );
  }
});

test("operator reads generate a fresh nonce instead of replaying a request", async () => {
  const nonces = [];
  const client = new ToriiClient(BASE_URL, {
    operatorSigningContext: signingContext(),
    fetchImpl: async (_url, init) => {
      nonces.push(header(init.headers, "x-iroha-operator-nonce"));
      return new Response("[]", {
        status: 200,
        headers: { "Content-Type": "application/json" },
      });
    },
  });

  await client.listPeers();
  await client.listPeers();
  assert.equal(nonces.length, 2);
  assert.notEqual(nonces[0], nonces[1]);
});

test("operator reads reject token and precomputed signature fallback", async () => {
  for (const options of [
    { authToken: "retired-bearer" },
    { apiToken: "retired-token" },
    { defaultHeaders: { Cookie: "operator-session=ambient" } },
    { defaultHeaders: { "Proxy-Authorization": "Basic cHJveHk=" } },
    { defaultHeaders: { "X-Iroha-Account": "retired-account" } },
    { defaultHeaders: { "X-Iroha-Operator-Nonce": "precomputed" } },
  ]) {
    const client = new ToriiClient(BASE_URL, {
      ...options,
      operatorSigningContext: signingContext(),
      fetchImpl: async () => {
        throw new Error("retired auth must fail before dispatch");
      },
    });
    // eslint-disable-next-line no-await-in-loop
    await assert.rejects(() => client.listPeers(), /generated operator signing/u);
  }
});
