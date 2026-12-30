"use strict";

import test from "node:test";
import assert from "node:assert/strict";
import { ed25519 } from "@noble/curves/ed25519.js";

import {
  assetReferencesMatch,
  canonicalizeMultihashHex,
  composeAssetHoldingId,
  ensureCanonicalAccountId,
  extractAssetDefinitionId,
  normalizeAccountAliasFqn,
  normalizeAssetAliasFqn,
  normalizeAssetDefinitionId,
  normalizeAssetHoldingId,
  normalizeIdentifierInput,
  normalizeToriiAccountReference,
  parseAssetBalanceScope,
  tryNormalizeAccountAliasFqn,
  tryNormalizeAssetAliasFqn,
  tryExtractAssetDefinitionId,
  tryNormalizeAssetDefinitionId,
} from "../src/normalizers.js";
import { AccountAddress } from "../src/address.js";
import { ValidationError, ValidationErrorCode } from "../src/validationError.js";

const deterministicPublicKey = (seedByte) =>
  Buffer.from(ed25519.getPublicKey(Buffer.alloc(32, seedByte)));

test("ensureCanonicalAccountId preserves the parsed network discriminant", () => {
  const address = AccountAddress.fromAccount({
    algorithm: "ed25519", publicKey: deterministicPublicKey(7),
  });

  for (const chainDiscriminant of [753, 369, 42]) {
    const accountId = address.toI105(chainDiscriminant);
    assert.equal(ensureCanonicalAccountId(accountId), accountId);
  }
});

test("canonicalizeMultihashHex rejects non-hex characters", () => {
  assert.throws(
    () => canonicalizeMultihashHex("1202zz", "value"),
    (error) => {
      assert(error instanceof ValidationError);
      assert.equal(error.code, ValidationErrorCode.INVALID_HEX);
      return true;
    },
  );
});

test("canonicalizeMultihashHex rejects mismatched length varints", () => {
  assert.throws(
    () => canonicalizeMultihashHex("1202aa", "value"),
    (error) => {
      assert(error instanceof ValidationError);
      assert.equal(error.code, ValidationErrorCode.INVALID_MULTIHASH);
      return true;
    },
  );
});

test("normalizeIdentifierInput canonicalizes phone and account-number inputs", () => {
  assert.equal(
    normalizeIdentifierInput(" +1 (555) 123-4567 ", "phone_e164", "phone"),
    "+15551234567",
  );
  assert.equal(
    normalizeIdentifierInput(" ab-12 / cd ", "account_number", "accountNumber"),
    "AB12/CD",
  );
});

test("normalizeIdentifierInput rejects malformed emails", () => {
  assert.throws(
    () => normalizeIdentifierInput("broken-email", "email_address", "email"),
    (error) => {
      assert(error instanceof ValidationError);
      assert.equal(error.code, ValidationErrorCode.INVALID_STRING);
      return true;
    },
  );
});

test("normalizes reusable account and asset aliases", () => {
  assert.equal(normalizeAccountAliasFqn("TREASURY@GARDEN.TEST2"), "treasury@garden.test2");
  assert.equal(normalizeAssetAliasFqn("ROSE#GARDEN.TEST2"), "rose#garden.test2");
  assert.equal(tryNormalizeAccountAliasFqn("bad alias@garden.test2"), null);
});

test("scoped aliases keep their separator, error path and one or two scope segments", () => {
  for (const [separator, normalize, tryNormalize] of [
    ["@", normalizeAccountAliasFqn, tryNormalizeAccountAliasFqn],
    ["#", normalizeAssetAliasFqn, tryNormalizeAssetAliasFqn],
  ]) {
    for (const scope of ["Pay-Net", "Bank-1.Pay-Net"]) {
      const alias = `Sales.Team_1${separator}${scope}`;
      assert.equal(normalize(` ${alias} `), alias.toLowerCase());
    }
    const path = "request.alias";
    const message = `${path} must use <name>${separator}<dataspace> or <name>${separator}<domain>.<dataspace> form`;
    for (const input of [
      "banking@@test2", "banking@garden.test2.extra", " banking @garden.test2", "-banking@test2",
      "banking@garden..test2", "rose@@test2", "rose@garden.test2.extra", "rose@garden..test2", "rose @test2",
      "rose@-test2", "@test2", "rose@", "rose@test2@", "rose@test2.", "rose@.test2", "rose@garden.test2.",
    ]) {
      const value = input.replaceAll("@", separator);
      assert.throws(() => normalize(value, path), (error) => {
        assert(error instanceof ValidationError);
        assert.equal(error.code, ValidationErrorCode.INVALID_STRING);
        assert.equal(error.path, path);
        assert.equal(error.message, message);
        return true;
      }, value);
      assert.equal(tryNormalize(value), null);
    }
  }
});

