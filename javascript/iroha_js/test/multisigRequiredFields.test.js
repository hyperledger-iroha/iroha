import assert from "node:assert/strict";
import test from "node:test";

import { isMultisigSignerAuthorized } from "../src/instructionBuilders.js";
import { ValidationError, ValidationErrorCode } from "../src/validationError.js";

const KEY = "ed0120D75A980182B10AB7D54BFED3C964073A0EE172F3DAA62325AF021A68F707511A";
const policy = (fields) => ({ version: 1, threshold: 1, members: [{ public_key: KEY, weight: 1 }], ...fields });

const cases = [
  ["absent policy", { transaction_ttl_ms: 1 }, "policy", "is required", ValidationErrorCode.INVALID_OBJECT],
  ["null policy", { policy: null, transaction_ttl_ms: 1 }, "policy", "is required", ValidationErrorCode.INVALID_OBJECT],
  ["absent threshold", { policy: { version: 1, members: [{ public_key: KEY, weight: 1 }] }, transaction_ttl_ms: 1 }, "policy.threshold", "is required", ValidationErrorCode.INVALID_NUMERIC],
  ["other policy version", { policy: policy({ version: 2 }), transaction_ttl_ms: 1 }, "policy.version", "must be 1", ValidationErrorCode.INVALID_NUMERIC],
  ["absent TTL", { policy: policy({}) }, "transaction_ttl_ms", "is required", ValidationErrorCode.INVALID_NUMERIC],
  ["null TTL", { policy: policy({}), transaction_ttl_ms: null }, "transaction_ttl_ms", "is required", ValidationErrorCode.INVALID_NUMERIC],
  ["empty members", { policy: policy({ members: [] }), transaction_ttl_ms: 1 }, "policy.members", "must contain at least one entry", ValidationErrorCode.INVALID_OBJECT],
  ["repeated member", { policy: policy({ members: [{ public_key: KEY, weight: 1 }, { public_key: KEY.toLowerCase(), weight: 1 }] }), transaction_ttl_ms: 1 }, "policy.members[1].public_key", "repeats a member key", ValidationErrorCode.INVALID_OBJECT],
];

for (const [label, spec, field, diagnostic, code] of cases) {
  test(`multisig ${label} has the canonical diagnostic before signer admission`, () => {
    const signer = new Proxy({}, {
      get() { assert.fail("invalid specifications must be rejected before inspecting the signer"); },
    });
    assert.throws(() => isMultisigSignerAuthorized(spec, signer), (error) => {
      assert.ok(error instanceof ValidationError);
      assert.ok(error instanceof TypeError);
      assert.equal(error.name, "ValidationError");
      assert.equal(error.code, code);
      assert.equal(error.path, `spec.${field}`);
      assert.equal(error.message, `spec.${field} ${diagnostic}`);
      assert.equal(Object.hasOwn(error, "cause"), false);
      return true;
    });
  });
}

test("the retired signatories and quorum spec is refused before signer admission", () => {
  const signer = new Proxy({}, {
    get() { assert.fail("invalid specifications must be rejected before inspecting the signer"); },
  });
  assert.throws(
    () => isMultisigSignerAuthorized({ signatories: {}, quorum: 1, transaction_ttl_ms: 1 }, signer),
    (error) =>
      error instanceof ValidationError &&
      error.code === ValidationErrorCode.INVALID_OBJECT &&
      error.path === "spec" &&
      /retired signatories and quorum/.test(error.message),
  );
});
