// Copyright 2026 Hyperledger Iroha Contributors
// SPDX-License-Identifier: Apache-2.0

import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import test from "node:test";

import { NexusAppClient } from "../src/nexusApp.js";
import { NetworkId } from "../src/networkId.js";
import { finalizeBrowserSignedTransaction } from "../src/transactionCodec.js";

const HASH_HEX = "ab".repeat(32);
const fixture = JSON.parse(
  readFileSync(
    new URL("../../../fixtures/sdk/nexus_connect_transfer_v1.json", import.meta.url),
    "utf8",
  ),
);
const fixtureNetworkId = NetworkId.parse(fixture.transfer_input.network_id);
const fixtureChainDiscriminant = fixture.transfer_input.account_chain_discriminant;
const fixtureTransactionHash = fixture.expected.signed_transaction_hash_hex;
const receiptHeaders = {
  "x-iroha-entrypoint-hash": fixtureTransactionHash,
  "x-iroha-signed-transaction-hash": fixtureTransactionHash,
};
// Rust TransactionSubmissionReceipt::sign using Ed25519 seed [0x42; 32] for
// nexus_connect_transfer_v1.
const signedReceipt = {
  payload: {
    entrypoint_hash: "hash:0BD7C63CCD1F14AF0C7F7AA808601D59BDC1449B3F15207D6E346DD8F8F766CB#4A38",
    signed_transaction_hash: "hash:0BD7C63CCD1F14AF0C7F7AA808601D59BDC1449B3F15207D6E346DD8F8F766CB#4A38",
    submitted_at_ms: 1234567890,
    submitted_at_height: 7,
    signer: "ed01202152F8D19B791D24453242E15F2EAB6CB7CFFA7B6A5ED30097960E069881DB12",
  },
  signature: "A96305DF5E442DB6EA7D825EA57AF5A349E9E27A4CEBB1CAD9DDE9CF61167C34E96B5F87C90D1E95E06128285CCD02A829B42818E9D8FF6A3100001EB1A24D0C",
};

function hexBytes(value) {
  return Uint8Array.from(
    value.match(/../gu),
    (octet) => Number.parseInt(octet, 16),
  );
}

function fixtureSignable() {
  return {
    networkId: fixtureNetworkId,
    networkPrefix: fixtureChainDiscriminant,
    payloadBytes: hexBytes(fixture.expected.payload_bytes_hex),
    payloadHashHex: fixture.expected.payload_hash_hex,
    authority: fixture.transfer_input.authority,
    signingPublicKey: hexBytes(fixture.connect.approval_frame.signing_public_key_hex),
    signatureAlgorithm: "ed25519",
  };
}

function fixtureSignedTransaction() {
  const signable = fixtureSignable();
  return finalizeBrowserSignedTransaction(
    signable,
    hexBytes(fixture.expected.wallet_signature_hex),
    signable.signingPublicKey,
  ).signedTransaction;
}

function fixtureFeePayment() {
  return {
    payer: fixture.transfer_input.fee_payment.payer,
    chargeLimits: [...fixture.transfer_input.fee_payment.value.charge_limits],
    gasLimit: fixture.transfer_input.fee_payment.value.gas_limit,
  };
}

function mockResponse(status, body = "", headers = { "content-type": "application/json" }) {
  const encoded = new TextEncoder().encode(body);
  const normalizedHeaders = new Map(
    Object.entries(headers).map(([key, value]) => [key.toLowerCase(), String(value)]),
  );
  return {
    status,
    headers: {
      get(name) {
        return normalizedHeaders.get(String(name).toLowerCase()) ?? null;
      },
    },
    async arrayBuffer() {
      return encoded.buffer.slice(
        encoded.byteOffset,
        encoded.byteOffset + encoded.byteLength,
      );
    },
  };
}

function pipelineStatus(
  kind,
  {
    hash = HASH_HEX,
    blockHeight,
    scope = "global",
    resolvedFrom = "queue",
  } = {},
) {
  return {
    hash,
    status: {
      kind,
      ...(blockHeight === undefined ? {} : { block_height: blockHeight }),
    },
    scope,
    resolved_from: resolvedFrom,
  };
}

function authoritativeAppliedStatus(hash = HASH_HEX, blockHeight = 1) {
  return pipelineStatus("Applied", {
    hash,
    blockHeight,
    resolvedFrom: "state",
  });
}

function statusMiss(hash = HASH_HEX, scope = "global") {
  return {
    code: "pipeline_transaction_status_not_found",
    message: "No transaction status is available for the exact requested hash and scope.",
    details: { pipeline_transaction_status_not_found: { hash, scope } },
  };
}

test("browser Nexus runtime does not depend on a global Buffer shim", async () => {
  const signed = Uint8Array.from(fixtureSignedTransaction());
  const originalBuffer = globalThis.Buffer;
  let digest;
  let submittedBody;
  try {
    globalThis.Buffer = undefined;
    const browserModule = await import(
      new URL(`../src/nexusApp.js?no-global-buffer=${Date.now()}`, import.meta.url)
    );
    digest = browserModule.nexusPayloadHashHex(Uint8Array.from([1]));
    const client = new browserModule.NexusAppClient({
      chainDiscriminant: fixtureChainDiscriminant,
      toriiBaseUrl: "https://torii.example",
      async fetchImpl(_url, init) {
        submittedBody = Uint8Array.from(init.body);
        return mockResponse(202, "", receiptHeaders);
      },
    });
    assert.equal(await client.toriiClient.submitTransaction(signed), null);
  } finally {
    globalThis.Buffer = originalBuffer;
  }
  assert.match(digest, /^[0-9a-f]{64}$/u);
  assert.deepEqual(submittedBody, signed);
});

test("browser Nexus cancellation reaches an in-flight submission without starting a status read", async () => {
  const controller = new AbortController();
  const started = Promise.withResolvers();
  const pending = Promise.withResolvers();
  const calls = [];
  const client = new NexusAppClient({
    chainDiscriminant: fixtureChainDiscriminant,
    networkId: fixtureNetworkId,
    toriiBaseUrl: "https://torii.example",
    fetchImpl(_url, init) {
      calls.push(init.method);
      init.signal.addEventListener("abort", (event) => event.stopImmediatePropagation());
      started.resolve(init.signal);
      return pending.promise;
    },
  });
  const reason = new Error("stop waiting");
  const result = client.finalizeAndSubmit(fixtureSignable(), hexBytes(fixture.expected.wallet_signature_hex),
    { signal: controller.signal });
  const signal = await started.promise;
  controller.abort(reason);
  await assert.rejects(result, {
    code: "submission_outcome_unknown", submissionState: "unknown", cause: reason,
    signedTransactionHashHex: fixtureTransactionHash,
  });
  assert.equal(signal.aborted, true);
  let cancellations = 0;
  pending.resolve(new Response(new ReadableStream({
    cancel() { cancellations++; },
  }), { status: 202, headers: receiptHeaders }));
  await new Promise((resolve) => setImmediate(resolve));
  assert.equal(cancellations, 1);
  assert.deepEqual(calls, ["POST"]);
});

