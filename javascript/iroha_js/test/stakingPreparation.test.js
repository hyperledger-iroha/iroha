import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import test from "node:test";
import { setImmediate } from "node:timers/promises";
import { ToriiClient, LocalSigningContext, ToriiHttpError } from "../src/toriiClient.js";
import { NetworkId } from "../src/networkId.js";
import { crc64Xz } from "../src/crc64Xz.js";
import {
  decodeValidatorStakingPreparationFrameV1 as decode,
  encodeValidatorStakingPreparationFrameV1 as encode,
  validateValidatorStakingPreparationV1 as validate,
} from "../src/norito.js";

const rows = new Map(readFileSync(new URL("../../../fixtures/validator_staking/preparation_v1.tsv", import.meta.url), "utf8")
  .split("\n").filter((row) => row && !row.startsWith("#")).map((row) => {
    const [name, hex] = row.split("\t"); return [name, Buffer.from(hex, "hex")];
  }));
const names = ["registration", "bond", "unbond", "claim"];
function fixture(kind = "registration") {
  const requestBytes = rows.get(`prepare_${kind}_request`), responseBytes = rows.get(`prepare_${kind}_response`);
  assert.ok(requestBytes && responseBytes, `missing Rust preparation frames for ${kind}`);
  const request = decode("PreparationRequest", requestBytes), response = decode("Preparation", responseBytes);
  return { request, response, requestBytes, responseBytes, network: response.network_id, xor: response.xor_asset_definition_id };
}
function response(bytes, status = 200, headers = {}) {
  return new Response(bytes, { status, headers: { "Content-Type": "application/x-norito", ...headers } });
}
function client(f, fetchImpl, extra = {}) {
  return new ToriiClient("https://staking.invalid", { localSigningContext: new LocalSigningContext(f.network, 753),
    fetchImpl, maxRetries: 3, retryMethods: ["POST"], ...extra });
}

// Rust-authored `iroha_torii_shared::ErrorEnvelope` frames bind the envelope builder below.
const errorEnvelopeContract = JSON.parse(readFileSync(new URL(
  "../../../fixtures/privacy/bootle_lantern_issuance_client_v1.json", import.meta.url), "utf8")).errors;
const REFUSED = "staking_preparation_refused";
const REASON = "Iroha invariant violation: no funded reward entitlement is available to claim";
function leb128(value) {
  const out = [];
  do { out.push((value & 0x7f) | (value > 0x7f ? 0x80 : 0)); value >>>= 7; } while (value > 0);
  return Buffer.from(out);
}
const field = (bytes) => Buffer.concat([leb128(bytes.length), bytes]);
const text = (value) => field(Buffer.concat([leb128(Buffer.byteLength(value)), Buffer.from(value)]));
// `norito::encode_canonical(&ErrorEnvelope::new(code, message))`: compact-length code,
// message and absent-details fields framed under the envelope schema.
function errorEnvelopeFrame(code, message) {
  const payload = Buffer.concat([text(code), text(message), field(Buffer.of(0))]);
  const header = Buffer.alloc(40);
  header.write("NRT0", 0, "ascii");
  Buffer.from(errorEnvelopeContract.norito_envelope.schema_hash_hex, "hex").copy(header, 6);
  header.writeBigUInt64LE(BigInt(payload.length), 23);
  header.writeBigUInt64LE(crc64Xz(payload), 31);
  header[39] = Number.parseInt(errorEnvelopeContract.norito_envelope.flags_hex, 16);
  return Buffer.concat([header, payload]);
}
// `norito::json::to_json(&ErrorEnvelope::new(code, message))` for escape-free text.
const jsonErrorEnvelope = (code, message) => Buffer.from(`{"code":"${code}","message":"${message}"}`);

