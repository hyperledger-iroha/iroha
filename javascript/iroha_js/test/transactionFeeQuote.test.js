import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import test from "node:test";
import { AccountAddress } from "../src/address.js";
import { createNativeRuntime } from "../src/nativeRuntime.js";
import { NetworkId } from "../src/networkId.js";
import { LocalSigningContext, ToriiClient } from "../src/toriiClient.js";
import { _createTransactionApi } from "../src/transaction.js";

const fixture = JSON.parse(readFileSync(
  new URL("../../../fixtures/account/address_vectors.json", import.meta.url), "utf8",
)).cases.positive.find((row) => row.case_id === "addr-single-treasury-ed25519");
const { string: authority, prefix } = fixture.encodings.i105;
const authorityWitness = { kind: "Single", payload: fixture.controller.public_key_multihash };

function accepted(payload) {
  return {
    intent: structuredClone(payload.fee_payment),
    observation: { ledger_time_ms: 1, next_block_height: 1, route_dataspace_id: 0 },
    components: [],
    capacities: [],
    decision: {
      status: "accepted",
      value: { debit_source: { kind: "account", value: payload.authority }, program_revision: null },
    },
  };
}

function setup(t) {
  // Exercise the JS quote flow with one admitted fixture and a moving native clock.
  t.mock.method(AccountAddress, "parseEncoded", (literal) => {
    assert.equal(literal, authority);
    return { chainDiscriminant: prefix, address: { toI105: () => literal } };
  });
  const builds = [];
  const signatures = [];
  const api = _createTransactionApi(createNativeRuntime({
    buildTransactionPayload(network, account, instructions, fee, metadata, time, ttl, nonce) {
      const payload = {
        authority: account, creation_time_ms: time ?? 100 + builds.length,
        domain: { kind: "network", value: NetworkId.fromBytes(network).literal },
        instructions: instructions.map((json) => JSON.parse(json)),
        fee_payment: JSON.parse(fee), metadata: JSON.parse(metadata), ttl, nonce,
      };
      builds.push(payload);
      const json = JSON.stringify(payload);
      return { payloadJson: json, payloadBytes: Buffer.from(json), payloadHash: Buffer.alloc(32, 1) };
    },
    signQuotedTransactionPayload(_network, json, _fee, key) {
      signatures.push({ json, key: Buffer.from(key) });
      return { signedTransaction: Buffer.of(1), hash: Buffer.alloc(32, 1) };
    },
    transactionPayloadSigningHash(bytes) {
      signatures.push({ json: bytes.toString() });
      return Buffer.alloc(32, 1);
    },
  }));
  const input = {
    networkId: NetworkId.fromBytes(Buffer.alloc(32, 1)), authority,
    instructions: [{ Log: { level: "INFO", message: "original" } }],
    metadata: { order: { id: 1 } }, ttlMs: 500, nonce: 1,
    feePayment: { payer: "authority", chargeLimits: [] },
  };
  const privateKey = Buffer.alloc(32, fixture.input.seed_byte);
  const options = { canonicalAuth: { accountId: authority, privateKey }, authorityWitness };
  return { api, builds, signatures, input, privateKey, options };
}

test("external signing preserves the quoted clock and nested inputs across the request", async (t) => {
  const { api, builds, input, options, signatures } = setup(t);
  const client = { quoteFees: ({ payload }) => accepted(payload) };
  const pending = api.prepareExternalSignerTransactionPayload(client, input, options);
  input.metadata.order.id = 2;
  input.instructions[0].Log.message = "changed";
  input.networkId = NetworkId.fromBytes(Buffer.alloc(32, 3));
  input.nonce++;
  input.ttlMs++;
  const result = await pending;
  assert.deepEqual(result.payload, builds[0]);
  assert.deepEqual(JSON.parse(signatures[0].json), builds[0]);
});

