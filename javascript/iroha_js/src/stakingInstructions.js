import { Buffer } from "buffer";
import { AccountAddress } from "./address.js";
import { requireNetworkPrefix } from "./networkPrefix.js";
import {
  decodeValidatorStakingValueV1 as decodeValue,
  encodeValidatorStakingValueV1 as encodeValue,
  validateValidatorStakingPreparationV1,
} from "./norito.js";
import { exactStakingInstructionJson, parseStakingInstructionJson } from "./noritoStakingCodecs.js";

// Reserved registration and bond metadata; see `DelegationTerms` in iroha_data_model.
const RETIRED_DELEGATION_LIMIT = "delegation_limit_xor_minor";
const OPERATOR_COMMISSION = "operator_commission_bps";
const PIN_TERMS = ["networkId", "networkPrefix", "xorAssetDefinitionId", "laneId"];
const PRECONDITIONS = Object.freeze({ registration: "Registration", bond: "Bond", unbond: "Unbond" });

function requireTerms(terms, required, optional, label) {
  if (!terms || typeof terms !== "object" || ![Object.prototype, null].includes(Object.getPrototypeOf(terms))) {
    throw new TypeError(`${label} terms must be a plain object`);
  }
  const names = [...PIN_TERMS, ...required];
  for (const name of names) {
    if (terms[name] === undefined || terms[name] === null) throw new TypeError(`${label} requires ${name}`);
  }
  const unknown = Reflect.ownKeys(terms).find((name) => !names.includes(name) && !optional.includes(name));
  if (unknown !== undefined) throw new TypeError(`${label} has unknown term ${String(unknown)}`);
  requireNetworkPrefix(terms.networkPrefix, `${label} networkPrefix`);
}

/**
 * Bind one preparation to the caller's restated intent.
 *
 * Every term is compared through its canonical encoding with the request that the
 * preparation answers. The preparation is then checked again under the caller's own
 * NetworkId and XOR pins, so a preparation for another intent, network or asset never
 * reaches a signer.
 */
function bindPreparation(prepared, kind, terms, fields, label) {
  const bound = decodeValue("Preparation", encodeValue("Preparation", prepared));
  const { request } = bound;
  if (request.operation.kind !== kind) {
    throw new TypeError(`${label} requires a ${kind} preparation, not ${request.operation.kind}`);
  }
  const expected = encodeValue("PreparationRequest", request);
  const requireSame = (field, restated) => {
    if (!encodeValue("PreparationRequest", restated).equals(expected)) {
      throw new TypeError(`${label} preparation was requested for a different ${field}`);
    }
  };
  requireSame("laneId", { ...request, lane_id: terms.laneId });
  for (const [field, [term, value]] of Object.entries(fields)) {
    requireSame(term, {
      ...request,
      operation: { kind, value: { ...request.operation.value, [field]: value } },
    });
  }
  validateValidatorStakingPreparationV1(bound, request, terms.networkId, terms.xorAssetDefinitionId);
  return bound;
}

// The caller states accounts in its own deployment prefix, as native signing requires.
function accountTerm(terms, name, label) {
  try {
    return AccountAddress.parseEncoded(terms[name], terms.networkPrefix).address.toI105(terms.networkPrefix);
  } catch (cause) {
    throw new TypeError(`${label} ${name} must be an I105 account for network prefix ${terms.networkPrefix}`, { cause });
  }
}

const accountJson = (account, prefix) => AccountAddress.parseEncoded(account).address.toI105(prefix);
// Validated staking transfers name only global balances.
const assetJson = (asset, prefix) => `${asset.definition}#${accountJson(asset.account, prefix)}`;
const scopeJson = (scope) => ({ scope: "Network", value: scope.value.toString() });

function monetaryPlanJson(plan, prefix) {
  const { kind, value } = plan.precondition;
  return {
    network_scope: scopeJson(plan.network_scope),
    valid_until_height: plan.valid_until_height,
    source_asset: assetJson(plan.source_asset, prefix),
    destination_asset: assetJson(plan.destination_asset, prefix),
    amount: plan.amount,
    precondition: {
      operation: PRECONDITIONS[kind],
      value: kind === "bond" ? { ...value, peer_id: value.peer_id.public_key } : { ...value },
    },
  };
}

function claimPlanJson(plan, prefix) {
  const claim = plan.fee_claim;
  return {
    network_scope: scopeJson(plan.network_scope),
    valid_until_height: plan.valid_until_height,
    fee_claim: {
      lifecycle_seal: Buffer.from(claim.lifecycle_seal).toString("hex").toUpperCase(),
      beneficiary_id: accountJson(claim.beneficiary_id, prefix),
      beneficiary_revision: claim.beneficiary_revision,
      source_asset: assetJson(claim.source_asset, prefix),
      destination_asset: assetJson(claim.destination_asset, prefix),
      amount: claim.amount,
      expected_claim_sequence: claim.expected_claim_sequence,
    },
  };
}

