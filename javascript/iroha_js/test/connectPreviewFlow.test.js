import { test } from "node:test";
import assert from "node:assert/strict";
import { Buffer } from "node:buffer";
import { ml_kem768 } from "@noble/post-quantum/ml-kem.js";
import { bootstrapConnectPreviewSession } from "../src/connectPreviewFlow.js";
import { NetworkId } from "../src/networkId.js";

function testNetworkId() {
  const bytes = new Uint8Array(32).fill(0x41);
  bytes[31] |= 1;
  return NetworkId.fromBytes(bytes);
}

class FakeToriiClient {
  constructor(response = {}) {
    this.response = {
      sid: "0x00",
      wallet_uri: "iroha://connect?sid=AA&role=wallet&token=token-wallet",
      app_uri: "iroha://connect?sid=AA&role=app&token=token-app",
      token_app: "token-app",
      token_wallet: "token-wallet",
      token_management: "management-token",
      token_relay: "relay-token",
      extra: {},
      raw: {},
      ...response,
    };
    this.calls = [];
  }

  async createConnectSession(payload) {
    this.calls.push(payload);
    return {
      ...this.response,
      sid: payload.sid,
      network_id: payload.networkId,
      app_pk: Buffer.from(payload.appPublicKey).toString("base64url"),
      nonce: Buffer.from(payload.nonce).toString("base64url"),
    };
  }
}

function fixedPreviewOptions(overrides = {}) {
  const { publicKey, secretKey } = ml_kem768.keygen(new Uint8Array(64).fill(0x33));
  return {
    networkId: testNetworkId(),
    node: "torii.devnet.example",
    nonce: Buffer.alloc(16, 0x11),
    appKeyPair: { publicKey, privateKey: secretKey },
    ...overrides,
  };
}

test("bootstrapConnectPreviewSession registers by default", async () => {
  const client = new FakeToriiClient({
    token_app: "app-token",
    token_wallet: "wallet-token",
  });
  const result = await bootstrapConnectPreviewSession(
    client,
    fixedPreviewOptions(),
  );
  assert.match(result.preview.sidBase64Url, /^[A-Za-z0-9_-]+$/);
  assert.equal(result.preview.sidBase64Url.includes("="), false);
  assert.match(result.preview.walletUri, /role=wallet/);
  assert.match(result.preview.appUri, /role=app/);
  assert.doesNotMatch(result.preview.appUri, /connect\/app/);
  assert.equal(result.session?.token_app, "app-token");
  assert.equal(result.tokens?.wallet, "wallet-token");
  assert.equal(result.tokens?.management, "management-token");
  assert.equal(result.tokens?.relay, "relay-token");
  assert.equal(client.calls.length, 1);
  assert.equal(client.calls[0].sid, result.preview.sidBase64Url);
  assert.equal(client.calls[0].networkId, result.preview.networkId);
  assert.equal(client.calls[0].node, "torii.devnet.example");
  assert.deepEqual(client.calls[0].appPublicKey, result.preview.appKeyPair.publicKey);
  assert.deepEqual(client.calls[0].nonce, result.preview.nonce);
});

test("bootstrapConnectPreviewSession honours overrides and can skip registration", async () => {
  const client = new FakeToriiClient();
  const result = await bootstrapConnectPreviewSession(client, {
    ...fixedPreviewOptions({ node: null }),
    register: false,
    sessionOptions: { node: "torii.override" },
  });
  assert.match(result.preview.sidBase64Url, /^[A-Za-z0-9_-]+$/);
  assert.equal(result.session, null);
  assert.equal(result.tokens, null);
  assert.equal(client.calls.length, 0);

  const registered = await bootstrapConnectPreviewSession(client, {
    ...fixedPreviewOptions({ node: null }),
    sessionOptions: { node: "torii.override" },
  });
  assert.equal(client.calls.length, 1);
  assert.equal(client.calls[0].node, "torii.override");
  assert.equal(registered.session?.sid, registered.preview.sidBase64Url);
});
