import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import test from "node:test";

import * as sdk from "../src/index.js";
import { _createKaigiSessionCallsV1 } from "../src/kaigiSessionCallsV1.js";
import { createNativeRuntime } from "../src/nativeRuntime.js";
import { makeNativeTest, nativeBinding } from "./helpers/native.js";

/** Typed-call instructions and vouchers over the fixture that every SDK shares. */
const NATIVE = [
  "kaigiMediaKeyIdV1", "kaigiVoucherPublicKeyV1", "kaigiVoucherDigestV1", "signKaigiVoucherV1",
  "verifyKaigiVoucherV1", "noritoEncodeInstruction", "noritoDecodeInstruction", "accountAddressParseEncoded",
];
const nativeTest = makeNativeTest(test, { require: NATIVE });
const fixture = JSON.parse(readFileSync(new URL(
  "../../../fixtures/kaigi/session_instructions_v1.json", import.meta.url,
), "utf8"));
const hex = (value) => Buffer.from(value, "hex");
const base64 = (value) => Buffer.from(value, "base64");
const networkId = sdk.NetworkId.fromBytes(hex(fixture.network_id));
const callId = { domainId: fixture.domain_id, callName: fixture.call_name };
const instance = hex(fixture.instance);
const tariff = {
  asset: fixture.asset_definition_id,
  pricePerMinute: fixture.price_per_minute,
  claimWindowMs: fixture.claim_window_ms,
};
const voucherPublicKey = hex(fixture.voucher_public_key);
const deposit = { callId, instance, tariff, voucherPublicKey, amount: fixture.deposit };
const body = {
  networkId, instance, payerId: fixture.payer_id,
  serial: BigInt(fixture.voucher_serial), cumulativeMs: BigInt(fixture.voucher_cumulative_ms),
};
const claim = { callId, networkId, instance, voucher: base64(fixture.voucher), voucherPublicKey };
const CODES = new Map([["INVALID_INPUT", -701], ["INVALID_STATEMENT", -702], ["PROOF_REJECTED", -704]]);

const refusal = (code, message) => (error) =>
  error instanceof TypeError && error.code === code && message.test(error.message);

nativeTest("every typed-call builder encodes the exact Rust instruction", () => {
  const built = new Map([
    ["setMediaKey", sdk.buildSetKaigiMediaKeyInstruction({
      callId, mediaKeyId: sdk.kaigiMediaKeyIdV1(fixture.media_public_key),
    })],
    ["withdrawMediaKey", sdk.buildWithdrawKaigiMediaKeyInstruction({ callId })],
    ["setTariff", sdk.buildSetKaigiTariffInstruction({ callId, tariff })],
    ["fundUsage", sdk.buildFundKaigiUsageInstruction(deposit)],
    ["topUpUsage", sdk.buildTopUpKaigiUsageInstruction({ ...deposit, amount: fixture.top_up })],
    ["claimUsage", sdk.buildClaimKaigiUsageInstruction(claim)],
    ["refundUsage", sdk.buildRefundKaigiUsageInstruction({ callId, payerId: fixture.payer_id })],
    ["prune", sdk.buildPruneKaigiInstruction({ callId })],
  ]);
  assert.deepEqual([...built.keys()].sort(), fixture.instructions.map(({ name }) => name).sort());
  for (const expected of fixture.instructions) {
    const instruction = built.get(expected.name);
    assert.deepEqual(Object.values(instruction)[0], expected.json, expected.name);
    const frame = base64(expected.instruction);
    assert.deepEqual(sdk.noritoEncodeInstruction(instruction, fixture.chain_discriminant), frame, expected.name);
    assert.deepEqual(sdk.noritoDecodeInstruction(frame, fixture.chain_discriminant), instruction, expected.name);
  }
});