test("preparation reproduces every Rust request/response frame and pinned Global XOR binding", () => {
  for (const name of names) {
    const f = fixture(name);
    assert.deepEqual(encode("PreparationRequest", f.request), f.requestBytes);
    assert.deepEqual(encode("Preparation", f.response), f.responseBytes);
    assert.equal(validate(f.response, f.request, f.network, f.xor), f.response);
    assert.equal(f.response.observed_height, 200n);
    assert.equal(f.response.assumed_execution_height, 201n);
    assert.equal(f.response.balances.length, 2);
    for (const row of f.response.balances) {
      assert.equal(row.stake_reserved, "1000"); assert.equal(row.rewards_reserved, "22");
      assert.deepEqual(row.asset.scope, { kind: "global", value: null });
    }
  }
});

test("preparation deposits require whole XOR minor units", () => {
  for (const name of ["registration", "bond"]) {
    const { request } = fixture(name);
    const withAmount = (amount) => ({
      ...request,
      operation: { ...request.operation, value: { ...request.operation.value, amount } },
    });
    const wire = encode("PreparationRequest", withAmount("0.000000001"));
    assert.equal(decode("PreparationRequest", wire).operation.value.amount, "0.000000001");
    assert.throws(() => encode("PreparationRequest", withAmount("1.0000000001")), /nine decimal places/);
  }
});

test("preparation exact frames reject truncation, schema, layout, CRC, padding and oversize", () => {
  const f = fixture();
  for (let end = 0; end < f.responseBytes.length; end += 1) assert.throws(() => decode("Preparation", f.responseBytes.subarray(0, end)));
  for (const index of [4, 5, 6, 22, 23, 31, 39]) {
    const bytes = Buffer.from(f.responseBytes); bytes[index] ^= 1;
    assert.throws(() => decode("Preparation", bytes));
  }
  assert.throws(() => decode("Preparation", Buffer.concat([f.responseBytes, Buffer.of(0)])));
  assert.throws(() => decode("Preparation", Buffer.concat([f.responseBytes.subarray(0, 40), Buffer.of(0), f.responseBytes.subarray(40)])));
  assert.throws(() => decode("Preparation", f.requestBytes));
  assert.throws(() => decode("Preparation", Buffer.alloc(256 * 1024 + 1)), /bound/);
  assert.throws(() => encode("PreparationRequest", { ...f.request, valid_for_blocks: 0 }), /positive/);
});

test("preparation response cannot change intent, network, XOR, scope, expiry or exact balance set", () => {
  const f = fixture();
  const reject = (value, message) => assert.throws(() => validate(value, f.request, f.network, f.xor), message);
  reject({ ...f.response, request: { ...f.request, lane_id: 1 } }, /request/);
  const other = Buffer.from(f.network.toBytes()); other[0] ^= 1;
  reject({ ...f.response, network_id: NetworkId.fromBytes(other) }, /network/);
  reject({ ...f.response, xor_asset_definition_id: "62Fk4FPcMuLvW5QjDGNF2a4jAmjM" }, /xor_asset_definition_id/);
  reject({ ...f.response, observed_height: 0n }, /height/);
  reject({ ...f.response, assumed_execution_height: 202n }, /height/);
  reject({ ...f.response, balances: [...f.response.balances].reverse() }, /balances/);
  reject({ ...f.response, balances: [f.response.balances[0]] }, /balances/);
  const p = f.response.plan.value;
  reject({ ...f.response, plan: { kind: "monetary", value: { ...p, amount: "999" } } }, /intent/);
  reject({ ...f.response, plan: { kind: "monetary", value: { ...p, valid_until_height: 211n } } }, /expiry/);
  reject({ ...f.response, plan: { kind: "monetary", value: { ...p, precondition: { kind: "registration", value: { activation_height: 0n } } } } }, /invalid staking monetary plan/);
  const scoped = { ...p.source_asset, scope: { kind: "dataspace", value: 7n } };
  const badScope = { ...f.response, plan: { kind: "monetary", value: { ...p, source_asset: scoped, destination_asset: { ...p.destination_asset, scope: scoped.scope } } },
    balances: f.response.balances.map((row) => ({ ...row, asset: { ...row.asset, scope: scoped.scope } })) };
  reject(badScope, /invalid staking monetary plan/);
  assert.throws(() => validate(f.response, f.request, f.network, "invalid-xor"));
});

