import assert from "node:assert/strict";
import { registerHooks } from "node:module";
import test from "node:test";
import { fixture, otherFixture } from "./helpers/feeQuoteAddressRuntime.js";
import { createNativeRuntime } from "../src/nativeRuntime.js";
import { NetworkId } from "../src/networkId.js";
// Load the real canonical account parser against this file's address
// vectors. Resolve only address.js's runtime import, then remove the hook.
const addressModule = new URL("../src/address.js", import.meta.url).href;
const fixtureModule = new URL("./helpers/feeQuoteAddressRuntime.js", import.meta.url).href;
const hook = registerHooks({
  resolve(specifier, context, nextResolve) {
    if (context.parentURL === addressModule && specifier === "./nativeRuntime.js") {
      return { url: fixtureModule, shortCircuit: true };
    }
    return nextResolve(specifier, context);
  },
});
const { AccountAddress, parseCanonicalI105AccountLiteral } = await import(addressModule)
  .finally(() => hook.deregister());
const { LocalSigningContext, ToriiClient } = await import("../src/toriiClient.js");
const { _createTransactionApi } = await import("../src/transaction.js");

const { string: authority, prefix } = fixture.encodings.i105;
const authorityWitness = { kind: "Single", payload: fixture.controller.public_key_multihash };

test("fee quote identity uses the admitted fixture's exact canonical bytes", () => {
  assert.deepEqual(parseCanonicalI105AccountLiteral(authority), {
    canonicalHex: fixture.encodings.canonical_hex, chainDiscriminant: prefix,
  });
  assert.throws(() => parseCanonicalI105AccountLiteral(`${authority}x`));
});

// Model exact native JSON tokens independently of the SDK's lossless parser.
function parseFixtureJson(json) {
  return JSON.parse(json, (_key, value, context) =>
    typeof value === "number" && !Number.isSafeInteger(value) ? BigInt(context.source) : value);
}

function fixtureJson(value) {
  return JSON.stringify(value, (_key, item) =>
    typeof item === "bigint" ? JSON.rawJSON(item.toString()) : item);
}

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

test("full-width revision equality cannot substitute a different sponsor identity", () => {
  const sponsor = otherFixture.encodings.i105.string;
  const id = { sponsor, name: "wallet_fx" };
  const revision = (1n << 53n) + 1n;
  const payload = {
    authority, fee_payment: { payer: "sponsor", value: {
      program_id: id, program_revision: revision, charge_limits: [], gas_limit: null,
    } },
  };
  const quote = accepted(payload);
  quote.decision.value = {
    debit_source: { kind: "sponsor_program", value: structuredClone(id) },
    program_revision: revision,
  };
  assert.deepEqual(ToriiClient.validateFeeQuoteForDraft(payload, quote), quote);
  quote.decision.value.debit_source.value.sponsor = authority;
  assert.throws(() => ToriiClient.validateFeeQuoteForDraft(payload, quote), /inconsistent with sponsor/u);
  quote.intent.value.program_id.sponsor = authority;
  assert.throws(() => ToriiClient.validateFeeQuoteForDraft(payload, quote), /changed the draft payer/u);
});

