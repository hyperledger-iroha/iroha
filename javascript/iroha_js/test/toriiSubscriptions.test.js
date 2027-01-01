import { test } from "node:test";
import assert from "node:assert/strict";
import {
  LocalSigningContext,
  ToriiClient as BaseToriiClient,
} from "../src/toriiClient.js";
import { AccountAddress } from "../src/address.js";
import { KotodamaQuantity, NumericV1 } from "../src/numericV1.js";
import { blake2b256 } from "../src/blake2b.js";
import { NetworkId } from "../src/networkId.js";
import { TORII_TEST_NATIVE_BINDING } from "../src/toriiTestHooks.js";
import { SUBSCRIPTION_ID, subscriptionDraft } from "./helpers/subscriptionDraft.js";

const BASE_URL = "https://localhost:8080";
const SAMPLE_ACCOUNT_ID = AccountAddress.fromAccount({ algorithm: "ed25519", publicKey: Buffer.from(
    "EDF6D7B52C7032D03AEC696F2068BD53101528F3C7B6081BFF05A1662D7FC245",
    "hex",
  ),
}).toI105();
const OTHER_ACCOUNT_ID = "mallory@universal";
const LOCAL_SIGNING_CONTEXT = new LocalSigningContext(
  NetworkId.fromBytes(Buffer.alloc(32, 0xa5)), 753,
);
const CANONICAL_AUTH = Object.freeze({
  accountId: SAMPLE_ACCOUNT_ID,
  privateKey: Buffer.alloc(32, 0x31),
});
const MUTATION_OPTIONS = Object.freeze({ canonicalAuth: CANONICAL_AUTH });

class ToriiClient extends BaseToriiClient {
  constructor(baseUrl, options = {}) {
    super(baseUrl, { localSigningContext: LOCAL_SIGNING_CONTEXT, ...options });
  }
}

function createResponse({ status, jsonData = {}, arrayData, textBody, headers }) {
  const resolvedHeaders = headers ?? { "content-type": "application/json" };
  const body = arrayData ?? textBody ?? JSON.stringify(jsonData ?? {});
  return new Response(body, { status, headers: resolvedHeaders });
}

function asUrl(input) {
  return typeof input === "string" ? new URL(input) : new URL(input.toString());
}

function transactionDraft(extra = {}) {
  const payload = Buffer.from([1, 2, 3]);
  const signingMessage = Buffer.from(blake2b256(payload));
  signingMessage[signingMessage.length - 1] |= 1;
  return {
    submitted: false,
    transaction_payload_b64: payload.toString("base64"),
    signing_message_b64: signingMessage.toString("base64"),
    ...extra,
  };
}

test("subscription plan and create endpoints send normalized payloads", async () => {
  const captured = [];
  const draft = subscriptionDraft(SAMPLE_ACCOUNT_ID, "create", { usage: true });
  const responses = new Map([
    [
      "/v1/subscriptions/plans",
      transactionDraft({ plan_id: "plan#subs" }),
    ],
    ["/v1/subscriptions", draft.response],
  ]);
  const fetchImpl = async (url, init = {}) => {
    const parsed = asUrl(url);
    captured.push({ path: parsed.pathname, init });
    const jsonData = responses.get(parsed.pathname);
    return createResponse({ status: 200, jsonData });
  };
  const client = new ToriiClient(BASE_URL, {
    fetchImpl, [TORII_TEST_NATIVE_BINDING]: draft.binding,
  });

  const planRequest = {
    authority: SAMPLE_ACCOUNT_ID,
    planId: "plan#subs",
    plan: { provider: SAMPLE_ACCOUNT_ID, pricing: { kind: "fixed" } },
  };
  const planResponse = await client.createSubscriptionPlan(planRequest, MUTATION_OPTIONS);
  assert.equal(planResponse.plan_id, "plan#subs");
  const planBody = JSON.parse(captured[0].init.body);
  assert.equal(planBody.authority, SAMPLE_ACCOUNT_ID);
  assert.equal(captured[0].init.redirect, "error");
  assert.equal("private_key" in planBody, false);
  assert.equal(planBody.plan_id, "plan#subs");
  assert.deepEqual(planBody.plan, planRequest.plan);

  const subscriptionRequest = {
    authority: SAMPLE_ACCOUNT_ID,
    subscriptionId: SUBSCRIPTION_ID,
    planId: "plan#subs",
    billingTriggerId: "sub-bill",
    usageTriggerId: "sub-usage",
    firstChargeMs: 1728000000,
    grantUsageToProvider: true,
  };
  const subscriptionResponse = await client.createSubscription(subscriptionRequest, MUTATION_OPTIONS);
  assert.equal(subscriptionResponse.subscription_id, SUBSCRIPTION_ID);
  const subscriptionBody = JSON.parse(captured[1].init.body);
  assert.equal(subscriptionBody.authority, SAMPLE_ACCOUNT_ID);
  assert.equal("private_key" in subscriptionBody, false);
  assert.equal(subscriptionBody.subscription_id, SUBSCRIPTION_ID);
  assert.equal(subscriptionBody.plan_id, "plan#subs");
  assert.equal(subscriptionBody.billing_trigger_id, "sub-bill");
  assert.equal(subscriptionBody.usage_trigger_id, "sub-usage");
  assert.equal(subscriptionBody.first_charge_ms, 1728000000);
  assert.equal(subscriptionBody.grant_usage_to_provider, true);
  assert.equal(captured[1].init.redirect, "error");
});

