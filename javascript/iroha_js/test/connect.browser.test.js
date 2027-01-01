import assert from "node:assert/strict";
import { createHash } from "node:crypto";
import { build } from "esbuild";
import test from "node:test";
import { readFileSync } from "node:fs";
import { ml_kem768 } from "@noble/post-quantum/ml-kem.js";
import { ml_dsa65 } from "@noble/post-quantum/ml-dsa.js";
import { ed25519 } from "@noble/curves/ed25519.js";
import { chacha20poly1305 } from "@noble/ciphers/chacha.js";
import { blake2b } from "@noble/hashes/blake2.js";
import { hkdf } from "@noble/hashes/hkdf.js";
import { sha512 } from "@noble/hashes/sha2.js";
import { sha256 } from "@noble/hashes/sha2.js";

import {
  ConnectApprovalRejectedError,
  ConnectSessionClosedError,
  ConnectSignRequestError,
  CONNECT_SIGN_REQUEST_TX_FRAME_OVERHEAD_V1,
  validateConnectTransactionTransportStatus,
  NetworkId,
  TORII_CANONICAL_REQUEST_DOMAIN_TAG,
  buildConnectTokenProtocol,
  buildOffchainSigningMessageV1,
  offchainPurposeForConnectRawTag,
  buildConnectWebSocketUrl,
  createConnectAppSession,
  createConnectPairingSession,
  createConnectCanonicalRequestAuth,
  createConnectSessionPreview,
  deleteConnectSession,
  openConnectWebSocket,
  registerConnectSession,
  resolveConnectLaunchUri,
  resolveConnectLaunchUriForProtocol,
  resolveConnectQrUri,
  rewriteConnectUriProtocol,
  toBase64Url,
  toHex,
} from "../src/connect.browser.js";
import { AccountAddress } from "../src/address.js";
import { getCurveEntryByAlgorithm } from "../src/curveRegistry.js";
import { inspectToriiAccountIdentityViaNativeTransport } from "../src/nativeAccountInspection.js";
import {
  buildCanonicalJsonRequest,
  canonicalRequestSignatureMessage,
} from "../src/canonicalRequest.js";
import { NexusAppClient } from "../src/nexusApp.js";

const connectVectors = JSON.parse(
  readFileSync(new URL("../../../fixtures/connect/session_vectors.json", import.meta.url), "utf8"),
);

class RecordingWebSocket {
  constructor(url, protocols) {
    this.url = url;
    this.protocols = protocols;
    this.sent = [];
    this.closeCalls = 0;
    this.listeners = new Map();
    this.readyState = 0;
    RecordingWebSocket.instances.push(this);
  }

  addEventListener(name, handler) {
    const handlers = this.listeners.get(name) ?? [];
    handlers.push(handler);
    this.listeners.set(name, handlers);
  }

  send(data) {
    this.sent.push(Buffer.from(data));
  }

  open() {
    this.readyState = 1;
    this.emit("open", {});
  }

  receive(data) {
    this.emit("message", { data });
  }

  triggerError() {
    this.emit("error", {});
  }

  close() {
    this.closeCalls += 1;
    this.readyState = 3;
    this.emit("close", {});
  }

  emit(name, payload) {
    for (const handler of this.listeners.get(name) ?? []) {
      handler(payload);
    }
  }
}
RecordingWebSocket.instances = [];
RecordingWebSocket.OPEN = 1;

const encoder = new TextEncoder();
const CONNECT_SALT_PREFIX = encoder.encode("iroha-connect|salt|ml-kem-768|");
const CONNECT_AAD_PREFIX = encoder.encode("connect:v1");
const CONNECT_K_APP = encoder.encode("iroha-connect|k_app");
const CONNECT_K_WALLET = encoder.encode("iroha-connect|k_wallet");
const APPROVE_DOMAIN = encoder.encode("iroha-connect|approve|v1");
const RELAY_AUTH_DOMAIN = encoder.encode("iroha-connect|relay-auth|v1");
const CONNECT_ENVELOPE_TYPE_NAME = "iroha_torii_shared::connect::EnvelopeV1";
const CANONICAL_NETWORK_ID = NetworkId.fromBytes(Buffer.alloc(32, 0xa5));
const REGISTER_TOKEN_APP = "A".repeat(43);
const REGISTER_TOKEN_WALLET = "B".repeat(43);
const REGISTER_TOKEN_MANAGEMENT = "C".repeat(43);
const REGISTER_TOKEN_RELAY = "D".repeat(43);

function u16(value) {
  const out = Buffer.alloc(2);
  out.writeUInt16LE(value, 0);
  return out;
}

function u32(value) {
  const out = Buffer.alloc(4);
  out.writeUInt32LE(value, 0);
  return out;
}

function u64(value) {
  const out = Buffer.alloc(8);
  out.writeBigUInt64LE(BigInt(value), 0);
  return out;
}

function lenPrefixed(bytes) {
  return Buffer.concat([u64(bytes.length), Buffer.from(bytes)]);
}

function encodeString(value) {
  return lenPrefixed(Buffer.from(value, "utf8"));
}

function encodeBytes(value) {
  return lenPrefixed(Buffer.from(value));
}

function encodeStruct(fields) {
  return Buffer.concat(fields.map((field) => lenPrefixed(field)));
}

function encodeDir(value) {
  return u32(value);
}

function encodeRole(value) {
  return u32(value);
}

/** The maintained desktop wallet's compact encrypted layout: one algorithm byte and packed bytes. */
function encodeCompactWalletSignature(signature) {
  return encodeStruct([Buffer.from([signature.algorithm]), encodeBytes(signature.signature)]);
}

/** Native element-framed bytes: one u64-length-prefixed element per byte. */
function elementFramed(bytes) {
  return Buffer.concat(Array.from(Buffer.from(bytes), (byte) => Buffer.concat([u64(1), Buffer.from([byte])])));
}

/**
 * Canonical `WalletSignatureV1`, as Torii's Rust codec writes it in plain approvals and in
 * encrypted sign results: u32 algorithm + u64 count + element-framed bytes.
 */
function encodeRelayWalletSignature(signature) {
  return encodeStruct([
    u32(signature.algorithm),
    Buffer.concat([u64(signature.signature.length), elementFramed(signature.signature)]),
  ]);
}

function taggedApproveField(tag, value) {
  const tagBytes = Buffer.from(tag, "utf8");
  return Buffer.concat([u16(tagBytes.length), tagBytes, u64(value.length), Buffer.from(value)]);
}

function relayAuthHash(preview, relayToken) {
  return Buffer.from(sha256(Buffer.concat([
    Buffer.from(RELAY_AUTH_DOMAIN),
    Buffer.from(preview.sidBytes),
    Buffer.from(relayToken, "utf8"),
  ])));
}

function tokenAuthHash(kind, sidBytes, token) {
  return Buffer.from(sha256(Buffer.concat([
    Buffer.from("iroha-connect|token-auth|v1", "utf8"),
    Buffer.from(kind, "utf8"),
    Buffer.from(sidBytes),
    Buffer.from(token, "utf8"),
  ])));
}

test("Connect session vector fixture matches browser crypto helpers", () => {
  const networkId = NetworkId.parse(connectVectors.network_id);
  assert.equal(Buffer.from(networkId.toBytes()).toString("hex"), connectVectors.network_id_hex);
  const appPublicKey = Buffer.from(connectVectors.app_pk_hex, "hex");
  const nonce = Buffer.from(connectVectors.nonce_hex, "hex");
  const sidBytes = Buffer.from(connectVectors.sid_hex, "hex");
  assert.equal(
    Buffer.from(blake2b(Buffer.concat([
      Buffer.from("iroha-connect|sid|ml-kem-768|", "utf8"),
      Buffer.from(networkId.toBytes()),
      appPublicKey,
      nonce,
    ]), { dkLen: 32 })).toString("hex"),
    connectVectors.sid_hex,
  );
  const preview = {
    networkId,
    sidBytes,
    appKeyPair: { publicKey: appPublicKey },
  };
  assert.equal(
    relayAuthHash(preview, connectVectors.tokens.relay).toString("hex"),
    connectVectors.relay_auth_hash_hex,
  );
  assert.equal(
    tokenAuthHash("app", sidBytes, connectVectors.tokens.app).toString("hex"),
    connectVectors.token_hashes.app,
  );
  assert.equal(
    tokenAuthHash("wallet", sidBytes, connectVectors.tokens.wallet).toString("hex"),
    connectVectors.token_hashes.wallet,
  );
  assert.equal(
    tokenAuthHash("management", sidBytes, connectVectors.tokens.management).toString("hex"),
    connectVectors.token_hashes.management,
  );
  const approval = connectVectors.approval;
  const key = { wireTag: 4, publicKey: Buffer.from(approval.account_public_key_hex, "hex") };
  assert.equal(canonicalPublicKeyFrame(key).toString("hex"), approval.account_public_key_frame_hex);
  const preimage = approvalPreimage(
    preview,
    Buffer.from(approval.wallet_ct_hex, "hex"),
    approval.account_id,
    connectVectors.tokens.relay,
    key,
  );
  assert.equal(preimage.toString("hex"), approval.approve_preimage_hex);
  assert.equal(
    ml_dsa65.verify(
      Buffer.from(approval.signature_hex, "hex"),
      preimage,
      key.publicKey,
    ),
    true,
  );
});

test("Connect rejects a substituted preview or relay SID before opening a socket", () => {
  const preview = makePreview();
  const registered = { sid: preview.sidBase64Url, token_app: "app", token_relay: "relay" };
  const options = { preview, session: registered, baseUrl: preview.node, webSocketImpl: RecordingWebSocket };
  const count = RecordingWebSocket.instances.length;
  assert.throws(() => createConnectAppSession({ ...options, preview: { ...preview, nonce: new Uint8Array(16).fill(99) } }), /preview SID/);
  assert.throws(() => createConnectAppSession({ ...options, session: { ...registered, sid: "different" } }), /session SID/);
  assert.equal(RecordingWebSocket.instances.length, count);
});

function approvalPreimage(preview, walletCiphertext, accountId, relayToken, accountPublicKey) {
  const constraints = encodeStruct([Buffer.from(preview.networkId.toBytes())]);
  return Buffer.concat([
    taggedApproveField("domain", APPROVE_DOMAIN),
    taggedApproveField("kem", encoder.encode("ml-kem-768")),
    taggedApproveField("network_id", preview.networkId.toBytes()),
    taggedApproveField("constraints", blake2b(constraints, { dkLen: 32 })),
    taggedApproveField("sid", preview.sidBytes),
    taggedApproveField("app_pk", preview.appKeyPair.publicKey),
    taggedApproveField("wallet_ct", walletCiphertext),
    taggedApproveField("account_id", Buffer.from(accountId, "utf8")),
    taggedApproveField("account_public_key", canonicalPublicKeyFrame(accountPublicKey)),
    taggedApproveField("relay_auth", relayAuthHash(preview, relayToken)),
  ]);
}

function encodeApproveControlWithSignature(
  walletCiphertext,
  accountId,
  accountPublicKey,
  signature,
  encodeSignature = encodeRelayWalletSignature,
  signatureAlgorithm = 0,
) {
  const body = encodeStruct([
    Buffer.from(walletCiphertext),
    encodeString(accountId),
    encodeApprovePublicKey(accountPublicKey),
    Buffer.from([0]),
    Buffer.from([0]),
    encodeSignature({
      algorithm: signatureAlgorithm,
      signature,
    }),
  ]);
  return Buffer.concat([u32(1), u64(body.length), body]);
}

function encodeApproveControl(preview, walletCiphertext, accountId, accountPrivateKey, relayToken, accountPublicKey = ed25519.getPublicKey(accountPrivateKey)) {
  return encodeApproveControlWithSignature(
    walletCiphertext,
    accountId,
    accountPublicKey,
    ed25519.sign(
      approvalPreimage(preview, walletCiphertext, accountId, relayToken, accountPublicKey),
      accountPrivateKey,
    ),
  );
}

function mixedTorsionSignature(message, privateKey) {
  const extended = ed25519.utils.getExtendedPublicKey(privateKey);
  const Point = ed25519.Point;
  const orderTwoTorsion = Point.fromHex(
    "ecffffffffffffffffffffffffffffffffffffffffffffffffffffffffffff7f",
  );
  const scalarFromDigest = (digest) => {
    let scalar = 0n;
    for (let index = digest.length - 1; index >= 0; index -= 1) {
      scalar = (scalar << 8n) | BigInt(digest[index]);
    }
    return scalar % ed25519.Point.Fn.ORDER;
  };
  const hashToScalar = (...parts) => scalarFromDigest(
    createHash("sha512")
      .update(Buffer.concat(parts.map((part) => Buffer.from(part))))
      .digest(),
  );
  const nonce = hashToScalar(extended.prefix, message);
  const encodedNonce = Buffer.from(
    Point.BASE.multiply(nonce).add(orderTwoTorsion).toBytes(),
  );
  const challenge = hashToScalar(encodedNonce, extended.point.toBytes(), message);
  let response = (nonce + challenge * extended.scalar) % ed25519.Point.Fn.ORDER;
  const encodedResponse = Buffer.alloc(32);
  for (let index = 0; index < encodedResponse.length; index += 1) {
    encodedResponse[index] = Number(response & 0xffn);
    response >>= 8n;
  }
  return Buffer.concat([encodedNonce, encodedResponse]);
}

function encodeRejectControl(codeId, reason, code = 401) {
  const body = encodeStruct([
    u16(code),
    encodeString(codeId),
    encodeString(reason),
  ]);
  return Buffer.concat([u32(2), u64(body.length), body]);
}

function encodeFrame({ sidBytes, dir, seq, kind }) {
  return encodeStruct([elementFramed(sidBytes), encodeDir(dir), u64(seq), kind]);
}

function encodeControlFrame({ sidBytes, dir, seq, control }) {
  return encodeFrame({
    sidBytes,
    dir,
    seq,
    kind: Buffer.concat([u32(0), u64(control.length), control]),
  });
}

function noritoSchemaHash(typeName) {
  return Buffer.from(sha256(Buffer.concat([
    Buffer.from("norito:v1:type-name\0", "utf8"),
    Buffer.from(typeName, "utf8"),
  ]))).subarray(0, 16);
}