test("reward preparation binds the automatic entitlement and current recipient", () => {
  const f = fixture("claim"), plan = f.response.plan.value;
  const reject = (value) => assert.throws(() => validate({ ...f.response, plan: { kind: "claim", value } }, f.request, f.network, f.xor));
  reject({ ...plan, fee_claim: null });
  reject({ ...plan, fee_claim: { ...plan.fee_claim, amount: "0" } });
  reject({ ...plan, fee_claim: { ...plan.fee_claim, lifecycle_seal: Buffer.alloc(32) } });
  reject({ ...plan, fee_claim: { ...plan.fee_claim, destination_asset: plan.fee_claim.source_asset } });
  for (const retired of ["max_records", "upto_epoch", "accrued_sources"]) {
    const request = { ...f.request, operation: { ...f.request.operation, value: { ...f.request.operation.value, [retired]: null } } };
    assert.throws(() => encode("PreparationRequest", request), /exact native fields/);
  }
});

test("staking preparation sends one exact unsigned POST and retains request against callback mutation", async () => {
  const f = fixture(); let calls = 0;
  const c = client(f, async (url, init) => {
    calls += 1; assert.equal(url, "https://staking.invalid/v1/nexus/staking/prepare");
    assert.equal(init.method, "POST"); assert.equal(init.redirect, "error");
    assert.deepEqual(Buffer.from(init.body), f.requestBytes);
    assert.equal(new Headers(init.headers).get("Content-Type"), "application/x-norito");
    assert.equal(new Headers(init.headers).get("x-iroha-signature"), null);
    f.request.operation.value.amount = "999";
    return response(f.responseBytes);
  });
  const result = await c.preparePublicLanePlan(f.request, f.xor);
  assert.equal(result.plan.value.amount, "1000"); assert.equal(calls, 1);
});

test("staking preparation refuses contradictory or misrouted responses before using the plan", async () => {
  const f = fixture("unbond");
  for (const reply of [
    response(f.responseBytes, 200, { "x-iroha-reject-code": REFUSED }),
    response(f.responseBytes, 200, { "x-iroha-reject-code": "" }),
    { status: 200, url: "https://staking.invalid/other",
      body: response(f.responseBytes).body, headers: new Headers({ "Content-Type": "application/x-norito" }) },
  ]) {
    const c = client(f, async () => reply);
    await assert.rejects(c.preparePublicLanePlan(f.request, f.xor), /rejection code|endpoint/u);
    assert.ok((await reply.body.getReader().read()).done);
  }
});

test("staking transport rejects wrong media, missing binding, cancellation and unbounded error bodies", async () => {
  const f = fixture();
  for (const reply of [() => response(f.responseBytes, 200, { "Content-Type": "application/json" }),
    () => response(f.responseBytes, 200, { "Content-Length": String(256 * 1024 + 1) }),
    () => response(Buffer.alloc(256 * 1024 + 1), 503), () => response(Buffer.of(1), 503)]) {
    let calls = 0; const c = client(f, async () => { calls += 1; return reply(); });
    await assert.rejects(c.preparePublicLanePlan(f.request, f.xor)); assert.equal(calls, 1);
  }
  let calls = 0; const c = client(f, async () => { calls += 1; return response(f.responseBytes); });
  const signal = AbortSignal.abort(new Error("cancelled"));
  await assert.rejects(c.preparePublicLanePlan(f.request, f.xor, { signal }), /cancelled/); assert.equal(calls, 0);
  const noPin = new ToriiClient("https://staking.invalid", { fetchImpl: async () => { calls += 1; } });
  await assert.rejects(noPin.preparePublicLanePlan(f.request, f.xor)); assert.equal(calls, 0);
});

test("refusal envelope builder reproduces every Rust-authored ErrorEnvelope frame", () => {
  const frames = errorEnvelopeContract.responses.filter(({ media_type: type }) => type === "application/x-norito");
  assert.equal(frames.length, 7);
  for (const { code, body_hex: hex } of frames) assert.deepEqual(errorEnvelopeFrame(code, code), Buffer.from(hex, "hex"));
  const json = errorEnvelopeContract.responses.find(({ media_type: type }) => type === "application/json");
  assert.deepEqual(jsonErrorEnvelope(json.code, json.code), Buffer.from(json.body_utf8));
});

