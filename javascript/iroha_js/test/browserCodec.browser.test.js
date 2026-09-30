import test from "node:test";
import assert from "node:assert/strict";
import { readFile } from "node:fs/promises";
import vm from "node:vm";
import { webcrypto } from "node:crypto";
import { build } from "esbuild";
import { ed25519 } from "@noble/curves/ed25519";

const nativeFixture = JSON.parse(await readFile(new URL("../../../fixtures/norito_rpc/browser_transfer_codec_v1.json", import.meta.url), "utf8"));
const sponsorFixture = JSON.parse(await readFile(new URL("../../../fixtures/norito_rpc/browser_transfer_sponsor_codec_v1.json", import.meta.url), "utf8"));
const accountInstructionFixture = JSON.parse(await readFile(new URL("../../../fixtures/norito_rpc/browser_accounts_instructions_codec_v1.json", import.meta.url), "utf8"));
const argumentFixture = JSON.parse(await readFile(new URL("../../../fixtures/norito_rpc/browser_arguments_codec_v1.json", import.meta.url), "utf8"));
const source = `import { NetworkId, ToriiBrowserCodec, ToriiBrowserClient, browserSignedTransactionHashHex } from "@iroha/iroha-js/browser";
import { buildCanonicalJsonRequest } from "@iroha/iroha-js/canonical-request";
globalThis.sdk = { NetworkId, ToriiBrowserCodec, ToriiBrowserClient, browserSignedTransactionHashHex, buildCanonicalJsonRequest };`;
const bundle = await build({ stdin: { contents: source, resolveDir: new URL("..", import.meta.url).pathname },
  bundle: true, platform: "browser", format: "iife", write: false, metafile: true });
const context = vm.createContext({ Uint8Array, ArrayBuffer, Response, Headers, URL, URLSearchParams, TextDecoder, TextEncoder,
  AbortSignal, crypto: webcrypto, setTimeout, clearTimeout });
vm.runInContext(bundle.outputFiles[0].text, context);
const { sdk } = context;

function realm(value) {
  const json = JSON.stringify(value);
  return vm.runInContext(`JSON.parse(${JSON.stringify(json)}, (key, value) => key === "networkId" ? sdk.NetworkId.parse(value) : value)`, context);
}
function input(fixture = nativeFixture) {
  const request = structuredClone(fixture.request);
  return realm({ networkId: sdk.NetworkId.parse(request.network_id), networkPrefix: request.network_prefix,
    authority: request.authority.account_id, authorityPublicKeyHex: request.authority.public_key_hex,
    destinationAccountId: request.destination.account_id, destinationPublicKeyHex: request.destination.public_key_hex,
    sourceAssetHoldingId: request.source_asset_holding_id, quantity: request.quantity,
    feePayment: request.fee_payment.payer === "authority" ? { payer: "authority", chargeLimits: [] } : {
      payer: "sponsor", programId: `${request.fee_payment.value.program_id.sponsor}/${request.fee_payment.value.program_id.name}`,
      programRevision: request.fee_payment.value.program_revision, chargeLimits: [] },
    ...(request.sponsor ? { sponsorPublicKeyHex: request.sponsor.public_key_hex } : {}), metadata: request.metadata,
    creationTimeMs: request.creation_time_ms, ttlMs: request.ttl_ms, nonce: request.nonce });
}
function client(transform = (value) => value, calls = [], fixture = nativeFixture) {
  return new sdk.ToriiBrowserCodec("https://torii.example", { fetch: async (url, init) => {
    calls.push({ url, init });
    const value = transform(structuredClone(fixture.response));
    return new Response(JSON.stringify(value), { headers: { "Content-Type": "application/json" } });
  } });
}

test("real browser export graph contains no native Node loader or WebAssembly", () => {
  assert.ok(Object.keys(bundle.metafile.inputs).some((path) => path.endsWith("native.browser.js")));
  assert.ok(!Object.keys(bundle.metafile.inputs).some((path) => /(?:^|\/)native\.js$/u.test(path)));
  assert.doesNotMatch(bundle.outputFiles[0].text, /WebAssembly\.(?:instantiate|compile)|node:fs/u);
});

