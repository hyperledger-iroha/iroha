import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import test from "node:test";
import { AccountAddress } from "../src/address.js";
import { createNativeRuntime } from "../src/nativeRuntime.js";
import { NetworkId } from "../src/networkId.js";
import {
  _createNoritoInstructionApi,
  decodeValidatorStakingPreparationFrameV1 as decodeFrame,
  noritoDecodeInstruction,
  noritoDecodeInstructionBoxArchive,
  noritoEncodeInstruction,
  noritoEncodeInstructionBoxArchive,
} from "../src/norito.js";
import {
  exactStakingInstructionJson,
  isStakingInstruction,
  parseStakingInstructionJson,
} from "../src/noritoStakingCodecs.js";
import {
  buildBondPublicLaneStakeInstruction as bond,
  buildClaimPublicLaneRewardsInstruction as claim,
  buildFinalizePublicLaneUnbondInstruction as finalize,
  buildRegisterPublicLaneValidatorInstruction as register,
} from "../src/stakingInstructions.js";
import { signedMetadata } from "../src/stakingDelegation.js";
import { _createTransactionApi } from "../src/transaction.js";

const U64_MAX = (1n << 64n) - 1n;
// RFC 8032 section 7.1 test 1.
const RFC8032_ED25519_PEER = "ed0120D75A980182B10AB7D54BFED3C964073A0EE172F3DAA62325AF021A68F707511A";
const PREFIX = 753;
const rows = new Map(readFileSync(new URL("../../../fixtures/validator_staking/preparation_v1.tsv", import.meta.url), "utf8")
  .split("\n").filter((line) => line && !line.startsWith("#")).map((line) => {
    const [name, hex] = line.split("\t"); return [name, Buffer.from(hex, "hex")];
  }));
function row(name) {
  assert.ok(rows.has(name), `missing Rust fixture ${name}; regenerate fixtures/validator_staking/preparation_v1.tsv`);
  return rows.get(name);
}
const prepared = (kind) => decodeFrame("Preparation", row(`prepare_${kind}_response`));
const pins = (value) => ({
  networkId: value.network_id, networkPrefix: PREFIX,
  xorAssetDefinitionId: value.xor_asset_definition_id, laneId: 0,
});
function registration() {
  const value = prepared("direct_registration"), intent = value.request.operation.value;
  return [value, { ...pins(value), validator: intent.validator, peerId: intent.peer_id.public_key,
    initialStake: intent.amount, delegation: { commissionBps: 525 },
    metadata: { purpose: "sdk-fixture" } }];
}
function selfBond() {
  const value = prepared("bond"), intent = value.request.operation.value;
  return [value, { ...pins(value), validator: intent.validator, staker: intent.staker, amount: intent.amount }];
}
function withdrawal() {
  const value = prepared("unbond"), intent = value.request.operation.value;
  return [value, { ...pins(value), validator: intent.validator, staker: intent.staker, requestId: intent.request_id }];
}
function reward() {
  const value = prepared("claim");
  return [value, { ...pins(value), recipient: value.request.operation.value.recipient }];
}
const custody = () => prepared("bond").plan.value.destination_asset.account;
// A nomination differs from the Rust self-bond only in its validator account.
function nomination() {
  const [value, terms] = selfBond(), validator = custody();
  const { request } = value;
  return [
    { ...value, request: { ...request, operation: { kind: "bond", value: { ...request.operation.value, validator } } } },
    { ...terms, validator, delegation: { commissionBps: 0 } },
  ];
}

test("staking builders reproduce every Rust instruction frame", () => {
  for (const [name, build, [value, terms]] of [
    ["register_validator_instruction", register, registration()],
    ["bond_stake_instruction", bond, selfBond()],
    ["finalize_unbond_instruction", finalize, withdrawal()],
    ["claim_rewards_instruction", claim, reward()],
  ]) {
    const instruction = build(value, terms), frame = noritoEncodeInstruction(instruction, PREFIX);
    assert.deepEqual(frame, row(name), name);
    const archive = noritoEncodeInstructionBoxArchive(instruction, PREFIX);
    for (const decoded of [
      noritoDecodeInstruction(frame, PREFIX), noritoDecodeInstructionBoxArchive(archive, PREFIX),
    ]) {
      assert.deepEqual(decoded, instruction, name);
      assert.deepEqual(noritoEncodeInstruction(decoded, PREFIX), frame, name);
    }
  }
});