nativeTest("vouchers have the exact Rust body, digest and signature", () => {
  assert.equal(sdk.kaigiMediaKeyIdV1(fixture.media_public_key).toString("hex"), fixture.media_key_id);
  assert.throws(() => sdk.kaigiMediaKeyIdV1("not a key"), { code: "INVALID_INPUT" });
  const key = hex(fixture.voucher_seed);
  assert.deepEqual(sdk.kaigiVoucherPublicKeyV1(key), voucherPublicKey);
  assert.equal(sdk.kaigiUsageVoucherDigestV1(body).toString("hex"), fixture.voucher_digest);
  assert.deepEqual(sdk.signKaigiUsageVoucherV1(body, key), claim.voucher);
  assert.deepEqual(key, hex(fixture.voucher_seed), "the caller keeps the key for later vouchers");
  const { signature, ...read } = sdk.decodeKaigiUsageVoucherV1(claim.voucher);
  assert.equal(signature.toString("hex"), fixture.voucher_signature);
  assert.deepEqual(read, body);
  assert.equal(sdk.verifyKaigiUsageVoucherV1(claim.voucher, voucherPublicKey), undefined);
  const fresh = sdk.generateKaigiVoucherKeyV1();
  assert.equal(fresh.length, 32);
  assert.notDeepEqual(sdk.kaigiVoucherPublicKeyV1(fresh), voucherPublicKey);
});

nativeTest("every shared voucher negative is refused", () => {
  assert.equal(fixture.voucher_negatives.length, 11);
  for (const negative of fixture.voucher_negatives) {
    const voucher = negative.voucher === undefined ? claim.voucher : base64(negative.voucher);
    const key = negative.voucher_key === undefined ? voucherPublicKey : hex(negative.voucher_key);
    assert.throws(() => nativeBinding.verifyKaigiVoucherV1(voucher, key),
      (error) => CODES.get(error.code) === negative.code, negative.name);
    assert.throws(() => sdk.verifyKaigiUsageVoucherV1(voucher, key), negative.name);
    assert.throws(() => sdk.buildClaimKaigiUsageInstruction({ ...claim, voucher, voucherPublicKey: key }), negative.name);
  }
  assert.equal(fixture.claim_negatives.length, 2);
  for (const negative of fixture.claim_negatives) {
    const voucher = base64(negative.voucher);
    sdk.verifyKaigiUsageVoucherV1(voucher, voucherPublicKey);
    assert.throws(() => sdk.buildClaimKaigiUsageInstruction({ ...claim, voucher }),
      refusal("ERR_INVALID_OBJECT", /another network or call instance/u), negative.name);
  }
});

nativeTest("a voucher above 2^53 - 1 has an exact frame and no instruction object", () => {
  const key = hex(fixture.voucher_seed);
  const large = { ...body, serial: 0xffff_ffff_ffff_ffffn };
  const voucher = sdk.signKaigiUsageVoucherV1(large, key);
  assert.equal(sdk.decodeKaigiUsageVoucherV1(voucher).serial, large.serial);
  assert.throws(() => sdk.buildClaimKaigiUsageInstruction({ ...claim, voucher }),
    refusal("ERR_VALUE_OUT_OF_RANGE", /serial must not exceed/u));
});

nativeTest("a voucher that is not one canonical frame is refused", () => {
  const { voucher } = claim;
  for (let size = 0; size < voucher.length; size += 1) {
    assert.throws(() => sdk.decodeKaigiUsageVoucherV1(voucher.subarray(0, size)),
      refusal("ERR_INVALID_OBJECT", /voucher/u), `${size}`);
  }
  const padded = Buffer.concat([voucher.subarray(0, 40), Buffer.alloc(8), voucher.subarray(40)]);
  for (const changed of [Buffer.concat([voucher, Buffer.alloc(1)]), padded, Buffer.alloc(1025), base64(fixture.voucher_body)]) {
    assert.throws(() => sdk.decodeKaigiUsageVoucherV1(changed), refusal("ERR_INVALID_OBJECT", /voucher/u));
  }
  assert.throws(() => sdk.decodeKaigiUsageVoucherV1(fixture.voucher), refusal("ERR_INVALID_OBJECT", /Uint8Array/u));
});

