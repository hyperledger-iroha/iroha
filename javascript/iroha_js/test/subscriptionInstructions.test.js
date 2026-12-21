import { test } from "node:test";
import assert from "node:assert/strict";
import { createNativeRuntime } from "../src/nativeRuntime.js";
import { validateSubscriptionInstructions } from "../src/subscriptionInstructions.js";
import { NFT_DIGEST, subscriptionDraft } from "./helpers/subscriptionDraft.js";

function check({ binding, request, response }) {
  validateSubscriptionInstructions(response, request, createNativeRuntime(binding), 753);
}

test("subscription drafts admit the exact create, action and cancellation sequences", () => {
  for (const [action, options] of [
    ["create"], ["create", { usage: true }], ["create", { usage: true, provider: "provider" }],
    ["pause"], ["pause", { hasTrigger: false }], ["resume"], ["resume", { hasTrigger: true }],
    ["charge_now"], ["charge_now", { hasTrigger: false }], ["keep"],
    ["cancel", { periodEnd: true }], ["cancel"], ["cancel", { hasTrigger: false }],
    ["cancel", { revision: (1n << 64n) - 1n }],
  ]) {
    check(subscriptionDraft("owner", action, options));
  }
  const derived = subscriptionDraft("owner", "create");
  delete derived.request.billing_trigger_id;
  const trigger = `sub_bill_${NFT_DIGEST}`;
  derived.response.billing_trigger_id = trigger;
  derived.state.billing_trigger_id = trigger;
  derived.decoded[0].Register.Nft.content.subscription.billing_trigger_id = trigger;
  derived.decoded[1].Register.Trigger.id = trigger;
  check(derived);
});

test("only charge-now without a requested time requires PreCommit and preserves the row time", () => {
  for (const hasTrigger of [false, true]) {
    const immediate = subscriptionDraft("owner", "charge_now", { hasTrigger });
    delete immediate.request.charge_at_ms;
    assert.throws(() => check(immediate), /trigger action/);
    immediate.summaries.billing.charge_at_ms = null;
    check(immediate);
    immediate.response.details.effective_charge_ms += 1;
    assert.throws(() => check(immediate), /charge time/);
    immediate.response.details.effective_charge_ms = null;
    assert.throws(() => check(immediate), /charge time/);
  }
  for (const action of ["create", "resume", "charge_now"]) {
    const scheduled = subscriptionDraft("owner", action);
    scheduled.summaries.billing.charge_at_ms = null;
    assert.throws(() => check(scheduled), /trigger action/);
    if (action !== "charge_now") {
      delete scheduled.request.first_charge_ms;
      delete scheduled.request.charge_at_ms;
      assert.throws(() => check(scheduled), /trigger action/);
      scheduled.summaries.billing.charge_at_ms = scheduled.state.next_charge_ms;
      check(scheduled);
    }
  }
});

test("creation rejects coincident trigger IDs even when one is derived", () => {
  const draft = subscriptionDraft("owner", "create", { usage: true });
  const id = `sub_usage_${NFT_DIGEST}`;
  draft.request.billing_trigger_id = id;
  delete draft.request.usage_trigger_id;
  draft.response.billing_trigger_id = id;
  draft.response.usage_trigger_id = id;
  draft.state.billing_trigger_id = id;
  assert.throws(() => check(draft), /shared billing and usage trigger ID/);
});

test("creation rejects reordered triggers, detached grants, and actions for another subscription", () => {
  for (const mutate of [
    ({ response }) => { response.tx_instructions.reverse(); },
    ({ decoded }) => { decoded[0].Register.Nft.content.subscription_live_0 = false; },
    ({ decoded }) => { decoded[1].Register.Trigger.id = "other"; },
    ({ summaries }) => { summaries.billing.authority = "other"; },
    ({ summaries }) => { summaries.billing.subscription_id = "other"; },
    ({ summaries }) => { summaries.billing.charge_at_ms += 1; },
    ({ summaries }) => { summaries.usage.trigger_id = "other"; },
    ({ decoded }) => { decoded[3].Grant.Permission.destination = "stranger"; },
    ({ decoded }) => { decoded[3].Grant.Permission.object.payload.trigger = "other"; },
  ]) {
    const draft = subscriptionDraft("owner", "create", { usage: true, provider: "provider" });
    mutate(draft);
    assert.throws(() => check(draft), /subscription draft/);
  }
});

test("usage programs must bind the exact requested NFT even with a matching trigger and grant", () => {
  for (const provider of ["owner", "provider"]) {
    const draft = subscriptionDraft("owner", "create", { usage: true, provider });
    draft.summaries.usage.subscription_id = "sub-1$other.universal";
    assert.throws(() => check(draft), /registered trigger action/);
    delete draft.summaries.usage.subscription_id;
    assert.throws(() => check(draft), /registered trigger action/);
  }
});