test("browser Nexus default Torii transport submits exact signed bytes", async () => {
  const calls = [];
  const client = new NexusAppClient({
    chainDiscriminant: fixtureChainDiscriminant,
    toriiBaseUrl: "https://torii.example/gateway/v1/",
    async fetchImpl(url, init) {
      calls.push({ url, init, body: Buffer.from(init.body) });
      return mockResponse(
        202,
        JSON.stringify(signedReceipt),
        { ...receiptHeaders, "content-type": "application/json" },
      );
    },
  });
  const signed = Uint8Array.from(fixtureSignedTransaction());
  const original = Buffer.from(signed);
  const receipt = await client.toriiClient.submitTransaction(signed);

  assert.deepEqual(receipt, signedReceipt);
  assert.equal(calls.length, 1);
  assert.equal(
    calls[0].url,
    "https://torii.example/gateway/v1/pipeline/transactions",
  );
  assert.equal(calls[0].init.method, "POST");
  assert.equal(calls[0].init.headers["Content-Type"], "application/x-norito");
  assert.equal(calls[0].init.headers.Accept, "application/json");
  assert.equal(calls[0].init.credentials, "omit");
  assert.equal(calls[0].init.redirect, "error");
  assert.equal(calls[0].init.referrerPolicy, "no-referrer");
  assert.equal(calls[0].init.signal.aborted, true);
  assert.deepEqual(calls[0].body, Buffer.from(signed));
  signed.fill(0xff);
  assert.deepEqual(calls[0].body, original);
  assert.deepEqual(Buffer.from(calls[0].init.body), original);
});

test("browser Nexus checks admission status, URL and both identities before accepting receipts", async () => {
  const signed = fixtureSignedTransaction();
  const json = { ...receiptHeaders, "content-type": "application/json" };
  const other = "hash:ABABABABABABABABABABABABABABABABABABABABABABABABABABABABABABABAB#B99E";
  for (const response of [
    ...[200, 201, 204].map((status) => mockResponse(status, "", receiptHeaders)),
    { ...mockResponse(202, "", receiptHeaders), url: "https://other.example/v1/pipeline/transactions" },
    mockResponse(202),
    mockResponse(202, "", { ...receiptHeaders, "x-iroha-entrypoint-hash": HASH_HEX }),
    mockResponse(202, "", { ...receiptHeaders, "x-iroha-signed-transaction-hash": HASH_HEX }),
    mockResponse(202, JSON.stringify({ hashHex: fixtureTransactionHash }), json),
    mockResponse(202, JSON.stringify(signedReceipt), { ...json, "content-type": "application/x-norito" }),
    mockResponse(202, JSON.stringify({
      ...signedReceipt, payload: { ...signedReceipt.payload, signed_transaction_hash: other },
    }), json),
  ]) {
    let posts = 0;
    const client = new NexusAppClient({
      chainDiscriminant: fixtureChainDiscriminant,
      toriiBaseUrl: "https://torii.example",
      fetchImpl: async () => {
        posts += 1;
        return response;
      },
    });
    await assert.rejects(client.toriiClient.submitTransaction(signed));
    assert.equal(posts, 1);
  }
});

test("browser Nexus distinguishes empty acknowledgements from nonempty and truncated bodies", async () => {
  const signed = fixtureSignedTransaction();
  const headers = { ...receiptHeaders, "content-type": "application/json" };
  const truncated = { ...headers, "content-length": "1" };
  const bomOnly = Uint8Array.of(0xef, 0xbb, 0xbf);
  const responses = [
    new Response(bomOnly, { status: 202, headers }),
    mockResponse(202, "\uFEFF", headers),
    new Response(null, { status: 202, headers: truncated }),
    new Response(JSON.stringify(signedReceipt), { status: 202, headers: truncated }),
    { status: 202, headers: new Headers(truncated), text: async () => "" },
    mockResponse(202, "", { ...headers, "content-length": "0" }),
  ];
  const client = new NexusAppClient({
    chainDiscriminant: fixtureChainDiscriminant,
    toriiBaseUrl: "https://torii.example",
    fetchImpl: async () => responses.shift(),
  });
  const submit = () => client.toriiClient.submitTransaction(signed);
  await assert.rejects(submit(), /receipt/iu);
  await assert.rejects(submit(), /receipt/iu);
  for (let i = 0; i < 3; i += 1) await assert.rejects(submit(), /Content-Length/u);
  assert.equal(await submit(), null);
});

test("browser Nexus snapshots transaction receipt chunks and releases the reader", async () => {
  const bytes = new TextEncoder().encode(JSON.stringify(signedReceipt));
  const scratch = new Uint8Array(64);
  let offset = 0;
  let released = false;
  const reader = {
    async read() {
      if (offset >= bytes.length) return { done: true };
      const chunk = bytes.subarray(offset, offset + scratch.length);
      offset += chunk.length;
      scratch.set(chunk);
      return { done: false, value: scratch.subarray(0, chunk.length) };
    },
    releaseLock() { released = true; },
  };
  const client = new NexusAppClient({
    chainDiscriminant: fixtureChainDiscriminant,
    toriiBaseUrl: "https://torii.example",
    fetchImpl: async () => ({
      status: 202,
      headers: new Headers({ ...receiptHeaders, "content-type": "application/json" }),
      body: { getReader: () => reader },
    }),
  });
  assert.deepEqual(await client.toriiClient.submitTransaction(fixtureSignedTransaction()), signedReceipt);
  assert.equal(released, true);
});

