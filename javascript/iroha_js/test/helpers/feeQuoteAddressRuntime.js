// Fixture-only owner for the two address operations used by fee quote unit tests.
// Admission of arbitrary I105 literals remains the native suite's responsibility.
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { createNativeRuntime } from "../../src/nativeRuntime.js";

export { resolveNativeRuntimeBinding } from "../../src/nativeRuntime.js";

const fixtures = JSON.parse(readFileSync(
  new URL("../../../../fixtures/account/address_vectors.json", import.meta.url), "utf8",
)).cases.positive;
export const fixture = fixtures.find((row) => row.case_id === "addr-single-treasury-ed25519");
export const otherFixture = fixtures.find((row) => row.case_id === "addr-single-default-ed25519");
const addresses = [fixture.encodings, otherFixture.encodings];

export const defaultNativeRuntime = createNativeRuntime({
  accountAddressParseEncoded(literal, expected) {
    const entry = addresses.find(({ i105 }) => i105.string === literal);
    assert.ok(entry, "unknown fixture account");
    if (expected !== undefined) assert.equal(expected, entry.i105.prefix);
    const canonicalBytes = Buffer.from(entry.canonical_hex.slice(2), "hex");
    return { networkPrefix: entry.i105.prefix, canonicalBytes };
  },
  accountAddressRender(canonical, discriminant) {
    const canonicalHex = `0x${Buffer.from(canonical).toString("hex")}`;
    const entry = addresses.find((row) => row.canonical_hex === canonicalHex);
    assert.ok(entry, "unknown canonical account fixture");
    assert.equal(discriminant, entry.i105.prefix);
    return { canonicalHex, i105: entry.i105.string };
  },
});
