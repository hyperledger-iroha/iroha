import { test } from "node:test";
import assert from "node:assert/strict";

import { NetworkId } from "../src/networkId.js";
import { ISO_PAYMENT_INTENT } from "./fixtures/isoNativePayment.js";
import { normalizeIntegrationString, parseBooleanEnv, prepareIsoPayments } from "./integrationToriiEnv.js";

test("parseBooleanEnv recognizes disabled integration switches", () => {
  assert.equal(parseBooleanEnv(null), false);
  assert.equal(parseBooleanEnv(""), false);
  assert.equal(parseBooleanEnv("0"), false);
  assert.equal(parseBooleanEnv(" FALSE "), false);
});

test("parseBooleanEnv preserves permissive enabled switches", () => {
  assert.equal(parseBooleanEnv("1"), true);
  assert.equal(parseBooleanEnv("true"), true);
  assert.equal(parseBooleanEnv("enabled"), true);
});

test("normalizeIntegrationString rejects absent and blank values", () => {
  assert.equal(normalizeIntegrationString(null), null);
  assert.equal(normalizeIntegrationString("  "), null);
  assert.equal(normalizeIntegrationString(" value "), "value");
});

const { networkId } = ISO_PAYMENT_INTENT.nexusSettlement;
const payment = {
  ...ISO_PAYMENT_INTENT,
  nexusSettlement: { ...ISO_PAYMENT_INTENT.nexusSettlement, expiresAtHeight: "100" },
  creationDateTime: "2026-02-01T00:00:00Z",
  settlementDate: "2026-02-02",
  instructionId: "instruction",
  amount: { currency: "USD", value: "1.50" },
  instigatingAgent: { bic: "DEUTDEFF" },
  instructedAgent: { bic: "MARKDEFF" },
  debtorAgent: { bic: "DEUTDEFF" },
  creditorAgent: { bic: "MARKDEFF" },
  debtorAccount: { iban: "GB82WEST12345698765432" },
  creditorAccount: { iban: "GB33BUKB20201555555555" },
};
const customer = {
  ...payment,
  messageId: "customer",
  uetr: "123e4567-e89b-42d3-a456-426614174001",
  amount: { currency: "JPY", value: "9" },
};

function prepare(pacs008, pacs009) {
  return prepareIsoPayments({
    IROHA_TORII_INTEGRATION_ISO_PACS008: JSON.stringify(pacs008),
    IROHA_TORII_INTEGRATION_ISO_PACS009: JSON.stringify(pacs009),
  }, networkId);
}

test("ISO filtered runs preserve each selected payment and require missing cases on use", () => {
  const get = prepare({ poll: customer }, { defaultHeaders: payment });
  assert.match(get("PACS008.poll").xml, /<IntrBkSttlmAmt Ccy="JPY">9<\/IntrBkSttlmAmt>/u);
  const { fields, xml } = get("PACS009.defaultHeaders");
  assert.ok(fields.nexusSettlement.networkId.equals(networkId));
  assert.equal(fields.uetr, payment.uetr);
  assert.match(xml, /<IntrBkSttlmAmt Ccy="USD">1\.50<\/IntrBkSttlmAmt>/u);
  assert.match(xml, /<BizMsgIdr>instruction<\/BizMsgIdr>/u);
  assert.throws(() => get("PACS008.wait"), /PACS008\.wait/u);
  assert.throws(() => prepare({ defaultHeaders: customer }), /Invalid ISO payment case/u);
  assert.throws(() => prepare(undefined, { defaultHeaders: customer }), /must omit/u);
});

test("ISO preflight rejects duplicate replay identities across cases and families", () => {
  for (const [override, expected] of [
    [{ uetr: customer.uetr.toUpperCase() }, /duplicates the UETR/u],
    [{ instructionId: customer.messageId }, /duplicates the MsgId/u],
    [{ businessMessageId: customer.messageId }, /duplicates the BizMsgIdr/u],
  ]) {
    assert.throws(() => prepare({ submit: customer }, { wait: { ...payment, ...override } }), expected);
  }
  assert.throws(() => prepare(undefined, { structured: payment, wait: payment }), /duplicates the UETR/u);
});

test("ISO preflight requires explicit money, network, UETR and payment bindings", () => {
  for (const [override, expected] of [
    [{ amount: undefined }, /amount\.value/u],
    [{ amount: { currency: "USD", value: 1.5 } }, /amount\.value/u],
    [{ amount: { value: "1" } }, /amount\.currency/u],
    [{ nexusSettlement: undefined }, /NetworkId/u],
    [{ nexusSettlement: { ...payment.nexusSettlement, networkId: NetworkId.fromBytes(new Uint8Array(32).fill(1)) } }, /operator signing network/u],
    [{ uetr: undefined }, /uetr/u],
    [{ creditorAccount: undefined }, /creditorAccount/u],
    [{ debtorAgent: undefined }, /debtorAgent/u],
  ]) {
    assert.throws(() => prepare({ structured: { ...customer, ...override } }), expected);
  }
});
