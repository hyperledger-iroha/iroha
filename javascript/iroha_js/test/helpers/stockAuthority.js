/** Rust Connect's public ML-DSA-65 test vector, admitted through the Torii browser boundary. */
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { generateKeyPair } from "../../src/crypto.browser.js";
import { NetworkId } from "../../src/networkId.js";
import { inspectToriiAccountIdentityViaNativeTransport } from "../../src/nativeAccountInspection.js";

const vector = JSON.parse(readFileSync(new URL("../../../../fixtures/connect/session_vectors.json", import.meta.url)));
export async function stockAuthority() {
  const fixture = vector.approval;
  const authority = fixture.account_id;
  const networkId = NetworkId.parse(vector.network_id);
  const baseUrl = "https://torii.example";
  const { publicKey, privateKey } = generateKeyPair({
    algorithm: "ml-dsa", seed: Buffer.from(fixture.account_private_key_seed_hex, "hex"),
  });
  assert.equal(publicKey.toString("hex"), fixture.account_public_key_hex);
  const nativeIdentity = await inspectToriiAccountIdentityViaNativeTransport({
    accountId: authority, networkId, baseUrl,
  }, async ({ body }) => ({
    ...JSON.parse(body), account_id_hex: fixture.account_canonical_hex,
    kind: "single_key", curve_id: 2, algorithm: "ml-dsa", controller: { status: "absent" },
  }));
  return { authority, networkId, networkPrefix: 753, nativeIdentity, baseUrl, publicKey, privateKey };
}
