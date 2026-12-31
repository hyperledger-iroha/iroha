// SPDX-License-Identifier: Apache-2.0

import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import test from "node:test";
import { ed25519 } from "@noble/curves/ed25519.js";

import { AccountAddress, LocalSigningContext, NetworkId, ToriiClient } from "../src/index.js";
import { makeNativeTest } from "./helpers/native.js";

const nativeTest = makeNativeTest(test, { require: ["accountAddressParseEncoded", "accountAddressRender"] });
const vectors = JSON.parse(readFileSync(
  new URL("../../../fixtures/governance/economic_reads_v1.json", import.meta.url), "utf8",
));

nativeTest("an explicit I105 binds both private economic frames even for a delegated key", async () => {
  const accountId = vectors.account_id;
  const account = AccountAddress.fromI105(accountId, vectors.chain_discriminant);
  const origin = "https://torii.invalid";
  const localSigningContext = new LocalSigningContext(NetworkId.parse(vectors.network_id), vectors.chain_discriminant);
  // Rust generated the target account from seed 7 and the other account from seed 8.
  // Torii establishes signing authority. A successful reply still has to name accountId.
  for (const [name, method] of [
    ["own_participation", "getOwnEconomicParticipationWireV1"],
    ["facility", "getEconomicFacilityWireV1"],
  ]) {
    const own = vectors.reads.find((row) => row.name === name);
    const frame = Buffer.from(own.frame_hex, "hex");
    const wrong = vectors.foreign.find((row) => row.name === name && row.identity === "account");
    const other = Buffer.from(wrong.frame_hex, "hex");
    for (const seed of [7, 8]) {
      const canonicalAuth = { accountId, privateKey: Buffer.alloc(32, seed) };
      const key = Buffer.from(ed25519.getPublicKey(canonicalAuth.privateKey)).toString("base64");
      let body = frame;
      const torii = new ToriiClient(origin, {
        localSigningContext,
        fetchImpl: async (url, init) => {
          assert.equal(url, origin + own.path);
          const headers = new Headers(init.headers);
          assert.equal(headers.get("x-iroha-account"), account.canonicalHex());
          assert.equal(headers.get("x-iroha-public-key"), key);
          return new Response(body, { headers: { "Content-Type": "application/x-norito" } });
        },
      });
      const read = () => torii[method](vectors.id, { canonicalAuth });
      assert.deepEqual(await read(), frame);
      body = other;
      await assert.rejects(read(), /another account/u);
    }
  }
});
