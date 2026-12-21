import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import test from "node:test";
import { encodeValidatorStakingValueV1 as encode, decodeValidatorStakingValueV1 as decode,
  decodeAccountIdNoritoValue, encodeAccountIdNoritoValue } from "../src/norito.js";
import { AccountAddress } from "../src/address.js";
import { computeHashLiteralCrc } from "../src/hashLiteralCrc.js";
import { NetworkId } from "../src/networkId.js";
import { createNoritoStakingCodecs } from "../src/noritoStakingCodecs.js";
import { BufferReader, decodeStructFields, encodeEnumTagValue, encodeStructValue,
  u64ToLittleEndianBuffer, withNoritoCompactLengths } from "../src/noritoValueCodecs.js";

// RFC 8032 section 7.1 test 1 (section 10 vector V1's key).
const RFC8032_ED25519_KEY_HEX = "d75a980182b10ab7d54bfed3c964073a0ee172f3daa62325af021a68f707511a";

const rows = new Map(readFileSync(new URL("../../../fixtures/validator_staking/norito_v1.tsv", import.meta.url), "utf8")
  .split("\n").filter((line) => line && !line.startsWith("#")).map((line) => {
    const [name, hex] = line.split("\t"); return [name, Buffer.from(hex, "hex")];
  }));
const names = {
  validator_generation: "ValidatorGeneration", epoch_authorization: "EpochAuthorization",
  monetary_plan: "MonetaryPlan", monetary_bond_plan: "MonetaryPlan", monetary_unbond_plan: "MonetaryPlan", monetary_slash_plan: "MonetaryPlan",
  fee_reward_claim_plan: "RewardClaimPlan",
};
const plan = (name = "monetary_plan") => decode("MonetaryPlan", rows.get(name));
const claim = () => decode("RewardClaimPlan", rows.get("fee_reward_claim_plan"));

test("staking balance scope wraps the Rust DataSpaceId record exactly once", () => {
  const codec = createNoritoStakingCodecs({
    encodeEnumTagValue, encodeStructValue, decodeStructFields,
    encodeU64Value: u64ToLittleEndianBuffer,
    decodeU64Value(bytes, context) {
      const reader = new BufferReader(bytes, context);
      const id = reader.readU64LE("id");
      reader.assertEof();
      return id;
    },
  });
  withNoritoCompactLengths(() => {
    // Rust asset_balance_scope_dataspace_encoding_shape.
    for (const [value, hex] of [
      [0n, "0100000009080000000000000000"],
      [42n, "0100000009082a00000000000000"],
      [18446744073709551615n, "010000000908ffffffffffffffff"],
    ]) {
      const bytes = Buffer.from(hex, "hex");
      const scope = { kind: "dataspace", value };
      assert.deepEqual(codec.encode("AssetScope", scope), bytes);
      assert.deepEqual(codec.decode("AssetScope", bytes), scope);
    }
    for (const body of [
      "082a00000000000000", "08072a000000000000", "0a092a0000000000000000",
      "0a082a0000000000000000",
    ]) {
      assert.throws(() => codec.decode("AssetScope", Buffer.from("01000000" + body, "hex")));
    }
  });
});

test("staking canonical Rust fixtures retain all monetary bindings and generation separation", () => {
  assert.equal(Object.keys(names).length, 7);
  for (const [name, type] of Object.entries(names)) {
    assert.ok(rows.has(name), `missing Rust fixture ${name}`);
    assert.deepEqual(encode(type, decode(type, rows.get(name))), rows.get(name));
  }
  const generation = decode("ValidatorGeneration", rows.get("validator_generation"));
  const epoch = decode("EpochAuthorization", rows.get("epoch_authorization"));
  assert.equal(generation.generation, 0n); assert.equal(generation.validators.length, 4);
  assert.equal(epoch.authority_generation, generation.generation);
  assert.ok(epoch.network_id.equals(generation.network_id));
  const later = { ...epoch, epoch: 42n, first_height: 4201n, last_height: 4300n, decision: { kind: "retain", value: null } };
  assert.equal(decode("EpochAuthorization", encode("EpochAuthorization", later)).authority_generation, 0n);
  for (const [row, kind] of [["monetary_plan", "registration"], ["monetary_bond_plan", "bond"], ["monetary_unbond_plan", "unbond"], ["monetary_slash_plan", "slash"]]) {
    const value = plan(row);
    assert.equal(value.precondition.kind, kind); assert.equal(value.precondition.value.activation_height, 201n);
    assert.equal(value.source_asset.definition, "6TEAJqbb8oEPmLncoNiMRbLEK6tw");
    assert.equal(value.destination_asset.definition, value.source_asset.definition);
    assert.deepEqual(value.source_asset.scope, { kind: "global", value: null });
    assert.equal(value.amount, "1000"); assert.ok(value.network_scope.value.equals(generation.network_id));
  }
  assert.deepEqual(plan("monetary_bond_plan").precondition.value.peer_id, generation.validators[0]);
  assert.equal(plan("monetary_slash_plan").precondition.value.slashable_exposure, "1500");
  assert.deepEqual(plan("monetary_unbond_plan").source_asset, plan().destination_asset);
});

