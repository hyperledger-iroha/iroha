// Copyright 2026 Hyperledger Iroha Contributors
// SPDX-License-Identifier: Apache-2.0

/** Browser integration check. Supply a fresh Playwright Page after building SDK dist. */
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { build } from "esbuild";
import { browserTransactionPayloadHashHex } from "../../src/transactionCodec.js";
import { claimFixture, fixture, identity, publicKey } from "./stockWallet.js";

export async function checkStockWalletRenderer(page) {
  const { outputFiles } = await build({
    stdin: { contents: [
      'export { approvePendingStockRequest, approvePendingStockClaim } from "./recipes/stock_settlement_wallet.mjs";',
      'export { ToriiBrowserClient, NetworkId } from "@iroha/iroha-js/browser";',
    ].join("\n"), resolveDir: process.cwd() },
    bundle: true, write: false, platform: "browser", format: "iife", globalName: "sdk",
  });
  const accountHex = JSON.parse(readFileSync(
    new URL("../../../../fixtures/connect/session_vectors.json", import.meta.url),
  )).approval.account_canonical_hex;
  const origin = "https://wallet.test";
  // An isolated offline document and local JS bundle. No external endpoints.
  await page.route("**/*", route => {
    const url = route.request().url();
    if (url === origin + "/") return route.fulfill({
      contentType: "text/html",
      body: '<!doctype html><html lang="en"><meta charset="utf-8"><body><script src="/sdk.js"></script></body></html>',
      headers: { "Content-Security-Policy": "default-src 'none'; script-src 'self'" },
    });
    if (url === origin + "/sdk.js") return route.fulfill({
      contentType: "text/javascript", body: outputFiles[0].text,
    });
    return route.abort();
  });
  await page.goto(origin);
  let pending;
  let signatures = 0;
  await page.exposeFunction("approvePendingStockHash", async (id, digest) => {
    assert.equal(id, "pending-stock");
    assert.equal(digest, pending.digest);
    signatures++;
    return Array.from(await pending.wallet.signTransactionHash({
      review: { signatureAlgorithm: "ml-dsa", payloadHashHex: digest }, payloadHash: Buffer.from(digest, "hex"),
    }));
  });
  async function open(ttlMs = 120_000, claim = false) {
    const f = claim ? await claimFixture() : fixture();
    const payload = claim ? f.payload({}, { ttlMs }) : f.payload({ ttlMs });
    pending = { digest: browserTransactionPayloadHashHex(payload, identity.networkPrefix), wallet: f.wallet };
    await page.evaluate(({ request, accountHex, record, receipt, ownerHex }) => {
      const { networkId, baseUrl } = request;
      const client = new sdk.ToriiBrowserClient(baseUrl, {
        networkId: sdk.NetworkId.parse(networkId),
        fetchImpl: async (_url, init) => new Response(JSON.stringify({
          ...JSON.parse(init.body),
          account_id_hex: JSON.parse(init.body).account_id === request.authority ? accountHex : ownerHex,
          kind: "single_key", curve_id: 2, algorithm: "ml-dsa", controller: { status: "absent" },
        }), { headers: { "content-type": "application/json" } }),
      });
      window.isCurrent = true;
      window.result = null;
      const bridge = {
        pendingStockRequest: async () => ({
          ...request,
          signingPublicKey: Uint8Array.from(request.signingPublicKey),
          payloadBytes: Uint8Array.from(request.payloadBytes),
        }),
        isCurrentStockRequest: () => window.isCurrent,
        finalizedStockSession: () => Uint8Array.from(record),
        verifyStockSettlement: () => receipt,
        verifyStockClaim: () => receipt,
        approvePendingStockHash: async (id, hash) => Uint8Array.from(await window.approvePendingStockHash(id, hash)),
      };
      const approve = request.operation === "ClaimGamePayoutV1"
        ? sdk.approvePendingStockClaim : sdk.approvePendingStockRequest;
      approve(bridge, client, "pending-stock").then(
        approved => { window.result = approved.review.payloadHashHex; },
        error => { window.result = error.message; },
      );
    }, {
      accountHex, receipt: f.receipt, record: [...f.record], ownerHex: f.ownerHex,
      request: {
        operation: claim ? "ClaimGamePayoutV1" : "SettleStockSessionV1",
        owner: f.pins.owner, amount: f.pins.amount, slot: f.pins.slot, revision: f.pins.revision,
        networkId: identity.networkId.toString(), baseUrl: identity.baseUrl, authority: identity.authority,
        networkPrefix: identity.networkPrefix, signingPublicKey: [...publicKey], payloadBytes: [...payload],
        sessionId: f.pins.sessionId, maxFee: f.pins.maxFee, xorAssetDefinition: f.pins.xorAssetDefinition,
      },
    });
    await page.waitForFunction(() => document.querySelector("div") !== null || window.result !== null);
    assert.equal(await page.evaluate(() => window.result), null);
  }
  async function done() {
    await page.waitForFunction(() => window.result !== null && document.querySelector("div") === null);
    return page.evaluate(() => window.result);
  }

  await page.setViewportSize({ width: 1280, height: 900 });
  await open();
  await page.keyboard.press("Tab");
  await page.keyboard.press("Enter");
  assert.equal(await done(), pending.digest);
  await open(120_000, true);
  await page.keyboard.press("Tab");
  await page.keyboard.press("Enter");
  assert.equal(await done(), pending.digest);
  await open();
  await page.keyboard.press("Enter");
  assert.match(await done(), /not approved/);
  await open();
  await page.keyboard.press("Escape");
  assert.match(await done(), /not approved/);
  await open();
  await page.evaluate(() => { window.isCurrent = false; });
  assert.match(await done(), /not approved/);
  await page.setViewportSize({ width: 375, height: 708 });
  await open(3000);
  assert.match(await done(), /not approved/);
  assert.equal(signatures, 2);
}
