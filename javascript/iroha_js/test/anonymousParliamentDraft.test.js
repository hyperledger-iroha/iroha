import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import test from "node:test";
import { ToriiClient } from "../src/toriiClient.js";

const drafts = JSON.parse(readFileSync(new URL(
  "../../../fixtures/governance/anonymous_ballot_http_v1/drafts.json", import.meta.url,
), "utf8"));

for (const [kind, fixture] of Object.entries(drafts)) {
  test("authenticated anonymous Parliament draft binds the local " + kind + " frame", async () => {
    const client = new ToriiClient("https://node.invalid");
    const canonicalAuth = {
      accountId: "alice-1@wonderland",
      privateKey: Buffer.alloc(32, 7),
    };
    const request = fixture.request;
    let hex = fixture.payload_hex;
    if (kind === "credentials") {
      const proof = Buffer.alloc(fixture.proof_bytes, fixture.proof_byte);
      request.registration.proof = proof.toString("base64");
      hex = fixture.payload_prefix_hex + proof.toString("hex");
    }
    const frame = Buffer.from(hex, "hex");
    const expected = { wire_id: fixture.wire_id, payload_hex: hex };
    let response = expected;
    let count = 0;
    client._request = async (method, path, options) => {
      count += 1;
      assert.equal(method, "POST");
      assert.equal(path, fixture.path);
      assert.deepEqual(JSON.parse(options.body), request);
      assert.equal(options.canonicalAuth.accountId, canonicalAuth.accountId);
      return new Response(JSON.stringify(response), { headers: { "Content-Type": "application/json" } });
    };
    const draft = (body = request, local = frame) =>
      client.draftAnonymousParliamentInstructionV1(kind, body, local, { canonicalAuth });
    assert.deepEqual(await draft(), expected);
    for (const override of [{ wire_id: "wrong" }, { payload_hex: "ff" }, { extra: true }]) {
      response = { ...expected, ...override };
      await assert.rejects(draft(), /differs from the local instruction/u);
    }
    for (const fields of fixture.refused_fields) {
      await assert.rejects(draft({ ...request, ...fields }));
    }
    await assert.rejects(client.draftAnonymousParliamentInstructionV1(kind, request, frame, {}));
    await assert.rejects(draft({ ...request, ballot: {} }));
    await assert.rejects(draft({ ...request, private_key: "forbidden" }));
    await assert.rejects(draft(request, frame.subarray(1)));
    assert.equal(count, 4);
  });
}
