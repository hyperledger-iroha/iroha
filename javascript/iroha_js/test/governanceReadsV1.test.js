// SPDX-License-Identifier: Apache-2.0

import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { readFileSync } from "node:fs";
import test from "node:test";
import { fileURLToPath } from "node:url";

import { AccountAddress, ToriiClient, ToriiHttpError } from "../src/index.js";
import { readCitizenshipBlocker } from "../src/governanceReadsV1.js";
import { makeNativeTest } from "./helpers/native.js";

// The native part checks the text of an account ID, and these answers name accounts.
const nativeTest = makeNativeTest(test, { require: [] });

// Torii's own answers on a ledger of signed blocks: `governance_account_reads_http` in Torii
// compares them with the same file.
const FIXTURE = JSON.parse(readFileSync(
  new URL("../../../fixtures/governance/account_reads_v1.json", import.meta.url), "utf8",
));
const ESCROW_ID = answer("open_offer").escrow.escrow_id;
const canonicalAuth = { accountId: "alice-1@wonderland", privateKey: Buffer.alloc(32, 7) };

function answer(name) {
  return structuredClone(FIXTURE.cases.find((entry) => entry.name === name).response);
}

function clientFor(payload, calls = []) {
  const client = new ToriiClient("https://example.invalid");
  client._request = async (method, path, options) => {
    calls.push({ method, path, params: options.params, signed: options.canonicalAuth !== undefined });
    return new Response(JSON.stringify(payload), {
      status: 200, headers: { "content-type": "application/json" },
    });
  };
  return client;
}

function call(client, method, options = {}) {
  const input = { canonicalAuth, ...options };
  return method === "getAssetEscrowV1" ? client[method](ESCROW_ID, input) : client[method](input);
}

test("an anonymous C3 hold names exact slots and cannot suggest a bypass", () => {
  const blocker = {
    code: "ANONYMOUS_PARLIAMENT_ATTEMPT",
    governance_attempt_id: "ab".repeat(32),
    referendum_id: null,
    pending_pulse_slots: ["9", "19", "18446744073709551615"],
    pulse_remedy: "WAIT_FOR_EXACT_PULSE",
  };
  const read = (row) => readCitizenshipBlocker(row, "blocker");
  assert.deepEqual(read(blocker), blocker);
  assert.ok(Object.isFrozen(read(blocker).pending_pulse_slots));
  for (const change of [
    { pulse_remedy: null }, { pulse_remedy: "SKIP" }, { code: "PARLIAMENT_ATTEMPT" },
    { pending_pulse_slots: [] }, { pending_pulse_slots: ["0"] },
    { pending_pulse_slots: ["18446744073709551616"] },
    { pending_pulse_slots: ["12", "12"] }, { pending_pulse_slots: ["13", "12"] },
    { pending_pulse_slots: Array.from({ length: 18 }, (_, i) => String(i + 1)) },
  ]) {
    assert.throws(() => read({ ...blocker, ...change }), TypeError);
  }
  for (const row of answer("bond_held_by_proposal").blockers) {
    assert.deepEqual(read(row), row);
    assert.throws(() => read({ ...row, pending_pulse_slots: ["19"],
      pulse_remedy: "WAIT_FOR_EXACT_PULSE" }), TypeError);
  }
});

nativeTest("the client reads every answer that Torii writes", async () => {
  assert.equal(FIXTURE.cases.length, 9);
  for (const { name, target, client_method: method, response } of FIXTURE.cases) {
    const calls = [];
    const result = await call(clientFor(response, calls), method);
    assert.deepEqual(result, response, name);
    assert.ok(Object.isFrozen(result) && Object.isFrozen(result.clock), name);
    assert.equal(calls.length, 1, name);
    assert.deepEqual([calls[0].method, calls[0].path, calls[0].signed], ["GET", target, true], name);
  }
});