test("native golden transfer is independently reproduced and signed only by local callback", async () => {
  const calls = [];
  const prepared = await client(undefined, calls).prepareTransfer(input());
  assert.equal(calls.length, 1);
  assert.equal(calls[0].url, "https://torii.example/v1/codec/transfer");
  assert.deepEqual(JSON.parse(calls[0].init.body), nativeFixture.request);
  assert.equal(calls[0].init.credentials, "omit");
  assert.equal(calls[0].init.redirect, "error");
  assert.equal(prepared.signable.payloadHashHex, nativeFixture.response.payload_hash_hex);
  const before = Uint8Array.from(prepared.signable.payloadBytes);
  prepared.signable.payloadBytes.fill(0);
  prepared.signable.signingPublicKey.fill(0);
  assert.deepEqual(Uint8Array.from(prepared.signable.payloadBytes), before);
  const privateKey = new Uint8Array(32).fill(1);
  let signed = false;
  const result = await prepared.sign(async (message, signable) => {
    signed = true;
    assert.equal(Buffer.from(message).toString("hex"), nativeFixture.response.payload_hash_hex);
    assert.equal(signable.authority, nativeFixture.request.authority.account_id);
    return ed25519.sign(message, privateKey);
  });
  assert.equal(signed, true);
  assert.equal(calls.length, 1);
  assert.equal(sdk.browserSignedTransactionHashHex(result.signedTransaction, 753), result.hashHex);
  assert.throws(() => prepared.finalize(new Uint8Array(64).fill(1)), /signature/iu);
});

test("native sponsor golden binds exact sponsor program, revision and controller", async () => {
  const calls = [];
  const codec = client(undefined, calls, sponsorFixture);
  const prepared = await codec.prepareTransfer(input(sponsorFixture));
  assert.deepEqual(JSON.parse(calls[0].init.body), sponsorFixture.request);
  assert.equal(prepared.signable.payloadHashHex, sponsorFixture.response.payload_hash_hex);
  await assert.rejects(codec.prepareTransfer(realm({ ...input(sponsorFixture),
    feePayment: { ...input(sponsorFixture).feePayment, programRevision: 2 } })), /pinned transfer intent/u);
  await assert.rejects(client((value) => ({ ...value, sponsor: value.authority }), [], sponsorFixture)
    .prepareTransfer(input(sponsorFixture)), /pinned controller/u);
});

test("changed server account, network, payload, hash and extra fields cannot reach signing", async () => {
  for (const transform of [
    (value) => ({ ...value, network_prefix: 369 }),
    (value) => ({ ...value, submitted: true }),
    (value) => ({ ...value, authority: value.destination }),
    (value) => ({ ...value, destination: value.authority }),
    (value) => ({ ...value, payload_b64: Buffer.from("changed").toString("base64") }),
    (value) => ({ ...value, payload_hash_hex: "00".repeat(32) }),
    (value) => ({ ...value, signing_message_b64: value.payload_b64 }),
  ]) await assert.rejects(client(transform).prepareTransfer(input()));
});

test("changed intent and private-key input fail before the codec request", async () => {
  const calls = [];
  await assert.rejects(client(undefined, calls).prepareTransfer(realm({ ...input(), privateKeyHex: "secret" })));
  await assert.rejects(client(undefined, calls).prepareTransfer(realm({ ...input(), ttlMs: 0 })));
  await assert.rejects(client(undefined, calls).prepareTransfer(realm({ ...input(), quantity: "1.250" })));
  await assert.rejects(client(undefined, calls).prepareTransfer(realm({ ...input(), authorityPublicKeyHex: "00".repeat(32) })));
  assert.equal(calls.length, 0);
  await assert.rejects(client().prepareTransfer(realm({ ...input(), quantity: "2" })), /pinned transfer intent/u);
});