test("guided signing owns the draft and signing key throughout a quote", async (t) => {
  const { api, input, privateKey, signatures } = setup(t);
  const key = Buffer.from(privateKey);
  let json;
  const client = {
    quoteFees(draft, options) {
      assert.deepEqual(options.authorityWitness, authorityWitness);
      json = draft.payloadJson;
      const quote = accepted(draft.payload);
      draft.payload.nonce++;
      draft.payloadJson = JSON.stringify(draft.payload);
      draft.payloadBytes.fill(0);
      draft.payloadHash.fill(0);
      options.canonicalAuth.privateKey.fill(0);
      return quote;
    },
  };
  const pending = api.quoteAndSignTransaction(client, { ...input, privateKey });
  privateKey.fill(2);
  const { draft } = await pending;
  assert.deepEqual(signatures, [{ json, key }]);
  assert.deepEqual(draft.payload, JSON.parse(json));
  assert.equal(draft.payloadBytes.toString(), json);
  assert.deepEqual(draft.payloadHash, Buffer.alloc(32, 1));
  assert.deepEqual(privateKey, Buffer.alloc(32, 2));
});

test("the validated quote is also the quote used for the signing hash", async (t) => {
  const { api, input, options } = setup(t);
  let reads = 0;
  const client = {
    quoteFees({ payload }) {
      const quote = accepted(payload);
      return {
        ...quote,
        get intent() {
          const intent = structuredClone(quote.intent);
          if (++reads > 1) intent.value.gas_limit = 42;
          return intent;
        },
      };
    },
  };
  const result = await api.prepareExternalSignerTransactionPayload(client, input, options);
  assert.equal(result.payload.fee_payment.value.gas_limit, null);
  assert.equal(result.quote.intent.value.gas_limit, null);
  assert.equal(reads, 1);
});

for (const method of ["quoteAndSignTransaction", "prepareExternalSignerTransactionPayload"]) {
  test(`${method} stops before an already cancelled request`, async (t) => {
    const { api, builds, input, privateKey, options } = setup(t);
    const reason = new Error("cancelled");
    const client = { quoteFees: () => assert.fail("sent a cancelled quote") };
    await assert.rejects(api[method](client, { ...input, privateKey }, {
      ...options, signal: AbortSignal.abort(reason),
    }), (error) => error === reason);
    assert.equal(builds.length, 0);
  });

  test(`${method} cancels even when a delegated quote ignores abort`, async (t) => {
    const { api, builds, input, privateKey, options, signatures } = setup(t);
    const controller = new AbortController();
    const { signal } = controller;
    signal.addEventListener("abort", (event) => event.stopImmediatePropagation());
    const deferred = Promise.withResolvers();
    const onAbort = t.mock.fn();
    const client = {
      quoteFees(_draft, request) {
        request.signal.addEventListener("abort", onAbort);
        return deferred.promise;
      },
    };
    const pending = api[method](client, { ...input, privateKey }, { ...options, signal });
    controller.abort(new Error("cancelled in flight"));
    const settled = assert.rejects(pending, (error) => error === signal.reason);
    // Settle the delegated operation late, even on a failed assertion.
    const nextTurn = new Promise((resolve) => setImmediate(() => resolve("still waiting")));
    try {
      assert.equal(await Promise.race([settled, nextTurn]), undefined);
    } finally {
      deferred.resolve(accepted(builds[0]));
      await settled;
    }
    assert.equal(signatures.length, 0);
    assert.equal(builds.length, 1);
    assert.equal(onAbort.mock.callCount(), 1);
  });

  test(`${method} preserves cancellation when the client throws during abort`, async (t) => {
    const { api, input, privateKey, options, signatures } = setup(t);
    const controller = new AbortController();
    const { signal } = controller;
    const client = {
      quoteFees() {
        controller.abort(new Error("user cancelled"));
        throw new Error("disconnected");
      },
    };
    await assert.rejects(api[method](client, { ...input, privateKey }, { ...options, signal }),
      (error) => error === signal.reason);
    assert.equal(signatures.length, 0);
  });
}

