// Copyright 2026 Hyperledger Iroha Contributors
// SPDX-License-Identifier: Apache-2.0

import { Buffer } from "buffer";
import { defaultNativeRuntime, resolveNativeRuntimeBinding } from "./nativeRuntime.js";

const MAX_RESPONSE_BYTES = 8 * 1024 * 1024;
const MAX_SESSION_BYTES = 4 * 1024 * 1024;

/** @internal Bind the production facade to the verified native runtime. */
export function createStockSessionEncoderV1(runtime) {
  return function canonicalStockSessionV1(recordJson, networkPrefix) {
    if (typeof recordJson !== "string" || recordJson.length === 0 ||
        recordJson.length > MAX_RESPONSE_BYTES || !recordJson.isWellFormed() ||
        Buffer.byteLength(recordJson, "utf8") > MAX_RESPONSE_BYTES) {
      throw new TypeError("Stock session requires 1..8388608 bytes of well-formed UTF-8 response text");
    }
    if (!Number.isInteger(networkPrefix) || networkPrefix < 0 || networkPrefix > 65535) {
      throw new RangeError("Stock networkPrefix must be a u16");
    }
    const native = resolveNativeRuntimeBinding(runtime);
    if (typeof native.canonicalStockSessionV1 !== "function") {
      throw new Error("Stock session native codec is unavailable");
    }
    // Preserve every token, including u64 values beyond Number.MAX_SAFE_INTEGER.
    const record = native.canonicalStockSessionV1(recordJson, networkPrefix);
    if (!(record instanceof Uint8Array) || record.byteLength === 0 || record.byteLength > MAX_SESSION_BYTES) {
      throw new TypeError("Stock native codec returned invalid session bytes");
    }
    return Uint8Array.from(record);
  };
}

/**
 * Encode the raw text from /v1/games/sessions/{session_id} as a candidate native
 * session record. Canonical encoding does not attest finality or freshness.
 */
export const canonicalStockSessionV1 = /* @__PURE__ */ createStockSessionEncoderV1(defaultNativeRuntime);