function crc64Table() {
  const poly = 0xc96c5795d7870f42n;
  const table = new Array(256);
  for (let byte = 0; byte < 256; byte += 1) {
    let crc = BigInt(byte);
    for (let bit = 0; bit < 8; bit += 1) {
      crc = (crc & 1n) === 1n ? (crc >> 1n) ^ poly : crc >> 1n;
    }
    table[byte] = BigInt.asUintN(64, crc);
  }
  return table;
}

const CRC64_TABLE = crc64Table();

function crc64Ecma(bytes) {
  let crc = (1n << 64n) - 1n;
  for (const byte of bytes) {
    const index = Number((crc ^ BigInt(byte)) & 0xffn);
    crc = CRC64_TABLE[index] ^ (crc >> 8n);
  }
  return BigInt.asUintN(64, crc ^ ((1n << 64n) - 1n));
}

function frameNorito(typeName, payload, flags = 0) {
  return Buffer.concat([
    Buffer.from("NRT0", "ascii"),
    Buffer.from([0, 0]),
    noritoSchemaHash(typeName),
    Buffer.from([0]),
    u64(payload.length),
    u64(crc64Ecma(payload)),
    Buffer.from([flags]),
    payload,
  ]);
}

// An Approve key (specs/account_id_commitment.md section 6.4) as
// `{ wireTag, publicKey }`: the `Algorithm` wire tag and the key bytes. A bare
// byte array is an Ed25519 key (wire tag 0).
function approveKey(key) {
  return key instanceof Uint8Array ? { wireTag: 0, publicKey: key } : key;
}

/** The Connect frame field: a Norito `PublicKey`, a `ConstVec<u8>` with u64-framed elements. */
function encodeApprovePublicKey(key) {
  const { wireTag, publicKey } = approveKey(key);
  const elements = Buffer.concat([Buffer.of(wireTag), Buffer.from(publicKey)]);
  return Buffer.concat([u64(elements.length), elementFramed(elements)]);
}

/**
 * `norito::encode_canonical(&PublicKey)`: the 40-byte header with the
 * COMPACT_LEN flag (0x02), then a u64 count and each byte behind a one-byte
 * varint length.
 */
function canonicalPublicKeyFrame(key) {
  const { wireTag, publicKey } = approveKey(key);
  const elements = Buffer.concat([Buffer.of(wireTag), Buffer.from(publicKey)]);
  const payload = Buffer.concat([u64(elements.length), ...[...elements].map((byte) => Buffer.of(1, byte))]);
  return frameNorito("iroha_crypto::PublicKey", payload, 0x02);
}

function transactionDigest(bytes) {
  const digest = blake2b(bytes, { dkLen: 32 });
  digest[31] |= 1;
  return digest;
}

function deriveKeys(preview, walletPrivateKey) {
  const { sharedSecret: sessionKey } = ml_kem768.encapsulate(preview.appKeyPair.publicKey, walletPrivateKey);
  const salt = blake2b(Buffer.concat([CONNECT_SALT_PREFIX, Buffer.from(preview.sidBytes)]), { dkLen: 32 });
  return {
    appKey: hkdf(sha256, sessionKey, salt, CONNECT_K_APP, 32),
    walletKey: hkdf(sha256, sessionKey, salt, CONNECT_K_WALLET, 32),
  };
}

function aad(preview, dir, seq) {
  return Buffer.concat([
    CONNECT_AAD_PREFIX,
    Buffer.from(preview.sidBytes),
    Buffer.from([dir]),
    u64(seq),
    Buffer.from([1]),
  ]);
}

function nonce(seq) {
  return Buffer.concat([Buffer.alloc(4), u64(seq)]);
}

function encodeSignResultOk(preview, keys, seq, signature, algorithm = 0, encodeSignature = encodeRelayWalletSignature) {
  const payload = Buffer.concat([
    u32(3),
    lenPrefixed(
      encodeSignature({
        algorithm,
        signature,
      }),
    ),
  ]);
  const envelope = frameNorito(CONNECT_ENVELOPE_TYPE_NAME, encodeStruct([u64(seq), payload]));
  const ciphertext = Buffer.from(
    chacha20poly1305(keys.walletKey, nonce(seq), aad(preview, 1, seq)).encrypt(envelope),
  );
  const cipherStruct = encodeStruct([encodeDir(1), encodeBytes(ciphertext)]);
  return encodeFrame({
    sidBytes: preview.sidBytes,
    dir: 1,
    seq,
    kind: Buffer.concat([u32(1), u64(cipherStruct.length), cipherStruct]),
  });
}

function encodeSignResultErr(preview, keys, seq, code, message) {
  const payload = Buffer.concat([
    u32(4),
    lenPrefixed(encodeString(code)),
    lenPrefixed(encodeString(message)),
  ]);
  const envelope = frameNorito(CONNECT_ENVELOPE_TYPE_NAME, encodeStruct([u64(seq), payload]));
  const ciphertext = Buffer.from(
    chacha20poly1305(keys.walletKey, nonce(seq), aad(preview, 1, seq)).encrypt(envelope),
  );
  const cipherStruct = encodeStruct([encodeDir(1), encodeBytes(ciphertext)]);
  return encodeFrame({
    sidBytes: preview.sidBytes,
    dir: 1,
    seq,
    kind: Buffer.concat([u32(1), u64(cipherStruct.length), cipherStruct]),
  });
}

function encodeEncryptedClose(preview, keys, seq, reason) {
  const control = Buffer.concat([
    u32(0),
    lenPrefixed(
      Buffer.concat([
        u32(0),
        lenPrefixed(encodeRole(1)),
        lenPrefixed(u16(1001)),
        lenPrefixed(encodeString(reason)),
        lenPrefixed(Buffer.from([0])),
      ]),
    ),
  ]);
  const envelope = frameNorito(CONNECT_ENVELOPE_TYPE_NAME, encodeStruct([u64(seq), control]));
  const ciphertext = Buffer.from(
    chacha20poly1305(keys.walletKey, nonce(seq), aad(preview, 1, seq)).encrypt(envelope),
  );
  const cipherStruct = encodeStruct([encodeDir(1), encodeBytes(ciphertext)]);
  return encodeFrame({
    sidBytes: preview.sidBytes,
    dir: 1,
    seq,
    kind: Buffer.concat([u32(1), u64(cipherStruct.length), cipherStruct]),
  });
}

function decodeAppSignRequest(preview, keys, frameBytes) {
  let offset = 0;
  const readLen = () => {
    const length = Number(frameBytes.readBigUInt64LE(offset));
    offset += 8;
    return length;
  };
  const sidLength = readLen();
  offset += sidLength;
  const dirLength = readLen();
  offset += dirLength;
  const seqLength = readLen();
  const seq = Number(frameBytes.readBigUInt64LE(offset));
  offset += seqLength;
  const kindLength = readLen();
  const kindTag = frameBytes.readUInt32LE(offset);
  assert.equal(kindTag, 1);
  const kindBodyLength = Number(frameBytes.readBigUInt64LE(offset + 4));
  const kindBody = frameBytes.subarray(offset + 12, offset + 12 + kindBodyLength);
  const dirFieldLength = Number(kindBody.readBigUInt64LE(0));
  const aeadFieldLength = Number(kindBody.readBigUInt64LE(8 + dirFieldLength));
  const aeadField = kindBody.subarray(16 + dirFieldLength, 16 + dirFieldLength + aeadFieldLength);
  const aeadLength = Number(aeadField.readBigUInt64LE(0));
  const ciphertext = aeadField.subarray(8, 8 + aeadLength);
  const plaintext = Buffer.from(
    chacha20poly1305(keys.appKey, nonce(seq), aad(preview, 0, seq)).decrypt(ciphertext),
  );
  const payload = plaintext.subarray(40);
  let envOffset = 0;
  const envSeqLength = Number(payload.readBigUInt64LE(envOffset));
  envOffset += 8;
  const envSeq = Number(payload.readBigUInt64LE(envOffset));
  envOffset += envSeqLength;
  const payloadLength = Number(payload.readBigUInt64LE(envOffset));
  envOffset += 8;
  const payloadBytes = payload.subarray(envOffset, envOffset + payloadLength);
  const payloadTag = payloadBytes.readUInt32LE(0);
  let payloadOffset = 4;
  const readPayloadField = () => {
    const fieldLength = Number(payloadBytes.readBigUInt64LE(payloadOffset));
    payloadOffset += 8;
    const field = payloadBytes.subarray(payloadOffset, payloadOffset + fieldLength);
    payloadOffset += fieldLength;
    const valueLength = Number(field.readBigUInt64LE(0));
    return field.subarray(8, 8 + valueLength);
  };
  if (payloadTag === 1) {
    return {
      kind: "raw",
      seq: envSeq,
      domainTag: readPayloadField().toString("utf8"),
      bytes: readPayloadField(),
      kindLength,
    };
  }
  assert.equal(payloadTag, 2);
  return {
    kind: "transaction",
    seq: envSeq,
    txBytes: readPayloadField(),
    kindLength,
  };
}

function testAppPair() {
  const { publicKey, secretKey } = ml_kem768.keygen(new Uint8Array(64).fill(0x33));
  return { publicKey, privateKey: secretKey };
}

function makePreview() {
  return createConnectSessionPreview({
    networkId: CANONICAL_NETWORK_ID,
    node: "https://taira.sora.org",
    nonce: new Uint8Array(16).fill(0x11),
    appKeyPair: testAppPair(),
  });
}

function makeAccount() {
  const privateKey = new Uint8Array(32).fill(0x77);
  const publicKey = ed25519.getPublicKey(privateKey);
  const accountId = AccountAddress.fromAccount({ publicKey, algorithm: "ed25519" }).toI105();
  return { accountId, privateKey, publicKey };
}

const SIGNING_PRIVATE_KEY = new Uint8Array(32).fill(0x31);

/** The account's separate off-chain signing key, as Torii would report it. */
function makeSigningKey(generation = 1) {
  return { privateKey: SIGNING_PRIVATE_KEY, publicKey: ed25519.getPublicKey(SIGNING_PRIVATE_KEY), generation };
}

function signingKeyResolver(signingKey) {
  return async () => (signingKey === null ? null : { publicKey: signingKey.publicKey, generation: signingKey.generation });
}

/** The off-chain envelope the account's signing key signs for a raw request. */
function rawEnvelope(account, signingKey, domainTag, bytes, networkId = CANONICAL_NETWORK_ID) {
  return buildOffchainSigningMessageV1({
    purpose: offchainPurposeForConnectRawTag(domainTag),
    networkId,
    ...(account.canonicalHex === undefined
      ? { accountId: account.accountId }
      : { accountCanonicalBytes: Buffer.from(account.canonicalHex.slice(2), "hex") }),
    generation: signingKey.generation,
    domainTag,
    bytes,
  });
}

/** Let the session resolve the signing key and send its raw request. */
function flushMicrotasks() {
  return new Promise((resolve) => setImmediate(resolve));
}

function makeNativeInspectionFixtureAccount() {
  // Use the canonical native fixture verbatim: browser transport tests must
  // not require a local native codec just to prepare the inspection response.
  const vectors = JSON.parse(readFileSync(
    new URL("../../../fixtures/account/address_vectors.json", import.meta.url), "utf8",
  ));
  const vector = vectors.cases.positive.find(entry => entry.case_id === "addr-single-treasury-ed25519");
  assert.ok(vector);
  const privateKey = new Uint8Array(32).fill(vector.input.seed_byte);
  const publicKey = ed25519.getPublicKey(privateKey);
  assert.equal(toHex(publicKey), vector.controller.public_key_hex.toLowerCase());
  return {
    privateKey, publicKey, accountId: vector.encodings.i105.string,
    canonicalHex: vector.encodings.canonical_hex.toLowerCase(),
  };
}

async function createApprovedTestSession({
  permissions = null,
  nativeInspection = false,
  signingKey = makeSigningKey(),
  resolveAccountSigningKey = signingKeyResolver(signingKey),
  fetchImpl,
} = {}) {
  RecordingWebSocket.instances.length = 0;
  const preview = makePreview();
  const account = nativeInspection ? makeNativeInspectionFixtureAccount() : makeAccount();
  const relayToken = "relay-token";
  const walletPrivateKey = new Uint8Array(32).fill(0x55);
  const walletCiphertext = ml_kem768.encapsulate(preview.appKeyPair.publicKey, walletPrivateKey).cipherText;
  const keys = deriveKeys(preview, walletPrivateKey);
  const session = createConnectAppSession({
    baseUrl: "https://taira.sora.org",
    preview,
    session: {
      sid: preview.sidBase64Url,
      token_app: "token-app",
      token_relay: relayToken,
    },
    permissions,
    webSocketImpl: RecordingWebSocket,
    // `null` leaves the session's default Torii resolver in place.
    ...(resolveAccountSigningKey === null ? {} : { resolveAccountSigningKey }),
    ...(fetchImpl === undefined ? {} : { fetchImpl }),
    inspectAccountIdentity: nativeInspection ? async () => inspectToriiAccountIdentityViaNativeTransport({
      networkId: preview.networkId, baseUrl: "https://taira.sora.org", accountId: account.accountId,
    }, async ({ body }) => ({
      ...JSON.parse(body),
      ...inspectedSingleKey(account.canonicalHex),
    })) : undefined,
  });
  const socket = RecordingWebSocket.instances[0];
  socket.open();
  socket.receive(
    encodeControlFrame({
      sidBytes: preview.sidBytes,
      dir: 1,
      seq: 1,
      control: encodeApproveControl(
        preview,
        walletCiphertext,
        account.accountId,
        account.privateKey,
        relayToken,
      ),
    }),
  );
  await session.waitForApproval();
  return { account, keys, preview, session, socket, signingKey };
}

test("createConnectSessionPreview is deterministic with fixed nonce and keypair", () => {
  const options = {
    networkId: CANONICAL_NETWORK_ID,
    node: "https://taira.sora.org",
    nonce: new Uint8Array(16).fill(0x11),
    appKeyPair: testAppPair(),
  };

  const first = createConnectSessionPreview(options);
  const second = createConnectSessionPreview(options);

  assert.equal(first.sidBase64Url, second.sidBase64Url);
  assert.equal(first.sidBase64Url.includes("="), false);
  assert.equal(toHex(first.nonce), "11".repeat(16));
  const walletUri = new URL(first.walletUri);
  const appUri = new URL(first.appUri);
  assert.equal(walletUri.searchParams.get("network_id"), CANONICAL_NETWORK_ID.toString());
  assert.equal(walletUri.searchParams.get("app_pk"), toBase64Url(first.appKeyPair.publicKey));
  assert.equal(walletUri.searchParams.get("nonce"), toBase64Url(first.nonce));
  assert.equal(walletUri.searchParams.get("role"), "wallet");
  assert.equal(appUri.searchParams.get("role"), "app");
  assert.equal(
    first.wsUrl,
    `wss://taira.sora.org/v1/connect/ws?sid=${first.sidBase64Url}&role=app`,
  );
});