test("registration distinguishes zero commission from self-stake only", () => {
  const [value, terms] = registration();
  const { RegisterPublicLaneValidator: payload } = register(value, terms);
  assert.equal(payload.stake_account, payload.validator);
  assert.deepEqual({ ...payload.metadata }, { operator_commission_bps: 525, purpose: "sdk-fixture" });
  for (const commissionBps of [0, 10_000]) {
    const open = register(value, { ...terms, delegation: { commissionBps }, metadata: undefined });
    assert.deepEqual({ ...open.RegisterPublicLaneValidator.metadata }, { operator_commission_bps: commissionBps });
  }
  assert.throws(() => register(value, { ...terms, delegation: { commissionBps: 10_001 } }), /out of range/);
  const closed = register(value, { ...terms, delegation: undefined, metadata: undefined });
  assert.deepEqual(Object.keys(closed.RegisterPublicLaneValidator.metadata), []);
});

test("registration refuses a preparation for another intent or for a candidate", () => {
  const [value, terms] = registration(), other = custody();
  for (const [change, field] of [
    [{ validator: other }, "validator"], [{ initialStake: "999" }, "initialStake"], [{ laneId: 1 }, "laneId"],
    [{ peerId: RFC8032_ED25519_PEER }, "peerId"],
  ]) {
    assert.throws(() => register(value, { ...terms, ...change }), new RegExp(`requested for a different ${field}`, "u"));
  }
  const candidate = prepared("registration");
  assert.equal(candidate.request.operation.value.candidate, true);
  assert.throws(() => register(candidate, terms), /requested for a different registration mode/);
});

test("bond, withdrawal and claim builders refuse a preparation for another intent", () => {
  const other = custody();
  const [bondValue, bondTerms] = selfBond(), [unbondValue, unbondTerms] = withdrawal(), [claimValue, claimTerms] = reward();
  const [nominated, nominationTerms] = nomination();
  for (const [build, value, terms, message] of [
    [bond, bondValue, { ...bondTerms, amount: "1000.000000001" }, /different amount/],
    [bond, bondValue, { ...bondTerms, laneId: 1 }, /different laneId/],
    [bond, bondValue, { ...bondTerms, validator: other, staker: other }, /different validator/],
    [bond, nominated, { ...nominationTerms, staker: other, delegation: null }, /different staker/],
    [finalize, unbondValue, { ...unbondTerms, validator: other }, /different validator/],
    [finalize, unbondValue, { ...unbondTerms, staker: other }, /different staker/],
    [finalize, unbondValue, { ...unbondTerms, requestId: unbondValue.observed_block_hash }, /different requestId/],
    [finalize, unbondValue, { ...unbondTerms, laneId: 1 }, /different laneId/],
    [claim, claimValue, { ...claimTerms, recipient: other }, /different recipient/],
    [claim, claimValue, { ...claimTerms, laneId: 1 }, /different laneId/],
    [bond, unbondValue, bondTerms, /requires a bond preparation, not finalize_unbond/],
    [finalize, bondValue, unbondTerms, /requires a finalize_unbond preparation, not bond/],
    [claim, bondValue, claimTerms, /requires a claim_rewards preparation, not bond/],
    [register, claimValue, { ...bondTerms, peerId: "x", initialStake: "1", staker: undefined, amount: undefined }, /unknown term/],
  ]) {
    assert.throws(() => build(value, terms), message);
  }
});

