// Source-level native test binding. Each wire pair selects one fixed native
// projection. Frame decoding and trigger bytecode checks belong to Rust.
import assert from "node:assert/strict";

export const SUBSCRIPTION_ID = "sub-1$subscriptions.universal";
export const NFT_DIGEST = "217c5f67c1b72e73798a0f3b6068bfd4ec2543eb9145fdb37731096de073c5d9";

const wireIds = {
  Register: "iroha.register",
  Unregister: "iroha.unregister",
  SetKeyValue: "iroha.set_key_value",
  RemoveKeyValue: "iroha.remove_key_value",
  Grant: "iroha.grant",
  ExecuteTrigger: "iroha.execute_trigger",
};

export function subscriptionDraft(authority, action, {
  provider = authority,
  periodEnd = false,
  hasTrigger = action !== "resume",
  revision = 7n,
  usage = false,
} = {}) {
  const id = SUBSCRIPTION_ID;
  const trigger = "sub-bill";
  const usageId = "sub-usage";
  const immediate = action === "cancel" && !periodEnd;
  const charge = action === "resume" || action === "charge_now";
  const at = action === "charge_now" ? 1730000000 : 1728000000;
  const state = {
    plan_id: "plan#subs",
    subscriber: authority,
    provider,
    status: { status: action === "pause" ? "paused" : immediate ? "canceled" : "active", value: null },
    current_period_start_ms: 1700000000,
    current_period_end_ms: 1800000000,
    next_charge_ms: at,
    cancel_at_period_end: periodEnd,
    cancel_at_ms: periodEnd ? 1800000000 : null,
    failure_count: 0,
    usage_accumulated: {},
    billing_trigger_id: trigger,
  };
  const response = { version: 1, authority, action, subscription_id: id };
  const request = { authority };
  const decoded = [];
  const billing = { Register: { Trigger: { id: trigger, action: "billing" } } };
  const summaries = {
    billing: { version: 1, authority, kind: "billing", subscription_id: id, charge_at_ms: at },
    usage: { version: 1, authority, kind: "usage", trigger_id: usageId, subscription_id: id },
  };
  if (action === "create") {
    const grant = usage && provider !== authority;
    Object.assign(request, {
      subscription_id: id, plan_id: state.plan_id, billing_trigger_id: trigger,
      first_charge_ms: at, grant_usage_to_provider: true,
    });
    if (usage) request.usage_trigger_id = usageId;
    Object.assign(response, {
      billing_trigger_id: trigger, plan_id: state.plan_id, first_charge_ms: at,
      usage_trigger_id: usage ? usageId : null, provider_usage_grant_included: grant,
      resulting_subscription: state,
    });
    decoded.push({ Register: { Nft: {
      id, content: { subscription: structuredClone(state), subscription_live_0: true },
    } } }, billing);
    if (usage) decoded.push({ Register: { Trigger: { id: usageId, action: "usage" } } });
    if (grant) decoded.push({ Grant: { Permission: {
      destination: provider, object: { name: "CanExecuteTrigger", payload: { trigger: usageId } },
    } } });
  } else {
    if (action === "cancel") request.cancel_mode = { mode: periodEnd ? "period_end" : "immediate", value: null };
    if (charge) request.charge_at_ms = at;
    const keep = action === "keep" || periodEnd;
    response.details = {
      billing_trigger_id: trigger,
      billing_trigger_operation: keep || (!hasTrigger && !charge) ? "none"
        : charge ? hasTrigger ? "replace" : "register" : "unregister",
      effective_charge_ms: charge ? at : null,
      cancel_mode: structuredClone(request.cancel_mode ?? null),
      resulting_subscription: state,
    };
    const source = action === "resume" ? "pause" : "live";
    const next = action === "pause" ? "pause" : "live";
    const guardId = "sub-guard";
    summaries.owner = {
      version: 1, kind: "owner", authority, trigger_id: guardId, subscription_id: id,
      paused: source === "pause", actions: [action], resulting_subscription: structuredClone(state),
    };
    decoded.push(
      { Register: { Trigger: { id: guardId, action: "owner" } } },
      { RemoveKeyValue: { Nft: { object: id, key: `subscription_${source}_${revision}` } } },
      { ExecuteTrigger: { trigger: guardId, args: {} } },
    );
    if (!immediate) decoded.push({ SetKeyValue: { Nft: {
      object: id, key: `subscription_${next}_${revision + 1n}`, value: true,
    } } });
    if (keep || hasTrigger) {
      const marker = { object: trigger, key: `subscription_binding_${NFT_DIGEST}` };
      decoded.push({ RemoveKeyValue: { Trigger: { ...marker } } });
      decoded.push(keep ? { SetKeyValue: { Trigger: { ...marker, value: true } } }
        : { Unregister: { Trigger: trigger } });
    }
    if (charge) decoded.push(billing);
  }
  response.tx_instructions = decoded.map((item, index) => ({
    wire_id: wireIds[Object.keys(item)[0]], payload_hex: Buffer.from([index]).toString("hex"),
  }));
  const binding = {
    instructionJsonFromWirePair(wireId, bytes, prefix) {
      assert.equal(prefix, 753);
      assert.equal(bytes.length, 1);
      const item = decoded[bytes[0]];
      assert.equal(wireId, wireIds[Object.keys(item)[0]]);
      return JSON.stringify(item);
    },
    inspectSubscriptionTriggerAction(name, prefix) {
      assert.equal(prefix, 753);
      return JSON.stringify(summaries[name]);
    },
  };
  return { binding, decoded, request, response, summaries, state };
}
