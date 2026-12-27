import { buildPacs008Message, buildPacs009Message, requireIsoPaymentFields } from "../src/isoBridge.js";
import { NetworkId } from "../src/networkId.js";
import { isPlainObject } from "./integrationToriiAssertions.js";

/** Parse the permissive boolean literals used by the live Torii suite. */
export function parseBooleanEnv(value) {
  if (!value) {
    return false;
  }
  const normalized = value.trim().toLowerCase();
  return normalized !== "0" && normalized !== "false";
}

/** Normalize optional string settings without accepting blank values. */
export function normalizeIntegrationString(value) {
  if (typeof value !== "string") {
    return null;
  }
  const trimmed = value.trim();
  return trimmed.length === 0 ? null : trimmed;
}

/** Check all supplied payments before any POST. A filtered run needs only its selected cases. */
export function prepareIsoPayments(environment, operatorNetwork) {
  const payments = new Map();
  const references = new Map();
  for (const [kind, cases, build] of [
    ["pacs.008", ["submit", "poll", "wait", "structured"], buildPacs008Message],
    ["pacs.009", ["submit", "wait", "structured", "defaultHeaders"], buildPacs009Message],
  ]) {
    const family = kind.replace(".", "").toUpperCase();
    const variable = `IROHA_TORII_INTEGRATION_ISO_${family}`;
    const raw = environment[variable];
    if (raw === undefined) continue;
    const entries = JSON.parse(raw);
    if (!isPlainObject(entries)) {
      throw new TypeError(`${variable} must be a JSON object keyed by test case`);
    }
    for (const [name, payment] of Object.entries(entries)) {
      const key = `${family}.${name}`;
      if (!cases.includes(name) || !isPlainObject(payment)) {
        throw new TypeError(`Invalid ISO payment case ${key}`);
      }
      if (
        name === "defaultHeaders" &&
        ["messageId", "businessMessageId", "messageDefinitionId"].some((id) => Object.hasOwn(payment, id))
      ) {
        throw new TypeError(`${key} must omit messageId, businessMessageId and messageDefinitionId`);
      }
      if (typeof payment.amount?.value !== "string") {
        throw new TypeError(`${key} requires an exact decimal string for amount.value`);
      }
      const networkId = NetworkId.parse(payment.nexusSettlement?.networkId);
      const fields = { ...payment, nexusSettlement: { ...payment.nexusSettlement, networkId } };
      requireIsoPaymentFields(fields, kind, operatorNetwork);
      const xml = build(fields);
      const messageId = (fields.messageId ?? fields.instructionId).trim();
      for (const [label, value] of [
        ["UETR", fields.uetr.toLowerCase()],
        ["MsgId", messageId],
        ["BizMsgIdr", (fields.businessMessageId ?? messageId).trim()],
      ]) {
        const reference = `${label}:${value}`;
        if (references.has(reference)) {
          throw new TypeError(`${key} duplicates the ${label} of ${references.get(reference)}`);
        }
        references.set(reference, key);
      }
      payments.set(key, { fields, xml });
    }
  }
  return (key) => {
    if (!payments.has(key)) {
      throw new TypeError(`Supply a retained payment for IROHA_TORII_INTEGRATION_ISO_${key}`);
    }
    return payments.get(key);
  };
}
