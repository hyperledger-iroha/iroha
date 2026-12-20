// Validate the unsigned instruction list against the reviewed subscription mutation.
// Only the native model decodes and re-frames each (wire_id, payload) pair.
import { Buffer } from "buffer";
import { blake2b256 } from "./blake2b.js";
import { resolveNativeRuntimeBinding } from "./nativeRuntime.js";
import { _createNoritoInstructionApi } from "./norito.js";
import { parseStrictLosslessIntegerJson } from "./strictLosslessJson.js";

function requireBinding(ok, field) {
  if (!ok) throw new TypeError(`subscription draft has an invalid ${field}`);
}

function sameJson(actual, expected) {
  if (actual === expected) return true;
  if (actual === null || expected === null || typeof actual !== "object"
      || typeof expected !== "object" || Array.isArray(actual) !== Array.isArray(expected)) {
    return false;
  }
  const keys = Object.keys(expected);
  return keys.length === Object.keys(actual).length
    && keys.every((key) => Object.hasOwn(actual, key) && sameJson(actual[key], expected[key]));
}

function checkState(state, draft, request, triggerId) {
  requireBinding(state?.subscriber === request.authority && state.billing_trigger_id === triggerId
    && typeof triggerId === "string" && triggerId.length > 0, "subscriber or billing trigger");
  const status = state.status?.status;
  requireBinding(state.status?.value === null, "subscription status");
  const active = status === "active" || status === "past_due";
  const continuing = state.cancel_at_period_end === false && state.cancel_at_ms === null;
  switch (draft.action) {
    case "create":
      requireBinding(state.plan_id === request.plan_id && status === "active" && continuing
        && state.failure_count === 0 && sameJson(state.usage_accumulated, {}), "initial state");
      break;
    case "pause":
      requireBinding(status === "paused" && state.failure_count === 0, "paused state");
      break;
    case "resume":
    case "charge_now":
      requireBinding(status === "active" && state.failure_count === 0, "billing state");
      break;
    case "keep":
      requireBinding(active && continuing, "continued state");
      break;
    case "cancel":
      requireBinding(request.cancel_mode.mode === "immediate"
        ? status === "canceled" && continuing
        : active && state.cancel_at_period_end === true
          && Number.isSafeInteger(state.current_period_end_ms)
          && state.cancel_at_ms === state.current_period_end_ms, "cancellation state");
      break;
    default:
      throw new TypeError("unknown subscription action");
  }
}

function checkRevision(decoded, id, action, immediate) {
  const removal = decoded[1]?.RemoveKeyValue?.Nft;
  const revision = /^subscription_(live|pause)_(0|[1-9][0-9]{0,19})$/u.exec(removal?.key);
  requireBinding(removal?.object === id && revision !== null, "revision removal");
  const number = BigInt(revision[2]);
  const max = (1n << 64n) - 1n;
  requireBinding(number <= max, "revision number");
  if (immediate) return revision[1] === "pause";
  requireBinding(number < max && (revision[1] === "pause") === (action === "resume"),
    "source revision");
  const key = `subscription_${action === "pause" ? "pause" : "live"}_${number + 1n}`;
  requireBinding(sameJson(decoded[3], {
    SetKeyValue: { Nft: { object: id, key, value: true } },
  }), "successor revision");
  return revision[1] === "pause";
}

