import { test } from "node:test";
import assert from "node:assert/strict";

import {
  AccountAddress,
  AccountAddressError,
  ValidationError,
  ValidationErrorCode,
  ensureCanonicalAccountId,
  normalizeAccountId,
  buildRegisterDomainInstruction,
} from "../src/index.js";

const SAMPLE_KEY = Buffer.from(
  "68F4B6017D0F876A55C80A82B8388A54AAD264D367269E2DE8BE079C935B5F96",
  "hex",
);

test("normalizeAccountId exposes ValidationError metadata", () => {
  assert.throws(
    () => normalizeAccountId("missing-domain", "accountId"),
    (error) => {
      assert.ok(error instanceof ValidationError);
      assert.equal(error.code, ValidationErrorCode.INVALID_ACCOUNT_ID);
      assert.equal(error.path, "accountId");
      return true;
    },
  );
});

test("normalizeAccountId rejects '@domain' literals (no UTS-46 canonicalization path)", () => {
  assert.throws(
    () => normalizeAccountId("alice@Exämple", "accountId"),
    (error) =>
      error instanceof ValidationError &&
      error.code === ValidationErrorCode.INVALID_ACCOUNT_ID &&
      /must not include '@domain'/i.test(error.message),
  );
});

test("normalizeAccountId accepts a canonical domainless literal", () => {
  const address = AccountAddress.fromAccount({
    algorithm: "ed25519", publicKey: SAMPLE_KEY,
  });
  const literalWithoutDomain = address.toI105();
  const normalized = normalizeAccountId(literalWithoutDomain, "accountId");
  assert.equal(normalized, literalWithoutDomain);
  assert.throws(
    () =>
      normalizeAccountId(
        `${literalWithoutDomain}@dataspace`,
        "accountId",
      ),
    (error) =>
      error instanceof ValidationError &&
      error.code === ValidationErrorCode.INVALID_ACCOUNT_ID &&
      /must not include '@domain'/i.test(error.message),
  );
});

test("normalizeAccountId rejects canonical hex account literals", () => {
  const address = AccountAddress.fromAccount({
    algorithm: "ed25519", publicKey: SAMPLE_KEY,
  });
  const canonicalHex = address.canonicalHex();
  assert.throws(
    () => normalizeAccountId(canonicalHex, "accountId"),
    (error) =>
      error instanceof ValidationError &&
      error.code === ValidationErrorCode.INVALID_ACCOUNT_ID &&
      /must be a canonical I105 account id/i.test(error.message),
  );
});

test("normalizeAccountId accepts a canonical I105 literal", () => {
  const address = AccountAddress.fromAccount({
    algorithm: "ed25519", publicKey: SAMPLE_KEY,
  });
  const canonicalI105 = address.toI105();
  const normalized = normalizeAccountId(canonicalI105, "accountId");

  const parsed = AccountAddress.parseEncoded(normalized).address;
  assert.deepEqual(
    Buffer.from(parsed.canonicalBytes()),
    Buffer.from(address.canonicalBytes()),
  );
});

test("account normalization rejects shape-valid I105 text with an altered checksum", () => {
  const address = AccountAddress.fromAccount({ algorithm: "ed25519", publicKey: SAMPLE_KEY });
  // One network for each named I105 sentinel: sora, test and dev.
  for (const chainDiscriminant of [753, 369, 0]) {
    const canonical = address.toI105(chainDiscriminant);
    const altered = `${canonical.slice(0, -1)}${canonical.endsWith("1") ? "2" : "1"}`;
    assert.throws(() => AccountAddress.parseEncoded(altered), AccountAddressError);
    for (const normalize of [normalizeAccountId, ensureCanonicalAccountId]) {
      assert.equal(normalize(canonical, "accountId"), canonical);
      assert.throws(
        () => normalize(altered, "accountId"),
        (error) =>
          error instanceof ValidationError &&
          error.code === ValidationErrorCode.INVALID_ACCOUNT_ID &&
          error.path === "accountId",
      );
    }
  }
});

test("normalizeAccountId canonicalizes i105 literal without suffix", () => {
  const address = AccountAddress.fromAccount({
    algorithm: "ed25519", publicKey: SAMPLE_KEY,
  });
  const i105 = address.toI105();

  const normalized = normalizeAccountId(i105, "accountId");
  const parsed = AccountAddress.parseEncoded(normalized).address;
  assert.deepEqual(
    Buffer.from(parsed.canonicalBytes()),
    Buffer.from(address.canonicalBytes()),
  );
});

test("normalizeAccountId preserves canonical i105 literals", () => {
  const address = AccountAddress.fromAccount({
    algorithm: "ed25519", publicKey: SAMPLE_KEY,
  });
  const literalWithoutDomain = address.toI105();
  const normalized = normalizeAccountId(literalWithoutDomain, "accountId");
  assert.equal(normalized, literalWithoutDomain);
});

test("normalizeAccountId preserves explicit I105 chain discriminants", () => {
  const address = AccountAddress.fromAccount({
    algorithm: "ed25519", publicKey: SAMPLE_KEY,
  });
  const literalWithoutDomain = address.toI105(369);
  const normalized = normalizeAccountId(literalWithoutDomain, "accountId");
  assert.equal(normalized, literalWithoutDomain);
});

test("normalizeAccountId rejects alias-shaped literals", () => {
  assert.throws(
    () => normalizeAccountId("alice@bad domain", "accountId"),
    (error) =>
      error instanceof ValidationError &&
      error.code === ValidationErrorCode.INVALID_ACCOUNT_ID &&
      /must not include '@domain'/i.test(error.message),
  );
});

test("instruction builders propagate ValidationError", () => {
  assert.throws(
    () =>
      buildRegisterDomainInstruction({
        domainId: "",
      }),
    (error) => {
      assert.ok(error instanceof ValidationError);
      assert.equal(error.code, ValidationErrorCode.INVALID_STRING);
      assert.equal(error.path, "domainId");
      return true;
    },
  );
});

test("ValidationError preserves metadata", () => {
  const cause = new Error("inner");
  const error = new ValidationError(ValidationErrorCode.INVALID_STRING, "bad id", {
    path: "accountId",
    cause,
  });

  assert.ok(error instanceof Error);
  assert.ok(error instanceof TypeError);
  assert.equal(error.name, "ValidationError");
  assert.equal(error.code, ValidationErrorCode.INVALID_STRING);
  assert.equal(error.path, "accountId");
  assert.equal(error.cause, cause);
});

test("normalizeAccountId rejects encoded addresses with domain suffixes", () => {
  const address = AccountAddress.fromAccount({
    algorithm: "ed25519", publicKey: SAMPLE_KEY,
  });
  const mismatchedId = `${address.toI105()}@dataspace`;
  assert.throws(
    () => normalizeAccountId(mismatchedId, "accountId"),
    (error) =>
      error instanceof ValidationError &&
      error.code === ValidationErrorCode.INVALID_ACCOUNT_ID &&
      /must not include '@domain'/i.test(error.message),
  );
});

test("normalizeAccountId rejects alias-style literals with domain suffixes", () => {
  const aliasLike = `ed0120${"ab".repeat(32)}`;
  assert.throws(
    () => normalizeAccountId(`${aliasLike}@Example-Domain`, "accountId"),
    (error) =>
      error instanceof ValidationError &&
      error.code === ValidationErrorCode.INVALID_ACCOUNT_ID &&
      /must not include '@domain'/i.test(error.message),
  );
});