const callName = `${fixture.domain_id}:${fixture.call_name}`;
/** The shared Torii answer with some fields changed; an undefined field is absent. */
function answer(read, change = {}) {
  const torii = new sdk.ToriiClient("https://localhost:8080", {
    localSigningContext: new sdk.LocalSigningContext(networkId, fixture.chain_discriminant),
    canonicalRequestAuth: { accountId: fixture.payer_id, privateKey: Buffer.alloc(32, 5) },
    fetchImpl: async () => new Response(JSON.stringify({ ...fixture.reads[read], ...change }), {
      headers: { "content-type": "application/json" },
    }),
  });
  return read === "call" ? torii.getKaigiCall(callName) : torii.getKaigiCallParticipation(callName);
}

nativeTest("Torii's answers carry what a member needs to pay", async () => {
  const call = await answer("call");
  const { asset, price_per_minute: pricePerMinute, claim_window_ms: claimWindowMs } = call.tariff;
  assert.deepEqual({ asset, pricePerMinute, claimWindowMs }, tariff);
  assert.deepEqual({ ...call.metadata }, fixture.reads.call.metadata);
  assert.deepEqual(sdk.kaigiCallInstanceV1(call), instance);
  const paying = await answer("participation");
  assert.deepEqual(paying.deposit, fixture.reads.participation.deposit);
  assert.equal(paying.deposit.voucher_key, fixture.voucher_public_key);
  assert.equal(BigInt(paying.deposit.serial), body.serial);
  assert.deepEqual(sdk.kaigiCallInstanceV1(paying), instance);

  const left = { ...paying.deposit, present_since_ms: null, departed_at_ms: 1_700_000_002_000 };
  assert.deepEqual((await answer("participation", { deposit: left })).deposit, left);
  assert.equal((await answer("participation", { deposit: undefined })).deposit, undefined);
  assert.equal((await answer("call", { tariff: undefined })).tariff, undefined);
});

nativeTest("a call without an instance is not a typed call", async () => {
  for (const untyped of [
    await answer("call", { instance_hex: undefined, tariff: undefined }),
    await answer("participation", { instance_hex: undefined, deposit: undefined }),
  ]) {
    assert.throws(() => sdk.kaigiCallInstanceV1(untyped),
      refusal("INVALID_STATEMENT", /^the call is not a typed call$/u));
  }
});

nativeTest("every altered Torii answer is refused", async () => {
  assert.equal(fixture.reads.negatives.length, 20);
  for (const { name, read, field, value } of fixture.reads.negatives) {
    await assert.rejects(answer(read, { [field]: value }), (error) => error.message.includes(field), name);
    await assert.rejects(answer(read, { [field]: null }), `null ${field}`);
  }
});

test("terms that the ledger always refuses are refused before signing", () => {
  const priced = (change) => ({ callId, tariff: { ...tariff, ...change } });
  for (const claimWindowMs of [...fixture.refused_claim_windows_ms, 600_000.5, "600000"]) {
    assert.throws(() => sdk.buildSetKaigiTariffInstruction(priced({ claimWindowMs })),
      refusal("ERR_VALUE_OUT_OF_RANGE", /claimWindowMs/u));
  }
  for (const claimWindowMs of [sdk.KAIGI_CLAIM_WINDOW_MIN_MS_V1, sdk.KAIGI_CLAIM_WINDOW_MAX_MS_V1]) {
    assert.equal(
      sdk.buildSetKaigiTariffInstruction(priced({ claimWindowMs })).SetKaigiTariffV1.tariff.claim_window_ms,
      claimWindowMs,
    );
  }
  for (const pricePerMinute of fixture.refused_prices) {
    assert.throws(() => sdk.buildSetKaigiTariffInstruction(priced({ pricePerMinute })),
      refusal("ERR_VALUE_OUT_OF_RANGE", /pricePerMinute must be positive/u));
  }
  for (const pricePerMinute of ["0.250", "-1", -1n, 0.25, null]) {
    assert.throws(() => sdk.buildSetKaigiTariffInstruction(priced({ pricePerMinute })),
      refusal("ERR_INVALID_NUMERIC", /pricePerMinute/u));
  }
  for (const amount of fixture.refused_deposits) {
    assert.throws(() => sdk.buildFundKaigiUsageInstruction({ ...deposit, amount }),
      refusal("ERR_VALUE_OUT_OF_RANGE", /at least one minute/u));
  }
  for (const amount of fixture.refused_top_ups) {
    assert.throws(() => sdk.buildTopUpKaigiUsageInstruction({ ...deposit, amount }),
      refusal("ERR_VALUE_OUT_OF_RANGE", /positive/u));
  }
  for (const [amount, text] of [["0.25", "0.25"], [1n, "1"], [new sdk.KotodamaQuantity("3.5"), "3.5"]]) {
    assert.equal(sdk.buildFundKaigiUsageInstruction({ ...deposit, amount }).FundKaigiUsageV1.amount, text);
  }
});