test("subscription collections use flat rows and the shared cursor query", async () => {
  const captured = [];
  const client = new ToriiClient(BASE_URL, { fetchImpl: async (url, init) => {
    const path = asUrl(url).pathname;
    captured.push({ path, init, body: JSON.parse(init.body) });
    const row = path.includes("/plans/")
      ? { id: "plan#subs", provider: SAMPLE_ACCOUNT_ID, billing: {}, pricing: {} }
      : { id: "sub-1$subscriptions", owned_by: SAMPLE_ACCOUNT_ID, status: "past_due", invoice: null, plan: null };
    return createResponse({ status: 200, jsonData: { items: [row], next_cursor: null, total: 1 } });
  }});
  const plans = await client.subscriptionPlans.list({ filter: `provider = "${SAMPLE_ACCOUNT_ID}"`, limit: 5, includeTotal: true });
  assert.equal(plans.items[0].id, "plan#subs");
  assert.equal(plans.items[0].provider, SAMPLE_ACCOUNT_ID);
  assert.equal(captured[0].path, "/v1/subscriptions/plans/query");
  assert.equal(captured[0].init.method, "POST");
  assert.equal(captured[0].body.limit, 5);
  assert.equal(captured[0].body.include_total, true);
  const subs = await client.subscriptions.list({ filter: 'status = "past_due"', limit: 1 });
  assert.equal(subs.items[0].id, "sub-1$subscriptions");
  assert.equal(subs.items[0].status, "past_due");
  assert.equal(captured[1].path, "/v1/subscriptions/query");
  assert.equal(captured[1].body.limit, 1);
  await assert.rejects(() => client.subscriptions.list({ offset: 0 }), /offset/);
  assert.equal(captured.length, 2);
});

test("subscription action endpoints send normalized payloads", async () => {
  const captured = new Map();
  let binding;
  const fetchImpl = async (url, init = {}) => {
    const parsed = asUrl(url);
    captured.set(parsed.pathname, JSON.parse(init.body));
    if (parsed.pathname.endsWith("/usage")) {
      return createResponse({
        status: 200,
        jsonData: transactionDraft({
          subscription_id: SUBSCRIPTION_ID,
        }),
      });
    }
    const suffix = parsed.pathname.split("/").at(-1);
    const action = suffix === "charge-now" ? "charge_now" : suffix;
    const draft = subscriptionDraft(SAMPLE_ACCOUNT_ID, action);
    binding = draft.binding;
    return createResponse({ status: 200, jsonData: draft.response });
  };
  const client = new ToriiClient(BASE_URL, {
    fetchImpl,
    [TORII_TEST_NATIVE_BINDING]: {
      instructionJsonFromWirePair: (...args) => binding.instructionJsonFromWirePair(...args),
      inspectSubscriptionTriggerAction: (...args) => binding.inspectSubscriptionTriggerAction(...args),
    },
  });
  const subscriptionId = SUBSCRIPTION_ID;
  const encodedId = encodeURIComponent(subscriptionId);
  const actionRequest = { authority: SAMPLE_ACCOUNT_ID };

  await client.pauseSubscription(subscriptionId, actionRequest, MUTATION_OPTIONS);
  await client.resumeSubscription(subscriptionId, {
    ...actionRequest,
    chargeAtMs: 1728000000,
  }, MUTATION_OPTIONS);
  await client.cancelSubscription(subscriptionId, {
    ...actionRequest,
    cancelMode: "immediate",
  }, MUTATION_OPTIONS);
  await client.keepSubscription(subscriptionId, actionRequest, MUTATION_OPTIONS);
  await client.chargeSubscriptionNow(subscriptionId, {
    ...actionRequest,
    chargeAtMs: 1730000000,
  }, MUTATION_OPTIONS);
  await client.recordSubscriptionUsage(subscriptionId, {
    authority: SAMPLE_ACCOUNT_ID,
    unitKey: "compute_ms",
    delta: "12.5",
    usageTriggerId: "sub-usage",
  }, MUTATION_OPTIONS);

  const pauseBody = captured.get(`/v1/subscriptions/${encodedId}/pause`);
  assert.equal(pauseBody.authority, SAMPLE_ACCOUNT_ID);
  assert.equal("private_key" in pauseBody, false);
  assert.ok(!("charge_at_ms" in pauseBody));

  const resumeBody = captured.get(`/v1/subscriptions/${encodedId}/resume`);
  assert.equal(resumeBody.charge_at_ms, 1728000000);

  const cancelBody = captured.get(`/v1/subscriptions/${encodedId}/cancel`);
  assert.ok(!("charge_at_ms" in cancelBody));
  assert.deepEqual(cancelBody.cancel_mode, { mode: "immediate", value: null });

  const keepBody = captured.get(`/v1/subscriptions/${encodedId}/keep`);
  assert.ok(!("charge_at_ms" in keepBody));

  const chargeBody = captured.get(`/v1/subscriptions/${encodedId}/charge-now`);
  assert.equal(chargeBody.charge_at_ms, 1730000000);

  const usageBody = captured.get(`/v1/subscriptions/${encodedId}/usage`);
  assert.equal(usageBody.unit_key, "compute_ms");
  assert.equal("private_key" in usageBody, false);
  assert.equal(usageBody.delta, "12.5");
  assert.equal(usageBody.usage_trigger_id, "sub-usage");
});