function setup(t) {
  // Exercise the JS quote flow with one admitted fixture and a moving native clock.
  t.mock.method(AccountAddress, "parseEncoded", (literal) => {
    assert.equal(literal, authority);
    return { chainDiscriminant: prefix, address: { toI105: () => literal } };
  });
  const builds = [];
  const signatures = [];
  const signedFees = [];
  const api = _createTransactionApi(createNativeRuntime({
    buildTransactionPayload(network, account, instructions, fee, metadata, time, ttl, nonce) {
      const payload = {
        authority: account, creation_time_ms: time ?? 100 + builds.length,
        domain: { kind: "network", value: NetworkId.fromBytes(network).literal },
        instructions: instructions.map((json) => JSON.parse(json)),
        fee_payment: parseFixtureJson(fee), metadata: JSON.parse(metadata), ttl, nonce,
      };
      builds.push(payload);
      const json = fixtureJson(payload);
      return { payloadJson: json, payloadBytes: Buffer.from(json), payloadHash: Buffer.alloc(32, 1) };
    },
    signQuotedTransactionPayload(_network, json, fee, key) {
      signedFees.push(fee);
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
  return { api, builds, signatures, signedFees, input, privateKey, options };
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

test("quote observations preserve full-width u64 tokens and reject lossy or invalid values", async (t) => {
  const { api, input, options } = setup(t);
  const draft = api.buildTransactionPayload(input);
  const client = new ToriiClient("https://torii.example");
  const max = (1n << 64n) - 1n;
  const quote = accepted(draft.payload);
  let route = max.toString();
  t.mock.method(client, "_request", async () => new Response(
    JSON.stringify(quote)
      .replace('"route_dataspace_id":0', `"route_dataspace_id":${route}`)
      .replace('"next_block_height":1', `"next_block_height":${max}`)
      .replace('"ledger_time_ms":1', `"ledger_time_ms":${max}`),
    { headers: { "Content-Type": "application/json" } },
  ));
  assert.deepEqual((await client.quoteFees(draft, options)).observation, {
    ledger_time_ms: max, next_block_height: max, route_dataspace_id: max,
  });
  for (route of [(max + 1n).toString(), "-1", '"123"']) {
    await assert.rejects(client.quoteFees(draft, options), /route_dataspace_id/u);
  }
  quote.observation.route_dataspace_id = Number(max);
  assert.throws(() => ToriiClient.validateFeeQuoteForDraft(draft, quote), /route_dataspace_id/u);
  quote.observation.route_dataspace_id = 0;
  quote.observation.next_block_height = 0;
  assert.throws(() => ToriiClient.validateFeeQuoteForDraft(draft, quote), /next_block_height/u);
});

test("external sponsor signing pins program, revision and gas with exact private limits", async (t) => {
  const { api, input, options, signatures } = setup(t);
  input.feePayment = {
    payer: "sponsor", programId: `${authority}/wallet_fx`, programRevision: 7,
    gasLimit: 50, chargeLimits: [],
  };
  const asset = "61CtjvNd9T3THAR65GsMVHr82Bjc";
  const limit = { kind: { kind: "nexus", value: null }, asset_definition_id: asset, max_amount: "1.25" };
  const client = {
    quoteFees({ payload }) {
      const quote = accepted(payload);
      quote.intent.value.charge_limits.push(limit);
      quote.observation.route_dataspace_id = 18_446_744_073_709_551_614n;
      quote.components = [limit];
      quote.capacities = [{
        asset_definition_id: asset, vault_balance: "1.25", reserve_floor: "0",
        block_remaining: "1.25", program_epoch_remaining: "1.25", beneficiary_epoch_remaining: "1.25",
      }];
      quote.decision.value = {
        debit_source: { kind: "sponsor_program", value: payload.fee_payment.value.program_id },
        program_revision: 7,
      };
      return quote;
    },
  };
  const result = await api.prepareExternalSignerTransactionPayload(client, input, options);
  assert.deepEqual(result.feePayment, {
    ...input.feePayment,
    chargeLimits: [{ kind: "nexus", assetDefinitionId: asset, maxAmount: "1.25" }],
  });
  assert.deepEqual(result.payload.fee_payment, result.quote.intent);
  assert.deepEqual(JSON.parse(signatures[0].json), result.payload);
  for (const change of [
    (quote) => { quote.intent = { payer: "authority", value: { charge_limits: [], gas_limit: 50 } }; },
    (quote) => { quote.intent.value.program_id.name = "other"; },
    (quote) => { quote.intent.value.program_revision++; },
    (quote) => { quote.intent.value.gas_limit++; },
  ]) {
    const substitute = {
      quoteFees(draft) {
        const quote = client.quoteFees(draft);
        change(quote);
        return quote;
      },
    };
    await assert.rejects(
      api.prepareExternalSignerTransactionPayload(substitute, input, options), /changed the draft payer/u,
    );
  }
  assert.equal(signatures.length, 1);
});

test("sponsor revision, decision and gas remain exact u64 tokens through both signing paths", async (t) => {
  const { api, input, options, privateKey, signatures, signedFees } = setup(t);
  const client = new ToriiClient("https://torii.example");
  const max = (1n << 64n) - 1n;
  const high = (1n << 53n) + 1n;
  const programId = `${authority}/wallet_fx`;
  let edit;
  const request = t.mock.method(client, "_request", async (_method, _path, { body }) => {
    const { payload } = parseFixtureJson(body);
    const intent = payload.fee_payment;
    assert.equal(intent.value.program_revision, input.feePayment.programRevision);
    assert.equal(intent.value.gas_limit, input.feePayment.gasLimit);
    const quote = accepted(payload);
    quote.observation.route_dataspace_id = max - 1n;
    quote.decision.value = {
      debit_source: { kind: "sponsor_program", value: intent.value.program_id },
      program_revision: intent.value.program_revision,
    };
    edit?.(quote);
    return new Response(fixtureJson(quote), { headers: { "Content-Type": "application/json" } });
  });
  for (const [programRevision, gasLimit] of [[max, high], [high, max]]) {
    input.feePayment = { payer: "sponsor", programId, programRevision, gasLimit, chargeLimits: [] };
    const external = await api.prepareExternalSignerTransactionPayload(client, input, options);
    assert.deepEqual(external.feePayment, input.feePayment);
    assert.equal(external.quote.decision.value.program_revision, programRevision);
    assert.deepEqual(parseFixtureJson(signatures.at(-1).json), external.payload);
    const direct = await api.quoteAndSignTransaction(client, { ...input, privateKey });
    assert.deepEqual(direct.draft.payload.fee_payment, direct.quote.intent);
    assert.equal(direct.quote.decision.value.program_revision, programRevision);
    assert.equal(parseFixtureJson(signedFees.at(-1)).value.program_revision, programRevision);
    assert.equal(parseFixtureJson(signedFees.at(-1)).value.gas_limit, gasLimit);
    api.signQuotedTransactionPayload({
      networkId: input.networkId, payload: external.payload,
      quotedFeePayment: external.quote.intent, privateKey,
    });
    assert.deepEqual(parseFixtureJson(signatures.at(-1).json), external.payload);
    assert.deepEqual(parseFixtureJson(signedFees.at(-1)), external.quote.intent);
  }
  assert.equal(request.mock.callCount(), 4);
  const before = signatures.length;
  // Adjacent revisions share a Number representation. Neither substitution is valid.
  assert.equal(Number(high), Number(high - 1n));
  for (const [change, expected] of [
    [(quote) => { quote.intent.value.program_revision = high - 1n; }, /changed the draft payer/u],
    [(quote) => { quote.decision.value.program_revision = high - 1n; }, /inconsistent with sponsor/u],
    [(quote) => { quote.intent.value.gas_limit = max - 1n; }, /gas bound/u],
  ]) {
    edit = change;
    await assert.rejects(api.prepareExternalSignerTransactionPayload(client, input, options), expected);
  }
  edit = undefined;
  const draft = api.buildTransactionPayload(input);
  const quote = await client.quoteFees(draft, options);
  for (const invalid of [0, -1n, max + 1n, Number(high), high.toString()]) {
    for (const field of [
      (x) => { x.intent.value.program_revision = invalid; },
      (x) => { x.decision.value.program_revision = invalid; },
      (x) => { x.intent.value.gas_limit = invalid; },
    ]) {
      const changed = structuredClone(quote);
      field(changed);
      assert.throws(() => ToriiClient.validateFeeQuoteForDraft(draft, changed), /program_revision|gas_limit/u);
    }
    const malformed = structuredClone(draft.payload);
    malformed.fee_payment.value.program_revision = invalid;
    assert.throws(() => api.signQuotedTransactionPayload({
      networkId: input.networkId, payload: malformed, quotedFeePayment: quote.intent, privateKey,
    }), /program_revision/u);
    await assert.rejects(client.quoteFees(malformed, options), /program_revision/u);
  }
  assert.equal(signatures.length, before);
  assert.equal(request.mock.callCount(), 8);
});