test("staking refusal surfaces Torii's typed code and exact reason from Norito and JSON envelopes once", async () => {
  const f = fixture("claim");
  for (const [type, body] of [["application/x-norito", errorEnvelopeFrame(REFUSED, REASON)],
    ["application/json", jsonErrorEnvelope(REFUSED, REASON)]]) {
    let calls = 0;
    const c = client(f, async () => {
      calls += 1;
      return response(body, 409, { "Content-Type": type, "x-iroha-reject-code": REFUSED });
    });
    await assert.rejects(c.preparePublicLanePlan(f.request, f.xor), (error) => {
      assert.ok(error instanceof ToriiHttpError, `${type}: ${error}`);
      assert.equal(error.status, 409);
      assert.equal(error.code, REFUSED);
      assert.equal(error.rejectCode, REFUSED);
      assert.equal(error.errorMessage, REASON);
      assert.equal(error.details, null);
      assert.ok(error.message.endsWith(`: ${REFUSED} — ${REASON}`), error.message);
      assert.equal(error.bodyText, type === "application/json" ? body.toString() : null);
      return true;
    });
    assert.equal(calls, 1, type);
  }
});

test("staking error bodies that are not canonical envelopes keep their generic failures", async () => {
  const f = fixture(), frame = errorEnvelopeFrame(REFUSED, REASON);
  const corrupted = Buffer.from(frame); corrupted[31] ^= 1;
  for (const [body, type] of [[corrupted, "application/x-norito"], [frame, "application/octet-stream"]]) {
    let calls = 0; const c = client(f, async () => { calls += 1; return response(body, 409, { "Content-Type": type }); });
    await assert.rejects(c.preparePublicLanePlan(f.request, f.xor), /staking preparation error response body must be strict UTF-8/);
    assert.equal(calls, 1);
  }
  // Whitespace is not Torii's canonical rendering, so the generic decoder keeps the raw text.
  const spaced = `${jsonErrorEnvelope(REFUSED, REASON)} `;
  let calls = 0;
  const c = client(f, async () => { calls += 1; return response(spaced, 409, { "Content-Type": "application/json" }); });
  await assert.rejects(c.preparePublicLanePlan(f.request, f.xor), (error) => {
    assert.ok(error instanceof ToriiHttpError);
    assert.equal(error.status, 409); assert.equal(error.code, REFUSED); assert.equal(error.bodyText, spaced);
    return true;
  });
  assert.equal(calls, 1);
});