test("native account admission supports actual browser canonical auth and rejects foreign networks", async () => {
  const transfer = input();
  let admissionRequest;
  const codec = new sdk.ToriiBrowserCodec("https://torii.example", { fetch: async (url, init) => {
    assert.equal(url, "https://torii.example/v1/codec/accounts");
    admissionRequest = JSON.parse(init.body);
    return new Response(JSON.stringify({ schema: "iroha.browser_accounts_codec.v1",
      network_id: nativeFixture.request.network_id, network_prefix: 753,
      accounts: [nativeFixture.response.authority] }), { headers: { "Content-Type": "application/json" } });
  } });
  const [account] = await codec.admitAccounts(realm({ networkId: transfer.networkId, networkPrefix: 753,
    accounts: [{ accountId: transfer.authority, publicKeyHex: transfer.authorityPublicKeyHex }] }));
  assert.equal(admissionRequest.accounts[0].public_key_hex, transfer.authorityPublicKeyHex);
  assert.equal(account.toI105(), transfer.authority);
  assert.equal(account.canonicalHex(), nativeFixture.response.authority.canonical_hex);
  assert.equal(Buffer.from(account.accountArchiveBytes()).toString("base64"), nativeFixture.response.authority.account_archive_b64);
  account.accountArchiveBytes().fill(0);
  assert.equal(Buffer.from(account.accountArchiveBytes()).toString("base64"), nativeFixture.response.authority.account_archive_b64);
  assert.throws(() => account.toI105(369), /prefix/u);
  const request = await sdk.buildCanonicalJsonRequest({ accountId: account, networkId: transfer.networkId,
    path: "/v1/accounts/query", body: {}, timestampMs: 123, nonce: "browser-test",
    sign: ({ message }) => ed25519.sign(message, new Uint8Array(32).fill(1)) });
  assert.equal(request.headers["X-Iroha-Account"], nativeFixture.response.authority.canonical_hex);
  const foreign = sdk.NetworkId.fromBytes(new Uint8Array(32).fill(0x55));
  await assert.rejects(sdk.buildCanonicalJsonRequest({ accountId: account, networkId: foreign,
    path: "/v1/accounts/query", body: {}, sign: () => { throw new Error("must not sign"); } }), /another network/u);
});

test("native multisig admission and instruction frames work in the actual browser graph", async () => {
  const transfer = input();
  const calls = [];
  const codec = new sdk.ToriiBrowserCodec("https://torii.example", { fetch: async (url, init) => {
    calls.push({ url, body: JSON.parse(init.body) });
    return new Response(JSON.stringify(url.endsWith("/accounts") ? {
      schema: "iroha.browser_accounts_codec.v1", network_id: nativeFixture.request.network_id,
      network_prefix: 753, accounts: [accountInstructionFixture.multisig],
    } : { schema: "iroha.browser_instructions_codec.v1", network_id: nativeFixture.request.network_id,
      network_prefix: 753, instruction_frames_b64: [accountInstructionFixture.instruction_frame_b64], instructions:[accountInstructionFixture.instruction] }),
    { headers: { "Content-Type": "application/json" } });
  } });
  const [account] = await codec.admitAccounts(realm({ networkId: transfer.networkId, networkPrefix: 753,
    accounts: [{ accountId: accountInstructionFixture.multisig.account_id }] }));
  assert.equal(account.publicKeyHex, null);
  assert.equal(Buffer.from(account.accountArchiveBytes()).toString("base64"), accountInstructionFixture.multisig.account_archive_b64);
  account.accountArchiveBytes().fill(0);
  assert.equal(Buffer.from(account.accountArchiveBytes()).toString("base64"), accountInstructionFixture.multisig.account_archive_b64);
  assert.equal(account.canonicalHex(), accountInstructionFixture.multisig.canonical_hex);
  const canonical = account.canonicalBytes(); canonical.fill(0);
  assert.equal(account.canonicalHex(), accountInstructionFixture.multisig.canonical_hex);
  assert.throws(() => account.controllerInfo(), /single Ed25519/u);
  const [frame] = await codec.encodeInstructions(realm({ networkId: transfer.networkId, networkPrefix: 753,
    instructions: [accountInstructionFixture.instruction] }));
  assert.equal(Buffer.from(frame).toString("base64"), accountInstructionFixture.instruction_frame_b64);
  assert.deepEqual(calls[1].body.instructions, [accountInstructionFixture.instruction]);
  await assert.rejects(codec.admitAccounts(realm({ networkId: transfer.networkId, networkPrefix: 753,
    accounts: [{ accountId: transfer.authority }] })), /pinned identity/u);
});

