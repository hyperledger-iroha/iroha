"use strict";

/**
 * Torii's account `controller` read (`specs/account_id_commitment.md`
 * sections 6.3 and 7.1). Account reads (`POST /v1/accounts/inspect`,
 * `/v1/accounts` rows, `GET /v1/accounts/{id}` and the Explorer account
 * routes) carry exactly one of `{status: "recorded", record}`,
 * `{status: "absent"}` or `{status: "too_large"}`, never `null`. `record` is
 * the `AccountController` JSON (`{kind: "Single" | "Multisig", payload}`) and
 * passes through as given: Rust owns its codec. `too_large` means the record
 * is read with the `FindAccountController` query.
 */

const RECORD_KINDS = Object.freeze({ Single: "single_key", Multisig: "multisig" });

function closedRecord(value, keys, label) {
  if (!value || typeof value !== "object" || Array.isArray(value)
      || ![Object.prototype, null].includes(Object.getPrototypeOf(value))) {
    throw new TypeError(`${label} must be a plain closed record`);
  }
  const descriptors = Object.getOwnPropertyDescriptors(value);
  if (Reflect.ownKeys(value).length !== keys.length
      || keys.some((key) => !descriptors[key] || !("value" in descriptors[key]))) {
    throw new TypeError(`${label} has unexpected fields`);
  }
  return value;
}

/**
 * Validate one controller read; any other status or field is refused.
 *
 * @param {unknown} value
 * @param {string} [label]
 * @returns {{status: "recorded", record: {kind: "Single" | "Multisig", payload: unknown}}
 *   | {status: "absent"} | {status: "too_large"}} the same object
 */
export function normalizeAccountControllerRead(value, label = "account controller") {
  const status = value !== null && typeof value === "object"
    ? Object.getOwnPropertyDescriptor(value, "status")?.value
    : undefined;
  if (status === "absent" || status === "too_large") {
    return closedRecord(value, ["status"], label);
  }
  if (status !== "recorded") {
    throw new TypeError(`${label}.status must be recorded, absent or too_large`);
  }
  closedRecord(value, ["status", "record"], label);
  const record = closedRecord(value.record, ["kind", "payload"], `${label}.record`);
  if (!Object.hasOwn(RECORD_KINDS, record.kind)
      || (record.kind === "Single"
        ? typeof record.payload !== "string" || !record.payload
        : record.payload === null || typeof record.payload !== "object" || Array.isArray(record.payload))) {
    throw new TypeError(`${label}.record must be a Single or Multisig account controller`);
  }
  return value;
}

/**
 * The account class (`single_key` or `multisig`) a recorded controller
 * belongs to, or `undefined` when nothing is recorded.
 *
 * @param {ReturnType<typeof normalizeAccountControllerRead>} read
 * @returns {"single_key" | "multisig" | undefined}
 */
export function accountControllerReadKind(read) {
  return read.status === "recorded" ? RECORD_KINDS[read.record.kind] : undefined;
}

/**
 * Require the `controller` of a complete account row or account read and
 * return the row unchanged. Projected rows (`select`) are not passed here.
 *
 * @template T
 * @param {T} row
 * @param {string} label
 * @returns {T}
 */
export function requireAccountRowController(row, label) {
  if (!row || typeof row !== "object" || Array.isArray(row)
      || !Object.hasOwn(row, "controller")) {
    throw new TypeError(`${label} must carry a controller`);
  }
  normalizeAccountControllerRead(row.controller, `${label}.controller`);
  return row;
}