test("createConnectSessionPreview rejects coercible non-byte array entries", () => {
  const appKeyPair = testAppPair();
  for (const entry of ["1", true, null]) {
    const nonce = new Array(16).fill(0x11);
    nonce[0] = entry;
    assert.throws(
      () => createConnectSessionPreview({ networkId: CANONICAL_NETWORK_ID, nonce, appKeyPair }),
      (error) => error instanceof TypeError && /nonce\[0\] must be a byte/.test(error.message),
    );
  }
});

test("buildConnectWebSocketUrl switches schemes for secure and insecure Torii urls", () => {
  assert.equal(
    buildConnectWebSocketUrl("https://taira.sora.org", "sid123", "app"),
    "wss://taira.sora.org/v1/connect/ws?sid=sid123&role=app",
  );
  assert.equal(
    buildConnectWebSocketUrl("http://127.0.0.1:8080", "sid123", "wallet"),
    "ws://127.0.0.1:8080/v1/connect/ws?sid=sid123&role=wallet",
  );
});

test("registerConnectSession posts the exact canonical session identity", async () => {
  const calls = [];
  const preview = makePreview();
  const response = await registerConnectSession("https://taira.sora.org", preview, {
    node: "https://taira.sora.org",
    fetchImpl: async (url, init) => {
      calls.push({ url: String(url), init });
      return new Response(
        JSON.stringify({
          sid: preview.sidBase64Url,
          network_id: preview.networkId.toString(),
          app_pk: toBase64Url(preview.appKeyPair.publicKey),
          nonce: toBase64Url(preview.nonce),
          wallet_uri: `${preview.walletUri}&token=${REGISTER_TOKEN_WALLET}&relay=${REGISTER_TOKEN_RELAY}`,
          app_uri: `${preview.appUri}&token=${REGISTER_TOKEN_APP}&relay=${REGISTER_TOKEN_RELAY}`,
          token_app: REGISTER_TOKEN_APP,
          token_wallet: REGISTER_TOKEN_WALLET,
          token_management: REGISTER_TOKEN_MANAGEMENT,
          token_relay: REGISTER_TOKEN_RELAY,
        }),
        {
          status: 200,
          headers: { "Content-Type": "application/json" },
        },
      );
    },
  });

  assert.equal(calls.length, 1);
  assert.equal(calls[0].url, "https://taira.sora.org/v1/connect/session");
  assert.equal(calls[0].init.method, "POST");
  assert.deepEqual(JSON.parse(calls[0].init.body), {
    sid: preview.sidBase64Url,
    network_id: preview.networkId.toString(),
    app_pk: toBase64Url(preview.appKeyPair.publicKey),
    nonce: toBase64Url(preview.nonce),
    node: "https://taira.sora.org",
  });
  assert.equal(response.token_app, REGISTER_TOKEN_APP);
});

test("registerConnectSession rejects deep-link substitution and replay-shaped duplicates", async () => {
  const preview = makePreview();
  for (const mutate of [
    (response) => {
      response.wallet_uri += `&sid=${preview.sidBase64Url}`;
    },
    (response) => {
      const uri = new URL(response.app_uri);
      uri.searchParams.set("relay", "E".repeat(43));
      response.app_uri = uri.toString();
    },
  ]) {
    const response = {
      sid: preview.sidBase64Url,
      network_id: preview.networkId.toString(),
      app_pk: toBase64Url(preview.appKeyPair.publicKey),
      nonce: toBase64Url(preview.nonce),
      wallet_uri: `${preview.walletUri}&token=${REGISTER_TOKEN_WALLET}&relay=${REGISTER_TOKEN_RELAY}`,
      app_uri: `${preview.appUri}&token=${REGISTER_TOKEN_APP}&relay=${REGISTER_TOKEN_RELAY}`,
      token_app: REGISTER_TOKEN_APP,
      token_wallet: REGISTER_TOKEN_WALLET,
      token_management: REGISTER_TOKEN_MANAGEMENT,
      token_relay: REGISTER_TOKEN_RELAY,
    };
    mutate(response);
    await assert.rejects(
      registerConnectSession("https://taira.sora.org", preview, {
        node: "https://taira.sora.org",
        fetchImpl: async () => new Response(JSON.stringify(response), {
          status: 200,
          headers: { "Content-Type": "application/json" },
        }),
      }),
      /(substituted|duplicate)/u,
    );
  }
});

test("deleteConnectSession tolerates missing sessions and uses DELETE", async () => {
  const calls = [];
  await deleteConnectSession("https://taira.sora.org", "sid123", {
    tokenManagement: "management-token",
    fetchImpl: async (url, init) => {
      calls.push({ url: String(url), init });
      return new Response("", { status: 404 });
    },
  });

  assert.equal(calls.length, 1);
  assert.equal(calls[0].url, "https://taira.sora.org/v1/connect/session/sid123");
  assert.equal(calls[0].init.method, "DELETE");
  assert.equal(calls[0].init.headers.Authorization, "Bearer management-token");
});

test("resolveConnectLaunchUri prefers canonical session deeplinks", () => {
  assert.equal(
    resolveConnectLaunchUri(
      "wallet",
      {
        walletUri: "iroha://connect?sid=preview&role=wallet",
        appUri: "iroha://connect?sid=preview&role=app",
      },
      {
        wallet_uri: "iroha://connect?sid=session&role=wallet&token=wallet-token",
        app_uri: "iroha://connect?sid=session&role=app&token=app-token",
      },
    ),
    "iroha://connect?sid=session&role=wallet&token=wallet-token",
  );
});

test("rewriteConnectUriProtocol swaps the scheme without changing the session payload", () => {
  assert.equal(
    rewriteConnectUriProtocol(
      "iroha://connect?sid=session&role=wallet&token=wallet-token",
    ),
    "irohaconnect://connect?sid=session&role=wallet&token=wallet-token",
  );
  assert.equal(
    rewriteConnectUriProtocol(
      "iroha://connect?sid=session&role=wallet&token=wallet-token",
      "irohaconnect:",
    ),
    "irohaconnect://connect?sid=session&role=wallet&token=wallet-token",
  );
});

test("resolveConnectLaunchUriForProtocol rewrites the selected launch URI", () => {
  assert.equal(
    resolveConnectLaunchUriForProtocol(
      "wallet",
      {
        walletUri: "iroha://connect?sid=preview&role=wallet",
        appUri: "iroha://connect?sid=preview&role=app",
      },
      {
        wallet_uri: "iroha://connect?sid=session&role=wallet&token=wallet-token",
        app_uri: "iroha://connect?sid=session&role=app&token=app-token",
      },
    ),
    "irohaconnect://connect?sid=session&role=wallet&token=wallet-token",
  );
});

test("resolveConnectQrUri leaves the application key out of the wallet link and nothing else", () => {
  const fields = {
    sid: "c2lk",
    network_id: "hash:00FF#1A2B",
    nonce: "bm9uY2U",
    node: "https://taira.sora.org:9445",
    role: "wallet",
    token: "wallet-token",
    relay: "relay-token",
  };
  const link = (values) => `iroha://connect?${new URLSearchParams(values)}`;
  const full = { ...fields, app_pk: "A".repeat(1579), v: "1" };
  assert.equal(resolveConnectQrUri({ wallet_uri: link(full) }), link({ v: "2", ...fields }));

  assert.throws(() => resolveConnectQrUri(null), /session\.wallet_uri/u);
  // Only the full wallet link of a registered session has everything the short one promises.
  for (const wrong of [{ v: "2" }, { role: "app" }, { app_pk: "" }]) {
    assert.throws(() => resolveConnectQrUri({ wallet_uri: link({ ...full, ...wrong }) }), /version 1 wallet link/u);
  }
  for (const field of ["sid", "network_id", "nonce", "node", "token", "relay"]) {
    assert.throws(() => resolveConnectQrUri({ wallet_uri: link({ ...full, [field]: "" }) }), new RegExp(field, "u"));
  }
});

test("openConnectWebSocket sends the connect token as the first subprotocol", () => {
  RecordingWebSocket.instances.length = 0;
  const socket = openConnectWebSocket("https://taira.sora.org", "sid123", "token-app", "app", {
    webSocketImpl: RecordingWebSocket,
    protocols: ["iroha-connect"],
  });

  assert(socket instanceof RecordingWebSocket);
  assert.equal(RecordingWebSocket.instances.length, 1);
  assert.equal(
    RecordingWebSocket.instances[0].url,
    "wss://taira.sora.org/v1/connect/ws?sid=sid123&role=app",
  );
  assert.deepEqual(RecordingWebSocket.instances[0].protocols, [
    buildConnectTokenProtocol("token-app"),
    "iroha-connect",
  ]);
});

const relayFrames = JSON.parse(
  readFileSync(new URL("../../../fixtures/connect/relay_frames_v1.json", import.meta.url), "utf8"),
);

/** Session preview bound to a captured frame's sid (and optional app key). */
function relayPreview(sidHex, appPublicKeyHex = connectVectors.app_pk_hex) {
  return {
    sidBytes: Buffer.from(sidHex, "hex"),
    networkId: NetworkId.parse(relayFrames.network_id),
    nonce: Buffer.from(connectVectors.nonce_hex, "hex"),
    appKeyPair: {
      publicKey: Buffer.from(appPublicKeyHex, "hex"),
      privateKey: Buffer.from(connectVectors.app_sk_hex, "hex"),
    },
  };
}

function relaySession(preview) {
  RecordingWebSocket.instances.length = 0;
  const session = createConnectAppSession({
    baseUrl: "https://taira.sora.org",
    preview,
    session: { sid: Buffer.from(preview.sidBytes).toString("base64url"), token_app: "app", token_relay: "relay" },
    webSocketImpl: RecordingWebSocket,
  });
  const socket = RecordingWebSocket.instances[0];
  socket.open();
  return { session, socket };
}

test("pairing proves a commitment without an account record or a signing interface", async () => {
  const vectors = connectVectors;
  function options() {
    const preview = createConnectSessionPreview({
      networkId: NetworkId.parse(vectors.network_id), nonce: Buffer.from(vectors.nonce_hex, "hex"),
      node: "https://taira.sora.org",
      appKeyPair: {
        publicKey: Buffer.from(vectors.app_pk_hex, "hex"), privateKey: Buffer.from(vectors.app_sk_hex, "hex"),
      },
    });
    return {
      preview, baseUrl: preview.node, webSocketImpl: RecordingWebSocket, networkPrefix: 753,
      session: { sid: preview.sidBase64Url, token_app: vectors.tokens.app, token_relay: vectors.tokens.relay },
    };
  }
  for (const bad of [{ networkPrefix: undefined }, { permissions: { methods: ["sign_transaction"] } },
    { inspectAccountIdentity() {} }, { resolveAccountSigningKey() {} }]) {
    assert.throws(() => createConnectPairingSession({ ...options(), ...bad }), TypeError);
  }
  for (const scenario of ["valid", "prefix", "relay", "controller"]) {
    const inputs = options();
    if (scenario === "prefix") inputs.networkPrefix = 369;
    if (scenario === "relay") inputs.session.token_relay = vectors.tokens.app;
    const session = createConnectPairingSession(inputs);
    assert.deepEqual(Object.keys(session).sort(), ["close", "waitForApproval"]);
    const socket = RecordingWebSocket.instances.at(-1);
    socket.open();
    if (scenario === "controller") {
      const account = makeNativeInspectionFixtureAccount();
      const ciphertext = ml_kem768.encapsulate(inputs.preview.appKeyPair.publicKey).cipherText;
      socket.receive(encodeControlFrame({
        sidBytes: inputs.preview.sidBytes, dir: 1, seq: 1,
        control: encodeApproveControl(inputs.preview, ciphertext, account.accountId,
          Buffer.alloc(32, 87), vectors.tokens.relay),
      }));
      await assert.rejects(session.waitForApproval(), /key does not control/);
    } else {
      socket.receive(Buffer.from(relayFrames.approve.hex, "hex"));
      if (scenario === "valid") {
        const approval = await session.waitForApproval();
        assert.equal(approval.accountId, vectors.approval.account_id);
        assert.equal(toHex(approval.signingPublicKey), vectors.approval.account_public_key_hex);
        assert.equal(approval.nativeIdentity, undefined);
      } else {
        await assert.rejects(session.waitForApproval(), scenario === "relay" ? /signature verification/ : /discriminant/);
      }
    }
    socket.close();
    await session.close();
  }
});

