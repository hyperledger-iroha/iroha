#!/usr/bin/env node
/**
 * Minimal Nexus App Facade transfer recipe.
 *
 * Run in Node with the SDK's verified native binding installed. The fake
 * Connect/Torii dependencies avoid live wallet or network requests; canonical
 * account validation and transaction encoding still use the native codec.
 */
import { NexusAppClient } from "@iroha/iroha-js/nexus-app";
import { NetworkId } from "@iroha/iroha-js";
import {
  browserSignedTransactionHashHex,
  browserTransactionCodec,
} from "@iroha/iroha-js/transaction-codec";

const accountChainDiscriminant = 369;
const accountId = "testQﾌﾆﾋｽﾊｼNｴmﾓｲbRDﾇﾜｲﾖｦimﾅMｸﾒRﾚVﾚCsQﾇｳobe614mﾈEｶCxﾘqVｳfﾄｱｴｲﾘﾓﾘYEQ51U";
const destinationAccountId = "testQﾌ8gdGﾜ1ﾛﾚﾇ2ﾅeｷMﾎｸEggeJv3ﾇｼmﾐﾏzrJｾiMqﾋbﾛﾐﾕｷﾃﾋﾗヱXekﾁ2E4ｲﾜmJｸX661YE";
const sourceAssetId = `53SSUt68Qn5PdKMMrViDK57X6DG2#${accountId}`;
const networkId = NetworkId.parse(
  "hash:32C903E5B3497E34C2B844EBFE8A39C19E6CF8F95D44C1FFB8BA9DCB42F91149#A2F0",
);
const signingPublicKey = Buffer.from(
  "c050c5637a44fa8629fff3cccce2300cb362a63d99d95fc54145266f4332445a",
  "hex",
);
const walletSignature = Buffer.from(
  "b3133ec472f0366035be10781e2428d5d046afb7a003bb35a18e9787653b79d8be3ed45aecc706b8d35239ea10406bf2bbc5df3f0d3bfcf4323b4e9de984f80b",
  "hex",
);
const signedTransactionHashHex = "0bd7c63ccd1f14af0c7f7aa808601d59bdc1449b3f15207d6e346dd8f8f766cb";

const connectTransport = {
  async startConnect() {
    return {
      sid: "sid-demo-1",
      walletLaunchUri: "iroha://connect?sid=sid-demo-1&role=wallet",
    };
  },
  async awaitApproval(_session) {
    return {
      accountId,
      signingPublicKey,
    };
  },
  async requestSignature(_session, signable) {
    console.log("payload hash:", signable.payloadHashHex);
    return { algorithm: "ed25519", signature: walletSignature };
  },
};

const toriiClient = {
  async submitTransaction(signedTransaction) {
    return {
      accepted: true,
      hashHex: browserSignedTransactionHashHex(signedTransaction, accountChainDiscriminant),
    };
  },
  async waitForTransactionStatus(hashHex) {
    return {
      hash: hashHex,
      status: { kind: "Applied", block_height: 1 },
      diagnostics: [],
      scope: "global",
      resolved_from: "state",
    };
  },
};

const client = new NexusAppClient({
  networkId,
  chainDiscriminant: accountChainDiscriminant,
  connectTransport,
  transactionCodec: browserTransactionCodec,
  toriiClient,
});

const session = await client.startConnect();
const approval = await client.awaitApproval(session);
const receipt = await client.transferWithWallet(approval.session, {
  sourceAssetId,
  quantity: "12.34",
  destinationAccountId,
  feePayment: { payer: "authority", chargeLimits: [] },
  metadata: { purpose: "nexus-app-fixture" },
  creationTimeMs: 1_700_000_000_000,
  ttlMs: 30_000,
  nonce: 7,
});

if (receipt.signedTransactionHashHex !== signedTransactionHashHex) {
  throw new Error("recipe signed transaction hash drifted from the shared fixture");
}
console.log("wallet URI:", session.walletLaunchUri);
console.log("signed transaction hash:", receipt.signedTransactionHashHex);
const finalStatus = receipt.status?.status ?? receipt.status;
console.log("final status:", finalStatus?.kind ?? finalStatus);