test("builders hold the caller's network, asset and prefix pins", () => {
  const [value, terms] = selfBond();
  const foreignNetwork = NetworkId.fromBytes(Buffer.alloc(32, 1));
  assert.throws(() => bond(value, { ...terms, networkId: foreignNetwork }), /response binding: network_id/);
  assert.throws(() => bond(value, { ...terms, networkId: value.network_id.toString() }), /exact NetworkId pin/);
  assert.throws(() => bond(value, { ...terms, xorAssetDefinitionId: "62Fk4FPcMuLvW5QjDGNF2a4jAmjM" }),
    /response binding: xor_asset_definition_id/);
  for (const name of ["networkId", "networkPrefix", "xorAssetDefinitionId", "laneId", "validator", "staker", "amount"]) {
    assert.throws(() => bond(value, { ...terms, [name]: undefined }), new RegExp(`requires ${name}`, "u"));
  }
  assert.throws(() => bond(value, { ...terms, networkPrefix: 65536 }), /0\.\.65535/);
  assert.throws(() => bond(value, { ...terms, networkPrefix: 369 }), /account for network prefix 369/);
  assert.throws(() => bond(value, { ...terms, stake: "1" }), /unknown term stake/);
  assert.throws(() => bond({ ...value, observed_height: 199n }, terms), /response binding: height/);

  const at = (account) => AccountAddress.parseEncoded(account).address.toI105(369);
  const instruction = bond(value, { ...terms, networkPrefix: 369, validator: at(terms.validator), staker: at(terms.staker) });
  const { staker, monetary_plan: plan } = instruction.BondPublicLaneStake;
  assert.equal(staker, at(terms.staker));
  assert.equal(plan.source_asset, `${terms.xorAssetDefinitionId}#${at(terms.staker)}`);
  assert.equal(plan.destination_asset, `${terms.xorAssetDefinitionId}#${at(custody())}`);
  assert.deepEqual(noritoEncodeInstruction(instruction, 369), row("bond_stake_instruction"));
});