test("browser opens the Rust ML-DSA account approval and decrypts its wallet reply", async () => {
  const vectors = connectVectors;
  const publicKey = Buffer.from(vectors.app_pk_hex, "hex");
  const preview = createConnectSessionPreview({
    networkId: NetworkId.parse(vectors.network_id), nonce: Buffer.from(vectors.nonce_hex, "hex"),
    node: "https://taira.sora.org",
    appKeyPair: { publicKey, privateKey: Buffer.from(vectors.app_sk_hex, "hex") },
  });
  const account = vectors.approval;
  const session = createConnectAppSession({
    preview, baseUrl: preview.node, webSocketImpl: RecordingWebSocket,
    session: { sid: preview.sidBase64Url, token_app: vectors.tokens.app, token_relay: vectors.tokens.relay },
    inspectAccountIdentity: (accountId) => inspectToriiAccountIdentityViaNativeTransport({
      accountId, networkId: preview.networkId, baseUrl: preview.node,
    }, async ({ body }) => ({
      ...JSON.parse(body), ...inspectedSingleKey(account.account_canonical_hex, account.signature_algorithm),
    })),
  });
  const socket = RecordingWebSocket.instances.at(-1);
  socket.open();
  socket.receive(Buffer.from(relayFrames.approve.hex, "hex"));
  const approval = await session.waitForApproval();
  assert.equal(toHex(approval.walletCiphertext), account.wallet_ct_hex);
  assert.equal(toHex(approval.signingPublicKey), account.account_public_key_hex);
  const reply = JSON.parse(readFileSync(new URL("../../../fixtures/connect/sign_result_ok_v1.json", import.meta.url), "utf8"));
  const message = Buffer.from(reply.message_hex, "hex");
  const pending = session.signTransaction(message);
  await new Promise(resolve => setImmediate(resolve));
  socket.receive(Buffer.from(reply.frame_base64, "base64"));
  await assert.rejects(pending, error => error.code === "INVALID_SIGNATURE");
  const transfer = JSON.parse(readFileSync(new URL("../../../fixtures/sdk/nexus_connect_transfer_ml_dsa_v1.json", import.meta.url)));
  const bytes = Buffer.from(transfer.expected.payload_bytes_hex, "hex");
  const encoder = new TextEncoder();
  const seed = hkdf(sha512, Buffer.from(account.account_private_key_seed_hex, "hex"),
    encoder.encode("iroha:ml-dsa:keygen:v1"), encoder.encode("iroha:ml-dsa:fips204:keypair"), 32);
  const signer = ml_dsa65.keygen(seed);
  assert.deepEqual(Buffer.from(signer.publicKey), Buffer.from(approval.signingPublicKey));
  const signature = ml_dsa65.sign(transactionDigest(bytes), signer.secretKey);
  const keys = { walletKey: Buffer.from(vectors.k_wallet_hex, "hex") };
  for (const [index, [label, reply, tag]] of [
    ["wrong controller", ml_dsa65.sign(transactionDigest(bytes), ml_dsa65.keygen(new Uint8Array(32)).secretKey), 4],
    ["wrong algorithm", new Uint8Array(64), 0],
    ["changed payload", ml_dsa65.sign(transactionDigest(bytes.subarray(1)), signer.secretKey), 4],
    ["valid", signature, 4],
  ].entries()) {
    const input = Buffer.from(bytes);
    const request = session.signTransaction(input);
    input.fill(0);
    await new Promise(resolve => setImmediate(resolve));
    socket.receive(encodeSignResultOk(preview, keys, 3 + index, reply, tag));
    if (label === "valid") assert.deepEqual(Buffer.from(await request), Buffer.from(signature));
    else await assert.rejects(request, error => error.code === (tag === 4 ? "INVALID_SIGNATURE" : "UNSUPPORTED_ALGORITHM"), label);
  }
  session.close();
});

test("Connect plain frames use the native relay layout pinned by shared v1 frames", async () => {
  const open = relayFrames.open;
  const { session: openSession, socket: openSocket } = relaySession(
    relayPreview(open.sid_hex, open.app_pk_hex),
  );
  assert.equal(openSocket.sent[0].toString("hex"), open.hex);
  assert.equal(open.hex.slice(0, 16), "2001000000000000");
  assert.equal(open.hex.slice(16, 16 + 576), elementFramed(Buffer.from(open.sid_hex, "hex")).toString("hex"));
  openSession.close();
  await assert.rejects(openSession.waitForApproval(), ConnectSessionClosedError);

  const close = relayFrames.close;
  const closeSid = Buffer.from(close.hex, "hex").subarray(8, 8 + 288);
  const closeSidHex = Buffer.from(
    Array.from({ length: 32 }, (_, index) => closeSid[index * 9 + 8]),
  ).toString("hex");
  const { session: closeSession, socket: closeSocket } = relaySession(relayPreview(closeSidHex));
  closeSocket.receive(Buffer.from(close.hex, "hex"));
  await assert.rejects(closeSession.waitForApproval(), (error) => {
    assert.ok(error instanceof ConnectSessionClosedError);
    assert.equal(error.reason, close.reason);
    assert.equal(error.code, close.code);
    assert.equal(error.retryable, close.retryable);
    return true;
  });

  // The fixture Approve decodes completely (relay layout wallet_ct and sig_wallet);
  // its signature binds a different relay token.
  const approve = relayFrames.approve;
  const { session: approveSession, socket: approveSocket } = relaySession(
    relayPreview(approve.sid_hex),
  );
  approveSocket.receive(Buffer.from(approve.hex, "hex"));
  await assert.rejects(approveSession.waitForApproval(), /approval signature verification failed/u);
  assert.ok(
    approve.hex.endsWith(
      Buffer.concat([
        u64(4),
        u32(4),
        u64(8 + 3309 * 9),
        u64(3309),
        elementFramed(Buffer.from(approve.signature_hex, "hex")),
      ]).toString("hex"),
    ),
  );

  // The retired raw `[u8; 32]` layout is rejected before any field is used.
  const rawApprove = Buffer.concat([
    u64(32),
    Buffer.from(approve.sid_hex, "hex"),
    Buffer.from(approve.hex, "hex").subarray(8 + 288),
  ]);
  const { session: rawSession, socket: rawSocket } = relaySession(relayPreview(approve.sid_hex));
  rawSocket.receive(rawApprove);
  await assert.rejects(rawSession.waitForApproval(), /frame\.sid must contain 32 element-framed bytes/u);
  const corrupted = Buffer.from(approve.hex, "hex");
  corrupted[8] = 2;
  const { session: corruptSession, socket: corruptSocket } = relaySession(relayPreview(approve.sid_hex));
  corruptSocket.receive(corrupted);
  await assert.rejects(corruptSession.waitForApproval(), /frame\.sid\[0\] must be exactly one byte/u);
});

test("createConnectAppSession observes a socket failure before waitForApproval is called", async () => {
  RecordingWebSocket.instances.length = 0;
  const preview = makePreview();
  const unhandled = [];
  const onUnhandled = (reason) => unhandled.push(reason);
  process.on("unhandledRejection", onUnhandled);
  try {
    const session = createConnectAppSession({
      baseUrl: "https://taira.sora.org",
      preview,
      session: { sid: preview.sidBase64Url, token_app: "token-app", token_relay: "relay" },
      webSocketImpl: RecordingWebSocket,
    });
    RecordingWebSocket.instances[0].triggerError();
    await new Promise((resolve) => setImmediate(resolve));
    await new Promise((resolve) => setImmediate(resolve));
    assert.deepEqual(unhandled, []);
    await assert.rejects(session.waitForApproval(), ConnectSessionClosedError);
  } finally {
    process.off("unhandledRejection", onUnhandled);
  }
});

test("approved close ends local use immediately and waits for peer detach before session deletion", async () => {
  const { session, socket, preview } = await createApprovedTestSession();
  const pending = session.signTransaction(Uint8Array.of(1));
  const rejected = assert.rejects(pending, /disconnecting/u);
  const stopping = session.close("disconnecting");
  assert.equal(session.close(), stopping);
  await rejected;
  await assert.rejects(session.signTransaction(Uint8Array.of(2)), ConnectSessionClosedError);
  await assert.rejects(session.accountSigningKey(), ConnectSessionClosedError);
  assert.equal(socket.closeCalls, 0);
  const count = socket.sent.length;
  socket.receive("ignore messages after local close");
  let deletes = 0;
  const deleting = deleteConnectSession("https://taira.sora.org/", preview.sidBase64Url, {
    tokenManagement: "test-management-token",
    fetchImpl: async () => {
      deletes++;
      return new Response(null, { status: 404 });
    },
  });
  await new Promise(resolve => setImmediate(resolve));
  assert.equal(deletes, 0);
  assert.equal(socket.sent.length, count);
  assert.equal(socket.closeCalls, 0);
  socket.close(); // The relay closes the app transport after the wallet detaches.
  await Promise.all([stopping, deleting]);
  assert.equal(socket.closeCalls, 1);
  assert.equal(deletes, 1);
});

test("approved close bounds its wait for an unresponsive wallet and closes immediately on send failure", async t => {
  t.mock.timers.enable({ apis: ["setTimeout"] });
  const { session, socket } = await createApprovedTestSession();
  const stopping = session.close();
  assert.equal(socket.closeCalls, 0);
  t.mock.timers.tick(3000);
  await stopping;
  assert.equal(socket.closeCalls, 1);
  const broken = await createApprovedTestSession();
  broken.socket.send = () => { throw new Error("transport failed"); };
  await broken.session.close();
  assert.equal(broken.socket.closeCalls, 1);
});

test("createConnectAppSession closes the transport once after an invalid approved-session frame", async () => {
  const { session, socket } = await createApprovedTestSession({ nativeInspection: true });
  let closeEvents = 0;
  socket.addEventListener("close", () => { closeEvents += 1; });
  const signature = session.signTransaction(Buffer.from([0xaa]));
  const rejected = assert.rejects(signature, /Connect WebSocket message must be binary/u);
  await Promise.resolve();
  socket.receive("not a binary frame");
  await rejected;

  assert.equal(socket.readyState, 3);
  assert.equal(socket.closeCalls, 1);
  assert.equal(closeEvents, 1);
  socket.triggerError();
  socket.emit("close", {});
  assert.equal(socket.closeCalls, 1);
  await assert.rejects(session.signTransaction(Buffer.from([0xbb])), /connect session closed/u);
});

test("createConnectAppSession does not close an already closed transport again", async () => {
  const { session, socket } = await createApprovedTestSession({ nativeInspection: true });
  const signature = session.signTransaction(Buffer.from([0xaa]));
  const rejected = assert.rejects(signature, /connect socket closed/u);
  socket.close();
  await rejected;
  assert.equal(socket.closeCalls, 1);
});

test("createConnectAppSession closes an idle approved transport on an encrypted peer close", async () => {
  const { session, socket, preview, keys } = await createApprovedTestSession({ nativeInspection: true });
  const closed = new Promise(resolve => socket.addEventListener("close", resolve));
  socket.receive(encodeEncryptedClose(preview, keys, 2, "wallet ended session"));
  await closed;
  assert.equal(socket.readyState, 3);
  assert.equal(socket.closeCalls, 1);
  await assert.rejects(session.signTransaction(Buffer.from([0xaa])), /connect session closed/u);
});

test("createConnectAppSession preserves the failure when transport cleanup throws", async () => {
  const { session, socket } = await createApprovedTestSession({ nativeInspection: true });
  const signature = session.signTransaction(Buffer.from([0xaa]));
  const rejected = assert.rejects(signature, /connect socket errored/u);
  let closeCalls = 0;
  socket.close = () => {
    closeCalls += 1;
    throw new Error("transport cleanup failed");
  };

  assert.doesNotThrow(() => socket.triggerError());
  await rejected;
  socket.triggerError();
  assert.equal(closeCalls, 1);
});

test("createConnectAppSession handles approval and sign success", async () => {
  RecordingWebSocket.instances.length = 0;
  const preview = makePreview();
  const account = makeAccount();
  const relayToken = "relay-token";
  const walletPrivateKey = new Uint8Array(32).fill(0x55);
  const walletCiphertext = ml_kem768.encapsulate(preview.appKeyPair.publicKey, walletPrivateKey).cipherText;
  const approvalSignature = ed25519.sign(
    approvalPreimage(preview, walletCiphertext, account.accountId, relayToken, account.publicKey),
    account.privateKey,
  );
  const keys = deriveKeys(preview, walletPrivateKey);
  const session = createConnectAppSession({
    baseUrl: "https://taira.sora.org",
    preview,
    session: {
      sid: preview.sidBase64Url,
      token_app: "token-app",
      token_relay: relayToken,
    },
    webSocketImpl: RecordingWebSocket,
  });
  const socket = RecordingWebSocket.instances[0];
  socket.open();
  assert.equal(socket.sent.length, 1);
  socket.receive(
    encodeControlFrame({
      sidBytes: preview.sidBytes,
      dir: 1,
      seq: 1,
      control: encodeApproveControl(preview, walletCiphertext, account.accountId, account.privateKey, relayToken),
    }),
  );

  const approval = await session.waitForApproval();
  assert.equal(approval.accountId, account.accountId);
  assert.deepEqual(Buffer.from(approval.signingPublicKey), Buffer.from(account.publicKey));
  assert.deepEqual(Buffer.from(approval.walletCiphertext), Buffer.from(walletCiphertext));
  assert.deepEqual(Buffer.from(approval.signature), Buffer.from(approvalSignature));
  assert.equal(Object.isFrozen(approval), true);

  approval.signingPublicKey.fill(0);
  approval.walletCiphertext.fill(0);
  approval.signature.fill(0);
  assert.throws(() => {
    approval.accountId = "mutated-account";
  }, TypeError);
  const secondApproval = await session.waitForApproval();
  assert.notStrictEqual(secondApproval, approval);
  assert.notStrictEqual(secondApproval.signingPublicKey, approval.signingPublicKey);
  assert.notStrictEqual(secondApproval.walletCiphertext, approval.walletCiphertext);
  assert.notStrictEqual(secondApproval.signature, approval.signature);
  assert.equal(secondApproval.accountId, account.accountId);
  assert.deepEqual(
    Buffer.from(secondApproval.signingPublicKey),
    Buffer.from(account.publicKey),
  );
  assert.deepEqual(
    Buffer.from(secondApproval.walletCiphertext),
    Buffer.from(walletCiphertext),
  );
  assert.deepEqual(
    Buffer.from(secondApproval.signature),
    Buffer.from(approvalSignature),
  );
  assert.equal(session.approvedAccountId, account.accountId);

  const nexusApproval = await new NexusAppClient({
    chainDiscriminant: 753,
    networkId: NetworkId.fromBytes(new Uint8Array(32).fill(3)),
  }).awaitApproval({
    sid: preview.sidBase64Url,
    appSession: session,
    preview,
  });
  assert.equal(nexusApproval.accountId, account.accountId);
  assert.deepEqual(nexusApproval.signingPublicKey, Buffer.from(account.publicKey));

  const signPromise = session.signTransaction(Buffer.from([0xaa, 0xbb, 0xcc]));
  await Promise.resolve();
  assert.equal(socket.sent.length, 2);
  const signRequest = decodeAppSignRequest(preview, keys, socket.sent[1]);
  assert.deepEqual([...signRequest.txBytes.values()], [0xaa, 0xbb, 0xcc]);

  const signature = Buffer.from(ed25519.sign(transactionDigest(signRequest.txBytes), account.privateKey));
  socket.receive(encodeSignResultOk(preview, keys, signRequest.seq, signature));
  const detached = await signPromise;
  assert.deepEqual(Buffer.from(detached), signature);
});