test("malformed typed-call input is refused before native code", () => {
  const unmarked = Buffer.from(instance);
  unmarked[31] &= 0xfe;
  for (const build of [
    () => sdk.buildSetKaigiMediaKeyInstruction({ callId, mediaKeyId: null }),
    () => sdk.buildSetKaigiMediaKeyInstruction({ callId, mediaKeyId: unmarked }),
    () => sdk.buildSetKaigiMediaKeyInstruction({ callId, mediaKeyId: Buffer.alloc(31, 1) }),
    () => sdk.buildWithdrawKaigiMediaKeyInstruction({ callId, mediaKeyId: null }),
    () => sdk.buildFundKaigiUsageInstruction({ ...deposit, instance: unmarked }),
    () => sdk.buildFundKaigiUsageInstruction({ ...deposit, voucherPublicKey: voucherPublicKey.subarray(1) }),
    () => sdk.buildFundKaigiUsageInstruction({ ...deposit, voucherKey: Buffer.alloc(32) }),
    () => sdk.buildSetKaigiTariffInstruction({ callId, tariff: { ...tariff, asset: "credit#kaigi" } }),
    () => sdk.buildPruneKaigiInstruction({ callId: { ...callId, callName: "two words" } }),
    () => sdk.buildPruneKaigiInstruction({ callId: { ...callId, domainId: "no-data-space" } }),
    () => sdk.buildPruneKaigiInstruction({ callId: `${fixture.domain_id}:${fixture.call_name}` }),
    () => sdk.buildPruneKaigiInstruction(null),
  ]) {
    assert.throws(build, TypeError);
  }
});

nativeTest("a voucher body or key with an invalid value never reaches the signer", () => {
  let called = false;
  const native = () => { called = true; };
  const api = _createKaigiSessionCallsV1(createNativeRuntime({
    kaigiVoucherDigestV1: native, signKaigiVoucherV1: native, verifyKaigiVoucherV1: native,
  }));
  for (const change of [
    { serial: 1 }, { serial: -1n }, { serial: 1n << 64n }, { cumulativeMs: 0n }, { cumulativeMs: 1 },
    { networkId: Buffer.alloc(32) }, { payerId: "alice@kaigi" }, { instance: Buffer.alloc(32) }, { extra: 1 },
  ]) {
    assert.throws(() => api.voucherDigest({ ...body, ...change }), TypeError);
    assert.throws(() => api.signVoucher({ ...body, ...change }, Buffer.alloc(32, 1)), TypeError);
  }
  assert.throws(() => api.signVoucher(body, Buffer.alloc(31)), TypeError);
  assert.throws(() => api.verifyVoucher(claim.voucher, Buffer.alloc(31)), TypeError);
  assert.equal(called, false);
  const missing = _createKaigiSessionCallsV1(createNativeRuntime({}));
  assert.throws(() => missing.mediaKeyId(fixture.media_public_key), /does not expose kaigiMediaKeyIdV1/u);
});
