/** First-release Stock gameplay bytes and browser transaction authentication. */
import assert from "node:assert/strict";
import { createHash } from "node:crypto";
import { readFileSync } from "node:fs";
import test from "node:test";
import { build } from "esbuild";
import { ml_dsa65 } from "@noble/post-quantum/ml-dsa.js";
import { gameHashLiteralV1 } from "../src/game.js";
import {
  decodeGameInstructionArchiveV1, encodeGameInstructionArchiveV1, validateSignedGameArchiveV1,
  noritoEncodeGameValueV1, noritoDecodeGameValueV1,
} from "../src/norito.js";
import { STOCK_REPLAY_PROFILE_ID_V1, STOCK_APPLICATION_ID_V1 } from "../src/noritoGameRegistry.js";
import { stockCheckpointDigestV1, stockReplayProofBytesV1 } from "../src/stockReplay.js";
import { stockAuthority } from "./helpers/stockAuthority.js";
import { inspectToriiAccountIdentityViaNativeTransport } from "../src/nativeAccountInspection.js";
import { NetworkId } from "../src/networkId.js";
import {
  browserTransactionPayloadHashHex, buildBrowserInstructionTransactionPayload,
  validateBrowserInstructionTransactionSignable, finalizeBrowserInstructionTransaction,
} from "../src/transactionCodec.js";

const vectors = JSON.parse(readFileSync(new URL("fixtures/game-v1-codec.json", import.meta.url))).vectors;
const row = (name) => vectors.find(entry => entry.name === name);
const bare = (name) => Buffer.from(row(name).encoded_hex, "hex");
const publicGame = row("OpenGameSessionV1").value;
const profile = gameHashLiteralV1(Buffer.from(STOCK_REPLAY_PROFILE_ID_V1, "hex"));
const gameKey = ml_dsa65.keygen(new Uint8Array(32).fill(0x82));
const inputKey = "ee01a00f" + Buffer.from(gameKey.publicKey).toString("hex").toUpperCase();
const manifest = {
  ...publicGame.manifest, profile_id: profile,
  application_id: gameHashLiteralV1(Buffer.from(STOCK_APPLICATION_ID_V1, "hex")),
  access: { kind: "invite", public_key: inputKey },
};
const join = { ...row("JoinGameSessionV1").value, input_key: inputKey };
const parts = {
  networkIdBytes: new Uint8Array(32).fill(0x41),
  manifestBytes: noritoEncodeGameValueV1("GameManifestV1", manifest),
  admissionBytes: bare("GameAdmissionBodyV1"),
  checkpointBytes: bare("GameCheckpointV1"),
  replay: Uint8Array.of(1, 0, 1, 0, 2, 4, 4, 0, 1, 0, 0, 0),
};
const digest = stockCheckpointDigestV1(parts);
const signature = ml_dsa65.sign(digest, gameKey.secretKey, { extraEntropy: false });
const signed = {
  checkpoint: row("GameCheckpointV1").value,
  signatures: [{ slot: 0, signature: Buffer.from(signature).toString("hex").toUpperCase() }],
  replay: Array.from(parts.replay),
};
const commit = { session_id: signed.checkpoint.session_id, checkpoint: signed, frontier: null };
const outcome = row("GameOutcomeV1").value;
const envelope = row("ExecutionProofEnvelopeV1").value;

test("Stock checkpoint commits the five length-delimited native values and source commits every session byte", () => {
  const hash = createHash("sha3-384").update("sora-cars/iroha/stock/checkpoint/v1\0");
  for (const [field, bytes] of Object.entries(parts)) {
    const length = Buffer.alloc(8);
    length.writeBigUInt64LE(BigInt(bytes.length));
    hash.update(length).update(bytes);
    const changed = Uint8Array.from(bytes);
    changed[0] ^= 1;
    assert.equal(ml_dsa65.verify(signature, stockCheckpointDigestV1({ ...parts, [field]: changed }), gameKey.publicKey), false);
  }
  assert.deepEqual(Buffer.from(digest), hash.digest());
  assert.ok(ml_dsa65.verify(signature, digest, gameKey.publicKey));
  const session = Uint8Array.of(1, 2, 3, 4);
  const source = stockReplayProofBytesV1(session);
  assert.deepEqual(Buffer.from(source), Buffer.concat([
    Buffer.from("SCP1"), createHash("sha3-384").update("sora-cars/iroha/stock/source/v1\0").update(session).digest(),
  ]));
  session[3] ^= 1;
  assert.notDeepEqual(stockReplayProofBytesV1(session), source);
  assert.throws(() => stockReplayProofBytesV1(new Uint8Array()));
  assert.throws(() => stockCheckpointDigestV1({ ...parts, replay: null }));
});