for (const changedQuote of [false, true]) {
  const outcome = changedQuote ? "rejects a changed" : "accepts the original";
  test(`Torii ${outcome} gas limit after the caller edits its draft`, async (t) => {
    const { api, input, options } = setup(t);
    const draft = api.buildTransactionPayload(input);
    const client = new ToriiClient("https://torii.example");
    t.mock.method(client, "_request", async (_method, _path, { body }) => {
      const { payload } = JSON.parse(body);
      const quote = accepted(payload);
      if (changedQuote) quote.intent.value.gas_limit = 42;
      return Response.json(quote);
    });
    const result = client.quoteFees(draft, options);
    draft.payload.fee_payment.value.gas_limit = 42;
    if (changedQuote) await assert.rejects(result, /gas bound/u);
    else assert.equal((await result).intent.value.gas_limit, null);
  });
}

test("Torii refuses a redirected, mismatched or rejected fee quote before reading prices", async (t) => {
  const { api, input, options } = setup(t);
  const draft = api.buildTransactionPayload(input);
  const canonicalAuth = { ...options.canonicalAuth, accountId: "merchant@paynet" };
  for (const fault of ["redirect", "destination", "reject"]) {
    let cancelled = 0;
    const client = new ToriiClient("https://torii.example", {
      localSigningContext: new LocalSigningContext(input.networkId, prefix),
      fetchImpl: async (url) => ({
        status: 200,
        url: fault === "destination" ? "https://torii.example/v1/fees/other" : url,
        redirected: fault === "redirect",
        headers: new Headers({
          "content-type": "application/json",
          ...(fault === "reject" ? { "x-iroha-reject-code": "queue_full" } : {}),
        }),
        body: new ReadableStream({
          start(controller) { controller.enqueue(Buffer.from(JSON.stringify(accepted(draft.payload)))); },
          pull(controller) { controller.close(); },
          cancel() { cancelled++; },
        }),
      }),
    });
    await assert.rejects(client.quoteFees(draft, { ...options, canonicalAuth }),
      /redirected|URL differs|rejection code/u);
    assert.equal(cancelled, 1);
  }
});

test("a misrouted 404 cannot hide a fee sponsor program", async (t) => {
  const { input, privateKey } = setup(t);
  const canonicalAuth = { accountId: "merchant@paynet", privateKey };
  let reads = 0;
  const client = new ToriiClient("https://torii.example", {
    localSigningContext: new LocalSigningContext(input.networkId, prefix),
    fetchImpl: async (url) => {
      reads++;
      return {
        status: 404,
        url: reads === 1 ? "https://torii.example/v1/other" : url,
        headers: new Headers({ "content-type": "application/json" }),
        body: Response.json({}).body,
      };
    },
  });
  const read = () => client.findFeeSponsorProgramById(`${authority}/wallet_fx`, { canonicalAuth });
  await assert.rejects(read(), /URL differs/u);
  assert.equal(await read(), null);
  assert.equal(reads, 2);
});

test("Torii quotes the native integer tokens and rejects a conflicting JSON projection", async (t) => {
  const { api, input, options } = setup(t);
  const draft = api.buildTransactionPayload(input);
  draft.payloadJson = draft.payloadJson.replace('"id":1', '"id":9007199254740993');
  draft.payload = JSON.parse(draft.payloadJson);
  const client = new ToriiClient("https://torii.example");
  const request = t.mock.method(client, "_request", async (_method, _path, { body }) => {
    assert.match(body, /"id":9007199254740993\b/u);
    return Response.json(accepted(JSON.parse(body).payload));
  });
  await client.quoteFees(draft, options);
  draft.payload.metadata.order.id = 9007199254740993n;
  await client.quoteFees(draft, options);
  await client.quoteFees(draft.payload, options);
  draft.payload.metadata.order.id = 2;
  await assert.rejects(client.quoteFees(draft, options), /payloadJson/u);
  draft.payloadJson = JSON.stringify(draft.payload) + ',"extra":1';
  await assert.rejects(client.quoteFees(draft, options), /payloadJson/u);
  assert.equal(request.mock.callCount(), 3);
});