test("the compact encrypted signature layout is excluded from plaintext approval", async () => {
  RecordingWebSocket.instances.length = 0;
  const preview = makePreview(), account = makeNativeInspectionFixtureAccount();
  const session = createConnectAppSession({
    baseUrl: "https://connect.test.invalid", preview, webSocketImpl: RecordingWebSocket,
    session: { sid: preview.sidBase64Url, token_app: "token-app", token_relay: "relay-token" },
  });
  const socket = RecordingWebSocket.instances.at(-1);
  socket.open();
  const walletCiphertext = ml_kem768.encapsulate(preview.appKeyPair.publicKey, new Uint8Array(32).fill(0x55)).cipherText;
  const signature = ed25519.sign(approvalPreimage(preview, walletCiphertext, account.accountId, "relay-token", account.publicKey), account.privateKey);
  const approval = session.waitForApproval();
  socket.receive(encodeControlFrame({ sidBytes: preview.sidBytes, dir: 1, seq: 1,
    control: encodeApproveControlWithSignature(walletCiphertext, account.accountId, account.publicKey, signature, encodeCompactWalletSignature) }));
  await assert.rejects(approval, /approve\.sig_wallet\.algorithm must be a 4-byte discriminant/u);
});

test("Connect rejects encrypted sign results with noncanonical framing", async () => {
  const signature = (account) => ed25519.sign(Buffer.from([0xaa]), account.privateKey);
  const signResult = (value) => Buffer.concat([u32(3), lenPrefixed(encodeRelayWalletSignature({ algorithm: 0, signature: value }))]);
  const cases = [
    [/Connect envelope payload exceeded available bytes/u,
      (seq, account) => Buffer.concat([frameNorito(CONNECT_ENVELOPE_TYPE_NAME, encodeStruct([u64(seq), signResult(signature(account))])), Buffer.of(0)])],
    [/envelope\.seq must contain eight bytes/u,
      (seq, account) => frameNorito(CONNECT_ENVELOPE_TYPE_NAME, encodeStruct([Buffer.concat([u64(seq), Buffer.of(0)]), signResult(signature(account))]))],
    [/sign_result_ok length mismatch/u,
      (seq, account) => frameNorito(CONNECT_ENVELOPE_TYPE_NAME, encodeStruct([u64(seq), Buffer.concat([signResult(signature(account)), Buffer.of(0)])]))],
    [/payload\.signature signature length does not match its algorithm/u,
      (seq, account) => frameNorito(CONNECT_ENVELOPE_TYPE_NAME, encodeStruct([u64(seq), signResult(signature(account).subarray(1))]))],
  ];
  for (const [expected, envelope] of cases) {
    const { account, keys, preview, session, socket } = await createApprovedTestSession({ nativeInspection: true });
    const pending = session.signTransaction(Buffer.from([0xaa]));
    await Promise.resolve();
    const seq = decodeAppSignRequest(preview, keys, socket.sent[1]).seq;
    const ciphertext = Buffer.from(chacha20poly1305(keys.walletKey, nonce(seq), aad(preview, 1, seq)).encrypt(envelope(seq, account)));
    const cipherStruct = encodeStruct([encodeDir(1), encodeBytes(ciphertext)]);
    socket.receive(encodeFrame({ sidBytes: preview.sidBytes, dir: 1, seq, kind: Buffer.concat([u32(1), u64(cipherStruct.length), cipherStruct]) }));
    await assert.rejects(pending, expected);
  }
  const { preview, session, socket } = await createApprovedTestSession({ nativeInspection: true });
  const pending = session.signTransaction(Buffer.from([0xaa]));
  await Promise.resolve();
  socket.receive(encodeStruct([elementFramed(preview.sidBytes), encodeDir(1), Buffer.concat([u64(2), Buffer.of(0)]), Buffer.concat([u32(1), u64(0)])]));
  await assert.rejects(pending, /frame\.seq must contain eight bytes/u);
});

test("Connect encrypts a complete execution payload as one bounded-size wire message", async () => {
  RecordingWebSocket.instances.length = 0;
  const preview = makePreview(), account = makeAccount(), relayToken = "relay-token";
  const walletPrivateKey = new Uint8Array(32).fill(0x55);
  const walletCiphertext = ml_kem768.encapsulate(preview.appKeyPair.publicKey, walletPrivateKey).cipherText;
  const keys = deriveKeys(preview, walletPrivateKey);
  const session = createConnectAppSession({
    baseUrl: "https://taira.sora.org", preview,
    session: { sid: preview.sidBase64Url, token_app: "token-app", token_relay: relayToken },
    webSocketImpl: RecordingWebSocket,
  });
  const socket = RecordingWebSocket.instances[0]; socket.open();
  socket.receive(encodeControlFrame({ sidBytes: preview.sidBytes, dir: 1, seq: 1,
    control: encodeApproveControl(preview, walletCiphertext, account.accountId, account.privateKey, relayToken) }));
  await session.waitForApproval();
  // Transport geometry fixture, not a proof or a native wallet interoperability claim.
  const payload = Buffer.alloc(4 * 1024 * 1024, 0xab);
  const pending = session.signTransaction(payload); await Promise.resolve();
  assert.equal(socket.sent.length, 2, "current protocol sends one complete ciphertext, with no chunk negotiation");
  assert.equal(socket.sent[1].length, payload.length + CONNECT_SIGN_REQUEST_TX_FRAME_OVERHEAD_V1);
  const decoded = decodeAppSignRequest(preview, keys, socket.sent[1]);
  assert.deepEqual(Buffer.from(decoded.txBytes), payload);
  const signature = Buffer.from(ed25519.sign(transactionDigest(decoded.txBytes), account.privateKey));
  socket.receive(encodeSignResultOk(preview, keys, decoded.seq, signature));
  assert.deepEqual(Buffer.from(await pending), signature);
  session.close();
});

test("Connect capacity preflight rejects default or contradictory large-transaction transport reports", () => {
  const length = 4 * 1024 * 1024;
  const status = { enabled: true, policy: { frame_max_bytes: length + 4096, session_buffer_max_bytes: 8 * 1024 * 1024 } };
  assert.equal(validateConnectTransactionTransportStatus(status, length).frameBytes, length + 472);
  for (const field of ["frame_max_bytes", "session_buffer_max_bytes"]) {
    assert.throws(() => validateConnectTransactionTransportStatus({ ...status, policy: { ...status.policy, [field]: length + 471 } }, length), /execution-qualified/);
    assert.equal(validateConnectTransactionTransportStatus({ ...status, policy: { ...status.policy, [field]: length + 472 } }, length).frameBytes, length + 472);
  }
  for (const value of [null, { ...status, enabled: false }, { enabled: true, policy: { frame_max_bytes: 96_000, session_buffer_max_bytes: 262_144 } }, { ...status, policy: { ...status.policy, session_buffer_max_bytes: 1 } }]) assert.throws(() => validateConnectTransactionTransportStatus(value, length), /execution-qualified/);
  assert.throws(() => validateConnectTransactionTransportStatus(status, Number.MAX_SAFE_INTEGER), /length/);
});

test("createConnectAppSession rejects a mixed-torsion approval signature", async () => {
  RecordingWebSocket.instances.length = 0;
  const preview = makePreview();
  const account = makeAccount();
  const relayToken = "relay-token";
  const walletPrivateKey = new Uint8Array(32).fill(0x55);
  const walletCiphertext = ml_kem768.encapsulate(preview.appKeyPair.publicKey, walletPrivateKey).cipherText;
  const session = createConnectAppSession({
    baseUrl: "https://taira.sora.org",
    preview,
    session: {
      sid: preview.sidBase64Url,
      token_app: "token-app",
      token_relay: relayToken,
    },
    webSocketImpl: RecordingWebSocket,
  });
  const socket = RecordingWebSocket.instances[0];
  socket.open();
  const preimage = approvalPreimage(
    preview,
    walletCiphertext,
    account.accountId,
    relayToken,
    account.publicKey,
  );
  socket.receive(
    encodeControlFrame({
      sidBytes: preview.sidBytes,
      dir: 1,
      seq: 1,
      control: encodeApproveControlWithSignature(
        walletCiphertext,
        account.accountId,
        account.publicKey,
        mixedTorsionSignature(preimage, account.privateKey),
      ),
    }),
  );

  await assert.rejects(session.waitForApproval(), /approval signature verification failed/u);
  assert.equal(session.approvedAccountId, null);
});

test("Connect approval names one canonical key that controls the account before its signature is checked", async () => {
  const account = makeNativeInspectionFixtureAccount();
  const relayToken = "relay-token";
  const foreignPrivateKey = new Uint8Array(32).fill(0x42);
  const foreignPublicKey = ed25519.getPublicKey(foreignPrivateKey);
  const approve = async (control) => {
    RecordingWebSocket.instances.length = 0;
    const preview = makePreview();
    const walletCiphertext = ml_kem768.encapsulate(preview.appKeyPair.publicKey, new Uint8Array(32).fill(0x55)).cipherText;
    const session = createConnectAppSession({
      baseUrl: "https://taira.sora.org",
      preview,
      session: { sid: preview.sidBase64Url, token_app: "token-app", token_relay: relayToken },
      webSocketImpl: RecordingWebSocket,
      resolveAccountSigningKey: signingKeyResolver(makeSigningKey()),
      inspectAccountIdentity: async () => inspectToriiAccountIdentityViaNativeTransport({
        networkId: preview.networkId, baseUrl: "https://taira.sora.org", accountId: account.accountId,
      }, async ({ body }) => ({
        ...JSON.parse(body),
        ...inspectedSingleKey(account.canonicalHex),
      })),
    });
    const socket = RecordingWebSocket.instances[0];
    socket.open();
    socket.receive(encodeControlFrame({ sidBytes: preview.sidBytes, dir: 1, seq: 1, control: control(preview, walletCiphertext) }));
    return session.waitForApproval();
  };
  const signedBy = (key, privateKey) => (preview, walletCiphertext) => encodeApproveControlWithSignature(
    walletCiphertext,
    account.accountId,
    key,
    ed25519.sign(approvalPreimage(preview, walletCiphertext, account.accountId, relayToken, key), privateKey),
  );

  const approval = await approve(signedBy(account.publicKey, account.privateKey));
  assert.deepEqual(Buffer.from(approval.signingPublicKey), Buffer.from(account.publicKey));
  // The preimage carries the key's complete default-layout frame.
  const frame = canonicalPublicKeyFrame(account.publicKey);
  assert.equal(frame.length, 40 + 8 + 2 * 33);
  assert.equal(toHex(frame.subarray(6, 22)), "b6b01d0a3d2b9cfe06ff97af6ba0f622");
  assert.equal(frame[39], 0x02);

  // A key that signs its own preimage but does not control the account.
  await assert.rejects(approve(signedBy(foreignPublicKey, foreignPrivateKey)), /approval key does not control the account/u);
  // The account's own signature does not rescue a foreign key: the binding comes first.
  await assert.rejects(approve(signedBy(foreignPublicKey, account.privateKey)), /approval key does not control the account/u);
  const secp256k1Key = { wireTag: 1, publicKey: Buffer.concat([Buffer.of(2), Buffer.alloc(32, 7)]) };
  await assert.rejects(approve(signedBy(secp256k1Key, account.privateKey)), /algorithm does not match the approval key/u);
  for (const key of [
    new Uint8Array(32),
    account.publicKey.subarray(1),
    { wireTag: 13, publicKey: account.publicKey },
  ]) {
    await assert.rejects(approve(signedBy(key, account.privateKey)), /approve\.account_public_key is not a canonical public key/u);
  }
  // A five-field Approve frame that names no key.
  await assert.rejects(approve((preview, walletCiphertext) => {
    const signature = ed25519.sign(approvalPreimage(preview, walletCiphertext, account.accountId, relayToken, account.publicKey), account.privateKey);
    const body = encodeStruct([
      Buffer.from(walletCiphertext),
      encodeString(account.accountId),
      Buffer.from([0]),
      Buffer.from([0]),
      encodeRelayWalletSignature({ algorithm: 0, signature }),
    ]);
    return Buffer.concat([u32(1), u64(body.length), body]);
  }), /approve\.account_public_key/u);
});

test("createConnectAppSession requests sign_raw permission and signs raw bytes under the exact domain", async () => {
  const { account, keys, preview, session, socket, signingKey } = await createApprovedTestSession({
    permissions: {
      methods: ["sign_raw"],
      resources: [TORII_CANONICAL_REQUEST_DOMAIN_TAG],
    },
  });
  assert.equal(socket.sent[0].includes(Buffer.from("sign_raw", "utf8")), true);
  assert.equal(
    socket.sent[0].includes(Buffer.from(TORII_CANONICAL_REQUEST_DOMAIN_TAG, "utf8")),
    true,
  );

  const message = Buffer.from("POST\n/v1/multisig/spec\n\nbody-hash\n123\nnonce", "utf8");
  const signPromise = session.signRaw(TORII_CANONICAL_REQUEST_DOMAIN_TAG, message);
  await flushMicrotasks();
  const signRequest = decodeAppSignRequest(preview, keys, socket.sent[1]);
  assert.equal(signRequest.kind, "raw");
  assert.equal(signRequest.domainTag, TORII_CANONICAL_REQUEST_DOMAIN_TAG);
  assert.deepEqual(signRequest.bytes, message);

  // The wallet signs the off-chain envelope with the account's signing key.
  const signature = ed25519.sign(
    rawEnvelope(account, signingKey, TORII_CANONICAL_REQUEST_DOMAIN_TAG, message),
    signingKey.privateKey,
  );
  socket.receive(encodeSignResultOk(preview, keys, signRequest.seq, signature));
  assert.deepEqual(Buffer.from(await signPromise), Buffer.from(signature));
});

test("createConnectAppSession rejects a raw signature that is not bound to the approved identity", async () => {
  const { keys, preview, session, socket } = await createApprovedTestSession();
  const message = Buffer.from("canonical request", "utf8");
  const signPromise = session.signRaw(TORII_CANONICAL_REQUEST_DOMAIN_TAG, message);
  await flushMicrotasks();
  const signRequest = decodeAppSignRequest(preview, keys, socket.sent[1]);
  const otherPrivateKey = new Uint8Array(32).fill(0x42);
  socket.receive(
    encodeSignResultOk(
      preview,
      keys,
      signRequest.seq,
      ed25519.sign(message, otherPrivateKey),
    ),
  );

  await assert.rejects(signPromise, (error) => {
    assert.ok(error instanceof ConnectSignRequestError);
    assert.equal(error.code, "INVALID_SIGNATURE");
    return true;
  });
});

