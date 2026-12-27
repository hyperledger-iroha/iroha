/** Canonical public statement of a private Kaigi proof. */
import { Buffer } from "buffer";
import { canonicalizeDomainId } from "./domainId.js";
import {
  COMPACT_LEN_FLAG,
  encodeAccountIdValue,
  encodeNameValue,
  encodeNoritoField,
  frameNoritoPayload,
  schemaHashForTypeName,
  u32ToLittleEndianBuffer,
  u64ToLittleEndianBuffer,
  withNoritoCompactLengths,
} from "./noritoValueCodecs.js";

const SCHEMA = "iroha_core_zk::kaigi_client_v1::KaigiStatementV1";
const ACTION_TAGS = Object.freeze({ hostCreate: 0, join: 1, leave: 2, hostEnd: 3, usage: 4 });

const struct = (...payloads) => Buffer.concat(payloads.map(encodeNoritoField));

function domainIdPayload(value) {
  const [name, dataspace] = canonicalizeDomainId(value, "callId.domainId").split(".");
  return struct(
    encodeNameValue(name, "callId.domainId"),
    encodeNameValue(dataspace, "callId.domainId"),
  );
}

function actionFields(statement) {
  const member = () => [
    encodeAccountIdValue(statement.subjectId, "subjectId"),
    u64ToLittleEndianBuffer(statement.participationSequence),
  ];
  switch (statement.action) {
    case "hostCreate":
      return [];
    case "join":
      return member();
    case "leave":
      return [...member(), statement.commitment];
    case "hostEnd":
      return [statement.preRosterRoot, statement.commitment];
    default:
      return [
        statement.preRosterRoot,
        u32ToLittleEndianBuffer(statement.segmentIndex),
        u64ToLittleEndianBuffer(statement.durationMs),
        u64ToLittleEndianBuffer(statement.billedGas),
        statement.commitment,
      ];
  }
}

/**
 * Encode the `KaigiStatementV1` frame of one action from validated fields.
 * The native verifier decodes it canonically and refuses any other encoding.
 */
export function encodeKaigiStatementV1(statement) {
  return withNoritoCompactLengths(() => {
    const payload = struct(
      statement.network,
      struct(domainIdPayload(statement.domainId), encodeNameValue(statement.callName, "callId.callName")),
      encodeAccountIdValue(statement.hostId, "hostId"),
      Buffer.concat([
        u32ToLittleEndianBuffer(ACTION_TAGS[statement.action]),
        struct(...actionFields(statement)),
      ]),
    );
    return frameNoritoPayload(payload, schemaHashForTypeName(SCHEMA), COMPACT_LEN_FLAG);
  });
}
