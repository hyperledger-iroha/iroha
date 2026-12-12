import assert from "node:assert/strict";
import { existsSync } from "node:fs";
import { mkdtemp, rm } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { test } from "node:test";
import { ToriiClient } from "../src/toriiClient.js";
import { TORII_TEST_HOOKS } from "../src/toriiTestHooks.js";

test("strict DA gateway requests refuse before disclosing the storage ticket", async (t) => {
  const fetchImpl = t.mock.fn();
  const gateway = t.mock.fn();
  const client = new ToriiClient("https://localhost:8080", {
    fetchImpl,
    [TORII_TEST_HOOKS]: { sorafsGatewayFetch: gateway },
  });
  for (const fetchOptions of [
    { transportPolicy: "soranet-strict" },
    { policyOverride: { transportPolicy: "soranet-strict" } },
    { writeMode: "upload-pq-only" },
  ]) {
    const request = { storageTicketHex: "ab".repeat(32), fetchOptions };
    await assert.rejects(client.fetchDaPayloadViaGateway(request), /requires an established SoraNet route/);
    await assert.rejects(client.proveDaAvailabilityToDir(request), /requires an established SoraNet route/);
  }
  assert.equal(fetchImpl.mock.callCount(), 0);
  assert.equal(gateway.mock.callCount(), 0);
});

test("DA clients reject misplaced transport policy before manifest or proof I/O", async (t) => {
  const root = await mkdtemp(join(tmpdir(), "iroha-sorafs-transport-"));
  t.after(() => rm(root, { recursive: true, force: true }));
  const outputDir = join(root, "proof");
  const fetchImpl = t.mock.fn();
  const gateway = t.mock.fn();
  const client = new ToriiClient("https://localhost:8080", {
    fetchImpl,
    [TORII_TEST_HOOKS]: { sorafsGatewayFetch: gateway },
  });
  const strict = { transportPolicy: "soranet-strict" };
  for (const misplaced of [
    strict,
    { gatewayOptions: strict },
    { fetchOptions: { transportPolicy: "direct-only" }, gatewayOptions: strict },
    { fetch_options: { transport_policy: "soranet-strict" } },
    { fetchOptions: { localProxy: strict } },
    { fetchOptions: { localProxy: { policyOverride: strict } } },
    { writeMode: "upload-pq-only" },
    { policyOverride: strict },
  ]) {
    const request = {
      storageTicketHex: "ab".repeat(32),
      gatewayProviders: [{
        name: "alpha",
        providerIdHex: "bb".repeat(32),
        gatewayPublicKeyHex: "dd".repeat(32),
        baseUrl: "https://gateway.test/",
        streamTokenB64: "dG9rZW4=",
      }],
      ...misplaced,
    };
    await assert.rejects(client.fetchDaPayloadViaGateway(request), /unsupported fields/);
    await assert.rejects(
      client.proveDaAvailabilityToDir({ ...request, outputDir }),
      /unsupported fields/,
    );
  }
  assert.equal(existsSync(outputDir), false);
  assert.equal(fetchImpl.mock.callCount(), 0);
  assert.equal(gateway.mock.callCount(), 0);
});