test("nominations sign the exact commission and self-bonds omit it", () => {
  const [value, terms] = nomination();
  const delegation = (commissionBps) => ({ ...terms, delegation: { commissionBps } });
  assert.deepEqual({ ...bond(value, terms).BondPublicLaneStake.metadata }, { operator_commission_bps: 0 });
  assert.deepEqual({ ...bond(value, delegation(10_000n)).BondPublicLaneStake.metadata }, { operator_commission_bps: 10_000 });
  assert.throws(() => bond(value, { ...terms, delegation: null }), /requires the validator's exact delegation terms/);
  const [own, ownTerms] = selfBond();
  assert.throws(() => bond(own, { ...ownTerms, delegation: terms.delegation }), /self-bond cannot change/);

  for (const rate of [-1n, 10_001, U64_MAX]) assert.throws(() => bond(value, delegation(rate)), /out of range/);
  for (const rate of [Number.MAX_SAFE_INTEGER + 1, 1.5, "1", NaN, true, null, undefined]) {
    assert.throws(() => bond(value, delegation(rate)), /bigint or a safe integer/);
  }
  assert.throws(() => bond(value, { ...terms, metadata: { count: Number.MAX_SAFE_INTEGER + 1 } }), /integers must be safe/);
  assert.throws(() => bond(value, { ...terms, metadata: [] }), /plain object/);
});

test("a nomination may exceed u64 minor units without changing the signed amount", () => {
  const [value, terms] = nomination();
  const amount = "18446744073.709551616";
  value.request.operation.value.amount = amount;
  value.plan.value.amount = amount;
  const instruction = bond(value, { ...terms, amount });
  const frame = noritoEncodeInstruction(instruction, PREFIX);
  assert.equal(noritoDecodeInstruction(frame, PREFIX).BondPublicLaneStake.amount, amount);
});

test("registration and nomination sign the complete bounded contract", () => {
  for (const [build, [value, terms]] of [[register, registration()], [bond, nomination()]]) {
    const delegation = { limitXorMinor: U64_MAX, commissionBps: 9_999 };
    const instruction = build(value, { ...terms, delegation });
    const frame = noritoEncodeInstruction(instruction, PREFIX);
    const [decoded] = Object.values(noritoDecodeInstruction(frame, PREFIX));
    assert.deepEqual({ ...decoded.metadata }, {
      ...terms.metadata, delegation_limit_xor_minor: U64_MAX, operator_commission_bps: 9_999,
    });
    assert.throws(() => build(value, {
      ...terms, delegation: { ...delegation, commissionBps: 10_000 },
    }), /out of range/);
  }
  const [preparedBond, nominationTerms] = nomination();
  const nominate = (limitXorMinor) => bond(preparedBond, {
    ...nominationTerms, delegation: { limitXorMinor, commissionBps: 0 },
  });
  assert.equal(nominate(1_000_000_000_000n).BondPublicLaneStake.metadata.delegation_limit_xor_minor, 1e12);
  assert.throws(() => nominate(999_999_999_999n), /exceeds the signed delegation limit/);
  const [own, ownTerms] = selfBond();
  assert.throws(() => bond(own, {
    ...ownTerms, delegation: { limitXorMinor: U64_MAX, commissionBps: 0 },
  }), /self-bond cannot change/);
});

test("builders reject incomplete terms and reserved metadata on both sides of a nomination", () => {
  for (const [build, [value, terms]] of [[register, registration()], [bond, nomination()]]) {
    for (const delegation of [{}, { limitXorMinor: 1n }, { commissionBps: 0, other: 1 }]) {
      assert.throws(() => build(value, { ...terms, delegation }), /requires commissionBps/);
    }
    for (const reserved of ["delegation_limit_xor_minor", "operator_commission_bps"]) {
      for (const field of [1, 0, null]) {
        assert.throws(() => build(value, { ...terms, metadata: { [reserved]: field } }), /reserved delegation fields/);
      }
    }
  }
});

// These cases need no fixture: the injected native owner records the exact JSON it is given.
const nomineeInstruction = (sequence = U64_MAX, height = U64_MAX) => ({
  BondPublicLaneStake: {
    lane_id: 0, amount: "1",
    metadata: { sequence, operator_commission_bps: 9_999, ratio: 1.25 },
    monetary_plan: { valid_until_height: height },
  },
});
const nomineeJson = '{"BondPublicLaneStake":{"lane_id":0,"amount":"1","metadata":{'
  + '"sequence":18446744073709551615,"operator_commission_bps":9999,"ratio":1.25},'
  + '"monetary_plan":{"valid_until_height":18446744073709551615}}}';

test("bounded registration and nomination JSON preserve the exact signed capacity", () => {
  for (const name of ["RegisterPublicLaneValidator", "BondPublicLaneStake"]) {
    const metadata = signedMetadata({}, { commissionBps: 0, limitXorMinor: U64_MAX }, name);
    const json = exactStakingInstructionJson({ [name]: { metadata } });
    assert.match(json, /"delegation_limit_xor_minor":18446744073709551615/);
    assert.deepEqual({ ...parseStakingInstructionJson(json, name)[name].metadata }, metadata);
  }
});

test("staking instruction JSON keeps every u64 token and refuses rounded numbers", () => {
  assert.equal(exactStakingInstructionJson({ Log: {} }), null);
  assert.equal(exactStakingInstructionJson("BondPublicLaneStake"), null);
  assert.equal(parseStakingInstructionJson('{"Log":{}}', "log"), null);
  assert.equal(isStakingInstruction({ ClaimPublicLaneRewards: {} }), true);
  assert.equal(isStakingInstruction({ Mint: {} }), false);
  const instruction = nomineeInstruction();
  assert.equal(exactStakingInstructionJson(instruction), nomineeJson);
  const calls = [];
  const codec = _createNoritoInstructionApi(createNativeRuntime({
    noritoEncodeInstruction(json) { calls.push(json); return Buffer.of(1); },
    noritoDecodeInstruction() { return nomineeJson; },
    noritoEncodeInstructionBoxArchive(json) { calls.push(json); return Buffer.of(2); },
    noritoDecodeInstructionBoxArchive() { return nomineeJson; },
  }));
  codec.noritoEncodeInstruction(instruction, PREFIX);
  codec.noritoEncodeInstructionBoxArchive(instruction, PREFIX);
  assert.deepEqual(calls, [nomineeJson, nomineeJson, nomineeJson]);
  for (const decoded of [
    codec.noritoDecodeInstruction(Buffer.of(1), PREFIX), codec.noritoDecodeInstructionBoxArchive(Buffer.of(2), PREFIX),
  ]) {
    const { metadata, monetary_plan: plan } = decoded.BondPublicLaneStake;
    assert.equal(metadata.sequence, U64_MAX);
    assert.equal(metadata.operator_commission_bps, 9_999);
    assert.equal(metadata.ratio, 1.25);
    assert.equal(plan.valid_until_height, U64_MAX);
    codec.noritoEncodeInstruction(decoded, PREFIX);
    assert.equal(calls.at(-1), nomineeJson);
  }

  const accepted = calls.length;
  for (const invalid of [
    nomineeInstruction(Number(U64_MAX)), nomineeInstruction(U64_MAX, Number.MAX_SAFE_INTEGER + 1),
    nomineeInstruction(U64_MAX, 1.5), nomineeInstruction(NaN), { ...instruction, Log: {} },
  ]) {
    assert.throws(() => codec.noritoEncodeInstruction(invalid, PREFIX), TypeError);
  }
  assert.equal(calls.length, accepted);
  assert.throws(() => parseStakingInstructionJson(
    nomineeJson.replace('"valid_until_height":18446744073709551615', '"valid_until_height":1.0'), "frame"), /canonical integers/);
});

test("staking u64 tokens survive transaction building, inspection and quote signing", () => {
  const instruction = nomineeInstruction();
  const common = {
    networkId: NetworkId.fromBytes(Buffer.alloc(32, 1)),
    authority: decodeFrame("PreparationRequest", row("prepare_claim_request")).operation.value.recipient,
    feePayment: { payer: "authority", chargeLimits: [] },
  };
  const payloadJson = `{"instructions":{"Instructions":[${nomineeJson}]},"metadata":{"fraction":2.5}}`;
  const signed = [];
  const transaction = _createTransactionApi(createNativeRuntime({
    buildTransactionPayload(_network, _authority, instructions) {
      assert.deepEqual(instructions, [nomineeJson]);
      return { payload_json: payloadJson, payload_bytes: Buffer.of(3), payload_hash: Buffer.alloc(32, 1) };
    },
    decodeSignedTransactionJson() { return `{"payload":${payloadJson},"signature":"fixture"}`; },
    signQuotedTransactionPayload(_network, json) {
      signed.push(json);
      return { signed_transaction: Buffer.of(1), hash: Buffer.alloc(32, 1) };
    },
  }));
  const sequence = (payload) =>
    payload.instructions.Instructions[0].BondPublicLaneStake.metadata.sequence;
  const draft = transaction.buildTransactionPayload({ ...common, instructions: [instruction] });
  assert.equal(sequence(draft.payload), U64_MAX);
  assert.equal(sequence(transaction.decodeSignedTransaction(Buffer.of(1), PREFIX).payload), U64_MAX);
  const sign = (payload) => transaction.signQuotedTransactionPayload({
    networkId: common.networkId, payload, quotedFeePayment: common.feePayment, privateKey: Buffer.alloc(32, 1),
  });
  sign(draft.payload);
  assert.deepEqual(signed, [payloadJson]);
  const rounded = structuredClone(draft.payload);
  rounded.instructions.Instructions[0].BondPublicLaneStake.monetary_plan.valid_until_height = Number(U64_MAX);
  assert.throws(() => sign(rounded), /safe integers/);
  assert.equal(signed.length, 1);
});
