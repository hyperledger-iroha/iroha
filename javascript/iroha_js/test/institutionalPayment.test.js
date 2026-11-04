import test from "node:test";
import assert from "node:assert/strict";
import {
  buildInstitutionalPaymentInstructionV1,
  INSTITUTIONAL_PAYMENT_INSTRUCTION_NAMES_V1,
  INSTITUTIONAL_PAYMENT_INSTRUCTION_WIRE_IDS_V1,
} from "../src/institutionalPayment.js";

test("institutional wire builder has only the three distinct native instructions", () => {
  assert.equal(INSTITUTIONAL_PAYMENT_INSTRUCTION_NAMES_V1.length, 3);
  assert.equal(new Set(INSTITUTIONAL_PAYMENT_INSTRUCTION_WIRE_IDS_V1).size, 3);
  assert.throws(() => buildInstitutionalPaymentInstructionV1("RetailFeeAssessmentV1", {}, 753), /unknown/);
  assert.throws(() => buildInstitutionalPaymentInstructionV1("MultisigPropose", {}, 753), /unknown/);
});

test("wire construction refuses lossy or hidden JSON before native codec invocation", () => {
  let called = false;
  const accessor = Object.defineProperty({}, "terms", { enumerable: true, get() { called = true; throw new Error("accessor must not execute"); } });
  const nonEnumerable = Object.defineProperty({}, "terms", { enumerable: false, value: {} });
  const symbol = { [Symbol("hidden")]: 1 };
  const sparse = { approvals: [, "a"] };
  const arrayWithProperty = []; arrayWithProperty.authority = "unexpected";
  for (const input of [accessor, nonEnumerable, symbol, sparse, { list: arrayWithProperty }, { amount: 9007199254740992 }, { amount: undefined }, { amount: 1n }, new Date(0)]) {
    assert.throws(() => buildInstitutionalPaymentInstructionV1("ApproveInstitutionalPaymentV1", input, 753), /institutional instruction/);
  }
  assert.equal(called, false);
});

test("cyclic and excessive JSON cannot reach a native signing boundary", () => {
  assert.throws(() => buildInstitutionalPaymentInstructionV1("ApproveInstitutionalPaymentV1", { terms: "x".repeat(1024 * 1024 + 1) }, 753), /bounded byte size/);
  const cyclic = {}; cyclic.original = cyclic;
  assert.throws(() => buildInstitutionalPaymentInstructionV1("ApproveInstitutionalPaymentV1", cyclic, 753), /bounded shape/);
  assert.throws(() => buildInstitutionalPaymentInstructionV1("ApproveInstitutionalPaymentV1", { records: Array(32769).fill(null) }, 753), /bounded shape/);
});