test("Stock uses the exact compact game archives, fixed profile and one signature suite", () => {
  for (const [name, input] of Object.entries({
    OpenGameSessionV1: { ...publicGame, manifest }, JoinGameSessionV1: join, CommitStockCheckpointV1: commit,
  })) {
    const bytes = encodeGameInstructionArchiveV1({ [name]: input });
    assert.deepEqual(decodeGameInstructionArchiveV1(bytes), { [name]: input });
    const altered = Buffer.from(bytes);
    altered[altered.length - 1] ^= 1;
    assert.throws(() => decodeGameInstructionArchiveV1(altered), /CRC/);
    assert.throws(() => decodeGameInstructionArchiveV1(Buffer.concat([bytes, Buffer.of(0)])));
  }
  for (const name of ["ExecutionProofEnvelopeV1", "GameOutcomeV1", "GameCheckpointV1"]) {
    assert.deepEqual(noritoEncodeGameValueV1(name, row(name).value), bare(name));
  }
  const native = encodeGameInstructionArchiveV1({ OpenGameSessionV1: publicGame });
  assert.ok(native.includes(Buffer.from(row("OpenGameSessionV1").framed_hex, "hex")));
  const encode = value => noritoEncodeGameValueV1("SignedStockCheckpointV1", value);
  const bytes = encode({ ...signed, replay: parts.replay });
  assert.deepEqual(noritoDecodeGameValueV1("SignedStockCheckpointV1", bytes), signed);
  assert.deepEqual(bytes, encode(signed));
  const installed = row("SignedGameCheckpointV1");
  assert.deepEqual(noritoEncodeGameValueV1(installed.name, installed.value), bare(installed.name));
  assert.throws(() => noritoDecodeGameValueV1(installed.name, bytes));
  assert.throws(() => noritoDecodeGameValueV1("SignedStockCheckpointV1", bare(installed.name)));
  assert.throws(() => noritoEncodeGameValueV1(installed.name, { ...installed.value, replay: [] }));
  assert.throws(() => noritoEncodeGameValueV1(installed.name, {
    checkpoint: signed.checkpoint, signatures: signed.signatures,
  }), /Ed25519/);
  assert.throws(() => encodeGameInstructionArchiveV1({ CommitGameCheckpointV1: commit }));
  assert.throws(() => encodeGameInstructionArchiveV1({ CommitStockCheckpointV1: {
    ...commit, checkpoint: installed.value,
  } }));
  assert.throws(() => encodeGameInstructionArchiveV1({ CommitStockCheckpointV1: {
    ...commit, checkpoint: { ...signed, replay: [] },
  } }), /replay prefix/);
  assert.throws(() => encode({ ...signed, replay: new Uint8Array(512 * 1024 + 1) }), /512/);
  const classical = { slot: 1, signature: "AA".repeat(64) };
  assert.throws(() => encode({ ...signed, signatures: [classical] }), /ML-DSA-65/);
  assert.throws(() => encode({ ...signed, signatures: [...signed.signatures, classical] }), /mixes/);
  assert.throws(() => encode({ ...signed, signatures: [{ slot: 0, signature: "AB".repeat(3308) }] }));
  assert.throws(() => encode({ checkpoint: signed.checkpoint, signatures: signed.signatures }), /missing/);
  assert.throws(() => encodeGameInstructionArchiveV1({ JoinGameSessionV1: { ...join, invitation: classical.signature } }), /suite/);
  assert.throws(() => encodeGameInstructionArchiveV1({ JoinGameSessionV1: { ...join, input_key: inputKey.slice(0, -2) } }));
  assert.throws(() => encodeGameInstructionArchiveV1({ JoinGameSessionV1: {
    ...join, input_key: "ee01a00f" + "00".repeat(1952),
  } }), /nonzero/);
  assert.throws(() => noritoEncodeGameValueV1("GameManifestV1", { ...manifest, profile_id: publicGame.manifest.profile_id }), /profile/);
  assert.throws(() => encodeGameInstructionArchiveV1({ CommitStockCheckpointV1: {
    ...commit, frontier: { ...row("GameCommitmentSetBodyV1").value, signatures: [classical] },
  } }), /same signature suite/);
  assert.throws(() => noritoEncodeGameValueV1("RaceSlotSignatureV1", signed.signatures[0]));
  assert.throws(() => encodeGameInstructionArchiveV1({ ExtraV1: {}, JoinGameSessionV1: join }));
});

