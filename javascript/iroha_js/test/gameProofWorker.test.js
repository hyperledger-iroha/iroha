import test from "node:test";
import assert from "node:assert/strict";
import fs from "node:fs";
import { createHash } from "node:crypto";
import {
  createFinalizedGameWorkerClientV1, decodeGameVerificationRequestV1,
  encodeGameVerificationRequestV1, parseGameExecutionReportV1,
  GAME_WORKER_PROTOCOL_V1,
  GameProofWorkerHttpError,
} from "../src/gameProofWorker.js";
import { encodeGameValueV1, decodeGameValueV1 } from "../src/game.js";
import { crc64Xz } from "../src/crc64Xz.js";
import { withNoritoWireLayout } from "../src/noritoValueCodecs.js";

const fixture = new URL("fixtures/game-finalized-segmented-v1/zero-motion/", import.meta.url);
const requestBytes = fs.readFileSync(new URL("request.nrt", fixture));
const reportText = fs.readFileSync(new URL("report.json", fixture), "utf8");
const nativeReport = JSON.parse(reportText);
const request = decodeGameVerificationRequestV1(requestBytes);
const id = "b".repeat(64), origin = "https://worker.example";

test("native worker requests retain their declared layout inside a dense codec scope", () => {
  withNoritoWireLayout("dense", () => {
    assert.deepEqual(encodeGameVerificationRequestV1(request), requestBytes);
    assert.deepEqual(decodeGameVerificationRequestV1(requestBytes), request);
  });
});

test("worker transports require HTTPS for remote origins and support local native workers", () => {
  for (const origin of ["https://worker.example", "http://localhost:3000", "http://127.0.0.1:3000", "http://[::1]:3000"]) {
    assert.equal(createFinalizedGameWorkerClientV1({ origin }).origin, origin);
  }
  assert.throws(() => createFinalizedGameWorkerClientV1({ origin: "http://worker.example" }), /HTTPS/);
});
function state(phase, extra = {}) {
  return { protocol: GAME_WORKER_PROTOCOL_V1, id, status: phase,
    replay_path: `/v1/jobs/${id}/replay`, status_path: `/v1/jobs/${id}`, ...extra };
}
function json(value, code = 200) {
  const text = JSON.stringify(value);
  return new Response(text, { status: code, headers: { "content-type": "application/json", "content-length": String(Buffer.byteLength(text)) } });
}
function complete(changes = {}) {
  return state("complete", { proof_path: `/v1/jobs/${id}/proof`, report: { ...nativeReport, ...changes } });
}
function responder(responses, options = {}) {
  const calls = [];
  const client = createFinalizedGameWorkerClientV1({ origin, ...options, fetchImpl: async (url, init) => {
    calls.push({ url, ...init });
    assert.ok(responses.length, "unexpected extra request");
    const next = responses.shift();
    return typeof next === "function" ? next(url, init) : next;
  } });
  return { client, calls };
}

test("native producer request archive matches SDK bytes exactly; retained fixture provenance is checked", () => {
  const provenance = JSON.parse(fs.readFileSync(new URL("provenance.json", fixture), "utf8"));
  for (const file of provenance.files) {
    const bytes = fs.readFileSync(new URL(file.file, fixture));
    assert.equal(bytes.length, file.bytes);
    assert.equal(createHash("sha256").update(bytes).digest("hex"), file.sha256);
  }
  assert.equal(requestBytes.length, 218);
  assert.deepEqual(encodeGameVerificationRequestV1(request), requestBytes);
  assert.equal(request.version, 1);
  assert.deepEqual(request.computation, { kind: "street", value: null });
  assert.deepEqual(request.mode, { kind: "selection", value: null });
  assert.equal(request.first_height, "2");
  assert.equal(request.target_height, "2");
  assert.equal(request.revision, "8");
  assert.equal(request.trusted_context_id, "hash:A7ADC1B272550E362F48BF85CF416D64EA527937CFF3E2CCAAB9FD3AD3FF317F#A135");
  assert.equal(request.network_id, nativeReport.network_id);
  assert.equal(request.target_block_hash, nativeReport.carrier_hash);
  assert.equal(request.session_id, nativeReport.session_id);
});