nativeTest("pages carry their limit, cursor and status", async () => {
  const cursor = "67766573637230312f";
  const calls = [];
  await clientFor(answer("own_resolved_escrow"), calls)
    .listAssetEscrowsV1({ canonicalAuth, limit: 50, cursor });
  await clientFor(answer("docket"), calls).listCourtDisputesV1({ canonicalAuth, limit: 1 });
  assert.deepEqual(calls.map(({ params }) => params), [
    { cursor, limit: "50" },
    { status: "DISPUTED", limit: "1" },
  ]);
  const client = clientFor(answer("docket"));
  for (const options of [
    { limit: 0 }, { limit: 51 }, { limit: 1.5 }, { cursor: "ABCD" }, { cursor: "" }, { status: "OPEN" },
  ]) {
    await assert.rejects(client.listCourtDisputesV1({ canonicalAuth, ...options }), TypeError);
  }
  await assert.rejects(client.listAssetEscrowsV1({ canonicalAuth, status: "DISPUTED" }), /status/u);
  await assert.rejects(client.listAssetEscrowsV1({ limit: 1 }), /canonicalAuth/u);
  await assert.rejects(
    client.listCourtDisputesV1({ canonicalAuth, status: "RESOLVED" }), /requested status RESOLVED/u,
  );
});

nativeTest("an answer that breaks the contract is refused", async () => {
  const cases = [
    ["own_ballot", (page) => { page.extra = 1; }, /exactly these fields/u],
    ["own_ballot", (page) => { delete page.next_cursor; }, /exactly these fields/u],
    ["own_ballot", (page) => { page.clock.current_height = 3; }, /current_height/u],
    ["own_ballot", (page) => { page.clock.current_height = "18446744073709551616"; }, /current_height/u],
    ["own_ballot", (page) => { page.referenda[0].own_ballot.amount = "40.0"; }, /amount/u],
    ["own_ballot", (page) => { page.referenda[0].own_ballot.direction = 0; }, /direction/u],
    ["own_ballot", (page) => { page.referenda[0].ballot.refusal = "CLOSED"; }, /exactly one of/u],
    ["own_ballot", (page) => { page.referenda[0].proposal = null; }, /origin, mode and status/u],
    ["own_ballot", (page) => { page.referenda[0].proposal.details_digest = "hash:00"; }, /details_digest/u],
    ["creation_open", (page) => { page.creation.available = false; }, /can be created/u],
    ["decided", (page) => { page.referenda[0].decision = null; }, /origin, mode and status/u],
    ["bond_held_by_ballot", (page) => { page.releasable = true; }, /can be released/u],
    ["bond_held_by_ballot", (page) => { page.account_id = "alice"; }, /account_id/u],
    ["bond_held_by_proposal", (page) => { page.blockers[0].referendum_id = null; }, /exactly one of/u],
    ["bond_held_by_proposal", (page) => { page.blockers[0].code = "PARLIAMENT_ATTEMPT"; }, /what it names/u],
    ["bond_held_by_proposal", (page) => { page.blockers.reverse(); }, /published order/u],
    ["bond_held_by_proposal", (page) => { page.blockers[1] = page.blockers[0]; }, /at most one own/u],
    ["invited", (page) => { page.attempts[0].actions[0].election_attempt_id = null; }, /needs it/u],
    ["invited", (page) => { page.attempts[0].bodies[0].deliberation_phase = "VOTE"; }, /phase/u],
    ["open_offer", (read) => { read.escrow.escrow_id = answer("docket").clock.current_height; }, /escrow_id/u],
    ["docket", (page) => { page.disputes[0].status = "OPEN"; }, /requested status/u],
    ["docket", (page) => { page.disputes = Array(51).fill(page.disputes[0]); }, /limit/u],
    ["own_resolved_escrow", (page) => { page.escrows[0].resolution = null; }, /resolution/u],
  ];
  for (const [name, change, expected] of cases) {
    const payload = answer(name);
    change(payload);
    const { client_method: method } = FIXTURE.cases.find((entry) => entry.name === name);
    await assert.rejects(call(clientFor(payload), method), (error) => {
      assert.ok(error instanceof TypeError, `${name}: ${error}`);
      assert.match(error.message, expected, name);
      return true;
    });
  }
});