test("browser package verifies an ML-DSA-65 witness without loading the native runtime", async () => {
  const compiled = await build({
    stdin: { contents: [
      'export * from "@iroha/iroha-js/transaction-codec";',
      'export { NetworkId, ToriiBrowserClient } from "@iroha/iroha-js/browser";',
    ].join("\n"), resolveDir: process.cwd() },
    platform: "browser", format: "esm", bundle: true, write: false, metafile: true,
  });
  assert.ok(!Object.keys(compiled.metafile.inputs).some(path => /(?:^|\/)native\.js$/u.test(path)));
  const code = compiled.outputFiles[0].text + "\n//# sourceURL=stock-game-browser.mjs";
  const sdk = await import(`data:text/javascript;base64,${Buffer.from(code).toString("base64")}`);
  const { authority, publicKey, privateKey, networkId: id, baseUrl, networkPrefix } = await stockAuthority();
  const networkId = sdk.NetworkId.parse(id.toString());
  const fixture = JSON.parse(readFileSync(new URL("../../../fixtures/connect/session_vectors.json", import.meta.url))).approval;
  const client = new sdk.ToriiBrowserClient(baseUrl, {
    networkId,
    fetchImpl: async (_url, init) => new Response(JSON.stringify({
      ...JSON.parse(init.body), account_id_hex: fixture.account_canonical_hex,
      kind: "single_key", curve_id: 2, algorithm: "ml-dsa", controller: { status: "absent" },
    }), { headers: { "content-type": "application/json" } }),
  });
  const nativeIdentity = await client.inspectAccountIdentity(authority);
  const identity = { networkId, networkPrefix, authority, nativeIdentity, baseUrl };
  const proof = {
    ...envelope, profile_id: profile, statement: { ...envelope.statement, network_id: id.toString() },
    proof_bytes: Array.from(stockReplayProofBytesV1(Uint8Array.of(1, 2, 3))),
  };
  const settlement = { session_id: proof.statement.session_id, proof, outcome };
  for (const instruction of [
    { OpenGameSessionV1: { ...publicGame, manifest } }, { JoinGameSessionV1: join },
    { CommitStockCheckpointV1: commit }, { SettleStockSessionV1: settlement },
  ]) {
    const payloadBytes = sdk.buildBrowserInstructionTransactionPayload({
      ...identity, creationTimeMs: 1234, ttlMs: 60000, instructions: [instruction],
      feePayment: { payer: "authority", chargeLimits: [{ kind: "nexus", assetDefinitionId: publicGame.asset_definition, maxAmount: "1" }] },
    });
    const payloadHashHex = sdk.browserTransactionPayloadHashHex(payloadBytes, networkPrefix);
    const signable = sdk.validateBrowserInstructionTransactionSignable({
      ...identity, payloadBytes, payloadHashHex, signingPublicKey: publicKey, signatureAlgorithm: "ml-dsa",
    }, { authority, signingPublicKey: publicKey, networkId, networkPrefix });
    const sig = ml_dsa65.sign(Buffer.from(payloadHashHex, "hex"), privateKey, { extraEntropy: false });
    const { signedTransaction, hashHex } = sdk.finalizeBrowserInstructionTransaction(signable, sig, publicKey);
    assert.equal(sdk.browserSignedTransactionHashHex(signedTransaction, networkPrefix), hashHex);
    for (const patch of [
      { baseUrl: "https://other.example" }, { nativeIdentity: { ...nativeIdentity } }, { authority: authority + "x" },
      { networkId: sdk.NetworkId.fromBytes(new Uint8Array(32).fill(3)) }, { signatureAlgorithm: "ed25519" },
      { signingPublicKey: gameKey.publicKey },
    ]) assert.throws(() => sdk.validateBrowserInstructionTransactionSignable({ ...signable, ...patch }));
    assert.throws(() => sdk.validateBrowserInstructionTransactionSignable(signable, { networkPrefix: 1 }));
    sig[0] ^= 1;
    assert.throws(() => sdk.finalizeBrowserInstructionTransaction(signable, sig, publicKey), /signature/i);
  }
});