test("createConnectAppSession rejects a mixed-torsion raw signature", async () => {
  const { account, keys, preview, session, socket, signingKey } = await createApprovedTestSession();
  const message = Buffer.from("canonical request", "utf8");
  const signPromise = session.signRaw(TORII_CANONICAL_REQUEST_DOMAIN_TAG, message);
  await flushMicrotasks();
  const signRequest = decodeAppSignRequest(preview, keys, socket.sent[1]);
  socket.receive(
    encodeSignResultOk(
      preview,
      keys,
      signRequest.seq,
      mixedTorsionSignature(
        rawEnvelope(account, signingKey, TORII_CANONICAL_REQUEST_DOMAIN_TAG, message),
        signingKey.privateKey,
      ),
    ),
  );

  await assert.rejects(signPromise, (error) => {
    assert.ok(error instanceof ConnectSignRequestError);
    assert.equal(error.code, "INVALID_SIGNATURE");
    return true;
  });
});

test("createConnectAppSession shares one stable in-flight gate before approval", async () => {
  RecordingWebSocket.instances.length = 0;
  const preview = makePreview();
  const account = makeAccount();
  const signingKey = makeSigningKey();
  const relayToken = "relay-token";
  const walletPrivateKey = new Uint8Array(32).fill(0x55);
  const walletCiphertext = ml_kem768.encapsulate(preview.appKeyPair.publicKey, walletPrivateKey).cipherText;
  const keys = deriveKeys(preview, walletPrivateKey);
  const session = createConnectAppSession({
    baseUrl: "https://taira.sora.org",
    preview,
    session: {
      sid: preview.sidBase64Url,
      token_app: "token-app",
      token_relay: relayToken,
    },
    webSocketImpl: RecordingWebSocket,
    resolveAccountSigningKey: signingKeyResolver(signingKey),
  });
  const socket = RecordingWebSocket.instances[0];
  socket.open();
  const message = Buffer.from("pending canonical request", "utf8");
  const rawPromise = session.signRaw(TORII_CANONICAL_REQUEST_DOMAIN_TAG, message);
  await assert.rejects(
    session.signTransaction(Buffer.from([0xaa])),
    (error) => {
      assert.ok(error instanceof ConnectSignRequestError);
      assert.equal(error.code, "REQUEST_IN_FLIGHT");
      return true;
    },
  );

  socket.receive(
    encodeControlFrame({
      sidBytes: preview.sidBytes,
      dir: 1,
      seq: 1,
      control: encodeApproveControl(
        preview,
        walletCiphertext,
        account.accountId,
        account.privateKey,
        relayToken,
      ),
    }),
  );
  await session.waitForApproval();
  await flushMicrotasks();
  const signRequest = decodeAppSignRequest(preview, keys, socket.sent[1]);
  socket.receive(
    encodeSignResultOk(
      preview,
      keys,
      signRequest.seq,
      ed25519.sign(rawEnvelope(account, signingKey, TORII_CANONICAL_REQUEST_DOMAIN_TAG, message), signingKey.privateKey),
    ),
  );
  await rawPromise;
});

test("createConnectAppSession rejects padded raw-sign domain tags before sending", async () => {
  const { session, socket } = await createApprovedTestSession();
  await assert.rejects(
    session.signRaw(` ${TORII_CANONICAL_REQUEST_DOMAIN_TAG}`, Buffer.from([0xaa])),
    /domainTag must not contain surrounding whitespace/u,
  );
  assert.equal(socket.sent.length, 1);
});

test("createConnectCanonicalRequestAuth signs the exact canonical message with the approved identity", async () => {
  const account = makeAccount();
  const signingKey = makeSigningKey();
  let captured = null;
  const auth = await createConnectCanonicalRequestAuth({
    async waitForApproval() {
      return { accountId: account.accountId, networkId: CANONICAL_NETWORK_ID };
    },
    async accountSigningKey() {
      return { publicKey: signingKey.publicKey, generation: signingKey.generation };
    },
    async signRaw(domainTag, bytes) {
      captured = { domainTag, bytes: Uint8Array.from(bytes) };
      return ed25519.sign(rawEnvelope(account, signingKey, domainTag, bytes), signingKey.privateKey);
    },
  });
  assert.equal(Object.isFrozen(auth), true);
  assert.equal(auth.authAccountId, account.accountId);
  // The adapter names the off-chain signing key that canonical requests carry.
  assert.deepEqual(Buffer.from(auth.publicKey), Buffer.from(signingKey.publicKey));

  const body = { multisig_account_id: account.accountId };
  const timestampMs = 123456;
  const nonce = "canonical-nonce";
  const request = await buildCanonicalJsonRequest({
    accountId: auth.authAccountId,
    networkId: CANONICAL_NETWORK_ID,
    method: "POST",
    path: "/v1/multisig/spec",
    body,
    sign: auth.sign,
    publicKey: auth.publicKey,
    timestampMs,
    nonce,
  });
  const expectedMessage = canonicalRequestSignatureMessage({
    networkId: CANONICAL_NETWORK_ID,
    method: "POST",
    path: "/v1/multisig/spec",
    body: JSON.stringify(body),
    timestampMs,
    nonce,
  });
  assert.equal(captured.domainTag, TORII_CANONICAL_REQUEST_DOMAIN_TAG);
  assert.deepEqual(Buffer.from(captured.bytes), expectedMessage);
  // Torii verifies the account's signing key over the envelope of the canonical message.
  assert.equal(
    request.headers["X-Iroha-Signature"],
    Buffer.from(ed25519.sign(
      rawEnvelope(account, signingKey, TORII_CANONICAL_REQUEST_DOMAIN_TAG, expectedMessage),
      signingKey.privateKey,
    )).toString("base64"),
  );
});

test("createConnectCanonicalRequestAuth refuses the account's transaction-key signature", async () => {
  const account = makeAccount();
  const signingKey = makeSigningKey();
  const auth = await createConnectCanonicalRequestAuth({
    async waitForApproval() {
      return { accountId: account.accountId, networkId: CANONICAL_NETWORK_ID };
    },
    async accountSigningKey() {
      return { publicKey: signingKey.publicKey, generation: signingKey.generation };
    },
    async signRaw(domainTag, bytes) {
      return ed25519.sign(rawEnvelope(account, signingKey, domainTag, bytes), account.privateKey);
    },
  });
  await assert.rejects(
    auth.sign({ message: Buffer.from("canonical request", "utf8") }),
    (error) => error instanceof ConnectSignRequestError && error.code === "INVALID_SIGNATURE",
  );
  await assert.rejects(
    createConnectCanonicalRequestAuth({
      async waitForApproval() {
        return { accountId: account.accountId, networkId: CANONICAL_NETWORK_ID };
      },
      async signRaw() {
        assert.fail("a session without an account signing key never signs");
      },
    }),
    /accountSigningKey must be a function/u,
  );
});

test("createConnectCanonicalRequestAuth rejects invalid wallet signatures", async () => {
  const account = makeAccount();
  const signingKey = makeSigningKey();
  const auth = await createConnectCanonicalRequestAuth({
    async waitForApproval() {
      return { accountId: account.accountId, networkId: CANONICAL_NETWORK_ID };
    },
    async accountSigningKey() {
      return { publicKey: signingKey.publicKey, generation: signingKey.generation };
    },
    async signRaw() {
      return new Uint8Array(64);
    },
  });
  await assert.rejects(
    auth.sign({ message: Buffer.from("canonical request", "utf8") }),
    (error) => {
      assert.ok(error instanceof ConnectSignRequestError);
      assert.equal(error.code, "INVALID_SIGNATURE");
      return true;
    },
  );
});

test("createConnectCanonicalRequestAuth rejects mixed-torsion wallet signatures", async () => {
  const account = makeAccount();
  const signingKey = makeSigningKey();
  const auth = await createConnectCanonicalRequestAuth({
    async waitForApproval() {
      return { accountId: account.accountId, networkId: CANONICAL_NETWORK_ID };
    },
    async accountSigningKey() {
      return { publicKey: signingKey.publicKey, generation: signingKey.generation };
    },
    async signRaw(domainTag, message) {
      return mixedTorsionSignature(rawEnvelope(account, signingKey, domainTag, message), signingKey.privateKey);
    },
  });
  await assert.rejects(
    auth.sign({ message: Buffer.from("canonical request", "utf8") }),
    (error) => {
      assert.ok(error instanceof ConnectSignRequestError);
      assert.equal(error.code, "INVALID_SIGNATURE");
      return true;
    },
  );
});

test("createConnectAppSession rejects duplicate approvals without replacing identity", async () => {
  RecordingWebSocket.instances.length = 0;
  const preview = makePreview();
  const account = makeAccount();
  const relayToken = "relay-token";
  const walletPrivateKey = new Uint8Array(32).fill(0x55);
  const walletCiphertext = ml_kem768.encapsulate(preview.appKeyPair.publicKey, walletPrivateKey).cipherText;
  const session = createConnectAppSession({
    baseUrl: "https://taira.sora.org",
    preview,
    session: {
      sid: preview.sidBase64Url,
      token_app: "token-app",
      token_relay: relayToken,
    },
    webSocketImpl: RecordingWebSocket,
  });
  const socket = RecordingWebSocket.instances[0];
  socket.open();
  socket.receive(
    encodeControlFrame({
      sidBytes: preview.sidBytes,
      dir: 1,
      seq: 1,
      control: encodeApproveControl(
        preview,
        walletCiphertext,
        account.accountId,
        account.privateKey,
        relayToken,
      ),
    }),
  );
  const first = await session.waitForApproval();

  const replacementPrivateKey = new Uint8Array(32).fill(0x66);
  const replacementPublicKey = ed25519.getPublicKey(replacementPrivateKey);
  const replacementAccountId = AccountAddress.fromAccount({
    publicKey: replacementPublicKey,
    algorithm: "ed25519",
  }).toI105();
  const replacementWalletPrivateKey = new Uint8Array(32).fill(0x44);
  socket.receive(
    encodeControlFrame({
      sidBytes: preview.sidBytes,
      dir: 1,
      seq: 2,
      control: encodeApproveControl(
        preview,
        ml_kem768.encapsulate(preview.appKeyPair.publicKey, replacementWalletPrivateKey).cipherText,
        replacementAccountId,
        replacementPrivateKey,
        relayToken,
      ),
    }),
  );
  await new Promise((resolve) => setTimeout(resolve, 0));

  assert.equal(first.accountId, account.accountId);
  assert.equal(session.approvedAccountId, account.accountId);
  assert.equal(socket.readyState, 3);
  assert.equal(socket.closeCalls, 1);
  await assert.rejects(session.waitForApproval(), (error) => {
    assert.ok(error instanceof ConnectSessionClosedError);
    assert.match(error.message, /more than one wallet approval/u);
    return true;
  });
  await assert.rejects(
    session.signTransaction(Buffer.from([0xaa])),
    /more than one wallet approval/u,
  );
});

test("createConnectAppSession rejects a transaction signature tagged for a different account algorithm", async () => {
  RecordingWebSocket.instances.length = 0;
  const preview = makePreview();
  const account = makeAccount();
  const relayToken = "relay-token";
  const walletPrivateKey = new Uint8Array(32).fill(0x12);
  const walletCiphertext = ml_kem768.encapsulate(preview.appKeyPair.publicKey, walletPrivateKey).cipherText;
  const keys = deriveKeys(preview, walletPrivateKey);
  const session = createConnectAppSession({
    baseUrl: "https://taira.sora.org",
    preview,
    session: {
      sid: preview.sidBase64Url,
      token_app: "token-app",
      token_relay: relayToken,
    },
    webSocketImpl: RecordingWebSocket,
  });
  const socket = RecordingWebSocket.instances[0];
  socket.open();
  socket.receive(
    encodeControlFrame({
      sidBytes: preview.sidBytes,
      dir: 1,
      seq: 1,
      control: encodeApproveControl(preview, walletCiphertext, account.accountId, account.privateKey, relayToken),
    }),
  );

  await session.waitForApproval();
  const signPromise = session.signTransaction(Buffer.from([0xaa]));
  await Promise.resolve();
  const signRequest = decodeAppSignRequest(preview, keys, socket.sent[1]);
  socket.receive(encodeSignResultOk(preview, keys, signRequest.seq, Buffer.alloc(64), 1));

  await assert.rejects(signPromise, (error) => {
    assert.ok(error instanceof ConnectSignRequestError);
    assert.equal(error.code, "UNSUPPORTED_ALGORITHM");
    assert.match(error.message, /unsupported wallet signature algorithm 1/);
    return true;
  });
});

test("createConnectAppSession surfaces wallet rejection", async () => {
  RecordingWebSocket.instances.length = 0;
  const preview = makePreview();
  const session = createConnectAppSession({
    baseUrl: "https://taira.sora.org",
    preview,
    session: {
      sid: preview.sidBase64Url,
      token_app: "token-app",
      token_relay: "relay-token",
    },
    webSocketImpl: RecordingWebSocket,
  });
  const socket = RecordingWebSocket.instances[0];
  socket.open();
  socket.receive(
    encodeControlFrame({
      sidBytes: preview.sidBytes,
      dir: 1,
      seq: 1,
      control: encodeRejectControl("USER_DENIED", "wallet rejected the session"),
    }),
  );

  await assert.rejects(() => session.waitForApproval(), (error) => {
    assert(error instanceof ConnectApprovalRejectedError);
    assert.equal(error.codeId, "USER_DENIED");
    return true;
  });
  assert.equal(socket.readyState, 3);
  assert.equal(socket.closeCalls, 1);
});

test("createConnectAppSession surfaces wallet sign errors", async () => {
  RecordingWebSocket.instances.length = 0;
  const preview = makePreview();
  const account = makeAccount();
  const relayToken = "relay-token";
  const walletPrivateKey = new Uint8Array(32).fill(0x55);
  const walletCiphertext = ml_kem768.encapsulate(preview.appKeyPair.publicKey, walletPrivateKey).cipherText;
  const keys = deriveKeys(preview, walletPrivateKey);
  const session = createConnectAppSession({
    baseUrl: "https://taira.sora.org",
    preview,
    session: {
      sid: preview.sidBase64Url,
      token_app: "token-app",
      token_relay: relayToken,
    },
    webSocketImpl: RecordingWebSocket,
  });
  const socket = RecordingWebSocket.instances[0];
  socket.open();
  socket.receive(
    encodeControlFrame({
      sidBytes: preview.sidBytes,
      dir: 1,
      seq: 1,
      control: encodeApproveControl(preview, walletCiphertext, account.accountId, account.privateKey, relayToken),
    }),
  );
  await session.waitForApproval();

  const signPromise = session.signTransaction(Buffer.from([0xaa]));
  await Promise.resolve();
  const signRequest = decodeAppSignRequest(preview, keys, socket.sent[1]);
  socket.receive(
    encodeSignResultErr(
      preview,
      keys,
      signRequest.seq,
      "USER_DENIED",
      "wallet refused to sign",
    ),
  );

  await assert.rejects(() => signPromise, (error) => {
    assert(error instanceof ConnectSignRequestError);
    assert.equal(error.code, "USER_DENIED");
    return true;
  });
});

