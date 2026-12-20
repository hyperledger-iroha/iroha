import assert from "node:assert/strict";
import test from "node:test";

import { feePaymentFromQuote, feePaymentIntentToNoritoJson } from "../src/transaction.js";
import { KotodamaQuantity } from "../src/numericV1.js";

const sponsor = {
  payer: "sponsor",
  programId: "soraQｹnﾒﾏﾏﾉDm5ﾇ5ﾎｱ8E2vﾄkﾜ7LﾅｻpXﾎBﾄｲt8ヰ2s3LfcｺﾘmtKz9ﾏｴoFﾀｻﾉﾅRK7ﾍPS9FST/wallet",
  chargeLimits: [],
  programRevision: 1,
  gasLimit: 1,
};

for (const field of ["gasLimit", "programRevision"]) {
  test(`fee payment requires a positive u64 for ${field}`, () => {
    for (const value of [-1, -1n, 0, 1n << 64n]) {
      assert.throws(() => feePaymentIntentToNoritoJson({ ...sponsor, [field]: value }), {
        name: "RangeError",
        message: `feePayment.${field} is outside its canonical u64 range`,
      });
    }
    const max = (1n << 64n) - 1n;
    const json = feePaymentIntentToNoritoJson({ ...sponsor, [field]: max });
    assert.ok(json.includes(field === "gasLimit" ? `"gas_limit":${max}` : `"program_revision":${max}`));
  });
}

test("fee quotes preserve supported charge kinds and reject missing or unknown kinds", () => {
  const limit = { asset_definition_id: "6TEAJqbb8oEPmLncoNiMRbLEK6tw", max_amount: "1.25" };
  const nexus = { ...limit, kind: { kind: "nexus", value: null } };
  const gas = { ...limit, kind: { kind: "pipeline_gas", value: null } };
  const quote = {
    intent: { payer: "authority", value: { charge_limits: [nexus, gas], gas_limit: 1 } },
  };
  const payment = feePaymentFromQuote(quote, { marginBps: 10_000 });
  assert.deepEqual(JSON.parse(feePaymentIntentToNoritoJson(payment)), quote.intent);
  for (const kind of [undefined, {}, { kind: "unknown", value: null }, { kind: "nexus", value: 1 }]) {
    quote.intent.value.charge_limits[1] = { ...limit, kind };
    assert.throws(() => feePaymentFromQuote(quote), {
      name: "TypeError",
      message: /quote\.intent\.value\.charge_limits\[1\]\.kind/u,
    });
  }
});

test("fee maxima must be exact positive quantities before and after scaling", () => {
  const asset = "6TEAJqbb8oEPmLncoNiMRbLEK6tw";
  const encode = (maxAmount) => feePaymentIntentToNoritoJson({
    payer: "authority",
    chargeLimits: [{ kind: "nexus", assetDefinitionId: asset, maxAmount }],
  });
  const fromQuote = (amount, marginBps) => feePaymentFromQuote({
    intent: {
      payer: "authority",
      value: {
        gas_limit: null,
        charge_limits: [{
          kind: { kind: "nexus", value: null },
          asset_definition_id: asset,
          max_amount: amount,
        }],
      },
    },
  }, { marginBps }).chargeLimits[0].maxAmount;
  const max = (1n << 511n) - 1n;
  for (const amount of [0.1, "-1", "0", "1.0", "0." + "0".repeat(28) + "1", String(max + 1n)]) {
    assert.throws(() => encode(amount), /maxAmount/u);
    assert.throws(() => fromQuote(amount), /max_amount/u);
  }
  assert.equal(encode(max), encode(String(max)));
  class DisplayQuantity extends KotodamaQuantity {
    toString() {
      return "0.13";
    }
  }
  assert.equal(encode(new DisplayQuantity("0.125")), encode("0.125"));
  assert.equal(fromQuote(String(max), 10_000), String(max));
  assert.throws(() => fromQuote(String(max)), /max_amount/u);
  // Doubling this fractional value needs an extra bit until the final zero is removed.
  assert.equal(fromQuote(`${max / 10n}.5`), String((max / 10n) * 2n + 1n));
  assert.equal(fromQuote("1.25", 12_500), "1.57");
  assert.equal(fromQuote("0.5"), "1");
});
