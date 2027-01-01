import assert from "node:assert/strict";
import test from "node:test";
import { ToriiBrowserClient, ToriiHttpError } from "@iroha/iroha-js/torii-browser";
import { canonicalRequestSignatureMessage } from "../dist/canonicalRequest.js";
import { NetworkId } from "../dist/networkId.js";
import { generateKeyPair, sign, verify } from "../dist/public/crypto.browser.js";

import { accountQrResponse as qr } from "./fixtures/explorerAccountQr.js";

const account = qr.literal;
const asset = {
  id: `62Fk4FPcMuLvW5QjDGNF2a4jAmjM#${account}`,
  definition_id: "62Fk4FPcMuLvW5QjDGNF2a4jAmjM", account_id: account, value: "15.25",
};

test("browser QR binds the returned projection to the exact account and signs the final path", async () => {
  const signal = new AbortController().signal;
  const route = `/v1/explorer/accounts/${encodeURIComponent(account)}/qr`;
  let signed;
  const client = new ToriiBrowserClient("https://torii.example/proxy", {
    networkId: NetworkId.fromBytes(Buffer.alloc(32, 0xa5)), networkPrefix: 753,
    canonicalRequestAuth: {
      accountId: "reader@public", publicKey: new Uint8Array(32).fill(0x32), sign: async (request) => {
        signed = request;
        return Buffer.alloc(64, 0x31);
      },
    },
    fetchImpl: async (url, init) => {
      assert.equal(new URL(url).pathname, `/proxy${route}`);
      assert.equal(init.method, "GET");
      assert.equal(init.signal.aborted, false);
      assert.equal(init.credentials, "omit");
      assert.equal(init.redirect, "error");
      assert.ok(init.headers["X-Iroha-Signature"]);
      return Response.json(qr);
    },
  });
  assert.deepEqual(await client.getExplorerAccountQr(account, { signal }), {
    canonicalId: account, literal: account, networkPrefix: 753,
    errorCorrection: "M", modules: 192, qrVersion: qr.qr_version, svg: qr.svg,
  });
  assert.equal(signed.path, `/proxy${route}`);
});

for (const algorithm of ["ml-dsa", "ml-dsa-87"]) {
  test(`browser QR sends the full ${algorithm} key and signature separately from the I105 payload`, async () => {
    const networkId = NetworkId.fromBytes(Buffer.alloc(32, 0xa5));
    const { publicKey, privateKey } = generateKeyPair({ algorithm, seed: Buffer.alloc(32, 0x51) });
    const client = new ToriiBrowserClient("https://torii.example/proxy", {
      networkId, networkPrefix: qr.network_prefix,
      canonicalRequestAuth: {
        accountId: "reader@public", publicKey,
        sign: ({ message }) => sign(message, privateKey, { algorithm }),
      },
      fetchImpl: async (url, { headers, method }) => {
        const path = new URL(url).pathname;
        assert.equal(path, `/proxy/v1/explorer/accounts/${encodeURIComponent(account)}/qr`);
        assert.equal(headers["X-Iroha-Public-Key"], publicKey.toString("base64"));
        const message = canonicalRequestSignatureMessage({
          networkId, path, method, timestampMs: Number(headers["X-Iroha-Timestamp-Ms"]),
          nonce: headers["X-Iroha-Nonce"],
        });
        const signature = Buffer.from(headers["X-Iroha-Signature"], "base64");
        assert.ok(verify(message, signature, publicKey, { algorithm }));
        return Response.json(qr);
      },
    });
    const snapshot = await client.getExplorerAccountQr(account);
    assert.equal(snapshot.literal, account);
    assert.equal(snapshot.svg, qr.svg);
  });
}

test("browser QR propagates cancellation during a pending fetch", { timeout: 5000 }, async () => {
  const controller = new AbortController();
  const started = Promise.withResolvers();
  const pending = Promise.withResolvers();
  const client = new ToriiBrowserClient("https://torii.example", {
    fetchImpl: (_url, { signal }) => {
      // A custom transport can block further listeners and ignore cancellation.
      signal.addEventListener("abort", (event) => event.stopImmediatePropagation());
      started.resolve(signal);
      return pending.promise;
    },
  });
  const request = client.getExplorerAccountQr(account, { signal: controller.signal });
  const fetchSignal = await started.promise;
  const reason = new Error("cancel account QR");
  try {
    assert.equal(fetchSignal.aborted, false);
    controller.abort(reason);
    await assert.rejects(request, (error) => error === reason);
    assert.equal(fetchSignal.aborted, true);
    assert.equal(fetchSignal.reason, reason);
  } finally {
    pending.resolve(Response.json(qr));
  }
});

test("browser QR preserves HTTP errors and rejects invalid paths and inconsistent responses", async () => {
  let requests = 0;
  const client = new ToriiBrowserClient("https://torii.example", {
    fetchImpl: async () => {
      ++requests;
      return new Response("missing", { status: 404 });
    },
  });
  for (const selector of ["alice@public", "..", ".", "", ` ${account}`, `${account.slice(0, -1)}1`]) {
    assert.throws(() => client.getExplorerAccountQr(selector), /accountId/);
  }
  assert.throws(() => client.getExplorerAccountQr(account, { format: "i105" }), /unsupported option/);
  assert.equal(requests, 0);
  await assert.rejects(() => client.getExplorerAccountQr(account), (error) =>
    error instanceof ToriiHttpError && error.status === 404 && error.bodyText === "missing");
  for (const change of [
    { literal: "other" }, { canonical_id: "other" }, { qr_version: 41 }, { qr_version: qr.qr_version + 1 },
    { network_prefix: 65536 }, { network_prefix: 754 }, { modules: 193 },
    { error_correction: "L" }, { svg: "no" }, { svg: qr.svg.replace("</svg>", "<rect/></svg>") }, { other: true },
  ]) {
    const bad = new ToriiBrowserClient("https://torii.example", {
      networkPrefix: 753, fetchImpl: async () => Response.json({ ...qr, ...change }),
    });
    await assert.rejects(() => bad.getExplorerAccountQr(account), /explorer account QR response/);
  }
});

test("browser Explorer asset detail and collection use the same full row and support projections", async () => {
  const client = new ToriiBrowserClient("https://torii.example", {
    fetchImpl: async (url, init) => {
      if (init.method === "GET") {
        assert.equal(new URL(url).pathname, `/v1/explorer/assets/${encodeURIComponent(asset.id)}`);
        return Response.json(asset);
      }
      assert.equal(init.method, "POST");
      assert.equal(new URL(url).pathname, "/v1/explorer/assets/query");
      return Response.json({
        items: [JSON.parse(init.body).select ? { value: asset.value } : asset],
        next_cursor: null,
      });
    },
  });
  assert.deepEqual(await client.getExplorerAsset(asset.id), asset);
  assert.deepEqual((await client.explorerAssets.list()).items, [asset]);
  assert.deepEqual((await client.explorerAssets.list({ select: ["value"] })).items, [{ value: asset.value }]);
  for (const invalid of [
    { ...asset, quantity: asset.value }, { ...asset, definition_id: undefined },
    { ...asset, id: " " }, { ...asset, account_id: 2 }, { ...asset, value: "015.25" },
  ]) {
    const bad = new ToriiBrowserClient("https://torii.example", {
      fetchImpl: async (_url, init) => Response.json(init.method === "GET" ? invalid : {
        items: [invalid], next_cursor: null,
      }),
    });
    await assert.rejects(() => bad.getExplorerAsset(asset.id), /explorer asset response/);
    await assert.rejects(() => bad.explorerAssets.list(), /explorer asset row/);
  }
});