test("validates canonical asset definition ids and asset holdings", () => {
  const assetId = "66owaQmAQMuHxPzxUN3bqZ6FJfDa";
  const accountId = AccountAddress.fromAccount({
    algorithm: "ed25519", publicKey: deterministicPublicKey(0x11),
  }).toI105();
  assert.equal(normalizeAssetDefinitionId(assetId), assetId);
  assert.equal(
    composeAssetHoldingId(assetId, accountId, "42"),
    `${assetId}#${accountId}#dataspace:42`,
  );
  assert.equal(assetReferencesMatch(assetId, `${assetId}#${accountId}`), true);
  assert.equal(tryNormalizeAssetDefinitionId("66owaQmAQMuHxPzxUN3bqZ6FJfDb"), null);
});

test("asset balance scopes require a canonical decimal u64", () => {
  assert.equal(parseAssetBalanceScope("dataspace:0"), 0n);
  assert.equal(parseAssetBalanceScope("dataspace:18446744073709551615"), (1n << 64n) - 1n);
  for (const scope of [
    null, "", "42", "global", "dataspace:01", "dataspace:+1", "dataspace:１", "dataspace:1\n",
    "dataspace:18446744073709551616", "dataspace:" + "9".repeat(5000),
  ]) {
    assert.equal(parseAssetBalanceScope(scope), null);
  }
});

test("asset holding composition rejects unsafe numbers and preserves exact data space IDs", () => {
  const assetId = "66owaQmAQMuHxPzxUN3bqZ6FJfDa";
  const accountId = AccountAddress.fromAccount({
    algorithm: "ed25519", publicKey: deterministicPublicKey(0x11),
  }).toI105();
  const global = `${assetId}#${accountId}`;
  assert.equal(composeAssetHoldingId(assetId, accountId), global);
  for (const id of [0, 42, "18446744073709551615"]) {
    const expected = `${global}#dataspace:${id}`;
    assert.equal(composeAssetHoldingId(assetId, accountId, id), expected);
    assert.equal(normalizeAssetHoldingId(expected), expected);
  }
  for (const id of ["", "01", "+1", "18446744073709551616"]) {
    assert.throws(() => composeAssetHoldingId(assetId, accountId, id), { code: ValidationErrorCode.INVALID_ASSET_ID });
    assert.throws(() => normalizeAssetHoldingId(`${global}#dataspace:${id}`), { code: ValidationErrorCode.INVALID_ASSET_ID });
  }
  assert.throws(() => composeAssetHoldingId(assetId, accountId, Number.MAX_SAFE_INTEGER + 1), {
    code: ValidationErrorCode.INVALID_ASSET_ID,
  });
});

test("rejects malformed asset definitions and holdings instead of matching by shape", () => {
  const assetId = "66owaQmAQMuHxPzxUN3bqZ6FJfDa";
  const badChecksumAssetId = "66owaQmAQMuHxPzxUN3bqZ6FJfDb";
  const accountId = AccountAddress.fromAccount({
    algorithm: "ed25519", publicKey: deterministicPublicKey(0x22),
  }).toI105();

  for (const value of [
    "",
    "0".repeat(28),
    `${assetId}:metadata`,
    `${assetId}#${accountId}`,
    "rose#garden.test2",
    badChecksumAssetId,
  ]) {
    assert.equal(tryNormalizeAssetDefinitionId(value), null, value);
  }
  assert.throws(
    () => normalizeAssetHoldingId(`${badChecksumAssetId}#${accountId}`),
    (error) => {
      assert(error instanceof ValidationError);
      assert.equal(error.code, ValidationErrorCode.INVALID_ASSET_DEFINITION_ID);
      return true;
    },
  );
  assert.throws(
    () => normalizeAssetHoldingId(`${assetId}#${accountId}#dataspace:not-a-number`),
    (error) => {
      assert(error instanceof ValidationError);
      assert.equal(error.code, ValidationErrorCode.INVALID_ASSET_ID);
      return true;
    },
  );
  assert.equal(tryExtractAssetDefinitionId(`${badChecksumAssetId}#${accountId}`), null);
  assert.equal(assetReferencesMatch(`${badChecksumAssetId}#${accountId}`, `${badChecksumAssetId}#${accountId}`), false);
  assert.equal(extractAssetDefinitionId(`${assetId}#${accountId}`), assetId);
});

test("normalizes Torii account references without accepting aliases", () => {
  const accountId = AccountAddress.fromAccount({
    algorithm: "ed25519", publicKey: deterministicPublicKey(0x11),
  }).toI105();
  assert.equal(normalizeToriiAccountReference(accountId), accountId);
  assert.equal(normalizeToriiAccountReference("treasury@garden.test2"), "");
});
