// Copyright 2026 Hyperledger Iroha Contributors
// SPDX-License-Identifier: Apache-2.0

// Signed governance reads that answer for the calling account
// (specs/governance_api.md, "Account reads"). Every response is checked completely: exact fields,
// canonical text values and closed enumerations, so a caller never displays a guess.

import { NumericV1 } from "./numericV1.js";
import { parseHashLiteral } from "./instructionBuilderPrimitives.js";
import { ensureCanonicalAccountId, normalizeAssetDefinitionId } from "./normalizers.js";

/** Largest page that a caller can ask for. */
export const GOVERNANCE_READ_MAX_LIMIT_V1 = 50;
/** Largest response body that the client reads. */
export const GOVERNANCE_READ_MAX_BYTES_V1 = 4 * 1024 * 1024;

const REFERENDA_PATH = "/v1/gov/referenda";
const ATTEMPTS_PATH = "/v1/gov/parliament/attempts";
const RELEASE_PATH = "/v1/gov/citizenship/release";
const ESCROWS_PATH = "/v1/gov/escrows";
const DISPUTES_PATH = "/v1/gov/court/disputes";

const MAX_U64 = (1n << 64n) - 1n;
const MAX_U128 = (1n << 128n) - 1n;
const DECIMAL = /^(?:0|[1-9][0-9]*)$/u;
const HEX32 = /^[0-9a-f]{64}$/u;
const CURSOR = /^(?:[0-9a-f]{2}){9,136}$/u;
const SELECTOR = /^[A-Za-z0-9_~-][A-Za-z0-9._~-]{0,127}$/u;

function refuse(context, expectation) {
  throw new TypeError(`${context} must be ${expectation}`);
}

// Each reader takes a value and its path, and returns the checked value.

function matching(accepts, expectation) {
  return (value, context) => (accepts(value) ? value : refuse(context, expectation));
}

function decimal(maximum, expectation) {
  return matching(
    (value) => typeof value === "string" && value.length <= 39 && DECIMAL.test(value)
      && BigInt(value) <= maximum,
    expectation,
  );
}

function canonical(convert, expectation) {
  return matching((value) => {
    if (typeof value !== "string") {
      return false;
    }
    try {
      return convert(value, "value") === value;
    } catch (error) {
      // Without its native part the SDK cannot judge the answer, so the answer is not at fault.
      if (error?.code === "ERR_IROHA_NATIVE_BINDING") {
        throw error;
      }
      return false;
    }
  }, expectation);
}

function oneOf(...names) {
  const accepted = new Set(names);
  return matching((value) => accepted.has(value), `one of ${names.join(", ")}`);
}

function nullable(read) {
  return (value, context) => (value === null ? null : read(value, context));
}

function listOf(read, maximum = Number.POSITIVE_INFINITY) {
  return (value, context) => {
    if (!Array.isArray(value) || value.length > maximum) {
      refuse(context, "an array within its limit");
    }
    return Object.freeze(value.map((item, index) => read(item, `${context}[${index}]`)));
  };
}

function record(fields, check = () => {}) {
  const names = Object.keys(fields);
  return (value, context) => {
    if (value === null || typeof value !== "object" || Array.isArray(value)) {
      refuse(context, "an object");
    }
    const present = Object.keys(value);
    if (present.length !== names.length || !names.every((name) => Object.hasOwn(value, name))) {
      refuse(context, `an object with exactly these fields: ${names.join(", ")}`);
    }
    const result = {};
    for (const name of names) {
      result[name] = fields[name](value[name], `${context}.${name}`);
    }
    check(result, context);
    return Object.freeze(result);
  };
}

const flag = matching((value) => typeof value === "boolean", "a boolean");
const small = matching((value) => Number.isSafeInteger(value) && value >= 0, "a small integer");
const version = matching((value) => value === 1, "1");
const u64 = decimal(MAX_U64, "a canonical u64 decimal string");
const u128 = decimal(MAX_U128, "a canonical u128 decimal string");
const quantity = canonical(
  (value) => NumericV1.decodeQuantityJson(value).toString(),
  "a canonical quantity string",
);
const hash = canonical(parseHashLiteral, "a canonical hash literal");
const account = canonical(ensureCanonicalAccountId, "a canonical I105 account ID");
const asset = canonical(normalizeAssetDefinitionId, "a canonical asset definition ID");
const hex32 = matching((value) => typeof value === "string" && HEX32.test(value), "64 lowercase hex characters");
const selector = matching((value) => typeof value === "string" && SELECTOR.test(value), "a referendum ID");
const text = matching((value) => typeof value === "string" && value !== "", "a non-empty string");
const cursor = matching((value) => typeof value === "string" && CURSOR.test(value), "a page cursor");
const body = oneOf(
  "rules-committee", "agenda-council", "interest-panel", "review-panel", "coordination-council",
  "mpc-committee", "fma-committee", "oversight-committee", "policy-jury", "confirmation-jury",
);

