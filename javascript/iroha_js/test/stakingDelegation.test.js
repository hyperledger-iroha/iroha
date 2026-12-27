import assert from "node:assert/strict";
import test from "node:test";
import { checkNominationAmount, signedMetadata } from "../src/stakingDelegation.js";

const U64_MAX = (1n << 64n) - 1n;
const sign = (delegation, metadata) => signedMetadata(metadata, delegation, "test");

test("signing preserves bounded consent and distinguishes zero commission from self-stake", () => {
  const extra = Object.freeze({ purpose: "nomination" });
  assert.deepEqual(sign(null, extra), extra);
  assert.deepEqual(sign(undefined), {});
  assert.deepEqual(sign({ commissionBps: 0 }), { operator_commission_bps: 0 });
  assert.deepEqual(sign({ commissionBps: 10_000n }), { operator_commission_bps: 10_000 });
  assert.deepEqual(sign({ limitXorMinor: U64_MAX, commissionBps: 9_999 }, extra), {
    purpose: "nomination", delegation_limit_xor_minor: U64_MAX, operator_commission_bps: 9_999,
  });
  assert.deepEqual(sign({ commissionBps: 0n, limitXorMinor: 1 }), {
    operator_commission_bps: 0, delegation_limit_xor_minor: 1n,
  });
});

test("signing refuses malformed, incomplete and conflicting delegation terms", () => {
  for (const limitXorMinor of [0, -1n, U64_MAX + 1n, 1.5, Number.MAX_SAFE_INTEGER + 1, "1", true, null, undefined]) {
    assert.throws(() => sign({ commissionBps: 0, limitXorMinor }), /delegation.limitXorMinor/);
  }
  for (const commissionBps of [-1, 10_000, 10_001n, NaN, 0.5, "1", false, undefined]) {
    assert.throws(() => sign({ commissionBps, limitXorMinor: 1n }), /delegation.commissionBps/);
  }
  assert.throws(() => sign({ commissionBps: 10_001 }), /out of range/);
  for (const terms of [{}, { limitXorMinor: 5 }, { commissionBps: 1, extra: 1 }, { commissionBps: 0, [Symbol()]: 1 }]) {
    assert.throws(() => sign(terms), /requires commissionBps/);
  }
  for (const name of ["delegation_limit_xor_minor", "operator_commission_bps"]) {
    assert.throws(() => sign(null, { [name]: 1 }), /reserved delegation fields/);
    assert.throws(() => sign({ commissionBps: 0 }, { [name]: null }), /reserved delegation fields/);
  }
});

test("nomination limits compare the whole amount without rounding or narrowing", () => {
  const one = sign({ commissionBps: 0, limitXorMinor: 1 });
  checkNominationAmount(one, "0.000000001");
  assert.throws(() => checkNominationAmount(one, "0.000000002"), /exceeds/);
  const max = sign({ commissionBps: 525, limitXorMinor: U64_MAX });
  checkNominationAmount(max, "18446744073.709551615");
  assert.throws(() => checkNominationAmount(max, "18446744073.709551616"), /exceeds/);
  checkNominationAmount(sign({ commissionBps: 525 }), "18446744073.709551616");
});