test("browser Nexus defaults build, finalize, and submit the shared canonical transfer", async () => {
  let submittedBody;
  const client = new NexusAppClient({
    chainDiscriminant: fixtureChainDiscriminant,
    networkId: fixtureNetworkId,
    authority: fixture.transfer_input.authority,
    signingPublicKey: hexBytes(
      fixture.connect.approval_frame.signing_public_key_hex,
    ),
    toriiBaseUrl: "https://torii.example",
    async fetchImpl(_url, init) {
      submittedBody = Uint8Array.from(init.body);
      return mockResponse(202, JSON.stringify(signedReceipt), {
        ...receiptHeaders,
        "content-type": "application/json",
      });
    },
  });
  const draft = client.buildTransferDraft({
    sourceAssetHoldingId: fixture.transfer_input.source_asset_id,
    quantity: fixture.transfer_input.quantity,
    destinationAccountId: fixture.transfer_input.destination_account_id,
    creationTimeMs: fixture.transfer_input.creation_time_ms,
    ttlMs: fixture.transfer_input.ttl_ms,
    nonce: fixture.transfer_input.nonce,
    feePayment: fixtureFeePayment(),
    metadata: fixture.transfer_input.metadata,
  });
  const receipt = await client.finalizeAndSubmit(
    draft.signable,
    hexBytes(fixture.expected.wallet_signature_hex),
    { wait: false },
  );

  assert.equal(
    receipt.signedTransactionHashHex,
    fixture.expected.signed_transaction_hash_hex,
  );
  assert.deepEqual(submittedBody, Uint8Array.from(receipt.signedTransaction));
  assert.equal(submittedBody[0], 1);
  assert.deepEqual(receipt.submission, signedReceipt);
});

test("browser Nexus reconciles delegated signed receipts with separate routing metadata", async () => {
  const route = { lane_id: 1 };
  const submission = { ...structuredClone(signedReceipt), route };
  const client = new NexusAppClient({
    chainDiscriminant: fixtureChainDiscriminant,
    toriiClient: { submitTransaction: async () => submission },
  });
  const submit = () => client.finalizeAndSubmit(
    fixtureSignable(),
    hexBytes(fixture.expected.wallet_signature_hex),
    { wait: false },
  );
  const result = await submit();
  submission.payload.entrypoint_hash = HASH_HEX;
  assert.deepEqual(result.submission, { ...signedReceipt, route });
  await assert.rejects(submit(), { code: "invalid_submission_response" });
  let reads = 0;
  Object.defineProperty(submission.payload, "entrypoint_hash", {
    get() {
      reads += 1;
      return signedReceipt.payload.entrypoint_hash;
    },
  });
  await assert.rejects(submit(), { code: "invalid_submission_response" });
  assert.equal(reads, 0);
});

test("browser Nexus classifies rejected and timed-out post-submit status waits", async () => {
  for (const [status, expectedCode] of [
    ["Rejected", "transaction_rejected"],
    ["Queued", "status_wait_timeout"],
  ]) {
    const client = new NexusAppClient({
    chainDiscriminant: fixtureChainDiscriminant,
      networkId: fixtureNetworkId,
      authority: fixture.transfer_input.authority,
      signingPublicKey: hexBytes(
        fixture.connect.approval_frame.signing_public_key_hex,
      ),
      toriiBaseUrl: "https://torii.example",
      async fetchImpl(_url, init) {
        if (init.method === "POST") {
          return mockResponse(202, "", { ...receiptHeaders, "preference-applied": "return=minimal" });
        }
        return mockResponse(
          200,
          JSON.stringify(
            pipelineStatus(status, {
              hash: fixture.expected.signed_transaction_hash_hex,
              resolvedFrom: status === "Rejected" ? "state" : "queue",
            }),
          ),
          { "content-type": "application/json" },
        );
      },
    });
    const draft = client.buildTransferDraft({
      sourceAssetHoldingId: fixture.transfer_input.source_asset_id,
      quantity: fixture.transfer_input.quantity,
      destinationAccountId: fixture.transfer_input.destination_account_id,
      creationTimeMs: fixture.transfer_input.creation_time_ms,
      ttlMs: fixture.transfer_input.ttl_ms,
      nonce: fixture.transfer_input.nonce,
      feePayment: fixtureFeePayment(),
      metadata: fixture.transfer_input.metadata,
      feePayment: {
        payer: fixture.transfer_input.fee_payment.payer,
        chargeLimits: fixture.transfer_input.fee_payment.value.charge_limits,
      },
    });

    await assert.rejects(
      () =>
        client.finalizeAndSubmit(
          draft.signable,
          hexBytes(fixture.expected.wallet_signature_hex),
          { intervalMs: 0, maxAttempts: 1 },
        ),
      (error) => {
        assert.equal(error.code, expectedCode);
        assert.equal(error.submissionState, "submitted");
        assert.equal(
          error.signedTransactionHashHex,
          fixture.expected.signed_transaction_hash_hex,
        );
        assert.equal(error.status?.status?.kind ?? error.status, status);
        return true;
      },
    );
  }
});

test("browser Nexus Torii base URL rejects ambient authority and URL smuggling", () => {
  for (const baseUrl of [
    "ftp://torii.example",
    "https://user:secret@torii.example",
    "https://torii.example?target=evil",
    "https://torii.example/#fragment",
    "not a URL",
  ]) {
    assert.throws(
      () => new NexusAppClient({
    chainDiscriminant: fixtureChainDiscriminant, toriiBaseUrl: baseUrl, fetchImpl() {} }),
      /toriiBaseUrl/u,
      baseUrl,
    );
  }
});

test("browser Nexus snapshots config descriptors without invoking getters", () => {
  let proxyGets = 0;
  const proxied = new Proxy(
    {
      chainDiscriminant: fixtureChainDiscriminant,
      networkId: fixtureNetworkId,
    },
    {
      get(target, key, receiver) {
        proxyGets += 1;
        return Reflect.get(target, key, receiver);
      },
    },
  );
  const client = new NexusAppClient(proxied);
  assert.equal(client.config.networkId, fixtureNetworkId);
  assert.equal(client.config.chainDiscriminant, fixtureChainDiscriminant);
  assert.equal(proxyGets, 0);

  let accessorGets = 0;
  const accessor = {};
  Object.defineProperty(accessor, "networkId", {
    enumerable: true,
    get() {
      accessorGets += 1;
      return fixtureNetworkId;
    },
  });
  for (const malformed of [
    Object.assign(Object.create({ inherited: true }), {
      networkId: fixtureNetworkId,
    }),
    accessor,
    { unsupported: true },
    { [Symbol("hidden")]: true },
  ]) {
    assert.throws(() => new NexusAppClient(malformed));
  }
  assert.equal(accessorGets, 0);
});