test("staking plans require active tenure and sufficient slashable exposure", () => {
  for (const row of ["monetary_plan", "monetary_bond_plan", "monetary_unbond_plan", "monetary_slash_plan"]) {
    const value = plan(row);
    const binding = { ...value.precondition.value, activation_height: 0n };
    assert.throws(() => encode("MonetaryPlan", {
      ...value, precondition: { ...value.precondition, value: binding },
    }), /invalid staking monetary plan/);
    const bytes = Buffer.from(rows.get(row));
    const height = u64ToLittleEndianBuffer(value.precondition.value.activation_height);
    const index = bytes.lastIndexOf(height);
    assert.ok(index >= 0);
    bytes.fill(0, index, index + height.length);
    assert.throws(() => decode("MonetaryPlan", bytes), /invalid staking monetary plan/);
  }
  const slash = plan("monetary_slash_plan");
  const wire = (amount, exposure) => encode("MonetaryPlan", {
    ...slash, amount, precondition: {
      kind: "slash", value: { ...slash.precondition.value, slashable_exposure: exposure },
    },
  });
  const wide = "1" + "0".repeat(120);
  for (const [amount, exposure] of [["1.01", "1.01"], ["1.01", "2"], ["1", "1.01"], [wide, wide]]) {
    assert.equal(decode("MonetaryPlan", wire(amount, exposure)).amount, amount);
  }
  for (const [amount, exposure] of [["1", "0"], ["1", "0.99"], ["1.01", "1"], [wide + ".000000001", wide]]) {
    assert.throws(() => wire(amount, exposure), /slash exceeds retained exposure/);
  }
});

test("staking transfers and fee claims require whole XOR minor units", () => {
  const minor = "0.000000001";
  const subMinor = "1.0000000001";
  for (const row of ["monetary_plan", "monetary_bond_plan", "monetary_unbond_plan", "monetary_slash_plan"]) {
    const value = plan(row);
    const wire = encode("MonetaryPlan", { ...value, amount: minor });
    assert.equal(decode("MonetaryPlan", wire).amount, minor);
    assert.throws(() => encode("MonetaryPlan", { ...value, amount: subMinor }), /invalid staking monetary plan/);
  }
  const reward = claim();
  const withAmount = (amount) => ({ ...reward, fee_claim: { ...reward.fee_claim, amount } });
  const wire = encode("RewardClaimPlan", withAmount(minor));
  assert.equal(decode("RewardClaimPlan", wire).fee_claim.amount, minor);
  assert.throws(() => encode("RewardClaimPlan", withAmount(subMinor)), /fee reward custody/);
});

test("staking typed preconditions reject old opaque bindings, wrong hashes and malformed key geometry", () => {
  const value = plan("monetary_bond_plan");
  assert.throws(() => encode("MonetaryPlan", { ...value, precondition: { kind: "bond", value: { activation_height: 201n, binding: Buffer.of(1) } } }), /exact native fields/);
  assert.throws(() => encode("MonetaryPlan", { ...value, precondition: { kind: "unknown", value: null } }), /unknown variant/);
  assert.throws(() => encode("MonetaryPlan", { ...value, precondition: { kind: "unbond", value: { activation_height: 201n, request_hash: "hash:00#00" } } }));
  assert.throws(() => encode("MonetaryPlan", { ...value, precondition: { ...value.precondition, value: { ...value.precondition.value, peer_id: { public_key: "00" } } } }));
  const zero = "00".repeat(32);
  const unmarked = `hash:${zero}#${computeHashLiteralCrc("hash", zero)}`;
  assert.throws(() => encode("MonetaryPlan", { ...value, precondition: { kind: "unbond", value: { activation_height: 201n, request_hash: unmarked } } }), /marker/);

  // Corrupt only the byte count of an otherwise valid account commitment.
  const account = Buffer.from(encodeAccountIdNoritoValue(value.source_asset.account));
  account.writeBigUInt64LE(1n << 40n);
  assert.throws(() => decodeAccountIdNoritoValue(account), /AccountId\.bytes overran payload/);
  assert.throws(() => encode("MonetaryPlan", { ...value, valid_until_height: Number.MAX_SAFE_INTEGER + 1 }), /exact unsigned/);
});