nativeTest("the client reads every name that the published schemas list", async () => {
  const { schemas } = JSON.parse(readFileSync(
    new URL("../../../artifacts/openapi/torii.json", import.meta.url), "utf8",
  )).components;
  const published = (schema, field) => {
    const declared = schemas[schema].properties[field];
    return declared.enum ?? declared.items?.enum ?? declared.anyOf[0].enum;
  };
  const read = async (name, change) => {
    const payload = answer(name);
    change(payload);
    const { client_method: method } = FIXTURE.cases.find((entry) => entry.name === name);
    assert.deepEqual(await call(clientFor(payload), method), payload);
  };
  const reads = [
    ["creation_open", "GovernanceReferendumCreationV1", "refusal", (page, refusal) => {
      const active = refusal === "ACTIVE_REFERENDUM_EXISTS" ? "park" : null;
      Object.assign(page.creation, { available: false, refusal, active_referendum_id: active });
    }],
    ["own_ballot", "GovernanceBallotAdviceV1", "refusal", (page, refusal) => {
      Object.assign(page.referenda[0].ballot, { action: null, refusal });
    }],
    ["own_ballot", "GovernanceBallotAdviceV1", "action", (page, action) => {
      Object.assign(page.referenda[0].ballot, { action, refusal: null });
    }],
    ["own_ballot", "GovernanceOwnBallotV1", "direction", (page, direction) => {
      page.referenda[0].own_ballot.direction = direction;
    }],
    ["bond_held_by_ballot", "GovernanceBondBlockerV1", "code", (page, code) => {
      const referendum = code.startsWith("OPEN_REFERENDUM_");
      page.blockers = [{
        code,
        referendum_id: referendum ? "park" : null,
        governance_attempt_id: referendum ? null : "ab".repeat(32),
        pending_pulse_slots: code === "ANONYMOUS_PARLIAMENT_ATTEMPT" ? ["19"] : [],
        pulse_remedy: code === "ANONYMOUS_PARLIAMENT_ATTEMPT" ? "WAIT_FOR_EXACT_PULSE" : null,
      }];
    }],
    ...["proposal_kind", "risk_tier", "stage", "status"].map((field) => [
      "invited", "GovernanceParliamentAttemptRowV1", field,
      (page, value) => { page.attempts[0][field] = value; },
    ]),
    ["invited", "GovernanceParliamentBodyRowV1", "decision_mode", (page, value) => {
      page.attempts[0].bodies[0].decision_mode = value;
    }],
    ["invited", "GovernanceParliamentBodyRowV1", "body_status", (page, value) => {
      const phase = value === "DELIBERATING" ? "VOTE" : null;
      Object.assign(page.attempts[0].bodies[0], { body_status: value, deliberation_phase: phase });
    }],
    ["invited", "GovernanceParliamentBodyRowV1", "deliberation_phase", (page, value) => {
      Object.assign(page.attempts[0].bodies[0], {
        body_status: "DELIBERATING", deliberation_phase: value,
      });
    }],
    ["invited", "GovernanceParliamentOwnInvitationV1", "rank", (page, value) => {
      page.attempts[0].own_invitations[0].rank = value;
    }],
    ["invited", "GovernanceParliamentOwnInvitationV1", "response", (page, value) => {
      page.attempts[0].own_invitations[0].response = value;
    }],
    ["invited", "GovernanceParliamentMemberActionV1", "kind", (page, kind) => {
      const ids = {
        RECORD_INVITATION_RESPONSE: ["election_attempt_id"],
        RECORD_ATTEMPT_ABSENCE: ["body_instance_id", "assignment_id"],
        ENDORSE_PUBLIC_FINDING: ["body_instance_id"],
        REGISTER_BALLOT_PARTICIPANT: ["ballot_attempt_id"],
        RECORD_BALLOT_DROPOUT: ["ballot_attempt_id"],
      }[kind] ?? [];
      const [action] = page.attempts[0].actions;
      for (const name of Object.keys(action).filter((field) => field.endsWith("_id"))) {
        action[name] = ids.includes(name) ? "ab".repeat(32) : null;
      }
      action.kind = kind;
    }],
    ["open_offer", "GovernanceAssetEscrowRowV1", "kind", (page, value) => {
      page.escrow.kind = value;
    }],
    ["open_offer", "GovernanceAssetEscrowRowV1", "status", (page, value) => {
      const { resolution } = answer("own_resolved_escrow").escrows[0];
      Object.assign(page.escrow, {
        status: value, resolution: value === "RESOLVED" ? resolution : null,
      });
    }],
    ["open_offer", "GovernanceAssetEscrowRowV1", "caller_role", (page, value) => {
      page.escrow.caller_role = value;
    }],
    ["open_offer", "GovernanceAssetEscrowRowV1", "actions", (page, value) => {
      page.escrow.actions = [value];
    }],
  ];
  for (const [name, schema, field, change] of reads) {
    const values = published(schema, field);
    assert.ok(values.length > 1, `${schema}.${field}`);
    for (const value of values) await read(name, (page) => change(page, value));
    await assert.rejects(read(name, (page) => change(page, "UNPUBLISHED")), TypeError);
  }
  // A referendum that no citizen created, by public and by confidential ballot.
  for (const change of [
    { origin: "STANDALONE", proposal: null },
    {
      origin: "STANDALONE", proposal: null, mode: "ZK", policy: null, ballot: null, own_ballot: null,
    },
  ]) {
    await read("own_ballot", (page) => { Object.assign(page.referenda[0], change); });
  }
});