test("browser Nexus preserves the encoded creation time and lifetime when rebuilding drafts", (t) => {
  const input = fixture.transfer_input;
  const client = new NexusAppClient({
    chainDiscriminant: fixtureChainDiscriminant,
    networkId: fixtureNetworkId,
    authority: input.authority,
    signingPublicKey: hexBytes(fixture.connect.approval_frame.signing_public_key_hex),
  });
  let now = input.creation_time_ms;
  t.mock.method(Date, "now", () => now);
  const transfer = {
    sourceAssetHoldingId: input.source_asset_id,
    quantity: input.quantity,
    destinationAccountId: input.destination_account_id,
    feePayment: fixtureFeePayment(),
  };
  const draft = client.buildTransferDraft(transfer);
  assert.equal(draft.input.creationTimeMs, now);
  assert.equal(draft.input.ttlMs, 100_000);
  assert.equal(draft.signable.networkPrefix, fixtureChainDiscriminant);
  now += 5_000;
  const rebuilt = client.buildTransferDraft(draft.input);
  const explicit = client.buildTransferDraft({ ...transfer, creationTimeMs: input.creation_time_ms, ttlMs: 100_000 });
  assert.deepEqual(rebuilt.signable.payloadBytes, explicit.signable.payloadBytes);
  assert.equal(rebuilt.signable.payloadHashHex, draft.signable.payloadHashHex);
  assert.notEqual(client.buildTransferDraft(transfer).signable.payloadHashHex, draft.signable.payloadHashHex);
});

test("browser Nexus observes the same timing rules with a custom codec", (t) => {
  const calls = [];
  const client = new NexusAppClient({
    chainDiscriminant: fixtureChainDiscriminant,
    networkId: fixtureNetworkId,
    authority: fixture.transfer_input.authority,
    signingPublicKey: hexBytes(fixture.connect.approval_frame.signing_public_key_hex),
    transactionCodec: {
      buildTransferPayload(input) {
        calls.push({ ...input });
        input.creationTimeMs = 1;
        return Uint8Array.of(1);
      },
    },
  });
  const transfer = {
    sourceAssetHoldingId: fixture.transfer_input.source_asset_id,
    quantity: "1",
    destinationAccountId: fixture.transfer_input.destination_account_id,
    feePayment: fixtureFeePayment(),
  };
  t.mock.method(Date, "now", () => 1234);
  const draft = client.buildTransferDraft({ ...transfer, ttlMs: null });
  assert.equal(calls[0].creationTimeMs, 1234);
  assert.equal(calls[0].ttlMs, 100_000);
  assert.equal(calls[0].networkPrefix, fixtureChainDiscriminant);
  assert.equal(draft.input.creationTimeMs, 1234);
  const rebuilt = client.buildTransferDraft({ ...draft.input, creationTimeMs: 0, ttlMs: 5, nonce: 1 });
  assert.equal(rebuilt.input.creationTimeMs, 0);
  assert.equal(calls[1].ttlMs, 5);
  for (const timing of [{ ttlMs: 0 }, { nonce: 0 }, { nonce: 2 ** 32 }, { creationTimeMs: -1 }]) {
    assert.throws(() => client.buildTransferDraft({ ...transfer, ...timing }), { code: "invalid_payload" });
  }
  assert.equal(calls.length, 2);
});

test("browser Nexus snapshots transfers and rejects retired chain aliases", () => {
  const client = new NexusAppClient({
    chainDiscriminant: fixtureChainDiscriminant,
    networkId: fixtureNetworkId,
    authority: fixture.transfer_input.authority,
    signingPublicKey: hexBytes(fixture.connect.approval_frame.signing_public_key_hex),
    transactionCodec: {
      buildTransferPayload() {
        return Uint8Array.from([1]);
      },
    },
  });
  const valid = {
    sourceAssetHoldingId: fixture.transfer_input.source_asset_id,
    quantity: "1",
    destinationAccountId: fixture.transfer_input.destination_account_id,
    feePayment: fixtureFeePayment(),
  };
  let proxyGets = 0;
  const draft = client.buildTransferDraft(
    new Proxy(valid, {
      get(target, key, receiver) {
        proxyGets += 1;
        return Reflect.get(target, key, receiver);
      },
    }),
  );
  assert.deepEqual([...draft.signable.payloadBytes], [1]);
  assert.equal(proxyGets, 0);

  let accessorGets = 0;
  const accessor = { ...valid };
  Object.defineProperty(accessor, "quantity", {
    enumerable: true,
    get() {
      accessorGets += 1;
      return "1";
    },
  });
  for (const malformed of [
    Object.assign(Object.create({ polluted: true }), valid),
    accessor,
    { ...valid, unsupported: true },
    { ...valid, chain: "legacy-chain" },
    { ...valid, chainId: "legacy-chain" },
    { ...valid, chain_id: "legacy-chain" },
    { ...valid, [Symbol("hidden")]: true },
  ]) {
    assert.throws(() => client.buildTransferDraft(malformed));
  }
  assert.equal(accessorGets, 0);
});

test("browser Nexus snapshots Connect options, sessions, and approvals", async () => {
  const approvedAccount = fixture.transfer_input.authority;
  const approvedSigningPublicKey = hexBytes(
    fixture.connect.approval_frame.signing_public_key_hex,
  );
  const client = new NexusAppClient({
    chainDiscriminant: fixtureChainDiscriminant,
    signingPublicKey: approvedSigningPublicKey,
    connectTransport: {
      startConnect(options) {
        return { sid: options.sid };
      },
      awaitApproval() {
        return { accountId: approvedAccount };
      },
    },
  });
  let optionGets = 0;
  const session = await client.startConnect(
    new Proxy(
      { sid: "safe-sid" },
      {
        get(target, key, receiver) {
          optionGets += 1;
          return Reflect.get(target, key, receiver);
        },
      },
    ),
  );
  assert.equal(session.sid, "safe-sid");
  assert.equal(optionGets, 0);

  let sessionGets = 0;
  const approval = await client.awaitApproval(
    new Proxy(
      { sid: "safe-sid" },
      {
        get(target, key, receiver) {
          sessionGets += 1;
          return Reflect.get(target, key, receiver);
        },
      },
    ),
  );
  assert.equal(approval.accountId, approvedAccount);
  assert.equal(sessionGets, 0);

  let optionAccessorGets = 0;
  const accessorOptions = {};
  Object.defineProperty(accessorOptions, "sid", {
    enumerable: true,
    get() {
      optionAccessorGets += 1;
      return "unsafe-sid";
    },
  });
  await assert.rejects(client.startConnect(accessorOptions));
  assert.equal(optionAccessorGets, 0);

  let approvalAccessorGets = 0;
  const approvalAccessor = {};
  Object.defineProperty(approvalAccessor, "accountId", {
    enumerable: true,
    get() {
      approvalAccessorGets += 1;
      return "unsafe-account";
    },
  });
  const unsafeApprovalClient = new NexusAppClient({
    chainDiscriminant: fixtureChainDiscriminant,
    signingPublicKey: new Uint8Array(32),
    connectTransport: {
      awaitApproval() {
        return approvalAccessor;
      },
    },
  });
  await assert.rejects(
    unsafeApprovalClient.awaitApproval({ sid: "safe-sid" }),
  );
  assert.equal(approvalAccessorGets, 0);

  for (const malformed of [
    Object.assign(Object.create({ polluted: true }), { sid: "safe-sid" }),
    { sid: "safe-sid", unsupported: true },
    { sid: "safe-sid", [Symbol("hidden")]: true },
  ]) {
    await assert.rejects(client.startConnect(malformed));
  }
});

