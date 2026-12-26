import assert from "node:assert/strict";
import test from "node:test";
import { blake3 } from "@noble/hashes/blake3.js";
import { postDaIngestPhase } from "../src/dataAvailability.js";

const partSize = 1024 * 1024;

test("multipart DA resumes at the first missing part and finishes with signed metadata", async () => {
  const wire = Buffer.alloc(partSize + 3, 0x51);
  const request = { network_id: "network", lane_id: 0, epoch: 5, payload: wire.toString("base64"), signatures: ["witness"] };
  const calls = [];
  const result = await postDaIngestPhase(request, wire, async (path, body, status) => {
    assert.equal(path, "/v1/da/ingest/parts");
    assert.deepEqual(body.upload.wire_hash, [Array.from(blake3(wire))]);
    assert.equal(body.upload.wire_bytes, wire.length);
    assert.equal(body.upload.stream_transaction, null);
    const { kind, value } = body.action;
    calls.push(kind);
    if (kind === "Finish") {
      assert.equal(status, 202);
      assert.deepEqual(value, { ...request, payload: "" });
      return "submitted";
    }
    assert.equal(status, 200);
    if (kind === "Put") assert.deepEqual(value, { index: 1, bytes_b64: wire.subarray(partSize).toString("base64") });
    else assert.equal(value, null);
    return { next_part: kind === "Begin" ? 1 : 2 };
  });
  assert.equal(result, "submitted");
  assert.deepEqual(calls, ["Begin", "Put", "Finish"]);
});

test("Taikai multipart admission binds every part to the signed opening transaction", async () => {
  const wire = Buffer.alloc(partSize + 1);
  const raw = "324dcf027dd4a30a932c441f365a25e86b173defa4b8e58948253471b81b72cf";
  const entry = {
    key: "taikai.stream_transaction",
    value: Buffer.from(raw, "utf8").toString("base64"),
    visibility: { visibility: "Public", value: null },
    encryption: { cipher: "None", params: null },
  };
  const request = {
    network_id: "network", lane_id: 0, epoch: 0xfaa3_d47d_02cf_4d32n,
    blob_class: { class: "TaikaiSegment", value: null }, metadata: { items: [entry] },
  };
  const calls = [];
  const result = await postDaIngestPhase(request, wire, async (_path, { upload, action }) => {
    assert.equal(upload.stream_transaction, "hash:324DCF027DD4A30A932C441F365A25E86B173DEFA4B8E58948253471B81B72CF#A3C5");
    assert.equal(upload.epoch, request.epoch);
    calls.push(action.kind);
    if (action.kind === "Finish") {
      assert.deepEqual(action.value.metadata, { items: [entry] });
      return "published";
    }
    return { next_part: action.kind === "Begin" ? 1 : 2 };
  });
  assert.equal(result, "published");
  assert.deepEqual(calls, ["Begin", "Put", "Finish"]);
  const noUpload = () => assert.fail("invalid stream must be rejected before Begin");
  await assert.rejects(postDaIngestPhase({ ...request, epoch: 0 }, wire, noUpload), /upload epoch/u);
  for (const items of [
    [], [entry, entry],
    [{ ...entry, visibility: { visibility: "GovernanceOnly", value: null } }],
    [{ ...entry, encryption: { cipher: "ChaCha20Poly1305", params: null } }],
    [{ ...entry, value: Buffer.from(raw.toUpperCase()).toString("base64") }],
    [{ ...entry, value: Buffer.from(raw.slice(0, -1) + "e").toString("base64") }],
  ]) {
    await assert.rejects(postDaIngestPhase({ ...request, metadata: { items } }, wire, noUpload), /Taikai stream transaction/u);
  }
});

test("multipart DA rejects impossible progress and leaves the signed payload intact", async () => {
  const wire = Buffer.alloc(partSize + 1);
  const request = { payload: wire.toString("base64") };
  for (const ack of [3, -1, 0.5]) {
    await assert.rejects(postDaIngestPhase(request, wire, async () => ({ next_part: ack })), /invalid DA upload progress/u);
  }
  await assert.rejects(postDaIngestPhase(request, wire, async () => ({ next_part: 0 })), /inconsistent DA part acknowledgment/u);
  assert.equal(request.payload, wire.toString("base64"));
  const direct = { payload: "YQ==" };
  await postDaIngestPhase(direct, Buffer.from("a"), async (path, body, status) => {
    assert.equal(path, "/v1/da/ingest");
    assert.equal(body, direct);
    assert.equal(status, 202);
  });
});