const clock = record({
  current_height: u64,
  current_block_timestamp_ms: u64,
  target_block_time_ms: u64,
});

function exactlyOne(result, context, left, right) {
  if ((result[left] === null) === (result[right] === null)) {
    refuse(context, `an object with exactly one of ${left} and ${right}`);
  }
}

const creation = record({
  available: flag,
  refusal: nullable(oneOf(
    "FEATURE_NOT_ACTIVE", "PLAIN_VOTING_DISABLED", "CITIZENSHIP_REQUIRED", "ACTIVE_REFERENDUM_EXISTS",
  )),
  active_referendum_id: nullable(selector),
  earliest_start_height: u64,
  latest_start_height: u64,
  minimum_window_blocks: u64,
  maximum_window_blocks: u64,
  title_max_bytes: small,
  question_max_bytes: small,
}, (result, context) => {
  if (result.available !== (result.refusal === null)
    || (result.refusal === "ACTIVE_REFERENDUM_EXISTS") !== (result.active_referendum_id !== null)) {
    refuse(context, "consistent about whether a referendum can be created");
  }
});

const referendum = record({
  referendum_id: selector,
  origin: oneOf("CITIZEN", "STANDALONE"),
  mode: oneOf("PLAIN", "ZK"),
  status: oneOf("PROPOSED", "OPEN", "CLOSED"),
  start_height: u64,
  end_height: u64,
  proposal: nullable(record({
    proposer: account,
    title: text,
    question: text,
    details_digest: nullable(hash),
    created_at_height: u64,
  })),
  policy: nullable(record({
    asset_definition_id: asset,
    asset_scale: small,
    conviction_step_blocks: u64,
    max_conviction: u64,
    approval_threshold_numerator: u64,
    approval_threshold_denominator: u64,
    minimum_turnout: u128,
    minimum_bond: quantity,
    bond_escrow_account: account,
    slash_receiver_account: account,
  })),
  tally: record({ approve: u128, reject: u128, abstain: u128, ballots: u64 }),
  decision: nullable(record({ approve: u128, reject: u128, abstain: u128, approved: flag })),
  own_ballot: nullable(record({
    direction: oneOf("AYE", "NAY", "ABSTAIN"),
    amount: quantity,
    slashed: quantity,
    duration_blocks: u64,
    expiry_height: u64,
    weight: u128,
  })),
  ballot: nullable(record({
    action: nullable(oneOf("CAST_PLAIN_BALLOT", "UPDATE_PLAIN_CONVICTION")),
    refusal: nullable(oneOf(
      "PLAIN_VOTING_DISABLED", "NOT_OPEN_YET", "CLOSED", "CITIZENSHIP_REQUIRED",
      "BALLOT_PERMISSION_REQUIRED", "BALLOT_SLASHED", "BALLOT_CAPACITY_REACHED",
    )),
    minimum_amount: quantity,
    minimum_duration_blocks: u64,
  }, (result, context) => exactlyOne(result, context, "action", "refusal"))),
}, (result, context) => {
  const plain = result.mode === "PLAIN";
  if ((result.origin === "CITIZEN") !== (result.proposal !== null)
    || plain !== (result.policy !== null)
    || plain !== (result.ballot !== null)
    || (result.decision !== null) !== (plain && result.status === "CLOSED")) {
    refuse(context, "consistent about its origin, mode and status");
  }
});

