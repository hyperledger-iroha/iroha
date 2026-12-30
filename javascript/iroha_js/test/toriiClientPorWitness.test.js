import { test } from "node:test";
import assert from "node:assert/strict";
import { NetworkId } from "../src/networkId.js";
import { ToriiClient } from "../src/toriiClient.js";
import { makeTestOperatorSigningContext } from "./toriiClientTestHelpers.js";

test("signed scheduled PoR requests carry the exact witness rows and forbid redirects", async () => {
  const requests = [];
  const network = NetworkId.parse(
    "hash:32C903E5B3497E34C2B844EBFE8A39C19E6CF8F95D44C1FFB8BA9DCB42F91149#A2F0",
  );
  const client = new ToriiClient("https://example.test", {
    operatorSigningContext: makeTestOperatorSigningContext(network),
    fetchImpl: async (url, init) => {
      assert.equal(init.method, "POST");
      assert.equal(init.redirect, "error");
      assert.ok(new Headers(init.headers).has("x-iroha-operator-signature"));
      requests.push([new URL(url).pathname, JSON.parse(init.body)]);
      return Response.json({ status: "accepted" });
    },
  });
  const proof = Buffer.from("signed");
  const witnesses = Buffer.from("first\nsecond");
  const verdict = Buffer.from("audited");
  await assert.rejects(() => client.recordSorafsPorProof({ proof }), /witnesses/);
  await client.recordSorafsPorProof({ proof, witnesses });
  await client.recordSorafsPorVerdict({ verdict });
  assert.deepEqual(requests, [
    ["/v1/sorafs/capacity/por-proof", {
      proof_b64: proof.toString("base64"),
      witnesses_b64: witnesses.toString("base64"),
    }],
    ["/v1/sorafs/capacity/por-verdict", { verdict_b64: verdict.toString("base64") }],
  ]);
});