test("only the ledger's own answer means that there is no escrow", async () => {
  const refusing = (status, body) => {
    const client = new ToriiClient("https://example.invalid");
    client._request = async () => new Response(JSON.stringify(body), {
      status, headers: { "content-type": "application/json" },
    });
    return client;
  };
  const missing = refusing(404, { code: "escrow_not_found", message: "no such escrow" });
  assert.equal(await missing.getAssetEscrowV1(ESCROW_ID, { canonicalAuth }), null);
  const noRoute = refusing(404, { code: "not_found", message: "no such route" });
  await assert.rejects(noRoute.getAssetEscrowV1(ESCROW_ID, { canonicalAuth }), ToriiHttpError);
  const closed = refusing(403, { code: "court_permission_required", message: "court only" });
  await assert.rejects(
    closed.listCourtDisputesV1({ canonicalAuth }),
    (error) => error instanceof ToriiHttpError && error.status === 403
      && error.code === "court_permission_required",
  );
  await assert.rejects(missing.getAssetEscrowV1("ab".repeat(32), { canonicalAuth }), TypeError);
});

test("a refused signer reaches the caller as an HTTP error with Torii's own code", async () => {
  // Torii writes these answers in `governance_account_reads_http.rs`, the same for every read.
  const forbidden = "Operation is not permitted: ";
  const refusals = [
    [401, "canonical_authentication_required", "canonical account request authentication is required"],
    [403, "query_validation_failed", `${forbidden}query signature failed verification`],
    [403, "canonical_account_not_registered", `${forbidden}canonical request account is not registered`],
    // A host of an earlier release. The SDK passes its answer on and does not translate it.
    [403, "query_validation_failed", `${forbidden}canonical request account is not registered`],
  ];
  const methods = [
    "listGovernanceReferendaV1", "listParliamentAttemptsV1", "getCitizenshipReleaseV1",
    "listAssetEscrowsV1", "getAssetEscrowV1", "listCourtDisputesV1",
  ];
  for (const [status, code, message] of refusals) {
    for (const method of methods) {
      const client = new ToriiClient("https://example.invalid");
      client._request = async () => new Response(JSON.stringify({ code, message }), {
        status, headers: { "content-type": "application/json" },
      });
      await assert.rejects(call(client, method), (error) => {
        assert.ok(error instanceof ToriiHttpError, method);
        assert.deepEqual(
          [error.status, error.code, error.envelopeCode, error.errorMessage, error.details],
          [status, code, code, message, null],
          method,
        );
        return true;
      });
    }
  }
});

test("a missing native part is not the fault of the answer", async (t) => {
  const missing = Object.assign(new Error("binding missing"), { code: "ERR_IROHA_NATIVE_BINDING" });
  t.mock.method(AccountAddress, "parseEncoded", () => { throw missing; });
  await assert.rejects(call(clientFor(answer("bond_held_by_ballot")), "getCitizenshipReleaseV1"), missing);
});

test("the read types name every field and admit only the page options", () => {
  const result = spawnSync(process.execPath, [
    fileURLToPath(new URL("../node_modules/typescript/bin/tsc", import.meta.url)),
    "--ignoreConfig", "--noEmit", "--strict", "--target", "ES2022", "--module", "NodeNext",
    "--moduleResolution", "NodeNext", "--types", "node",
    fileURLToPath(new URL("./fixtures/typescript/governanceReadsV1.types.ts", import.meta.url)),
  ], { encoding: "utf8" });
  assert.equal(result.status, 0, result.stdout + result.stderr);
});