const attempt = record({
  governance_attempt_id: hex32,
  proposal_content_id: hex32,
  proposal_kind: oneOf(
    "DEPLOY_CONTRACT", "RUNTIME_UPGRADE", "SCCP_ROUTE_GOVERNANCE", "VALIDATION_FEE_POLICY",
    "VALIDATION_FEE_PAYOUT_LIFECYCLE", "MUSUBI_REGISTRY_GOVERNANCE", "SORAFS_PROVIDER_GOVERNANCE",
    "CONTRACT_LIFECYCLE_GOVERNANCE", "CONTRACT_EMERGENCY_HOLD",
    "GLOBAL_DATA_TRIGGER_PERMISSION_GOVERNANCE", "ECONOMIC_MANDATE", "SORAFS_AUTHORITY",
  ),
  proposer: account,
  sequence: small,
  risk_tier: oneOf("ROUTINE", "STANDARD", "CONSTITUTIONAL", "EMERGENCY"),
  stage: oneOf(
    "QUALIFICATION", "RULES", "AGENDA", "INTEREST", "REVIEW", "COORDINATION", "MPC", "FMA",
    "OVERSIGHT", "POLICY_JURY", "CONFIRMATION_JURY", "CERTIFICATION", "ENACTMENT",
  ),
  status: oneOf("ACTIVE", "CERTIFIED", "REJECTED", "ENACTED", "SUPERSEDED", "EXECUTION_FAILED"),
  terminal_height: nullable(u64),
  bodies: listOf(record({
    body,
    decision_mode: oneOf("PUBLIC_FINDING", "HIDDEN_BINDING_BALLOT"),
    body_status: nullable(oneOf(
      "AWAITING_SORTITION", "ACCEPTING_INVITATIONS", "ROSTER_SEALED", "DELIBERATING", "BALLOTING",
      "APPROVED", "REJECTED", "NO_QUORUM", "NO_RESULT", "SUPERSEDED",
    )),
    deliberation_phase: nullable(oneOf(
      "ORIENTATION", "EVIDENCE", "QUESTIONS", "RESPONSES", "DELIBERATION", "REFLECTION", "VOTE",
    )),
  }, (result, context) => {
    if ((result.body_status === "DELIBERATING") !== (result.deliberation_phase !== null)) {
      refuse(context, "consistent about its deliberation phase");
    }
  })),
  own_seats: listOf(record({
    body,
    body_instance_id: hex32,
    assignment_id: hex32,
    absent: flag,
    endorsed_result_root: nullable(hex32),
  })),
  own_invitations: listOf(record({
    body,
    election_attempt_id: hex32,
    rank: oneOf("PRIMARY", "ALTERNATE"),
    response: nullable(oneOf("ACCEPTED", "DECLINED")),
    close_height: nullable(u64),
  })),
  actions: listOf(memberAction),
});

// The IDs that each action needs. Every other ID is null.
const ACTION_IDS = {
  RECORD_INVITATION_RESPONSE: ["election_attempt_id"],
  RECORD_ATTEMPT_ABSENCE: ["body_instance_id", "assignment_id"],
  ENDORSE_PUBLIC_FINDING: ["body_instance_id"],
  REGISTER_BALLOT_PARTICIPANT: ["ballot_attempt_id"],
  RECORD_BALLOT_DROPOUT: ["ballot_attempt_id"],
};

function memberAction(value, context) {
  return record({
    kind: oneOf(...Object.keys(ACTION_IDS)),
    body,
    election_attempt_id: nullable(hex32),
    body_instance_id: nullable(hex32),
    assignment_id: nullable(hex32),
    ballot_attempt_id: nullable(hex32),
    deadline_height: nullable(u64),
  }, (result) => {
    for (const name of ["election_attempt_id", "body_instance_id", "assignment_id", "ballot_attempt_id"]) {
      if (ACTION_IDS[result.kind].includes(name) !== (result[name] !== null)) {
        refuse(`${context}.${name}`, `present exactly when ${result.kind} needs it`);
      }
    }
  })(value, context);
}

const escrowStatus = oneOf(
  "OPEN", "ACCEPTED", "PAYMENT_SENT", "DISPUTED", "RELEASED", "CANCELLED", "RESOLVED", "LOCKED",
  "DRAWN_DOWN", "EXPIRED",
);
const escrow = record({
  escrow_id: hash,
  kind: oneOf("MARKETPLACE", "LOCK", "CONDITIONAL"),
  status: escrowStatus,
  seller: account,
  buyer: nullable(account),
  asset_definition_id: asset,
  amount: quantity,
  remaining_amount: quantity,
  custody: account,
  release_authority: nullable(account),
  expires_at_ms: nullable(u64),
  condition_count: small,
  evidence_hashes: listOf(hash),
  created_at_ms: u64,
  accepted_at_ms: nullable(u64),
  payment_sent_at_ms: nullable(u64),
  disputed_at_ms: nullable(u64),
  closed_at_ms: nullable(u64),
  resolution: nullable(record({
    resolver: account,
    buyer_amount: quantity,
    seller_amount: quantity,
    evidence_hashes: listOf(hash),
    resolved_at_ms: u64,
  })),
  caller_role: nullable(oneOf("SELLER", "BUYER")),
  actions: listOf(oneOf(
    "ACCEPT_ASSET_ESCROW", "MARK_ESCROW_PAYMENT_SENT", "RELEASE_ASSET_ESCROW", "CANCEL_ASSET_ESCROW",
    "OPEN_ESCROW_DISPUTE", "RESOLVE_ESCROW_DISPUTE",
  )),
}, (result, context) => {
  if ((result.status === "RESOLVED") !== (result.resolution !== null)) {
    refuse(context, "consistent about its resolution");
  }
});

function rowsOf(read) {
  return listOf(read, GOVERNANCE_READ_MAX_LIMIT_V1);
}