test("browser Nexus Torii responses are bounded and canonical JSON objects", async () => {
  let oversizedCancelled = 0;
  const oversized = new NexusAppClient({
    chainDiscriminant: fixtureChainDiscriminant,
    toriiBaseUrl: "https://torii.example",
    async fetchImpl() {
      return {
        ...mockResponse(202, "{}", { ...receiptHeaders, "content-length": "65537" }),
        body: {
          async cancel() {
            oversizedCancelled += 1;
          },
        },
      };
    },
  });
  await assert.rejects(
    oversized.toriiClient.submitTransaction(fixtureSignedTransaction()),
    /exceeds 65536 response bytes/u,
  );
  assert.equal(oversizedCancelled, 1);

  const scalar = new NexusAppClient({
    chainDiscriminant: fixtureChainDiscriminant,
    toriiBaseUrl: "https://torii.example",
    async fetchImpl() {
      return mockResponse(202, JSON.stringify("not-an-object"), {
        ...receiptHeaders, "content-type": "application/json",
      });
    },
  });
  await assert.rejects(
    scalar.toriiClient.submitTransaction(fixtureSignedTransaction()),
    /receipt/iu,
  );
});

test("browser Nexus cancels rejected Torii response streams", async () => {
  let submissionCancelled = 0;
  let statusCancelled = 0;
  const submissionClient = new NexusAppClient({
    chainDiscriminant: fixtureChainDiscriminant,
    toriiBaseUrl: "https://torii.example",
    async fetchImpl() {
      return {
        ...mockResponse(500),
        body: {
          async cancel() {
            submissionCancelled += 1;
          },
        },
      };
    },
  });
  await assert.rejects(
    submissionClient.toriiClient.submitTransaction(fixtureSignedTransaction()),
    /submission returned HTTP 500/u,
  );
  assert.equal(submissionCancelled, 1);

  const statusClient = new NexusAppClient({
    chainDiscriminant: fixtureChainDiscriminant,
    toriiBaseUrl: "https://torii.example",
    async fetchImpl() {
      return {
        ...mockResponse(404, "", { "content-length": "4097" }),
        body: {
          async cancel() {
            statusCancelled += 1;
          },
        },
      };
    },
  });
  await assert.rejects(
    statusClient.toriiClient.getTransactionStatus(HASH_HEX),
    /exceeds 4096 response bytes/u,
  );
  assert.equal(statusCancelled, 1);
});

test("browser Nexus validates wait options before requesting a wallet signature", async () => {
  const client = new NexusAppClient({ chainDiscriminant: fixtureChainDiscriminant });
  const controller = new AbortController();
  const reason = new Error("no signature requested");
  controller.abort(reason);
  let signatures = 0;
  client.buildTransferDraft = () => ({ signable: {} });
  client.requestSignature = async () => {
    signatures += 1;
    throw new Error("unexpected wallet request");
  };
  for (const options of [
    { intervalMs: -1 }, { maxAttempts: 0 }, { wait: false, timeoutMs: 500 },
    { signal: controller.signal }, { get timeoutMs() { throw new Error("unexpected getter"); } },
  ]) {
    await assert.rejects(client.transferWithWallet(null, {}, options), (error) => {
      assert.equal(error.code, options.signal ? "operation_aborted" : "invalid_finalize_options");
      assert.equal(error.submissionState, "not_submitted");
      if (options.signal) assert.equal(error.cause, reason);
      return true;
    });
  }
  const duringDraft = new AbortController();
  client.buildTransferDraft = () => {
    duringDraft.abort(reason);
    return { signable: {} };
  };
  await assert.rejects(
    client.transferWithWallet(null, {}, { signal: duringDraft.signal }),
    { code: "operation_aborted", cause: reason, submissionState: "not_submitted" },
  );
  assert.equal(signatures, 0);
});

test("browser Nexus snapshots wait options before the wallet can change them", async () => {
  const client = new NexusAppClient({ chainDiscriminant: fixtureChainDiscriminant });
  const options = { intervalMs: 5, maxAttempts: 2 };
  client.buildTransferDraft = () => ({ signable: {} });
  client.requestSignature = async () => {
    options.maxAttempts = 0;
    options.wait = false;
    return {};
  };
  client.finalizeAndSubmit = async (_signable, _signature, received) => ({ ...received });
  assert.deepEqual(await client.transferWithWallet(null, {}, options), { intervalMs: 5, maxAttempts: 2 });
});

test("browser Nexus leaves a stalled wallet without finalizing a late signature", async () => {
  const client = new NexusAppClient({ chainDiscriminant: fixtureChainDiscriminant });
  for (const outcome of ["resolve", "reject"]) {
    const controller = new AbortController();
    const signature = Promise.withResolvers();
    let finalizations = 0;
    client.buildTransferDraft = () => ({ signable: {} });
    client.requestSignature = () => signature.promise;
    client.finalizeAndSubmit = () => { finalizations++; };
    const result = client.transferWithWallet(null, {}, { signal: controller.signal }).catch((error) => error);
    controller.abort(null);
    const error = await Promise.race([result, new Promise((resolve) => setImmediate(resolve))]);
    assert.equal(error?.code, "operation_aborted");
    assert.equal(error.submissionState, "not_submitted");
    assert.equal(error.cause, null);
    signature[outcome]("late wallet response");
    await new Promise((resolve) => setImmediate(resolve));
    assert.equal(finalizations, 0);
  }
});

test("browser Nexus rechecks cancellation after resolving wallet and finalization methods", async () => {
  for (const key of ["requestSignature", "finalizeAndSubmit"]) {
    const controller = new AbortController();
    const client = new NexusAppClient({ chainDiscriminant: fixtureChainDiscriminant });
    client.buildTransferDraft = () => ({ signable: {} });
    client.requestSignature = async () => ({});
    let calls = 0;
    Object.defineProperty(client, key, {
      get() {
        controller.abort(false);
        return () => { calls++; };
      },
    });
    await assert.rejects(client.transferWithWallet(null, {}, { signal: controller.signal }),
      { code: "operation_aborted", submissionState: "not_submitted", cause: false });
    assert.equal(calls, 0);
  }
});