test("owner actions reject wrong principals, missing guards and reused or malformed revision keys", () => {
  for (const [action, mutate] of [
    ["pause", ({ state }) => { state.subscriber = "other"; }],
    ["resume", ({ state }) => { state.billing_trigger_id = "other"; }],
    ["resume", ({ response }) => { response.details.effective_charge_ms += 1; }],
    ["resume", ({ decoded }) => { decoded[1].RemoveKeyValue.Nft.key = "subscription_live_7"; }],
    ["resume", ({ decoded }) => { decoded[1].RemoveKeyValue.Nft.key = "subscription_pause_07"; }],
    ["resume", ({ decoded }) => { decoded[3].SetKeyValue.Nft.key = "subscription_live_7"; }],
    ["resume", ({ summaries }) => { summaries.owner.resulting_subscription.provider = "other"; }],
    ["resume", ({ summaries }) => { summaries.owner.subscription_id = "other"; }],
    ["resume", ({ summaries }) => { summaries.owner.actions = ["charge_now"]; }],
    ["resume", ({ summaries }) => { summaries.owner.paused = false; }],
    ["resume", ({ decoded }) => { decoded[0].Register.Trigger.id = "other"; }],
    ["resume", ({ decoded }) => { decoded[0].Register.Trigger.action = "billing"; }],
    ["resume", ({ decoded }) => { decoded[2].ExecuteTrigger.trigger = "other"; }],
    ["pause", ({ decoded }) => { decoded[2].ExecuteTrigger.args.extra = true; }],
    ["cancel", ({ summaries }) => { summaries.owner.paused = true; }],
    ["resume", ({ response }) => { response.tx_instructions.push(response.tx_instructions[0]); }],
    ["pause", ({ decoded }) => { decoded[1].RemoveKeyValue.Nft.object = "other"; }],
    ["pause", ({ response }) => { response.tx_instructions.splice(3, 1); }],
    ["cancel", ({ response }) => { response.details.cancel_mode.mode = "period_end"; }],
    ["cancel", ({ decoded }) => { decoded[3].RemoveKeyValue.Trigger.key = "subscription_ref"; }],
    ["cancel", ({ decoded }) => {
      decoded[3].RemoveKeyValue.Trigger.key = `subscription_binding_${"f".repeat(64)}`;
    }],
    ["charge_now", ({ decoded }) => { decoded[5].Unregister.Trigger = "other"; }],
    ["keep", ({ decoded }) => { decoded[4].RemoveKeyValue.Trigger.object = "other"; }],
    ["keep", ({ decoded }) => { decoded[5].SetKeyValue.Trigger.value = false; }],
    ["keep", ({ response }) => { response.details.billing_trigger_operation = "unregister"; }],
    ["keep", ({ response }) => { response.tx_instructions.reverse(); }],
  ]) {
    const draft = subscriptionDraft("owner", action);
    mutate(draft);
    assert.throws(() => check(draft), /subscription draft/);
  }
  assert.throws(() => check(subscriptionDraft("owner", "resume", { revision: (1n << 64n) - 1n })), /revision/);
});

test("pause, resume and charge-now cannot discard a pending retry", () => {
  for (const action of ["pause", "resume", "charge_now"]) {
    const draft = subscriptionDraft("owner", action);
    draft.state.failure_count = 1;
    draft.summaries.owner.resulting_subscription.failure_count = 1;
    assert.throws(() => check(draft), /state/);
    draft.state.failure_count = 0;
    draft.state.status.status = "past_due";
    draft.summaries.owner.resulting_subscription = structuredClone(draft.state);
    assert.throws(() => check(draft), /state/);
  }
});

test("cancellation and Keep preserve the pending retry count", () => {
  for (const [action, periodEnd] of [["keep", false], ["cancel", true], ["cancel", false]]) {
    const draft = subscriptionDraft("owner", action, { periodEnd });
    draft.state.failure_count = 2;
    if (action === "keep" || periodEnd) draft.state.status.status = "past_due";
    draft.summaries.owner.resulting_subscription = structuredClone(draft.state);
    check(draft);
  }
});

test("native decoder and trigger inspection failures propagate without a fallback", () => {
  for (const method of ["instructionJsonFromWirePair", "inspectSubscriptionTriggerAction"]) {
    const draft = subscriptionDraft("owner", "resume");
    draft.binding[method] = () => { throw new Error("native refusal"); };
    assert.throws(() => check(draft), /native refusal/);
  }
});