test("request codec rejects alternate framing, schema, CRC, enum, versions, pins and trailing bytes", () => {
  const mutations = [b => { b[6] ^= 1; }, b => { b[31] ^= 1; }, b => { b[39] = 0; },
    b => { b[41] = 2; b.writeBigUInt64LE(crc64Xz(b.subarray(40)), 31); },
    b => { b[44] = 2; b.writeBigUInt64LE(crc64Xz(b.subarray(40)), 31); }];
  for (const mutate of mutations) { const bytes = Buffer.from(requestBytes); mutate(bytes); assert.throws(() => decodeGameVerificationRequestV1(bytes)); }
  for (const value of [Buffer.concat([requestBytes, Buffer.of(0)]), requestBytes.subarray(40), new Uint8Array(4097), "{}", new Uint8Array()]) assert.throws(() => decodeGameVerificationRequestV1(value));
  for (const changes of [{ version: 2 }, { first_height: 0 }, { target_height: 0 }, { computation: { kind: "race", value: null } }, { mode: { kind: "selection", value: {} } }, { extra: true }, { revision: "01" }]) assert.throws(() => encodeGameVerificationRequestV1({ ...request, ...changes }));
  const high = { ...request, revision: 18_446_744_073_709_551_615n, mode: { kind: "archived_settled", value: null } };
  assert.equal(decodeGameVerificationRequestV1(encodeGameVerificationRequestV1(high)).revision, high.revision.toString());
  assert.throws(() => encodeGameVerificationRequestV1({ ...request, revision: 1n << 64n }));
});

test("native JSON report is closed, lossless and preserves false qualification flags", () => {
  const report = parseGameExecutionReportV1(reportText);
  assert.equal(report.proof_bytes, String(nativeReport.proof_bytes));
  assert.equal(report.components, 1);
  assert.equal(report.proofs, 1);
  assert.equal(report.record_finality_verified, true);
  for (const key of ["latest_freshness_verified", "removal_transitions_replayed", "profile_registered", "settlement_verified", "composed_security_qualified"]) assert.equal(report[key], false);
  assert.ok(Object.isFrozen(report.outcome.result));
  // Binary report round-trip is an SDK check; the fixture supplies native JSON, not native binary report bytes.
  assert.deepEqual(decodeGameValueV1("GameExecutionReportV1", encodeGameValueV1("GameExecutionReportV1", report)), report);
  const compact = JSON.stringify(nativeReport);
  assert.equal(parseGameExecutionReportV1(compact.replace('"revision":8', '"revision":18446744073709551615')).revision, "18446744073709551615");
  for (const text of [compact.replace('"revision":8', '"revision":"4"'), compact.replace('"revision":8', '"revision":8,"revision":5'), compact.replace('"components":1', '"components":"1"'), compact.replace('"proofs":1', '"proofs":"1"'), compact.replace('"computation_verified":true', '"computation_verified":1'), compact.replace("{", '{"unknown":true,'), " ".repeat(1024 * 1024 + 1)]) assert.throws(() => parseGameExecutionReportV1(text));
});

test("StockRace remains a distinct canonical enum and cannot accept a Street report", async () => {
  // Dispatch/transport checks only. Mandatory native vectors separately establish wire parity.
  for (const [kind, tag] of [["street", 0], ["stock_race", 1]]) {
    const value = { kind, value: null };
    assert.deepEqual(encodeGameValueV1("GameComputationV1", value), Buffer.of(tag, 0, 0, 0));
    assert.deepEqual(decodeGameValueV1("GameComputationV1", Buffer.of(tag, 0, 0, 0)), value);
  }
  assert.throws(() => decodeGameValueV1("GameComputationV1", Buffer.of(2, 0, 0, 0)));
  const stock = { ...request, computation: { kind: "stock_race", value: null } }, raw = encodeGameVerificationRequestV1(stock);
  assert.notDeepEqual(raw, requestBytes); assert.deepEqual(decodeGameVerificationRequestV1(raw), stock);
  const { client, calls } = responder([json(state("awaiting_upload"), 202), json(complete())]);
  const job = await client.reserve(raw);
  await assert.rejects(job.downloadProof(() => {}), /computation/); assert.equal(calls.length, 2);
  const opaque = Uint8Array.of(9, 4, 7);
  const positive = responder([json(state("awaiting_upload"), 202), json(complete({ computation: stock.computation, proof_bytes: opaque.length })),
    new Response(opaque, { headers: { "content-type": "application/octet-stream", "content-length": String(opaque.length) } })]);
  const stockJob = await positive.client.reserve(raw), chunks = [];
  const downloaded = await stockJob.downloadProof(chunk => chunks.push(chunk));
  assert.equal(downloaded.report.computation.kind, "stock_race");
  assert.equal(downloaded.report.proofs, 1);
  assert.equal(downloaded.report.settlement_verified, false); assert.equal(downloaded.assurance, "endpoint-reported");
  assert.deepEqual(Buffer.concat(chunks), Buffer.from(opaque));
  assert.deepEqual(Buffer.from(await positive.calls[0].body.arrayBuffer()), raw);
});