test("browser Nexus raw status reads allow only explicit diagnostic scopes", async () => {
  const urls = [];
  const client = new NexusAppClient({
    chainDiscriminant: fixtureChainDiscriminant,
    toriiBaseUrl: "https://torii.example",
    async fetchImpl(url) {
      urls.push(url);
      return mockResponse(
        404,
        JSON.stringify(statusMiss(HASH_HEX, new URL(url).searchParams.get("scope"))),
        { "content-type": "application/json" },
      );
    },
  });

  assert.equal(await client.toriiClient.getTransactionStatus(HASH_HEX), null);
  assert.equal(
    await client.toriiClient.getTransactionStatus(HASH_HEX, {
      scope: undefined,
    }),
    null,
  );
  assert.equal(
    await client.toriiClient.getTransactionStatus(HASH_HEX, { scope: "local" }),
    null,
  );
  assert.deepEqual(urls, [
    `https://torii.example/v1/pipeline/transactions/status?hash=${HASH_HEX}&scope=global`,
    `https://torii.example/v1/pipeline/transactions/status?hash=${HASH_HEX}&scope=global`,
    `https://torii.example/v1/pipeline/transactions/status?hash=${HASH_HEX}&scope=local`,
  ]);
  for (const scope of [null, "", "auto"]) {
    await assert.rejects(
      client.toriiClient.getTransactionStatus(HASH_HEX, { scope }),
      /must be local or global/u,
    );
  }
  for (const scope of [undefined, null, "global"]) {
    await assert.rejects(
      client.toriiClient.waitForTransactionStatus(HASH_HEX, { scope }),
      /unsupported field scope/u,
    );
  }
  for (const field of [
    "allowShortHash",
    "endpoints",
    "successStatuses",
    "failureStatuses",
    "terminalStatuses",
  ]) {
    await assert.rejects(
      client.toriiClient.getTransactionStatus(HASH_HEX, { [field]: [] }),
      new RegExp(`unsupported field ${field}`, "u"),
    );
  }
  assert.equal(urls.length, 3);

  for (const status of [202, 204]) {
    const retired = new NexusAppClient({
      chainDiscriminant: fixtureChainDiscriminant,
      toriiBaseUrl: "https://torii.example",
      async fetchImpl() {
        return mockResponse(status);
      },
    });
    await assert.rejects(
      retired.toriiClient.getTransactionStatus(HASH_HEX),
      new RegExp(`transaction status returned HTTP ${status}`, "u"),
    );
  }

  const empty = new NexusAppClient({
    chainDiscriminant: fixtureChainDiscriminant,
    toriiBaseUrl: "https://torii.example",
    async fetchImpl() {
      return mockResponse(200);
    },
  });
  await assert.rejects(
    empty.toriiClient.getTransactionStatus(HASH_HEX),
    /must be an object/u,
  );
});

test("browser Nexus raw status binds success and absence to the requested hash and scope", async () => {
  const json = { "content-type": "application/json" };
  const otherHash = "cd".repeat(32);
  const local = pipelineStatus("Queued", { scope: "local" });
  const read = (response, scope = "global") => {
    const { toriiClient } = new NexusAppClient({
      chainDiscriminant: fixtureChainDiscriminant,
      toriiBaseUrl: "https://torii.example",
      fetchImpl: async () => response,
    });
    return toriiClient.getTransactionStatus(HASH_HEX, { scope });
  };
  const success = (payload) => mockResponse(200, JSON.stringify(payload), json);
  assert.deepEqual(await read(success(local), "local"), local);
  for (const headers of [{}, { "content-type": "text/plain" }]) {
    await assert.rejects(read(mockResponse(200, JSON.stringify(authoritativeAppliedStatus()), headers)), /application\/json/u);
  }
  await assert.rejects(read({ ...success(authoritativeAppliedStatus()), redirected: true }), /redirect/u);
  await assert.rejects(
    read({ ...success(authoritativeAppliedStatus()), url: "https://another.example/status" }),
    /status URL/u,
  );
  const duplicate = JSON.stringify(local).replace('"hash":', `"hash":"${otherHash}","hash":`);
  await assert.rejects(read(mockResponse(200, duplicate, json), "local"), /duplicate/u);
  await assert.rejects(read(success(authoritativeAppliedStatus(otherHash))), /hash must match/u);
  await assert.rejects(read(success(local)), /scope must be global/u);
  await assert.rejects(
    read(success(authoritativeAppliedStatus()), "local"),
    /scope must be local/u,
  );
  for (const response of [
    mockResponse(404),
    mockResponse(404, JSON.stringify(statusMiss()), { "content-type": "text/plain" }),
    mockResponse(404, JSON.stringify({ code: "not_found" }), json),
    mockResponse(404, JSON.stringify(statusMiss(otherHash)), json),
    mockResponse(404, JSON.stringify(statusMiss(HASH_HEX, "local")), json),
  ]) {
    await assert.rejects(read(response), /HTTP 404/u);
  }
});

test("browser Nexus Torii polling keeps queue and cache Applied pending", async () => {
  const responses = [
    pipelineStatus("Queued"),
    pipelineStatus("Committed", { resolvedFrom: "cache" }),
    pipelineStatus("Applied", { blockHeight: 3, resolvedFrom: "queue" }),
    pipelineStatus("Applied", { blockHeight: 3, resolvedFrom: "cache" }),
    authoritativeAppliedStatus(HASH_HEX, 3),
  ];
  const urls = [];
  const client = new NexusAppClient({
    chainDiscriminant: fixtureChainDiscriminant,
    toriiBaseUrl: "https://torii.example",
    async fetchImpl(url) {
      urls.push(url);
      return mockResponse(
        200,
        JSON.stringify(responses.shift()),
        { "content-type": "application/json" },
      );
    },
  });
  const observed = [];
  const result = await client.toriiClient.waitForTransactionStatus(HASH_HEX, {
    intervalMs: 0,
    maxAttempts: 5,
    onStatus(status, _payload, attempt) {
      observed.push([status, attempt]);
    },
  });

  assert.deepEqual(result, authoritativeAppliedStatus(HASH_HEX, 3));
  assert.deepEqual(observed, [
    ["Queued", 1],
    ["Committed", 2],
    ["Applied", 3],
    ["Applied", 4],
    ["Applied", 5],
  ]);
  assert.equal(urls.length, 5);
  for (const url of urls) {
    assert.equal(
      url,
      `https://torii.example/v1/pipeline/transactions/status?hash=${HASH_HEX}&scope=global`,
    );
  }
});