export function validateSubscriptionInstructions(draft, request, nativeRuntime, networkPrefix) {
  const { action, subscription_id: id, tx_instructions: frames } = draft;
  const create = action === "create";
  const details = create ? draft : draft.details;
  const { billing_trigger_id: trigger, resulting_subscription: state } = details;
  checkState(state, draft, request, trigger);
  const charge = action === "charge_now" || action === "resume";
  const at = create ? draft.first_charge_ms : details.effective_charge_ms;
  const requested = create ? request.first_charge_ms : request.charge_at_ms;
  requireBinding(create || charge
    ? Number.isSafeInteger(at) && at >= 0 && at === state.next_charge_ms
      && (requested === undefined || requested === at)
    : at === null, "charge time");

  // The signed binding key and default trigger IDs use the same marked NFT digest.
  const digest = Buffer.from(blake2b256(Buffer.from(id, "utf8")));
  digest[31] |= 1;
  const suffix = digest.toString("hex");
  const mode = request.cancel_mode?.mode;
  const immediate = mode === "immediate";
  const guard = action === "keep" || mode === "period_end";
  const op = details.billing_trigger_operation;
  const remove = op === "unregister" || op === "replace";
  const usage = create && draft.usage_trigger_id !== null;
  const grant = usage && request.grant_usage_to_provider !== false && state.provider !== request.authority;
  if (create) {
    requireBinding(trigger === (request.billing_trigger_id ?? `sub_bill_${suffix}`), "billing trigger ID");
    if (usage || request.usage_trigger_id !== undefined) {
      requireBinding(draft.usage_trigger_id === (request.usage_trigger_id ?? `sub_usage_${suffix}`),
        "usage trigger ID");
      requireBinding(draft.usage_trigger_id !== trigger, "shared billing and usage trigger ID");
    }
    requireBinding(draft.provider_usage_grant_included === grant, "usage grant");
    requireBinding(frames.length === 2 + Number(usage) + Number(grant), "creation instruction count");
  } else {
    requireBinding(sameJson(details.cancel_mode, request.cancel_mode ?? null), "cancellation mode");
    requireBinding(charge ? op === "register" || op === "replace"
      : op === "none" || (!guard && op === "unregister"), "billing trigger operation");
    const count = (immediate ? 3 : 4) + (remove || guard ? 2 : 0) + Number(charge);
    requireBinding(frames.length === count, "action instruction count");
  }

  const native = resolveNativeRuntimeBinding(nativeRuntime);
  const decoded = frames.map(({ wire_id, payload_hex }, index) =>
    parseStrictLosslessIntegerJson(native.instructionJsonFromWirePair(
      wire_id, Buffer.from(payload_hex, "hex"), networkPrefix,
    ), `subscription instruction ${index}`));
  const inspect = (index, expectedId, expected) => {
    const registered = decoded[index]?.Register?.Trigger;
    requireBinding(registered?.id === expectedId, "registered trigger ID");
    const summary = _createNoritoInstructionApi(nativeRuntime)
      .inspectSubscriptionTriggerAction(registered.action, networkPrefix);
    requireBinding(sameJson(summary, { version: 1, authority: request.authority, ...expected }),
      "registered trigger action");
  };
  if (create) {
    requireBinding(sameJson(decoded[0], {
      Register: { Nft: { id, content: { subscription: state, subscription_live_0: true } } },
    }), "subscription registration");
    if (usage) {
      inspect(2, draft.usage_trigger_id, {
        kind: "usage", trigger_id: draft.usage_trigger_id, subscription_id: id,
      });
    }
    if (grant) {
      requireBinding(sameJson(decoded[3], {
        Grant: { Permission: {
          destination: state.provider,
          object: { name: "CanExecuteTrigger", payload: { trigger: draft.usage_trigger_id } },
        } },
      }), "provider usage permission");
    }
  } else {
    const paused = checkRevision(decoded, id, action, immediate);
    const update = decoded[0]?.Register?.Trigger;
    requireBinding(typeof update?.id === "string" && update.id !== trigger, "owner guard ID");
    // The native inspector rebuilds the full program and derives the allowed
    // transitions from its NFT snapshot, including the invoice and usage.
    const owner = _createNoritoInstructionApi(nativeRuntime)
      .inspectSubscriptionTriggerAction(update.action, networkPrefix);
    requireBinding(Array.isArray(owner?.actions) && owner.actions.includes(action)
      && sameJson(owner, {
        version: 1, authority: request.authority, kind: "owner",
        trigger_id: update.id, subscription_id: id, paused, actions: owner.actions,
        resulting_subscription: state,
      }), "owner trigger action");
    requireBinding(sameJson(decoded[2], {
      ExecuteTrigger: { trigger: update.id, args: {} },
    }), "owner guard invocation");
    if (remove || guard) {
      const index = immediate ? 3 : 4;
      const binding = { object: trigger, key: `subscription_binding_${suffix}` };
      requireBinding(sameJson(decoded[index], { RemoveKeyValue: { Trigger: binding } }),
        "billing binding removal");
      const next = remove ? { Unregister: { Trigger: trigger } }
        : { SetKeyValue: { Trigger: { ...binding, value: true } } };
      requireBinding(sameJson(decoded[index + 1], next), "billing trigger guard");
    }
  }
  if (create || charge) {
    // The projected time stays bound to the row even when the trigger must
    // execute at PreCommit instead of using that timestamp as a schedule.
    const precommit = action === "charge_now" && request.charge_at_ms === undefined;
    inspect(create ? 1 : decoded.length - 1, trigger, {
      kind: "billing", subscription_id: id, charge_at_ms: precommit ? null : at,
    });
  }
}