function operatorCommission(delegation, label) {
  if (delegation === undefined || delegation === null) return null;
  const keys = typeof delegation === "object" ? Reflect.ownKeys(delegation) : [];
  if (keys.length !== 1 || keys[0] !== "commissionBps") {
    throw new TypeError(`${label} delegation must contain only commissionBps`);
  }
  const value = delegation.commissionBps;
  if (!(typeof value === "bigint" || (typeof value === "number" && Number.isSafeInteger(value)))) {
    throw new TypeError(`${label} delegation.commissionBps must be a bigint or a safe integer`);
  }
  if (value < 0 || value >= 10_000) {
    throw new RangeError(`${label} delegation.commissionBps is out of range`);
  }
  return Number(value);
}

function signedMetadata(metadata, commission, label) {
  const values = metadata ?? {};
  if (typeof values !== "object" || ![Object.prototype, null].includes(Object.getPrototypeOf(values))) {
    throw new TypeError(`${label} metadata must be a plain object`);
  }
  if (Object.hasOwn(values, RETIRED_DELEGATION_LIMIT) || Object.hasOwn(values, OPERATOR_COMMISSION)) {
    throw new TypeError(`${label} metadata cannot contain reserved delegation fields`);
  }
  return commission === null ? { ...values } : { ...values, [OPERATOR_COMMISSION]: commission };
}

// Detach the instruction from the preparation and check that its exact JSON text is signable.
function finish(name, payload) {
  const json = exactStakingInstructionJson({ [name]: payload });
  return parseStakingInstructionJson(json, name);
}

/** Register for self-stake only unless the validator publishes a commission, including zero. */
export function buildRegisterPublicLaneValidatorInstruction(prepared, terms) {
  const label = "RegisterPublicLaneValidator";
  requireTerms(terms, ["validator", "peerId", "initialStake"], ["delegation", "metadata"], label);
  const validator = accountTerm(terms, "validator", label);
  const metadata = signedMetadata(terms.metadata, operatorCommission(terms.delegation, label), label);
  const bound = bindPreparation(prepared, "registration", terms, {
    validator: ["validator", validator],
    peer_id: ["peerId", { public_key: terms.peerId }],
    amount: ["initialStake", terms.initialStake],
    // A candidate preparation schedules a fresh peer key for RegisterPublicLaneCandidate.
    candidate: ["registration mode", false],
  }, label);
  const intent = bound.request.operation.value;
  return finish(label, {
    lane_id: bound.request.lane_id,
    validator,
    peer_id: intent.peer_id.public_key,
    stake_account: validator,
    initial_stake: intent.amount,
    metadata,
    monetary_plan: monetaryPlanJson(bound.plan.value, terms.networkPrefix),
  });
}

/**
 * Build a self-bond or a nomination from its authenticated preparation.
 *
 * A nomination signs the validator's exact commission. A self-bond omits it.
 */
export function buildBondPublicLaneStakeInstruction(prepared, terms) {
  const label = "BondPublicLaneStake";
  requireTerms(terms, ["validator", "staker", "amount"], ["delegation", "metadata"], label);
  const validator = accountTerm(terms, "validator", label);
  const staker = accountTerm(terms, "staker", label);
  const commission = operatorCommission(terms.delegation, label);
  if (staker === validator && commission !== null) {
    throw new TypeError("a self-bond cannot change the registered delegation terms");
  }
  if (staker !== validator && commission === null) {
    throw new TypeError("a nomination requires the validator's exact delegation terms");
  }
  const metadata = signedMetadata(terms.metadata, commission, label);
  const bound = bindPreparation(prepared, "bond", terms, {
    validator: ["validator", validator],
    staker: ["staker", staker],
    amount: ["amount", terms.amount],
  }, label);
  const { amount } = bound.request.operation.value;
  return finish(label, {
    lane_id: bound.request.lane_id,
    validator,
    staker,
    amount,
    metadata,
    monetary_plan: monetaryPlanJson(bound.plan.value, terms.networkPrefix),
  });
}

/** Build the payout of one matured withdrawal request from its authenticated preparation. */
export function buildFinalizePublicLaneUnbondInstruction(prepared, terms) {
  const label = "FinalizePublicLaneUnbond";
  requireTerms(terms, ["validator", "staker", "requestId"], [], label);
  const validator = accountTerm(terms, "validator", label);
  const staker = accountTerm(terms, "staker", label);
  const bound = bindPreparation(prepared, "finalize_unbond", terms, {
    validator: ["validator", validator],
    staker: ["staker", staker],
    request_id: ["requestId", terms.requestId],
  }, label);
  return finish(label, {
    lane_id: bound.request.lane_id,
    validator,
    staker,
    request_id: bound.request.operation.value.request_id,
    monetary_plan: monetaryPlanJson(bound.plan.value, terms.networkPrefix),
  });
}

/** Build a funded reward claim from its authenticated preparation. */
export function buildClaimPublicLaneRewardsInstruction(prepared, terms) {
  const label = "ClaimPublicLaneRewards";
  requireTerms(terms, ["recipient"], [], label);
  const recipient = accountTerm(terms, "recipient", label);
  const bound = bindPreparation(prepared, "claim_rewards", terms, {
    recipient: ["recipient", recipient],
  }, label);
  return finish(label, {
    lane_id: bound.request.lane_id,
    account: recipient,
    claim_plan: claimPlanJson(bound.plan.value, terms.networkPrefix),
  });
}
