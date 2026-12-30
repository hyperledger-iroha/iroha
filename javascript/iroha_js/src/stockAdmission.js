// Copyright 2026 Hyperledger Iroha Contributors
// SPDX-License-Identifier: Apache-2.0

import { Buffer } from "buffer";
import { accountIdBindsSingleKey, singleKeyAccountCurve } from "./accountId.js";
import { blake2b256 } from "./blake2b.js";
import { CurveId } from "./curveRegistry.js";
import { gameHashLiteralV1 } from "./game.js";
import { requireToriiNativeIdentity } from "./nativeAccountInspection.js";
import { networkIdBytes } from "./networkId.js";
import { encodeInspectedStockAdmissionV1 } from "./norito.js";

/**
 * Construct the exact public admission used by native Stock checkpoint signatures.
 * Torii renders the account literals. The caller must still authenticate the
 * roster hash against the selected network and session before accepting a result.
 */
export function encodeStockAdmissionV1({ networkId, baseUrl, sessionId, entrants }) {
  const network = networkIdBytes(networkId, "Stock admission network");
  if (!Array.isArray(entrants) || entrants.length < 2 || entrants.length > 8) {
    throw new RangeError("Stock requires two to eight entrants");
  }
  const byLiteral = new Map(), byCanonical = new Map();
  const participants = [];
  for (const { account, inputKeyHex, car, nativeIdentity } of entrants) {
    const identity = requireToriiNativeIdentity(nativeIdentity, { accountId: account, networkId, baseUrl });
    const canonical = identity.canonicalHex.slice(2);
    const id = Buffer.from(canonical, "hex");
    if (identity.kind !== "single_key" || identity.curveId !== CurveId.MLDSA
        || identity.algorithm !== "ml-dsa" || singleKeyAccountCurve(id) !== CurveId.MLDSA
        || byLiteral.has(account) || byCanonical.has(canonical)) {
      throw new TypeError("Stock requires distinct direct ML-DSA-65 accounts");
    }
    if (typeof inputKeyHex !== "string" || !/^[0-9a-f]{3904}$/u.test(inputKeyHex)
        || !Number.isInteger(car) || car < 0 || car > 5) {
      throw new TypeError("Stock requires a canonical ML-DSA-65 gameplay key and car");
    }
    byLiteral.set(account, id);
    byCanonical.set(canonical, account);
    participants.push({ account, input_key: "ee01a00f" + inputKeyHex.toUpperCase(), application_data: [car] });
  }
  for (const player of participants) {
    const key = Buffer.from(player.input_key.slice(8), "hex");
    for (const id of byLiteral.values()) {
      if (accountIdBindsSingleKey(id, CurveId.MLDSA, key)) {
        throw new TypeError("Stock gameplay keys must be separate from all spending keys");
      }
    }
  }
  const { admissionBytes, commitment } = encodeInspectedStockAdmissionV1(sessionId, participants, byLiteral, byCanonical);
  const digest = blake2b256(Buffer.concat([
    Buffer.from("iroha:game:session:v1\0"), Buffer.from(network), Buffer.from("roster"), commitment,
  ]));
  digest[31] |= 1;
  return Object.freeze({ admissionBytes, rosterHash: gameHashLiteralV1(digest) });
}