test("creation rejects an explicit shared trigger ID before contacting Torii", async () => {
  const client = new ToriiClient(BASE_URL, { fetchImpl: () => assert.fail("unexpected request") });
  await assert.rejects(() => client.createSubscription({
    authority: SAMPLE_ACCOUNT_ID, planId: "plan#subs", subscriptionId: SUBSCRIPTION_ID,
    billingTriggerId: "shared", usageTriggerId: "shared",
  }, MUTATION_OPTIONS), /distinct billing and usage trigger IDs/);
});

test("a charge-now request with no timestamp binds a one-shot PreCommit action", async () => {
  const draft = subscriptionDraft(SAMPLE_ACCOUNT_ID, "charge_now");
  draft.summaries.billing.charge_at_ms = null;
  const client = new ToriiClient(BASE_URL, {
    fetchImpl: async () => createResponse({ status: 200, jsonData: draft.response }),
    [TORII_TEST_NATIVE_BINDING]: draft.binding,
  });
  const request = { authority: SAMPLE_ACCOUNT_ID };
  const result = await client.chargeSubscriptionNow(SUBSCRIPTION_ID, request, MUTATION_OPTIONS);
  assert.equal(result.details.effective_charge_ms, draft.state.next_charge_ms);
  await assert.rejects(() => client.chargeSubscriptionNow(SUBSCRIPTION_ID, {
    ...request, chargeAtMs: draft.state.next_charge_ms,
  }, MUTATION_OPTIONS), /trigger action/);
});

test("resume binds the requested charge time and account to the returned instructions", async () => {
  const draft = subscriptionDraft(SAMPLE_ACCOUNT_ID, "resume");
  const client = new ToriiClient(BASE_URL, {
    fetchImpl: async () => createResponse({ status: 200, jsonData: draft.response }),
    [TORII_TEST_NATIVE_BINDING]: draft.binding,
  });
  const resume = (chargeAtMs) => client.resumeSubscription(
    SUBSCRIPTION_ID, { authority: SAMPLE_ACCOUNT_ID, chargeAtMs }, MUTATION_OPTIONS,
  );
  await assert.rejects(() => resume(draft.state.next_charge_ms + 1), /charge time/);
  draft.summaries.billing.authority = "different";
  await assert.rejects(() => resume(draft.state.next_charge_ms), /trigger action/);
});