test("createConnectAppSession surfaces encrypted close frames", async () => {
  RecordingWebSocket.instances.length = 0;
  const preview = makePreview();
  const account = makeAccount();
  const relayToken = "relay-token";
  const walletPrivateKey = new Uint8Array(32).fill(0x55);
  const walletCiphertext = ml_kem768.encapsulate(preview.appKeyPair.publicKey, walletPrivateKey).cipherText;
  const keys = deriveKeys(preview, walletPrivateKey);
  const session = createConnectAppSession({
    baseUrl: "https://taira.sora.org",
    preview,
    session: {
      sid: preview.sidBase64Url,
      token_app: "token-app",
      token_relay: relayToken,
    },
    webSocketImpl: RecordingWebSocket,
  });
  const socket = RecordingWebSocket.instances[0];
  socket.open();
  socket.receive(
    encodeControlFrame({
      sidBytes: preview.sidBytes,
      dir: 1,
      seq: 1,
      control: encodeApproveControl(preview, walletCiphertext, account.accountId, account.privateKey, relayToken),
    }),
  );
  await session.waitForApproval();

  const signPromise = session.signTransaction(Buffer.from([0xaa]));
  await Promise.resolve();
  const signRequest = decodeAppSignRequest(preview, keys, socket.sent[1]);
  socket.receive(encodeEncryptedClose(preview, keys, signRequest.seq, "wallet session closed"));

  await assert.rejects(() => signPromise, (error) => {
    assert(error instanceof ConnectSessionClosedError);
    assert.equal(error.reason, "wallet session closed");
    return true;
  });
  assert.equal(socket.readyState, 3);
  assert.equal(socket.closeCalls, 1);
});

test("createConnectCanonicalRequestAuth authenticates multisig and non-Ed25519 accounts through their Ed25519 signing key", async () => {
  const vectors = JSON.parse(
    readFileSync(new URL("../../../fixtures/account/address_vectors.json", import.meta.url), "utf8"),
  );
  const multisigVector = vectors.cases.positive.find(
    (vector) => vector.case_id === "addr-multisig-council-threshold3",
  );
  assert.ok(multisigVector);
  const multisig = AccountAddress.fromI105(multisigVector.encodings.i105.string);
  assert.deepEqual(
    Buffer.from(multisig.canonicalBytes()),
    Buffer.from(multisigVector.encodings.canonical_hex.replace(/^0x/u, ""), "hex"),
  );
  const secp256k1 = AccountAddress.fromAccount({
    algorithm: "secp256k1",
    publicKey: Buffer.from(
      readFileSync(new URL("../../../fixtures/account/secp256k1_public_key.hex", import.meta.url), "utf8").trim(),
      "hex",
    ),
  });
  for (const [kind, address] of [["multisig", multisig], ["secp256k1", secp256k1]]) {
    const accountId = address.toI105(753);
    assert.deepEqual(
      Buffer.from(AccountAddress.fromI105(accountId).canonicalBytes()),
      Buffer.from(address.canonicalBytes()),
      `${kind}: native-admitted canonical account`,
    );
    // Off-chain authentication no longer depends on the controller: the
    // account's registered Ed25519 signing key signs for any controller.
    const signingKey = makeSigningKey(2);
    const account = { accountId };
    let signCalls = 0;
    const auth = await createConnectCanonicalRequestAuth({
      async waitForApproval() {
        return { accountId, networkId: CANONICAL_NETWORK_ID };
      },
      async accountSigningKey() {
        return { publicKey: signingKey.publicKey, generation: signingKey.generation };
      },
      async signRaw(domainTag, bytes) {
        signCalls += 1;
        return ed25519.sign(rawEnvelope(account, signingKey, domainTag, bytes), signingKey.privateKey);
      },
    });
    const message = Buffer.from(`${kind} canonical request`, "utf8");
    assert.deepEqual(
      Buffer.from(await auth.sign({ message })),
      Buffer.from(ed25519.sign(
        rawEnvelope(account, signingKey, TORII_CANONICAL_REQUEST_DOMAIN_TAG, message),
        signingKey.privateKey,
      )),
      kind,
    );
    assert.equal(signCalls, 1, kind);
  }
});

/**
 * The step-6 `POST /v1/accounts/inspect` fields of a single-key account
 * (`specs/account_id_commitment.md` section 6.3): the ID's header, no key, and
 * a controller read that nothing here has recorded.
 */
function inspectedSingleKey(accountIdHex, algorithm = "ed25519") {
  return {
    account_id_hex: accountIdHex.toLowerCase(), kind: "single_key",
    curve_id: getCurveEntryByAlgorithm(algorithm).id, algorithm, controller: { status: "absent" },
  };
}

async function inspectedTestIdentity(account, networkId = CANONICAL_NETWORK_ID) {
  return inspectToriiAccountIdentityViaNativeTransport({
    networkId, baseUrl: "https://taira.sora.org", accountId: account.accountId,
  }, async ({ body }) => ({
    ...JSON.parse(body), ...inspectedSingleKey(AccountAddress.fromI105(account.accountId).canonicalHex()),
  }));
}

function nativeInspectedTestSession(inspectAccountIdentity) {
  RecordingWebSocket.instances.length = 0;
  const preview = makePreview();
  const account = makeAccount();
  const walletCiphertext = ml_kem768.encapsulate(preview.appKeyPair.publicKey, new Uint8Array(32).fill(0x55)).cipherText;
  const session = createConnectAppSession({
    baseUrl: "https://taira.sora.org", preview,
    session: { sid: preview.sidBase64Url, token_app: "token-app", token_relay: "relay-token" },
    webSocketImpl: RecordingWebSocket, inspectAccountIdentity,
    resolveAccountSigningKey: signingKeyResolver(makeSigningKey()),
  });
  const socket = RecordingWebSocket.instances[0];
  socket.open();
  const approve = (sequence = 1, privateKey = account.privateKey) => socket.receive(encodeControlFrame({
    sidBytes: preview.sidBytes, dir: 1, seq: sequence,
    // Keep the account witness bound when testing a signature made by another key.
    control: encodeApproveControl(
      preview, walletCiphertext, account.accountId, privateKey, "relay-token", account.publicKey,
    ),
  }));
  return { account, preview, session, socket, approve };
}

test("wallet facade rejects a substituted browser approval network and unbound inspection", async () => {
  const account = makeNativeInspectionFixtureAccount();
  const validProof = {
    accountId: account.accountId, networkId: CANONICAL_NETWORK_ID,
    signingPublicKey: account.publicKey, walletCiphertext: new Uint8Array(1088),
    signature: new Uint8Array(64),
  };
  const facade = new NexusAppClient({
    networkId: CANONICAL_NETWORK_ID, chainDiscriminant: 753, baseUrl: "https://taira.sora.org",
  });
  for (const fields of [
    { networkId: NetworkId.fromBytes(new Uint8Array(32).fill(3)) },
    { networkId: CANONICAL_NETWORK_ID.literal },
    { nativeIdentity: { accountId: account.accountId } },
  ]) {
    await assert.rejects(
      facade.awaitApproval({
        sid: "invalid-browser-context", appSession: { waitForApproval: () => ({ ...validProof, ...fields }) },
      }),
      { code: "invalid_wallet_approval" },
    );
  }
});

test("Connect verifies native-inspected approval and retains the exact identity", async () => {
  let identity;
  const { account, session, approve } = nativeInspectedTestSession(async (accountId, { signal }) => {
    assert.equal(signal.aborted, false);
    assert.equal(accountId, account.accountId);
    identity = await inspectedTestIdentity(account);
    return identity;
  });
  approve();
  const approved = await session.waitForApproval();
  assert.equal(approved.nativeIdentity, identity);
  assert.deepEqual(approved.signingPublicKey, account.publicKey);
  assert.equal((await createConnectCanonicalRequestAuth(session)).nativeIdentity, identity);
  const facade = new NexusAppClient({
    chainDiscriminant: 753, networkId: CANONICAL_NETWORK_ID, baseUrl: "https://taira.sora.org",
  });
  const projected = await facade.awaitApproval({ sid: "inspected-session", appSession: session });
  assert.equal(projected.accountId, approved.accountId);
  assert.deepEqual(projected.signingPublicKey, Buffer.from(approved.signingPublicKey));
  session.close();
});

test("Connect rejects incorrect approval signature against native-inspected key", async () => {
  const { account, session, approve } = nativeInspectedTestSession(() => inspectedTestIdentity(account));
  approve(1, new Uint8Array(32).fill(0x12));
  await assert.rejects(session.waitForApproval(), /signature verification failed/u);
});

test("Connect cannot reopen when native inspection finishes after close", async () => {
  let release;
  let inspectionSignal;
  let entered;
  const started = new Promise(resolve => { entered = resolve; });
  const { account, session, approve } = nativeInspectedTestSession((_id, { signal }) => {
    inspectionSignal = signal;
    entered();
    return new Promise(resolve => { release = resolve; });
  });
  approve();
  await started;
  session.close("inspection canceled");
  assert.equal(inspectionSignal.aborted, true);
  release(await inspectedTestIdentity(account));
  await assert.rejects(session.waitForApproval(), /inspection canceled/u);
  assert.equal(session.approvedAccountId, null);
});

test("Connect serializes duplicate approvals while native inspection is pending", async () => {
  let release;
  let entered;
  let inspectionCalls = 0;
  const started = new Promise(resolve => { entered = resolve; });
  const { account, session, socket, approve } = nativeInspectedTestSession(() => {
    inspectionCalls++;
    entered();
    return new Promise(resolve => { release = resolve; });
  });
  approve();
  await started;
  approve(2);
  release(await inspectedTestIdentity(account));
  await session.waitForApproval();
  await new Promise(resolve => setImmediate(resolve));
  assert.equal(inspectionCalls, 1);
  assert.equal(socket.readyState, 3);
  await assert.rejects(session.waitForApproval(), /more than one wallet approval/u);
});

test("explicit native inspector cannot silently use a local codec on empty result", async () => {
  const { session, approve } = nativeInspectedTestSession(async () => undefined);
  approve();
  await assert.rejects(session.waitForApproval(), /must be inspected/u);
});

test("the browser Connect package journals frames without a Node buffer polyfill", async () => {
  const compiled = await build({
    stdin: {
      contents: 'export { ConnectQueueJournal, ConnectJournalRecord, ConnectJournalError, ConnectDirection } from "@iroha/iroha-js/connect-browser";',
      resolveDir: process.cwd(),
    },
    platform: "browser", format: "esm", bundle: true, write: false,
  });
  const browser = await import(`data:text/javascript;base64,${Buffer.from(compiled.outputFiles[0].text).toString("base64")}`);
  const options = { storage: "memory" };
  const journal = new browser.ConnectQueueJournal("-_8", options);
  const binary = new browser.ConnectQueueJournal(Uint8Array.of(251, 255), options);
  assert.equal(journal.sessionKey, binary.sessionKey);
  assert.throws(() => new browser.ConnectQueueJournal("-_9", options), browser.ConnectJournalError);
  const direction = browser.ConnectDirection.APP_TO_WALLET;
  await journal.append(direction, 42, [1, 2]);
  const [record] = await journal.popOldest(direction);
  assert.ok(record instanceof browser.ConnectJournalRecord);
  assert.equal(record.sequence, 42n);
});