test("browser Nexus Torii polling waits through typed misses and non-state failures", async () => {
  const observed = [];
  const responses = [
    mockResponse(404, JSON.stringify(statusMiss()), { "content-type": "application/json" }),
    ...["Rejected", "Expired"].flatMap((kind) =>
      ["queue", "cache"].map((resolvedFrom) =>
        mockResponse(200, JSON.stringify(pipelineStatus(kind, { resolvedFrom }))),
      ),
    ),
    mockResponse(200, JSON.stringify(authoritativeAppliedStatus())),
  ];
  const client = new NexusAppClient({
    chainDiscriminant: fixtureChainDiscriminant,
    toriiBaseUrl: "https://torii.example",
    async fetchImpl() {
      return responses.shift();
    },
  });

  const result = await client.toriiClient.waitForTransactionStatus(HASH_HEX, {
    intervalMs: 0,
    maxAttempts: responses.length,
    onStatus(status, _payload, attempt) {
      observed.push([status, attempt]);
    },
  });
  assert.deepEqual(result, authoritativeAppliedStatus());
  assert.deepEqual(observed, [
    [null, 1],
    ["Rejected", 2],
    ["Rejected", 3],
    ["Expired", 4],
    ["Expired", 5],
    ["Applied", 6],
  ]);
});

test("browser Nexus Torii polling fails closed on malformed finality envelopes", async () => {
  for (const [payload, pattern] of [
    [
      pipelineStatus("Applied", {
        hash: "cd".repeat(32),
        blockHeight: 1,
        resolvedFrom: "state",
      }),
      /hash must match/u,
    ],
    [
      pipelineStatus("Applied", {
        blockHeight: 1,
        scope: "local",
        resolvedFrom: "state",
      }),
      /scope must be global/u,
    ],
    [
      pipelineStatus("Applied", {
        blockHeight: 1,
        scope: "auto",
        resolvedFrom: "state",
      }),
      /scope is unsupported/u,
    ],
    [
      pipelineStatus("Applied", {
        blockHeight: 0,
        resolvedFrom: "state",
      }),
      /positive safe integer/u,
    ],
  ]) {
    const client = new NexusAppClient({
    chainDiscriminant: fixtureChainDiscriminant,
      toriiBaseUrl: "https://torii.example",
      async fetchImpl() {
        return mockResponse(200, JSON.stringify(payload));
      },
    });
    await assert.rejects(
      client.toriiClient.waitForTransactionStatus(HASH_HEX, {
        intervalMs: 0,
        maxAttempts: 1,
      }),
      pattern,
    );
  }
});

test("browser Nexus Torii polling uses fixed failure and finality policy", async () => {
  const failures = ["Rejected", "Expired"];
  let reads = 0;
  const client = new NexusAppClient({
    chainDiscriminant: fixtureChainDiscriminant,
    toriiBaseUrl: "https://torii.example",
    async fetchImpl() {
      return mockResponse(
        200,
        JSON.stringify(pipelineStatus(failures[reads++], { resolvedFrom: "state" })),
      );
    },
  });
  for (const failure of failures) {
    await assert.rejects(
      client.toriiClient.waitForTransactionStatus(HASH_HEX, {
        intervalMs: 0,
        maxAttempts: 1,
      }),
      new RegExp(`failure status ${failure}`, "u"),
    );
  }
  for (const field of ["successStatuses", "failureStatuses", "terminalStatuses"]) {
    await assert.rejects(
      client.toriiClient.waitForTransactionStatus(HASH_HEX, {
        [field]: ["Committed"],
      }),
      new RegExp(`unsupported field.*${field}`, "u"),
    );
  }
});

test("browser Nexus rejects removed selectors without reading them or fetching", async () => {
  let selectorReads = 0;
  let fetchCalls = 0;
  const options = {};
  Object.defineProperty(options, "failureStatuses", {
    enumerable: true,
    get() {
      selectorReads += 1;
      return ["Rejected"];
    },
  });
  const client = new NexusAppClient({
    chainDiscriminant: fixtureChainDiscriminant,
    toriiBaseUrl: "https://torii.example",
    async fetchImpl() {
      fetchCalls += 1;
      return mockResponse(200, JSON.stringify(authoritativeAppliedStatus()));
    },
  });

  await assert.rejects(
    client.toriiClient.waitForTransactionStatus(HASH_HEX, options),
    /unsupported field failureStatuses/u,
  );
  assert.equal(selectorReads, 0);
  assert.equal(fetchCalls, 0);
});

test("browser Nexus polling uses intrinsic AbortSignal state and listeners", async () => {
  const controller = new AbortController();
  const reason = new Error("stop after the first observed status");
  Object.defineProperties(controller.signal, {
    aborted: { value: false },
    reason: { value: undefined },
    addEventListener: { value() {} },
    removeEventListener: { value() {} },
  });
  let fetches = 0;
  let callbacks = 0;
  const client = new NexusAppClient({
    chainDiscriminant: fixtureChainDiscriminant,
    toriiBaseUrl: "https://torii.example",
    async fetchImpl() {
      fetches += 1;
      return mockResponse(200, JSON.stringify(pipelineStatus("Queued")));
    },
  });

  await assert.rejects(
    client.toriiClient.waitForTransactionStatus(HASH_HEX, {
      signal: controller.signal,
      intervalMs: 0,
      maxAttempts: 2,
      onStatus() {
        callbacks += 1;
        controller.abort(reason);
      },
    }),
    (error) => error === reason,
  );
  assert.equal(fetches, 1);
  assert.equal(callbacks, 1);
});

test("browser Nexus rejects AbortSignal impostors without invoking public accessors", async () => {
  let accessorReads = 0;
  let fetches = 0;
  const fakeSignal = {};
  for (const property of [
    "aborted",
    "reason",
    "addEventListener",
    "removeEventListener",
  ]) {
    Object.defineProperty(fakeSignal, property, {
      get() {
        accessorReads += 1;
        throw new Error(`fake AbortSignal.${property} was read`);
      },
    });
  }
  const client = new NexusAppClient({
    chainDiscriminant: fixtureChainDiscriminant,
    toriiBaseUrl: "https://torii.example",
    async fetchImpl() {
      fetches += 1;
      return mockResponse(
        200,
        JSON.stringify(pipelineStatus("Committed", { resolvedFrom: "cache" })),
      );
    },
  });

  await assert.rejects(
    client.toriiClient.waitForTransactionStatus(HASH_HEX, {
      signal: fakeSignal,
    }),
    /must be an AbortSignal/u,
  );
  assert.equal(accessorReads, 0);
  assert.equal(fetches, 0);

  const proxiedSignal = new Proxy(
    { aborted: false },
    {
      get() {
        throw new Error("AbortSignal proxy trap");
      },
    },
  );
  await assert.rejects(
    client.toriiClient.waitForTransactionStatus(HASH_HEX, {
      signal: proxiedSignal,
    }),
    /must be an AbortSignal/u,
  );
  assert.equal(fetches, 0);
});

