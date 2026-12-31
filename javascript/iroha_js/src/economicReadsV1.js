// Copyright 2026 Hyperledger Iroha Contributors
// SPDX-License-Identifier: Apache-2.0

import { Buffer } from "buffer";
import { CurveId } from "./curveRegistry.js";
import { networkIdBytes } from "./networkId.js";
import {
  BufferReader, COMPACT_LEN_FLAG, decodeNoritoByteArray, encodeAccountIdValue,
  encodeSingleKeyAccountIdValue, readNoritoField, validateNoritoFrame, withNoritoWireLayout,
} from "./noritoValueCodecs.js";
import { rejectType } from "./validationThrow.js";

const RECORDS = "iroha_data_model::governance::economics::reads";
const MAGIC = Buffer.from("NRT0");

/** Check the outer record and its request identities. Preserve the original financial bytes. */
export function checkEconomicReadV1(frame, record, networkId, ids, account) {
  const context = "economic read";
  const { payload, flags } = validateNoritoFrame(frame, {
    context,
    expectedLayout: "current",
    expectedTypeName: `${RECORDS}::${record}`,
    expectedPaddingLength: record === "FacilityReadV1" ? 8 : 0,
    requireNonEmptyPayload: true,
  });
  // Require byte-exact magic even on hosts whose ASCII conversion strips high bits.
  if (!frame.subarray(0, MAGIC.length).equals(MAGIC) || flags !== COMPACT_LEN_FLAG) {
    rejectType("economic read requires compact NRT0 framing");
  }
  return withNoritoWireLayout("current", () => {
    const reader = new BufferReader(payload, context);
    if (!readNoritoField(reader, "network").equals(networkIdBytes(networkId))) {
      rejectType("economic read belongs to another network");
    }
    // A committed height is a u64. Never round it through a JavaScript Number.
    if (readNoritoField(reader, "height").length !== 8) {
      rejectType("economic read has no block height");
    }
    for (const id of ids) {
      const field = readNoritoField(reader, "id");
      if (decodeNoritoByteArray(field, 32, context).toString("hex") !== id) {
        rejectType("economic read describes another record");
      }
    }
    if (record === "OwnParticipationReadV1" || record === "FacilityReadV1") {
      const expected = typeof account === "string"
        ? encodeAccountIdValue(account, context)
        : encodeSingleKeyAccountIdValue(CurveId.ED25519, account, context);
      if (!readNoritoField(reader, "account").equals(expected)) {
        rejectType("economic read belongs to another account");
      }
    }
    // The aggregate participation read has separate report and refusal fields.
    const fields = record === "ParticipationReadV1" ? ["report", "refusal"] : ["result"];
    for (const field of fields) {
      if (readNoritoField(reader, field).length === 0) rejectType(`economic read has an empty ${field}`);
    }
    if (record === "FacilityReadV1" && readNoritoField(reader, "claimable").length !== 8) {
      rejectType("economic read requires a u64 claimable balance");
    }
    reader.assertEof();
    return frame;
  }, flags);
}