test("binary request and Blob replay transport use credential-free exact resources", async () => {
  const { client, calls } = responder([json(state("awaiting_upload"), 202), json(state("running"), 202), json(complete()), json(state("cancelling"), 202)]);
  const bytes = Buffer.from(requestBytes);
  const jobPromise = client.reserve(bytes); bytes.fill(0);
  const job = await jobPromise;
  const replay = new Blob([new Uint8Array(nativeReport.replay_bytes)]);
  assert.equal((await job.uploadReplay(replay)).status, "running");
  assert.equal((await job.status()).assurance, "endpoint-reported");
  assert.equal((await job.cancel()).status, "cancelling");
  assert.deepEqual(calls.map(c => [c.method, c.url]), [["POST", `${origin}/v1/jobs`], ["PUT", `${origin}/v1/jobs/${id}/replay`], ["GET", `${origin}/v1/jobs/${id}`], ["DELETE", `${origin}/v1/jobs/${id}`]]);
  assert.deepEqual(Buffer.from(await calls[0].body.arrayBuffer()), requestBytes);
  assert.equal(calls[1].body.size, nativeReport.replay_bytes);
  for (const call of calls) {
    assert.equal(call.credentials, "omit"); assert.equal(call.redirect, "error");
    assert.equal(call.cache, "no-store"); assert.equal(call.referrerPolicy, "no-referrer");
    assert.equal(call.headers["Content-Length"], undefined);
    assert.equal(call.headers.Range, undefined);
  }
  await assert.rejects(job.uploadReplay(replay), /already attempted/);
});

test("proof download validates endpoint report and streams bounded chunks without offset/resume routes", async () => {
  const proof = Uint8Array.from({ length: 150000 }, (_, i) => i % 251);
  const { client, calls } = responder([json(state("awaiting_upload"), 202), json(complete({ proof_bytes: proof.length })), new Response(proof, { headers: { "content-type": "application/octet-stream", "content-length": String(proof.length) } })]);
  const job = await client.reserve(requestBytes), chunks = [];
  const download = job.downloadProof;
  const result = await download(async chunk => { assert.ok(chunk.length <= 65536); chunks.push(chunk); });
  assert.equal(result.assurance, "endpoint-reported"); assert.equal(result.bytesWritten, proof.length);
  assert.equal(result.report.settlement_verified, false);
  assert.equal(result.report.proofs, nativeReport.proofs);
  assert.deepEqual(Buffer.concat(chunks), Buffer.from(proof));
  assert.equal(calls[2].url, `${origin}/v1/jobs/${id}/proof`);
});

for (const [name, changed] of [
  ["absolute replay path", { replay_path: `https://elsewhere.example/${id}` }],
  ["relative query", { status_path: `/v1/jobs/${id}?token=1` }],
  ["different id", { id: "c".repeat(64) }],
  ["unknown status", { status: "verifying" }],
  ["unknown field", { credentials: "include" }],
  ["old protocol", { protocol: "race-prover-v1" }],
  ["proof resume path", { proof_path: `/v1/jobs/${id}/proof?offset=1` }],
]) test(`worker status rejects ${name}`, async () => {
  const { client, calls } = responder([json(state("awaiting_upload"), 202), json({ ...complete(), ...changed })]);
  const job = await client.reserve(requestBytes);
  await assert.rejects(job.downloadProof(() => {})); assert.equal(calls.length, 2);
});

for (const [name, changes] of [
  ["computation", { computation: { kind: "stock_race", value: null } }],
  ["network", { network_id: request.session_id }], ["session", { session_id: request.network_id }],
  ["revision", { revision: 5 }], ["carrier height", { carrier_height: 7 }],
  ["carrier hash", { carrier_hash: request.session_id }], ["terminal", { outcome: { ...nativeReport.outcome, terminal_tick: 1 } }],
  ["missing proof count", { proofs: undefined }], ["zero proof count", { proofs: 0 }],
  ["too many proofs", { proofs: 2 }], ["quoted proof count", { proofs: "1" }],
  ["proof cap", { proof_bytes: 536870913 }], ["replay cap", { replay_bytes: 4294967297 }],
]) test(`worker report rejects mismatched ${name}`, async () => {
  const { client, calls } = responder([json(state("awaiting_upload"), 202), json(complete(changes))]);
  const job = await client.reserve(requestBytes);
  await assert.rejects(job.downloadProof(() => {})); assert.equal(calls.length, 2);
});