// These transports deliberately ignore fetch cancellation, as user-supplied
// fetch callbacks may do. The production owner must stop waiting and dispose
// the eventual response without relying on a cooperative callback.
test("staking preparation original deadline cancels a slow body after late headers", { timeout: 2000 }, async (t) => {
  const f = fixture();
  // Warm the optional module before measuring only dispatch and body timing.
  await client(f, async () => response(f.responseBytes)).preparePublicLanePlan(f.request, f.xor);
  // Keep native request preparation outside the real clock so a busy host cannot
  // turn this body-deadline control into the separate late-header disposal case.
  t.mock.timers.enable({ apis: ["setTimeout", "Date"], now: 1_800_000_000_000 });
  // The client captures its deadline timer at module evaluation. Give this
  // regression its own module instance so every deadline uses the same clock.
  const { ToriiClient: ClockedToriiClient, LocalSigningContext: ClockedLocalSigningContext } =
    await import("../src/toriiClient.js?staking-deadline-clock");
  for (const status of [200, 503]) {
    let cancelled = false, completed = false, settled = false, calls = 0, bodyTimer;
    let dispatched, reading;
    const dispatchStarted = new Promise((resolve) => { dispatched = resolve; });
    const bodyReading = new Promise((resolve) => { reading = resolve; });
    const c = new ClockedToriiClient("https://staking.invalid", {
      localSigningContext: new ClockedLocalSigningContext(f.network, 753),
      timeoutMs: 100, maxRetries: 3, retryMethods: ["POST"],
      fetchImpl: async () => {
        calls += 1;
        dispatched();
        await new Promise((resolve) => setTimeout(resolve, 60));
        return response(new ReadableStream({
          start(controller) {
            controller.enqueue(f.responseBytes.subarray(0, 1));
            // Completion is after the original 100 ms deadline but before a
            // mistakenly reset 100 ms body deadline starting at the headers.
            bodyTimer = setTimeout(() => {
              completed = true;
              controller.enqueue(f.responseBytes.subarray(1));
              controller.close();
            }, 70);
          },
          pull() { reading(); },
          cancel() { cancelled = true; clearTimeout(bodyTimer); },
        }), status);
      },
    });
    try {
      const preparation = c.preparePublicLanePlan(f.request, f.xor);
      preparation.then(() => { settled = true; }, () => { settled = true; });
      const rejected = assert.rejects(preparation, /timed out/);
      await dispatchStarted;
      t.mock.timers.tick(60);
      await bodyReading;
      t.mock.timers.tick(39);
      await setImmediate();
      assert.equal(settled, false, "body must remain pending before the original deadline");
      assert.equal(cancelled, false);
      t.mock.timers.tick(1);
      await setImmediate();
      assert.equal(settled, true, "headers must not reset the original deadline");
      await rejected;
      assert.equal(cancelled, true); assert.equal(completed, false); assert.equal(calls, 1);
      t.mock.timers.tick(30);
      await setImmediate();
      assert.equal(completed, false, "cancelled body must not reach its scheduled completion");
    } finally { clearTimeout(bodyTimer); }
  }
});

test("staking preparation original deadline disposes headers arriving after timeout", { timeout: 2000 }, async (t) => {
  const f = fixture(); let deliver, cancelled = false, calls = 0;
  t.mock.timers.enable({ apis: ["setTimeout"] });
  const { ToriiClient: ClockedToriiClient, LocalSigningContext: ClockedLocalSigningContext } =
    await import("../src/toriiClient.js?staking-late-headers-clock");
  let dispatched, settled = false;
  const dispatchStarted = new Promise((resolve) => { dispatched = resolve; });
  const c = new ClockedToriiClient("https://staking.invalid", {
    localSigningContext: new ClockedLocalSigningContext(f.network, 753),
    timeoutMs: 30, maxRetries: 3, retryMethods: ["POST"],
    fetchImpl: () => {
      calls += 1;
      return new Promise((resolve) => { deliver = resolve; dispatched(); });
    },
  });
  const preparation = c.preparePublicLanePlan(f.request, f.xor);
  preparation.then(() => { settled = true; }, () => { settled = true; });
  const rejected = assert.rejects(preparation, /timed out/);
  await dispatchStarted;
  t.mock.timers.tick(29);
  await setImmediate();
  assert.equal(settled, false, "headers may arrive until the original deadline");
  t.mock.timers.tick(1);
  await rejected;
  assert.equal(calls, 1);
  const disposed = new Promise((resolve) => {
    deliver(response(new ReadableStream({ cancel() { cancelled = true; resolve(); } })));
  });
  await disposed;
  assert.equal(cancelled, true);
});

test("staking preparation disposes a late response after synchronous dispatch cancellation", { timeout: 2000 }, async () => {
  const f = fixture(), controller = new AbortController(); let deliver, cancelled = false;
  const c = client(f, () => {
    controller.abort(new Error("cancelled during dispatch"));
    return new Promise((resolve) => { deliver = resolve; });
  });
  await assert.rejects(c.preparePublicLanePlan(f.request, f.xor, { signal: controller.signal }), /cancelled during dispatch/);
  await new Promise((resolve) => {
    deliver(response(new ReadableStream({ cancel() { cancelled = true; resolve(); } })));
  });
  assert.equal(cancelled, true);
});