test("staking fee claims require one exact funded entitlement with replay coordinates", () => {
  const value = claim(), fee = value.fee_claim;
  assert.equal(fee.beneficiary_revision, 4n); assert.equal(fee.expected_claim_sequence, 5n); assert.equal(fee.amount, "7");
  assert.deepEqual(fee.source_asset, plan().destination_asset); assert.deepEqual(fee.destination_asset, plan().source_asset);
  const { fee_claim: removed, ...absent } = value;
  assert.throws(() => encode("RewardClaimPlan", absent), /exact native fields/);
  for (const fee_claim of [undefined, null]) assert.throws(() => encode("RewardClaimPlan", { ...value, fee_claim }), /exact native fields/);
  for (const field of ["records", "sources", "expected_state"]) assert.throws(() => encode("RewardClaimPlan", { ...value, [field]: [] }), /exact native fields/);
  assert.throws(() => encode("RewardClaimPlan", { ...value, fee_claim: { ...fee, lifecycle_seal: Buffer.alloc(32) } }), /fee reward custody/);
  assert.throws(() => encode("RewardClaimPlan", { ...value, fee_claim: { ...fee, amount: "0" } }), /fee reward custody/);
  assert.throws(() => encode("RewardClaimPlan", { ...value, fee_claim: { ...fee, source_asset: { ...fee.source_asset, scope: { kind: "dataspace", value: 1n } } } }), /fee reward custody/);
  const maximum = { ...value, fee_claim: { ...fee, beneficiary_revision: (1n << 64n) - 1n, expected_claim_sequence: (1n << 64n) - 1n } };
  assert.equal(decode("RewardClaimPlan", encode("RewardClaimPlan", maximum)).fee_claim.expected_claim_sequence, (1n << 64n) - 1n);
});

test("staking exact layout rejects truncation, trailing data and superseded optional layout", () => {
  for (const [name, type] of Object.entries(names)) {
    const bytes = rows.get(name);
    assert.throws(() => decode(type, bytes.subarray(0, bytes.length - 1)), name);
    assert.throws(() => decode(type, Buffer.concat([bytes, Buffer.of(0)])), name);
  }
  const bytes = rows.get("monetary_plan");
  assert.equal(bytes[0], 37);
  assert.throws(() => decode("MonetaryPlan", Buffer.concat([Buffer.of(0xa5, 0), bytes.subarray(1)])), /varint is not minimally encoded/);
});

test("staking validator geometry and epoch units are exact without certifying observations", () => {
  const generation = decode("ValidatorGeneration", rows.get("validator_generation"));
  assert.throws(() => encode("ValidatorGeneration", { ...generation, validators: generation.validators.slice(0, 3) }), /geometry/);
  assert.throws(() => encode("ValidatorGeneration", { ...generation, validators: Array(32).fill(generation.validators[0]) }), /exceeds 31/);
  assert.throws(() => encode("ValidatorGeneration", { ...generation, version: 1 }), /exact native fields/);
  assert.throws(() => encode("ValidatorGeneration", { ...generation, validators: [...generation.validators].reverse() }), /strictly ordered/);
  assert.throws(() => encode("ValidatorGeneration", { ...generation, validators: Array(4).fill(generation.validators[0]) }), /strictly ordered/);
  const nonBlsPeer = { public_key: `ed0120${RFC8032_ED25519_KEY_HEX.toUpperCase()}` };
  assert.throws(() => encode("ValidatorGeneration", { ...generation, validators: [nonBlsPeer, ...generation.validators.slice(1)] }), /BLS-normal/);
  assert.throws(() => encode("AuthorityGeneration", generation), /unknown staking value type/);
  assert.throws(() => decode("ValidatorGeneration", Buffer.concat([Buffer.of(2, 1, 0), rows.get("validator_generation")])), /network|NetworkId|trailing/i);
  const epoch = decode("EpochAuthorization", rows.get("epoch_authorization"));
  assert.throws(() => encode("EpochAuthorization", { ...epoch, first_height: 0 }), /authorization/);
  assert.throws(() => encode("EpochAuthorization", { ...epoch, decision: { kind: "retain", value: 0 } }), /explicit null/);
  assert.throws(() => NetworkId.fromBytes(Buffer.alloc(32)));
  assert.throws(() => decode("toString", Buffer.alloc(0)), /unknown staking value type/);
});


test("staking plans accept multisig accounts and reject matching data space balances", () => {
  const value = plan();
  const multisig = AccountAddress.fromMultisigPolicy({
    threshold: 1,
    members: [{ curve: 1, publicKey: Buffer.from(RFC8032_ED25519_KEY_HEX, "hex"), weight: 1 }],
  }).toI105();
  const exact = { ...value, source_asset: { ...value.source_asset, account: multisig } };
  assert.equal(decode("MonetaryPlan", encode("MonetaryPlan", exact)).source_asset.account, multisig);
  const scope = { kind: "dataspace", value: 18446744073709551615n };
  const scoped = { ...value, source_asset: { ...value.source_asset, scope }, destination_asset: { ...value.destination_asset, scope } };
  assert.throws(() => encode("MonetaryPlan", scoped), /invalid staking monetary plan/);
  assert.throws(() => encode("MonetaryPlan", { ...scoped, destination_asset: value.destination_asset }), /invalid staking/);
  const wire = withNoritoCompactLengths(() => {
    const fields = decodeStructFields(rows.get("monetary_plan"), "plan", ["network", "expiry", "source", "destination", "amount", "precondition"]);
    const scopeBytes = Buffer.from("010000000908ffffffffffffffff", "hex");
    for (const name of ["source", "destination"]) {
      const asset = decodeStructFields(fields[name], name, ["account", "definition", "scope"]);
      fields[name] = encodeStructValue([[asset.account], [asset.definition], [scopeBytes]]);
    }
    return encodeStructValue(Object.values(fields).map((field) => [field]));
  });
  assert.throws(() => decode("MonetaryPlan", wire), /invalid staking monetary plan/);
});