test("native account archive substitution and noncanonical base64 fail before local signing", async () => {
  for (const account_archive_b64 of [nativeFixture.response.destination.account_archive_b64,
    nativeFixture.response.authority.account_archive_b64 + "=", Buffer.alloc(8193).toString("base64")]) {
    await assert.rejects(client((value) => ({ ...value, authority: { ...value.authority, account_archive_b64 } })).prepareTransfer(input()));
  }
});


test("native compiled ABI arguments bind exact artifact, reviewed JSON and canonical frames in the browser", async () => {
  const makeInput = () => {
    const request = argumentFixture.request;
    const value = realm({ networkId: request.network_id, networkPrefix: request.network_prefix,
      codeHashHex: request.code_hash_hex, entrypoint: request.entrypoint, payload: request.payload });
    value.artifact = Uint8Array.from(Buffer.from(request.code_b64,"base64"));
    return value;
  };
  let calls = 0;
  const codec = (change = (response) => response) => new sdk.ToriiBrowserCodec("https://torii.example", { fetch: async(url,options) => {
    calls += 1; assert.equal(url,"https://torii.example/v1/codec/arguments");
    assert.deepEqual(JSON.parse(options.body),argumentFixture.request);
    return new Response(JSON.stringify(change(structuredClone(argumentFixture.response))), { headers:{"Content-Type":"application/json"} });
  } });
  const admitted = await codec().encodeContractArguments(makeInput());
  assert.equal(Buffer.from(admitted.argumentRecordBytes).toString("base64"),argumentFixture.response.argument_record_b64);
  assert.equal(Buffer.from(admitted.argumentSchemaBytes).toString("base64"),argumentFixture.response.argument_schema_b64);
  admitted.argumentRecordBytes.fill(0);
  assert.equal(Buffer.from(admitted.argumentRecordBytes).toString("base64"),argumentFixture.response.argument_record_b64);
  const changed = makeInput(); changed.artifact[20] ^= 1;
  const before = calls; await assert.rejects(codec().encodeContractArguments(changed),/pinned code hash/u); assert.equal(calls,before);
  for (const change of [(response) => ({...response,entrypoint:"other"}),
    (response) => ({...response,payload:{...response.payload,memo:"changed"}}),
    (response) => ({...response,argument_record_b64:response.argument_record_b64+"="}),
    (response) => ({...response,argument_schema_b64:response.argument_record_b64}),
    (response) => ({...response,argument_record_b64:null})]) {
    await assert.rejects(codec(change).encodeContractArguments(makeInput()));
  }
  const secret = makeInput(); secret.privateKeyHex = "secret";
  await assert.rejects(codec().encodeContractArguments(secret),/unsupported field/u);
});


test("native frame projection preserves exact frames in the real browser",async()=>{
 const frames=[Uint8Array.from(Buffer.from(accountInstructionFixture.instruction_frame_b64,"base64"))];
 const make=(change=(v)=>v)=>new sdk.ToriiBrowserCodec("https://torii.example",{fetch:async(url,init)=>{
  assert.equal(url,"https://torii.example/v1/codec/instructions");assert.deepEqual(JSON.parse(init.body).instructions,[accountInstructionFixture.instruction_frame_b64]);
  return new Response(JSON.stringify(change({schema:"iroha.browser_instructions_codec.v1",network_id:nativeFixture.request.network_id,network_prefix:753,instruction_frames_b64:[accountInstructionFixture.instruction_frame_b64],instructions:[accountInstructionFixture.instruction]})),{headers:{"Content-Type":"application/json"}});
 }});
 const request=realm({networkId:input().networkId,networkPrefix:753});request.instructionFrames=frames;
 assert.equal(JSON.stringify(await make().decodeInstructions(request)),JSON.stringify([accountInstructionFixture.instruction]));
 await assert.rejects(make(v=>({...v,instruction_frames_b64:[nativeFixture.response.transaction_payload_b64]})).decodeInstructions(request));
 await assert.rejects(make(v=>({...v,network_prefix:369})).decodeInstructions(request));
});