test("direct browser claim requires a separate, current inspection for its exact destination", async (t) => {
  t.mock.timers.enable({ apis: ["Date"], now: 1000000 });
  const { publicKey, authority, networkId, networkPrefix, baseUrl, nativeIdentity } = await stockAuthority();
  const id = JSON.parse(readFileSync(new URL("../../../fixtures/account/id_commitment_vectors.json", import.meta.url)))
    .positive.find(entry => entry.name === "single-ml-dsa-65");
  const destination = id.i105.sora;
  const inspect = (extra = {}) => inspectToriiAccountIdentityViaNativeTransport({
    accountId: destination, networkId, baseUrl, ...extra,
  }, async ({ body }) => ({
    ...JSON.parse(body), account_id_hex: id.canonical_hex, kind: "single_key",
    curve_id: 2, algorithm: "ml-dsa", controller: { status: "absent" },
  }));
  const payoutIdentity = await inspect();
  const identity = { networkId, networkPrefix, authority, nativeIdentity, baseUrl, payoutIdentity };
  const claim = { session_id: publicGame.session_id, slot: 0, destination, amount: "1" };
  const input = {
    ...identity, creationTimeMs: Date.now(), ttlMs: 60000, instructions: [{ ClaimGamePayoutV1: claim }],
    feePayment: { payer: "authority", chargeLimits: [] },
  };
  const payloadBytes = buildBrowserInstructionTransactionPayload(input);
  const payloadHashHex = browserTransactionPayloadHashHex(payloadBytes, networkPrefix);
  const signable = validateBrowserInstructionTransactionSignable({
    ...identity, payloadBytes, payloadHashHex, signingPublicKey: publicKey, signatureAlgorithm: "ml-dsa",
  });
  assert.equal(signable.payoutIdentity, payoutIdentity);
  const archive = encodeGameInstructionArchiveV1({ ClaimGamePayoutV1: claim }, {
    literal: destination, canonical: Buffer.from(id.canonical_hex.slice(2), "hex"),
  });
  assert.ok(payloadBytes.includes(archive));
  validateSignedGameArchiveV1(archive);
  for (const replacement of [
    undefined, nativeIdentity, { ...payoutIdentity }, await inspect({ baseUrl: "https://other.example" }),
    await inspect({ networkId: NetworkId.fromBytes(new Uint8Array(32).fill(5)) }),
    (await stockAuthority()).nativeIdentity,
  ]) {
    const patch = { payoutIdentity: replacement };
    assert.throws(() => buildBrowserInstructionTransactionPayload({ ...input, ...patch }));
    assert.throws(() => validateBrowserInstructionTransactionSignable({ ...signable, ...patch }));
  }
  assert.throws(() => buildBrowserInstructionTransactionPayload({
    ...input, instructions: [{ ClaimGamePayoutV1: { ...claim, destination: authority } }],
  }), /destination/);
  for (const change of [
    { instructions: [...input.instructions, ...input.instructions] },
    { instructions: [{ JoinGameSessionV1: join }] },
    { creationTimeMs: Date.now() + 1 }, { ttlMs: 120001 },
  ]) assert.throws(() => buildBrowserInstructionTransactionPayload({ ...input, ...change }));
  t.mock.timers.tick(60000);
  assert.throws(() => validateBrowserInstructionTransactionSignable(signable), /expired/);
  t.mock.timers.tick(60000);
  assert.throws(() => buildBrowserInstructionTransactionPayload({ ...input, creationTimeMs: Date.now() }), /stale/);
  assert.throws(() => finalizeBrowserInstructionTransaction(signable, new Uint8Array(), publicKey), /stale/);
});