const referendaPage = record({
  version, clock, creation, referenda: rowsOf(referendum), next_cursor: nullable(cursor),
});
const attemptsPage = record({
  version, clock, attempts: rowsOf(attempt), next_cursor: nullable(cursor),
});
const escrowsPage = record({
  version, clock, escrows: rowsOf(escrow), next_cursor: nullable(cursor),
});
const escrowRead = record({ version, clock, escrow });
const docketPage = record({
  version,
  clock,
  status: oneOf("DISPUTED", "RESOLVED"),
  disputes: rowsOf(escrow),
  next_cursor: nullable(cursor),
});
/** What can hold a citizenship bond, in the order in which the answer lists it. */
const BOND_BLOCKER_CODES = [
  "OPEN_REFERENDUM_PROPOSAL",
  "OPEN_REFERENDUM_BALLOT",
  "PARLIAMENT_ATTEMPT",
  "ANONYMOUS_PARLIAMENT_ATTEMPT",
];
/** A single blocker, including its exact pending heights under the frozen rule. */
export const readCitizenshipBlocker = record({
  code: oneOf(...BOND_BLOCKER_CODES),
  referendum_id: nullable(selector),
  governance_attempt_id: nullable(hex32),
  pending_pulse_slots: listOf(u64, 17),
  pulse_remedy: nullable(oneOf("WAIT_FOR_EXACT_PULSE")),
}, (result, context) => {
  exactlyOne(result, context, "referendum_id", "governance_attempt_id");
  if (result.code.startsWith("OPEN_REFERENDUM_") !== (result.referendum_id !== null)) {
    refuse(context, "consistent about what it names");
  }
  const slots = result.pending_pulse_slots;
  if ((slots.length > 0) !== (result.pulse_remedy !== null)
      || (slots.length > 0 && result.code !== "ANONYMOUS_PARLIAMENT_ATTEMPT")
      || slots.some((slot, index) => slot === "0"
        || (index > 0 && BigInt(slot) <= BigInt(slots[index - 1])))) {
    refuse(context, "consistent about exact pulse holds and their remedy");
  }
});
const release = record({
  version,
  clock,
  account_id: account,
  is_citizen: flag,
  bonded_amount: nullable(quantity),
  releasable: flag,
  blockers: rowsOf(readCitizenshipBlocker),
  blockers_truncated: flag,
}, (result, context) => {
  if (result.releasable !== (result.bonded_amount !== null && result.blockers.length === 0)) {
    refuse(context, "consistent about whether the bond can be released");
  }
  const codes = result.blockers.map((blocker) => BOND_BLOCKER_CODES.indexOf(blocker.code));
  if (codes.some((code, index) => index > 0 && (code === 0 || code < codes[index - 1]))) {
    refuse(`${context}.blockers`, "in the published order, with at most one own referendum");
  }
});

function pageQuery(options, context, extra = {}) {
  const { limit, cursor: after } = options;
  const params = { ...extra };
  if (after !== undefined) {
    params.cursor = cursor(after, `${context}.cursor`);
  }
  if (limit !== undefined) {
    if (!Number.isSafeInteger(limit) || limit < 1 || limit > GOVERNANCE_READ_MAX_LIMIT_V1) {
      refuse(`${context}.limit`, `an integer from 1 to ${GOVERNANCE_READ_MAX_LIMIT_V1}`);
    }
    params.limit = String(limit);
  }
  return params;
}

function page(path, read) {
  return (options, context) => ({ path, params: pageQuery(options, context), read });
}

/**
 * How to ask for each read: `(input, context) => { path, params, read }`, where `read` checks the
 * response. A page takes `{ limit?, cursor? }`.
 */
export const GOVERNANCE_READS_V1 = Object.freeze({
  referenda: page(REFERENDA_PATH, referendaPage),
  attempts: page(ATTEMPTS_PATH, attemptsPage),
  escrows: page(ESCROWS_PATH, escrowsPage),
  release: () => ({ path: RELEASE_PATH, params: {}, read: release }),
  escrow: (escrowId, context) => {
    const literal = hash(escrowId, `${context}.escrowId`);
    return {
      path: `${ESCROWS_PATH}/${literal.slice(5, 69).toLowerCase()}`,
      params: {},
      read: (value, at) => {
        const result = escrowRead(value, at);
        return result.escrow.escrow_id === literal
          ? result
          : refuse(`${at}.escrow.escrow_id`, "the requested escrow");
      },
    };
  },
  disputes: (options, context) => {
    const status = options.status ?? "DISPUTED";
    oneOf("DISPUTED", "RESOLVED")(status, `${context}.status`);
    return {
      path: DISPUTES_PATH,
      params: pageQuery(options, context, { status }),
      read: (value, at) => {
        const result = docketPage(value, at);
        return result.status === status && result.disputes.every((row) => row.status === status)
          ? result
          : refuse(`${at}.status`, `the requested status ${status}`);
      },
    };
  },
});
