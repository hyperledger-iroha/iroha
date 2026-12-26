// Copyright 2026 Hyperledger Iroha Contributors
// SPDX-License-Identifier: Apache-2.0

/** Offline relayer example. Accept a saved Torii response and independently selected terms. */
import { buildGameInstructionV1 } from "@iroha/iroha-js/game";
import { canonicalStockSessionV1, deriveStockSettlementV1 } from "@iroha/iroha-js/stock-settlement";
import {
  browserTransactionPayloadHashHex,
  buildBrowserInstructionTransactionPayload,
} from "@iroha/iroha-js/transaction-codec";

/**
 * Use a NetworkId from the SDK and the exact response text from
 * GET /v1/games/sessions/{session_id}. The wallet must independently obtain
 * a finalized record and review the single instruction, fee cap and expiry.
 */
export function prepareStockRelay({
  recordJson, networkId, networkPrefix, sessionId, authority, xorAssetDefinition, maxFee, creationTimeMs,
}) {
  const candidate = canonicalStockSessionV1(recordJson, networkPrefix);
  const settlement = deriveStockSettlementV1(candidate, networkPrefix);
  if (settlement.session_id !== sessionId || settlement.proof.statement.network_id !== networkId.toString()) {
    throw new Error("Stock settlement differs from the selected network or session");
  }
  const payloadBytes = buildBrowserInstructionTransactionPayload({
    networkId, networkPrefix, authority, creationTimeMs, ttlMs: 60_000,
    instructions: [buildGameInstructionV1("SettleStockSessionV1", settlement)],
    feePayment: {
      payer: "authority",
      chargeLimits: [{ kind: "nexus", assetDefinitionId: xorAssetDefinition, maxAmount: maxFee }],
    },
  });
  const payloadHashHex = browserTransactionPayloadHashHex(payloadBytes, networkPrefix);
  return { payloadBytes, payloadHashHex };
}