test("browser Nexus aborts an uncooperative Fetch implementation via intrinsics", async () => {
  const controller = new AbortController();
  const reason = new Error("cancel uncooperative Fetch");
  Object.defineProperties(controller.signal, {
    aborted: { value: false },
    reason: { value: undefined },
    addEventListener: { value() {} },
    removeEventListener: { value() {} },
  });
  let fetches = 0;
  let fetchStarted;
  const started = new Promise((resolve) => {
    fetchStarted = resolve;
  });
  const client = new NexusAppClient({
    chainDiscriminant: fixtureChainDiscriminant,
    toriiBaseUrl: "https://torii.example",
    fetchImpl() {
      fetches += 1;
      fetchStarted();
      return new Promise(() => {});
    },
  });
  const pending = client.toriiClient.getTransactionStatus(HASH_HEX, {
    signal: controller.signal,
  });
  await started;
  controller.abort(reason);

  const outcome = await Promise.race([
    pending.then(
      () => ({ resolved: true }),
      (error) => ({ error }),
    ),
    new Promise((resolve) =>
      setTimeout(() => resolve({ timedOut: true }), 250),
    ),
  ]);
  assert.deepEqual(outcome, { error: reason });
  assert.equal(fetches, 1);
});

test("browser Nexus hard-bounds stalled bodies, cancellation, and callbacks", { timeout: 5_000 }, async (t) => {
  t.mock.timers.enable({ apis: ["Date", "setTimeout"] });
  t.mock.method(performance, "now", () => Date.now());
  for (const scenario of ["body", "cancel"]) {
    let stalledOperations = 0;
    const started = Promise.withResolvers();
    const stall = () => {
      stalledOperations += 1;
      started.resolve();
      return new Promise(() => {});
    };
    const client = new NexusAppClient({
      chainDiscriminant: fixtureChainDiscriminant,
      toriiBaseUrl: "https://torii.example",
      fetchImpl() {
        if (scenario === "body") {
          return {
            status: 200,
            headers: {
              get(name) {
                return name.toLowerCase() === "content-type"
                  ? "application/json"
                  : null;
              },
            },
            arrayBuffer: stall,
          };
        }
        if (scenario === "cancel") {
          return {
            ...mockResponse(500),
            body: { cancel: stall },
          };
        }
        throw new Error(`unexpected scenario: ${scenario}`);
      },
    });
    const pending = client.toriiClient.waitForTransactionStatus(HASH_HEX, {
      intervalMs: 0,
      timeoutMs: 5,
    });
    const rejected = assert.rejects(
      pending,
      (error) =>
        error instanceof Error && /state-resolved Applied finality within 5ms/u.test(error.message),
    );
    await started.promise;
    t.mock.timers.tick(5);
    await rejected;
    assert.equal(stalledOperations, 1, scenario);
  }

  const controller = new AbortController();
  const abortReason = new Error("abort stalled status callback");
  let callbacks = 0;
  const client = new NexusAppClient({
    chainDiscriminant: fixtureChainDiscriminant,
    toriiBaseUrl: "https://torii.example",
    fetchImpl() {
      return mockResponse(
        200,
        JSON.stringify(pipelineStatus("Queued")),
        { "content-type": "application/json" },
      );
    },
  });
  await assert.rejects(
    client.toriiClient.waitForTransactionStatus(HASH_HEX, {
      intervalMs: 0,
      signal: controller.signal,
      onStatus() {
        callbacks += 1;
        controller.abort(abortReason);
        return new Promise(() => {});
      },
    }),
    (error) => error === abortReason,
  );
  assert.equal(callbacks, 1);
});

test("browser Nexus does not invoke Fetch for an already-aborted direct status request", async () => {
  const controller = new AbortController();
  const reason = new Error("abort before direct status request");
  controller.abort(reason);
  let fetches = 0;
  const client = new NexusAppClient({
    chainDiscriminant: fixtureChainDiscriminant,
    toriiBaseUrl: "https://torii.example",
    async fetchImpl() {
      fetches += 1;
      return mockResponse(
        200,
        JSON.stringify(pipelineStatus("Committed", { resolvedFrom: "cache" })),
      );
    },
  });

  await assert.rejects(
    client.toriiClient.getTransactionStatus(HASH_HEX, {
      signal: controller.signal,
    }),
    (error) => error === reason,
  );
  assert.equal(fetches, 0);
});

test("browser Nexus aborts an in-flight fetch despite hostile listener shadows", async () => {
  const controller = new AbortController();
  const reason = new Error("cancel in-flight status fetch");
  Object.defineProperties(controller.signal, {
    aborted: { value: false },
    reason: { value: undefined },
    addEventListener: { value() {} },
    removeEventListener: { value() {} },
  });
  let markStarted;
  const started = new Promise((resolve) => {
    markStarted = resolve;
  });
  const client = new NexusAppClient({
    chainDiscriminant: fixtureChainDiscriminant,
    toriiBaseUrl: "https://torii.example",
    fetchImpl(_url, init) {
      markStarted();
      return new Promise((_resolve, reject) => {
        if (init.signal.aborted) {
          reject(init.signal.reason);
          return;
        }
        init.signal.addEventListener(
          "abort",
          () => reject(init.signal.reason),
          { once: true },
        );
      });
    },
  });

  const pending = client.toriiClient.getTransactionStatus(HASH_HEX, {
    signal: controller.signal,
  });
  await started;
  controller.abort(reason);
  await assert.rejects(pending, (error) => error === reason);
});

test("browser Nexus preserves a null abort reason during polling", async () => {
  const controller = new AbortController();
  const client = new NexusAppClient({
    chainDiscriminant: fixtureChainDiscriminant,
    toriiBaseUrl: "https://torii.example",
    async fetchImpl() {
      return mockResponse(200, JSON.stringify(pipelineStatus("Queued")));
    },
  });
  let caught = Symbol("not rejected");
  try {
    await client.toriiClient.waitForTransactionStatus(HASH_HEX, {
      signal: controller.signal,
      intervalMs: 0,
      onStatus() {
        controller.abort(null);
      },
    });
  } catch (error) {
    caught = error;
  }
  assert.equal(caught, null);
});

test("browser Nexus Torii status polling propagates an already-aborted signal", async () => {
  const controller = new AbortController();
  controller.abort(new Error("cancelled-by-wallet"));
  let requests = 0;
  const client = new NexusAppClient({
    chainDiscriminant: fixtureChainDiscriminant,
    toriiBaseUrl: "https://torii.example",
    async fetchImpl() {
      requests += 1;
      return mockResponse(200, "{}");
    },
  });
  await assert.rejects(
    client.toriiClient.waitForTransactionStatus(HASH_HEX, {
      signal: controller.signal,
    }),
    /cancelled-by-wallet/u,
  );
  assert.equal(requests, 0);
});
