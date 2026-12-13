import assert from "node:assert/strict";
import test from "node:test";
import { readFileSync } from "node:fs";
import { ToriiBrowserClient, ToriiHttpError } from "@iroha/iroha-js/torii-browser";
import { NetworkId } from "../dist/networkId.js";

const account = "soraQｺ6cﾌn8ﾋjagKｼヱﾄｸEﾒﾍCaｳ4ﾕiX9dﾆhiﾗcﾏn4CxKcnP7ﾋ8ﾚｻ9ｵtｿﾅｸYﾏtK1ｼEDA664";
const qr = {
  canonical_id: account, literal: account, network_prefix: 753,
  error_correction: "M", modules: 192, qr_version: 5, svg: "<svg />",
};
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
      assert.equal(init.signal, signal);
      assert.equal(init.credentials, "omit");
      assert.equal(init.redirect, "error");
      assert.ok(init.headers["X-Iroha-Signature"]);
      return Response.json(qr);
    },
  });
  assert.deepEqual(await client.getExplorerAccountQr(account, { signal }), {
    canonicalId: account, literal: account, networkPrefix: 753,
    errorCorrection: "M", modules: 192, qrVersion: 5, svg: "<svg />",
  });
  assert.equal(signed.path, `/proxy${route}`);
});

test("browser QR preserves the shared ML-DSA SVG", async () => {
  const fixture = JSON.parse(readFileSync(
    new URL("../../../fixtures/account/id_commitment_qr_vectors.json", import.meta.url), "utf8",
  ));
  const sample = fixture.svg_sample;
  assert.equal(sample.case_id, "V3");
  const symbol = fixture.symbols.find(({ case_id, sentinel }) =>
    case_id === sample.case_id && sentinel === sample.sentinel);
  const client = new ToriiBrowserClient("https://torii.example", {
    fetchImpl: async () => Response.json({
      ...qr, literal: symbol.literal, canonical_id: symbol.literal,
      qr_version: symbol.version, svg: sample.svg,
    }),
  });
  const snapshot = await client.getExplorerAccountQr(symbol.literal);
  assert.equal(snapshot.literal, symbol.literal);
  assert.equal(snapshot.svg, sample.svg);
  assert.equal(snapshot.qrVersion, symbol.version);
});

test("browser QR preserves HTTP errors and rejects invalid paths and inconsistent responses", async () => {
  let requests = 0;
  const client = new ToriiBrowserClient("https://torii.example", {
    fetchImpl: async () => {
      ++requests;
      return new Response("missing", { status: 404 });
    },
  });
  for (const selector of ["alice@public", "..", ".", "", ` ${account}`, `${account}x`, account.normalize("NFKC")]) {
    assert.throws(() => client.getExplorerAccountQr(selector), /accountId/);
  }
  assert.throws(() => client.getExplorerAccountQr(account, { format: "i105" }), /unsupported option/);
  const otherNetwork = new ToriiBrowserClient("https://torii.example", {
    networkPrefix: 369, fetchImpl: () => assert.fail("wrong network sent"),
  });
  assert.throws(() => otherNetwork.getExplorerAccountQr(account), /network prefix/);
  assert.equal(requests, 0);
  await assert.rejects(() => client.getExplorerAccountQr(account), (error) =>
    error instanceof ToriiHttpError && error.status === 404 && error.bodyText === "missing");
  for (const change of [
    { literal: "other" }, { canonical_id: "other" }, { qr_version: 41 },
    { network_prefix: 65536 }, { network_prefix: 754 }, { modules: 193 },
    { error_correction: "L" }, { svg: "no" }, { other: true },
  ]) {
    const bad = new ToriiBrowserClient("https://torii.example", {
      networkPrefix: 753, fetchImpl: async () => Response.json({ ...qr, ...change }),
    });
    await assert.rejects(() => bad.getExplorerAccountQr(account), /explorer account QR response/);
  }
});

test("browser QR rejects duplicate keys, fractional spellings and incorrect media types", async () => {
  const body = JSON.stringify(qr);
  for (const [text, type] of [
    [body.replace("{", '{"literal":"other",'), "application/json"],
    [body.replace('"modules":192', '"modules":192.0'), "application/json"],
    [body, "text/html"],
  ]) {
    const client = new ToriiBrowserClient("https://torii.example", {
      fetchImpl: async () => new Response(text, { headers: { "content-type": type } }),
    });
    await assert.rejects(() => client.getExplorerAccountQr(account), /explorer account QR response/);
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