test("browser-only Connect verifies approval and raw signature using native Torii inspection", async () => {
  const compiled = await build({
    stdin: { contents: [
      'export * from "@iroha/iroha-js/connect-browser";',
      'export { ToriiBrowserClient } from "@iroha/iroha-js/torii-browser";',
      'export { NexusAppClient } from "@iroha/iroha-js/nexus-app";',
    ].join("\n"), resolveDir: process.cwd() },
    platform: "browser", format: "esm", bundle: true, write: false, metafile: true,
  });
  assert.ok(!Object.keys(compiled.metafile.inputs).some(path => /(?:^|\/)native\.js$/u.test(path)));
  const browser = await import(`data:text/javascript;base64,${Buffer.from(`${compiled.outputFiles[0].text}\n//# sourceURL=browser-connect-native-inspection.mjs`).toString("base64")}`);
  const account = makeNativeInspectionFixtureAccount();
  const preview = browser.createConnectSessionPreview({
    networkId: browser.NetworkId.parse(CANONICAL_NETWORK_ID.toString()),
    node: "https://taira.sora.org", nonce: new Uint8Array(16).fill(0x11),
    appKeyPair: testAppPair(),
  });
  const publicClient = new browser.ToriiBrowserClient("https://taira.sora.org", {
    networkId: preview.networkId,
    fetchImpl: async (_url, init) => new Response(JSON.stringify({
      ...JSON.parse(init.body), ...inspectedSingleKey(account.canonicalHex),
    }), { headers: { "content-type": "application/json" } }),
  });
  RecordingWebSocket.instances.length = 0;
  const signingKey = makeSigningKey();
  const session = browser.createConnectAppSession({
    baseUrl: "https://taira.sora.org", preview,
    session: { sid: preview.sidBase64Url, token_app: "token-app", token_relay: "relay-token" },
    webSocketImpl: RecordingWebSocket,
    inspectAccountIdentity: (accountId, options) => publicClient.inspectAccountIdentity(accountId, options),
    resolveAccountSigningKey: signingKeyResolver(signingKey),
  });
  const socket = RecordingWebSocket.instances[0];
  const walletPrivateKey = new Uint8Array(32).fill(0x55);
  socket.open();
  socket.receive(encodeControlFrame({
    sidBytes: preview.sidBytes, dir: 1, seq: 1,
    control: encodeApproveControl(preview, ml_kem768.encapsulate(preview.appKeyPair.publicKey, walletPrivateKey).cipherText, account.accountId, account.privateKey, "relay-token"),
  }));
  const approval = await session.waitForApproval();
  assert.equal(approval.accountId, account.accountId);
  const project = (networkId, baseUrl = "https://taira.sora.org") => new browser.NexusAppClient({
    baseUrl, chainDiscriminant: 753, networkId,
  }).awaitApproval({ sid: preview.sidBase64Url, appSession: session });
  await assert.rejects(project(browser.NetworkId.parse(preview.networkId.literal)), {
    code: "ERR_IROHA_NATIVE_BINDING",
    nativeStatus: "browser_unavailable",
  });
  await assert.rejects(project(browser.NetworkId.fromBytes(new Uint8Array(32).fill(3))), (error) =>
    error.code === "invalid_wallet_approval" && error.cause?.message.includes("another network"));
  await assert.rejects(project(preview.networkId, "https://other-torii.example"), (error) =>
    error.code === "invalid_wallet_approval" && error.cause?.message.includes("exact account, network and Torii URL"));
  const auth = await browser.createConnectCanonicalRequestAuth(session);
  const message = Uint8Array.of(1, 2, 3);
  const signature = auth.sign({ message });
  await flushMicrotasks();
  const keys = deriveKeys(preview, walletPrivateKey);
  const request = decodeAppSignRequest(preview, keys, socket.sent[1]);
  const enveloped = ed25519.sign(
    rawEnvelope(
      account,
      signingKey,
      TORII_CANONICAL_REQUEST_DOMAIN_TAG,
      message,
      NetworkId.parse(preview.networkId.literal),
    ),
    signingKey.privateKey,
  );
  socket.receive(encodeSignResultOk(preview, keys, request.seq, enveloped));
  assert.deepEqual(await signature, enveloped);
  session.close();
});

test("raw requests verify only under the account's signing key, never its transaction key", async () => {
  const message = Buffer.from("iroha-connect login challenge", "utf8");
  const tag = "iroha-connect/v1/login";
  const cases = [
    ["transaction key over the envelope", (account, signingKey) => ed25519.sign(rawEnvelope(account, signingKey, tag, message), account.privateKey), false],
    ["signing key over the bare bytes", (_account, signingKey) => ed25519.sign(message, signingKey.privateKey), false],
    ["signing key over another tag's envelope", (account, signingKey) => ed25519.sign(rawEnvelope(account, signingKey, "iroha-connect/v1/other", message), signingKey.privateKey), false],
    ["signing key over the envelope", (account, signingKey) => ed25519.sign(rawEnvelope(account, signingKey, tag, message), signingKey.privateKey), true],
  ];
  for (const [label, sign, accepted] of cases) {
    const { account, keys, preview, session, socket, signingKey } = await createApprovedTestSession({ nativeInspection: true });
    const pending = session.signRaw(tag, message);
    await flushMicrotasks();
    const request = decodeAppSignRequest(preview, keys, socket.sent[1]);
    assert.equal(request.domainTag, tag, label);
    socket.receive(encodeSignResultOk(preview, keys, request.seq, sign(account, signingKey)));
    if (accepted) {
      assert.deepEqual(Buffer.from(await pending), Buffer.from(sign(account, signingKey)), label);
    } else {
      await assert.rejects(pending, (error) => error instanceof ConnectSignRequestError && error.code === "INVALID_SIGNATURE", label);
    }
    session.close();
  }
});

test("an account without a signing key is refused before the wallet is asked", async () => {
  const { session, socket } = await createApprovedTestSession({ nativeInspection: true, signingKey: null });
  await assert.rejects(
    session.signRaw("iroha-connect/v1/login", Buffer.from("challenge")),
    (error) => error instanceof ConnectSignRequestError && error.code === "SIGNING_KEY_REQUIRED",
  );
  assert.equal(socket.sent.length, 1, "no raw request reaches the wallet");
  await assert.rejects(session.accountSigningKey(), (error) => error.code === "SIGNING_KEY_REQUIRED");
  session.close();
});

test("the default resolver reads the account signing key from Torii", async () => {
  const signingKey = makeSigningKey(5);
  const requested = [];
  const fetchImpl = async (url, init) => {
    requested.push({ url, init });
    return new Response(JSON.stringify({
      public_key: `ed0120${Buffer.from(signingKey.publicKey).toString("hex").toUpperCase()}`,
      generation: signingKey.generation,
    }), { status: 200, headers: { "content-type": "application/json" } });
  };
  const { account, keys, preview, session, socket } = await createApprovedTestSession({
    nativeInspection: true, resolveAccountSigningKey: null, fetchImpl,
  });
  assert.deepEqual(await session.accountSigningKey(), { publicKey: signingKey.publicKey, generation: 5 });
  const message = Buffer.from("challenge", "utf8");
  const pending = session.signRaw("iroha-connect/v1/login", message);
  await flushMicrotasks();
  const request = decodeAppSignRequest(preview, keys, socket.sent[1]);
  const signature = ed25519.sign(rawEnvelope(account, signingKey, "iroha-connect/v1/login", message), signingKey.privateKey);
  socket.receive(encodeSignResultOk(preview, keys, request.seq, signature));
  assert.deepEqual(Buffer.from(await pending), Buffer.from(signature));
  assert.equal(requested.length, 1, "one lookup per session");
  assert.equal(requested[0].url, `https://taira.sora.org/v1/accounts/${encodeURIComponent(account.accountId)}/signing-key`);
  assert.equal(requested[0].init.method, "GET");
  session.close();

  const missing = await createApprovedTestSession({
    nativeInspection: true,
    resolveAccountSigningKey: null,
    fetchImpl: async () => new Response(JSON.stringify({ code: "account_signing_key_not_found" }), { status: 404 }),
  });
  await assert.rejects(missing.session.signRaw("iroha-connect/v1/login", message), (error) => error.code === "SIGNING_KEY_REQUIRED");
  missing.session.close();
});

// Exercise the source recipe through the published SDK entry points with a fresh
// ML-KEM keypair. Only Torii, transport and the wallet's local ledger are doubles.
let bundledStock;
async function stockBrowserRecipe() {
  const compiled = await build({
    entryPoints: ["recipes/stock_connect.mjs"], platform: "browser",
    format: "esm", bundle: true, write: false, metafile: true,
  });
  assert.ok(!Object.keys(compiled.metafile.inputs).some(path => /(?:^|\/)native\.js$/u.test(path)));
  const source = compiled.outputFiles[0].text + "\n//# sourceURL=browser-stock-connect.mjs";
  return import("data:text/javascript;base64," + Buffer.from(source).toString("base64"));
}

async function stockPairing(f, overrides = {}) {
  bundledStock ??= stockBrowserRecipe();
  const { connectStockClaimV1, connectStockSettlementV1 } = await bundledStock;
  const { baseUrl, networkId, networkPrefix, sessionId, xorAssetDefinition, maxFee, owner, slot, amount } = f.pins;
  let registered;
  const inspected = [];
  const opts = {
    baseUrl, networkId: networkId.toString(), networkPrefix, sessionId, xorAssetDefinition, maxFee,
    webSocketImpl: RecordingWebSocket,
    async fetchImpl(url, init) {
      const { origin, pathname } = new URL(url);
      assert.equal(origin, baseUrl);
      assert.equal(init.method, "POST");
      assert.equal(init.credentials, "omit");
      assert.equal(init.redirect, "error");
      const body = JSON.parse(init.body);
      if (pathname === "/v1/accounts/inspect") {
        inspected.push(body.account_id);
        const hex = body.account_id === owner ? f.ownerHex : connectVectors.approval.account_canonical_hex;
        return Response.json({ ...body, ...inspectedSingleKey(hex, "ml-dsa") });
      }
      assert.equal(pathname, "/v1/connect/session");
      assert.equal(registered, undefined);
      registered = body;
      const { node, ...identity } = registered;
      assert.equal(node, baseUrl);
      const uri = (role, token) => "iroha://connect?" + new URLSearchParams({
        ...identity, node, v: "1", role, token, relay: REGISTER_TOKEN_RELAY,
      });
      return Response.json({
        ...identity, wallet_uri: uri("wallet", REGISTER_TOKEN_WALLET), app_uri: uri("app", REGISTER_TOKEN_APP),
        token_app: REGISTER_TOKEN_APP, token_wallet: REGISTER_TOKEN_WALLET,
        token_management: REGISTER_TOKEN_MANAGEMENT, token_relay: REGISTER_TOKEN_RELAY,
      });
    },
  };
  const request = owner
    ? await connectStockClaimV1({ ...opts, owner, slot, amount, ...overrides })
    : await connectStockSettlementV1({ ...opts, sessionRecordBytes: f.record, settlement: f.settlement, ...overrides });
  const launch = new URL(request.walletUri);
  assert.equal(launch.searchParams.get("token"), REGISTER_TOKEN_WALLET);
  assert.equal(launch.searchParams.get("sid"), registered.sid);
  assert.ok(Object.isFrozen(request.terms));
  const preview = {
    sidBytes: Buffer.from(registered.sid, "base64url"),
    appKeyPair: { publicKey: Buffer.from(registered.app_pk, "base64url") },
    networkId: NetworkId.parse(registered.network_id),
  };
  const socket = RecordingWebSocket.instances.at(-1);
  socket.open();
  const coins = new Uint8Array(32).fill(42);
  const { cipherText } = ml_kem768.encapsulate(preview.appKeyPair.publicKey, coins);
  const keys = deriveKeys(preview, coins);
  const { stockAuthority } = await import("./helpers/stockAuthority.js");
  const signer = await stockAuthority();
  const key = { wireTag: 4, publicKey: signer.publicKey };
  const signature = ml_dsa65.sign(
    approvalPreimage(preview, cipherText, signer.authority, REGISTER_TOKEN_RELAY, key), signer.privateKey,
  );
  function approve() {
    socket.receive(encodeControlFrame({
      sidBytes: preview.sidBytes, dir: 1, seq: 1,
      control: encodeApproveControlWithSignature(cipherText, signer.authority, key, signature, encodeRelayWalletSignature, 4),
    }));
  }
  return { request, preview, keys, socket, approve, inspected };
}

test("Stock Connect verifies and finalizes one ML-DSA-65 settlement or independent payer claim", async () => {
  const { fixture, claimFixture } = await import("./helpers/stockWallet.js");
  const { approveStockSettlementV1, approveStockClaimV1 } = await import("../src/stockSettlement.js");
  for (const f of [fixture(), await claimFixture()]) {
    const claim = Boolean(f.pins.owner);
    const candidate = structuredClone(f.settlement);
    const { request, preview, keys, socket, approve, inspected } = await stockPairing(f, { settlement: candidate });
    assert.equal(request.terms.operation, claim ? "ClaimGamePayoutV1" : "SettleStockSessionV1");
    // The app cannot change transaction terms between launch and approval.
    candidate.outcome.winner_slots.splice(0);
    if (!claim) assert.deepEqual(request.terms.winnerSlots, [0, 2]);
    const result = request.sign();
    await assert.rejects(request.sign(), /single use/u);
    approve();
    await Promise.race([new Promise(resolve => setImmediate(resolve)), result]);
    const { kind, txBytes } = decodeAppSignRequest(preview, keys, socket.sent[1]);
    assert.equal(kind, "transaction");
    const approved = await (claim ? approveStockClaimV1 : approveStockSettlementV1)(txBytes, f.pins, f.wallet);
    socket.receive(encodeSignResultOk(preview, keys, 2, approved.signature, 4));
    const finalized = await result;
    assert.equal(finalized.hashHex, approved.hashHex);
    assert.equal(finalized.authority, f.pins.authority);
    assert.deepEqual(Buffer.from(finalized.signedTransaction), Buffer.from(approved.signedTransaction));
    assert.deepEqual(inspected, claim ? [f.pins.authority, f.pins.owner] : [f.pins.authority]);
    socket.close();
  }
});

test("Stock Connect rejects a substituted candidate or invalid terms before registration", async () => {
  const { fixture, claimFixture, hash } = await import("./helpers/stockWallet.js");
  const f = fixture();
  const noNetwork = { fetchImpl() { assert.fail("invalid draft reached Torii"); } };
  for (const changes of [
    { sessionRecordBytes: Uint8Array.of(3, 2, 1) }, { networkId: hash(5) }, { sessionId: hash(5) },
    { maxFee: "0" }, { networkPrefix: undefined }, { baseUrl: "http://torii.example" },
  ]) {
    await assert.rejects(stockPairing(f, { ...changes, ...noNetwork }), /Stock/u);
  }
  f.settlement.outcome.terminal_tick++;
  await assert.rejects(stockPairing(f, noNetwork), /SCP1/u);
  const claim = await claimFixture();
  for (const changes of [{ owner: "" }, { slot: 8 }, { amount: "0" }]) {
    await assert.rejects(stockPairing(claim, { ...changes, ...noNetwork }), /Stock claim/u);
  }
});

test("Stock Connect refuses changed payers, aborted approvals and bad ML-DSA signatures", async () => {
  const { fixture, accounts } = await import("./helpers/stockWallet.js");
  const f = fixture();
  const changed = await stockPairing(f, { expectedAuthority: accounts[0] });
  changed.approve();
  await assert.rejects(changed.request.sign(), /selected direct ML-DSA/u);
  changed.socket.close();
  const controller = new AbortController();
  const aborted = await stockPairing(f, { signal: controller.signal });
  const pending = aborted.request.sign();
  controller.abort();
  await assert.rejects(pending, /closed/u);
  assert.equal(aborted.socket.readyState, 3);
  const { request, socket, preview, keys, approve } = await stockPairing(f);
  const tampered = request.sign();
  approve();
  await Promise.race([new Promise(resolve => setImmediate(resolve)), tampered]);
  socket.receive(encodeSignResultOk(preview, keys, 2, new Uint8Array(3309), 4));
  await assert.rejects(tampered, error => error.code === "INVALID_SIGNATURE");
  socket.close();
});


test("Stock Connect discards an otherwise valid signature received after transaction expiry", async t => {
  const { fixture } = await import("./helpers/stockWallet.js");
  const { approveStockSettlementV1 } = await import("../src/stockSettlement.js");
  const f = fixture();
  const { request, socket, preview, keys, approve } = await stockPairing(f);
  const result = request.sign();
  approve();
  await Promise.race([new Promise(resolve => setImmediate(resolve)), result]);
  const { txBytes } = decodeAppSignRequest(preview, keys, socket.sent[1]);
  const { review, signature } = await approveStockSettlementV1(txBytes, f.pins, f.wallet);
  t.mock.method(Date, "now", () => Number(review.expiresAtMs));
  socket.receive(encodeSignResultOk(preview, keys, 2, signature, 4));
  await assert.rejects(result, /expired/u);
  socket.close();
});