test("uploaded replay size is bound to the later report", async () => {
  const { client } = responder([json(state("awaiting_upload"), 202), json(state("running"), 202), json(complete())]);
  const job = await client.reserve(requestBytes);
  await job.uploadReplay(new Blob([new Uint8Array(20)]));
  await assert.rejects(job.status(), /replay/);
});

for (const [name, response] of [
  ["short body", () => new Response(new Uint8Array(2), { headers: { "content-type": "application/octet-stream", "content-length": "3" } })],
  ["long body", () => new Response(new Uint8Array(4), { headers: { "content-type": "application/octet-stream", "content-length": "3" } })],
  ["missing length", () => new Response(new Uint8Array(3), { headers: { "content-type": "application/octet-stream" } })],
  ["quoted length", () => new Response(new Uint8Array(3), { headers: { "content-type": "application/octet-stream", "content-length": "03" } })],
  ["partial range", () => new Response(new Uint8Array(3), { headers: { "content-type": "application/octet-stream", "content-length": "3", "content-range": "bytes 0-2/3" } })],
  ["compression", () => new Response(new Uint8Array(3), { headers: { "content-type": "application/octet-stream", "content-length": "3", "content-encoding": "gzip" } })],
]) test(`proof download rejects ${name}`, async () => {
  const { client } = responder([json(state("awaiting_upload"), 202), json(complete({ proof_bytes: 3 })), response()]);
  const job = await client.reserve(requestBytes);
  await assert.rejects(job.downloadProof(() => {}));
});

test("closed origins, malformed Blob inputs and pre-aborted requests fail before network use", async () => {
  for (const value of ["https://user:pass@example.com", "https://worker.example/path", "https://worker.example/?x=1", "https://worker.example/#x", "file:///tmp", "https://WORKER.example"]) assert.throws(() => createFinalizedGameWorkerClientV1({ origin: value }));
  const { client, calls } = responder([json(state("awaiting_upload"), 202)]);
  const controller = new AbortController(); controller.abort(new Error("user aborted"));
  await assert.rejects(client.reserve(requestBytes, { signal: controller.signal }), /user aborted/);
  assert.equal(calls.length, 0);
  const job = await client.reserve(requestBytes);
  await assert.rejects(job.uploadReplay({ size: 3, arrayBuffer() {} }));
  await assert.rejects(job.uploadReplay(new Blob([])));
  assert.equal(calls.length, 1);
});

test("HTTP errors and redirects cancel response bodies and expose no native diagnostics", async () => {
  let cancelled = 0;
  const failed = new Response(new ReadableStream({ cancel() { cancelled++; } }), { status: 503 });
  const { client } = responder([failed]);
  await assert.rejects(client.reserve(requestBytes), error => error instanceof GameProofWorkerHttpError && error.status === 503 && !error.message.includes("private"));
  assert.equal(cancelled, 1);
  const redirected = json(state("awaiting_upload"), 202);
  Object.defineProperty(redirected, "redirected", { value: true });
  await assert.rejects(responder([redirected]).client.reserve(requestBytes), /changed response/);
});

test("status stream byte cap and duplicate JSON keys fail closed", async () => {
  const oversized = new Response(new Uint8Array(1024 * 1024 + 4097), { status: 202, headers: { "content-type": "application/json" } });
  await assert.rejects(responder([oversized]).client.reserve(requestBytes), /byte limit/);
  const duplicate = new Response(JSON.stringify(state("awaiting_upload")).replace("{", '{"id":"bad",'), { status: 202, headers: { "content-type": "application/json" } });
  await assert.rejects(responder([duplicate]).client.reserve(requestBytes), /duplicate/);
});

test("stalled proof reads and failed sinks abort the same bounded download", async () => {
  for (const stalled of [true, false]) {
    let cancelled = 0;
    const body = new ReadableStream({ start(controller) { if (!stalled) controller.enqueue(Uint8Array.of(1, 2, 3)); }, cancel() { cancelled++; } });
    const response = new Response(body, { headers: { "content-type": "application/octet-stream", "content-length": "3" } });
    const { client } = responder([json(state("awaiting_upload"), 202), json(complete({ proof_bytes: 3 })), response], { transferTimeoutMs: 20 });
    const job = await client.reserve(requestBytes);
    await assert.rejects(job.downloadProof(() => { throw new Error("sink failed"); }), stalled ? /deadline/ : /sink failed/);
    assert.equal(cancelled, 1);
  }
});
