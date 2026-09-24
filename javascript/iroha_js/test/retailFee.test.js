import test from "node:test";
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import {
  decodeRetailFeeAssessmentMarkerMessage,
  encodeRetailFeeAssessmentV1,
  encodeRetailFeeQuoteRequestV1,
  retailFeeAssessmentMarkerMessage,
  retailFeePaymentIntentHash,
} from "../src/norito.js";

const fixture = JSON.parse(readFileSync(new URL("./fixtures/retail_fee_codec_v1.json", import.meta.url), "utf8"));
const intentHashHex = (request) => Buffer.from(retailFeePaymentIntentHash(request)).toString("hex");

test("retail quote matches current Rust Norito and binds ordered payment legs", () => {
  assert.equal(encodeRetailFeeQuoteRequestV1(fixture.request).toString("hex"), fixture.request_hex);
  assert.equal(intentHashHex(fixture.request), fixture.intent_hash_hex);
  const first = fixture.request.transfers[0];
  const second = { ...first, amount_minor_units: 200 };
  assert.notEqual(
    intentHashHex({ ...fixture.request, transfers: [first, second] }),
    intentHashHex({ ...fixture.request, transfers: [second, first] }),
  );
});

test("zero-charge assessment retains its complete canonical marker", () => {
  assert.equal(fixture.assessment.fee_minor, 0);
  assert.equal(encodeRetailFeeAssessmentV1(fixture.assessment).toString("hex"), fixture.assessment_hex);
  assert.equal(retailFeeAssessmentMarkerMessage(fixture.assessment), fixture.marker);
  assert.deepEqual(decodeRetailFeeAssessmentMarkerMessage(fixture.marker), fixture.assessment);
  for (const key of ["payments_used_before", "policy_revision", "expires_at_ms"]) {
    const changed = { ...fixture.assessment, [key]: fixture.assessment[key] + 1 };
    assert.notEqual(retailFeeAssessmentMarkerMessage(changed), fixture.marker);
  }
  assert.throws(() => retailFeeAssessmentMarkerMessage({ ...fixture.assessment, fee_minor: 1 }));
  assert.notEqual(
    retailFeeAssessmentMarkerMessage({ ...fixture.assessment, retail_enrolled: false }),
    fixture.marker,
  );
});

test("retail fee codecs reject hidden fields, malformed commitments, and lossy quantities", () => {
  assert.throws(() => encodeRetailFeeQuoteRequestV1({ ...fixture.request, exempt: true }));
  assert.throws(() => encodeRetailFeeAssessmentV1({ ...fixture.assessment, disabled: true }));
  assert.throws(() => encodeRetailFeeAssessmentV1({ ...fixture.assessment, intent_hash: [1] }));
  for (const amount of [-1, 0.1, Number.MAX_SAFE_INTEGER + 1, "18446744073709551616"]) {
    assert.throws(() => encodeRetailFeeQuoteRequestV1({
      ...fixture.request,
      transfers: [{ ...fixture.request.transfers[0], amount_minor_units: amount }],
    }));
  }
  assert.throws(() => decodeRetailFeeAssessmentMarkerMessage(fixture.marker + "00"));
  assert.throws(() => decodeRetailFeeAssessmentMarkerMessage(fixture.marker.toUpperCase()));
});