test("subscription usage delta uses the canonical Quantity boundary", async () => {
  const submittedDeltas = [];
  const fetchImpl = async (_url, init = {}) => {
    submittedDeltas.push(JSON.parse(init.body).delta);
    return createResponse({
      status: 200,
      jsonData: transactionDraft({
        subscription_id: "sub-1$subscriptions",
      }),
    });
  };
  const client = new ToriiClient(BASE_URL, { fetchImpl });
  const request = {
    authority: SAMPLE_ACCOUNT_ID,
    unitKey: "compute_ms",
  };
  const scale28 = `0.${"0".repeat(27)}1`;
  const canonical = [
    ["0", "0"],
    ["12.5", "12.5"],
    [NumericV1.INT_MAX.toString(), NumericV1.INT_MAX.toString()],
    [scale28, scale28],
    [42n, "42"],
    [new KotodamaQuantity("7.25"), "7.25"],
  ];

  for (const [delta, expected] of canonical) {
    await client.recordSubscriptionUsage("sub-1$subscriptions", {
      ...request,
      delta,
    }, MUTATION_OPTIONS);
    assert.equal(submittedDeltas.at(-1), expected);
  }
  assert.equal(submittedDeltas.length, canonical.length);

  const invalid = [
    0,
    1,
    1.25,
    "+1",
    "01",
    "00",
    "00.1",
    "1.0",
    "1.20",
    "0.0",
    "-0",
    "-1",
    (NumericV1.INT_MAX + 1n).toString(),
    `0.${"0".repeat(28)}1`,
  ];
  for (const delta of invalid) {
    await assert.rejects(
      client.recordSubscriptionUsage("sub-1$subscriptions", {
        ...request,
        delta,
      }, MUTATION_OPTIONS),
      undefined,
      `subscription usage accepted noncanonical Quantity input ${String(delta)}`,
    );
  }
  assert.equal(
    submittedDeltas.length,
    canonical.length,
    "invalid Quantity inputs must fail before the request is sent",
  );
});

test("subscription mutations require bound canonical auth and never retry", async () => {
  let calls = 0;
  const client = new ToriiClient(BASE_URL, {
    maxRetries: 3,
    fetchImpl: async () => {
      calls += 1;
      return createResponse({ status: 503 });
    },
  });
  const request = {
    authority: SAMPLE_ACCOUNT_ID,
    planId: "plan#subs",
    plan: { provider: SAMPLE_ACCOUNT_ID, pricing: { kind: "fixed" } },
  };

  await assert.rejects(
    () => client.createSubscriptionPlan(request),
    /canonicalAuth is required/,
  );
  await assert.rejects(
    () => client.createSubscriptionPlan(request, {
      canonicalAuth: { ...CANONICAL_AUTH, accountId: OTHER_ACCOUNT_ID },
    }),
    /canonicalAuth\.accountId must equal payload\.authority/,
  );
  assert.equal(calls, 0, "missing or mismatched authority must fail before dispatch");

  await assert.rejects(() => client.createSubscriptionPlan(request, MUTATION_OPTIONS));
  assert.equal(calls, 1, "canonical mutation requests must never be replayed");
});

test("subscription plan and usage drafts reject inline private-key fields", async () => {
  const client = new ToriiClient(BASE_URL, {
    fetchImpl: async () => {
      throw new Error("fetch must not run for a secret-bearing request");
    },
  });
  await assert.rejects(
    () =>
      client.createSubscriptionPlan({
        authority: SAMPLE_ACCOUNT_ID,
        privateKey: "secret",
        planId: "plan#subs",
        plan: { provider: SAMPLE_ACCOUNT_ID, pricing: { kind: "fixed" } },
      }),
    /does not accept private-key fields/,
  );
  await assert.rejects(
    () =>
      client.recordSubscriptionUsage("sub-1$subscriptions", {
        authority: SAMPLE_ACCOUNT_ID,
        private_key_hex: "11".repeat(32),
        unitKey: "compute_ms",
        delta: "1",
      }),
    /does not accept private-key fields/,
  );
});

test("getSubscription returns null on 404", async () => {
  const fetchImpl = async () => createResponse({ status: 404 });
  const client = new ToriiClient(BASE_URL, { fetchImpl });
  const result = await client.getSubscription("sub-404$subscriptions");
  assert.equal(result, null);
});

test("getSubscription is signed only with canonicalAuth", async () => {
  const requests = [];
  const fetchImpl = async (input, init) => {
    requests.push({ path: asUrl(input).pathname, headers: init.headers });
    return createResponse({ status: 404 });
  };
  const anonymous = new ToriiClient(BASE_URL, { fetchImpl });
  await anonymous.getSubscription("sub-1$subscriptions");
  await anonymous.getSubscription("sub-1$subscriptions", MUTATION_OPTIONS);
  const configured = new ToriiClient(BASE_URL, {
    fetchImpl,
    canonicalRequestAuth: CANONICAL_AUTH,
  });
  await configured.getSubscription("sub-1$subscriptions");
  await configured.getSubscription("sub-1$subscriptions", { canonicalAuth: null });
  assert.deepEqual(
    requests.map(({ headers }) => typeof headers["X-Iroha-Signature"]),
    ["undefined", "string", "string", "undefined"],
  );
  assert.ok(requests.every(({ path }) => path === "/v1/subscriptions/sub-1%24subscriptions"));
  await assert.rejects(
    () => anonymous.getSubscription("sub-1$subscriptions", { authority: SAMPLE_ACCOUNT_ID }),
    /getSubscription options/,
  );
});
