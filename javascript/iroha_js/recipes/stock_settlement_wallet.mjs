// Copyright 2026 Hyperledger Iroha Contributors
// SPDX-License-Identifier: Apache-2.0

/** Integration example for the wallet's isolated desktop renderer. */
import { NetworkId } from "@iroha/iroha-js/browser";
import { approveStockClaimInWalletV1, approveStockSettlementInWalletV1 } from "@iroha/iroha-js/stock-settlement";

/**
 * All arguments come from the wallet. The native process holds a pending
 * Connect request, binds the sender and account, and owns all private keys.
 * Its signing method must check the digest against its stored request, repeat
 * the source and consent checks, and consume that pending request exactly once.
 * The renderer gets no general-purpose signing API.
 *
 * Use the same SDK instance for the wallet's ToriiBrowserClient and this
 * module so the opaque account inspection stays in one JavaScript realm.
 */
async function pending(nativeWallet, trustedToriiClient, requestId, operation) {
  const request = await nativeWallet.pendingStockRequest(requestId);
  if (request.operation !== operation) throw new Error("Pending Stock operation changed");
  const { payloadBytes, networkPrefix, authority, signingPublicKey, sessionId,
    xorAssetDefinition, maxFee, baseUrl } = request;
  const networkId = NetworkId.parse(request.networkId);
  const nativeIdentity = await trustedToriiClient.inspectAccountIdentity(authority);
  // The requester's only contribution is payloadBytes. Every pin below must
  // come from local wallet policy, authenticated session state or user selection.
  const pins = {
    networkId, networkPrefix, authority, signingPublicKey, sessionId,
    xorAssetDefinition, maxFee, baseUrl, nativeIdentity,
  };
  const wallet = {
    isCurrent: () => nativeWallet.isCurrentStockRequest(requestId),
    readFinalizedSession: selection => nativeWallet.finalizedStockSession(requestId, selection),
    signTransactionHash: ({ review }) =>
      nativeWallet.approvePendingStockHash(requestId, review.payloadHashHex),
  };
  return { request, payloadBytes, pins, wallet };
}

export async function approvePendingStockRequest(nativeWallet, trustedToriiClient, requestId) {
  const { payloadBytes, pins, wallet } = await pending(
    nativeWallet, trustedToriiClient, requestId, "SettleStockSessionV1",
  );
  return approveStockSettlementInWalletV1(payloadBytes, pins, {
    ...wallet, verifySettlement: input => nativeWallet.verifyStockSettlement(requestId, input),
  });
}

/** A separate prompt for a new pending request, after the award has finalized. */
export async function approvePendingStockClaim(nativeWallet, trustedToriiClient, requestId) {
  const { request, payloadBytes, pins, wallet } = await pending(
    nativeWallet, trustedToriiClient, requestId, "ClaimGamePayoutV1",
  );
  const { owner, amount, slot, revision } = request;
  const payoutIdentity = await trustedToriiClient.inspectAccountIdentity(owner);
  return approveStockClaimInWalletV1(payloadBytes, {
    ...pins, owner, amount, slot, revision, payoutIdentity,
  }, {
    ...wallet, verifyClaim: input => nativeWallet.verifyStockClaim(requestId, input),
  });
}
