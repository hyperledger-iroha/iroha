#!/usr/bin/env python3
"""
Tests for release_gate.py, built on synthetic evidence.

    python3 -m unittest test_release_gate -v
    python3 test_release_gate.py --write-example evidence.example.json

Every hash here is synthetic.  The tests prove the gate's logic; they say
nothing about any real tape.  The consumer-contract tests run the command
line exactly as a release pipeline would and read only its exit status and
JSON report.
"""
import copy
import hashlib
import json
import os
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path

import release_gate as rg

KEYS = rg.tape_keys(rg.DEFAULT_KINDS, rg.DEFAULT_SIDES)
ROLES = rg.DEFAULT_PARENT_ROLES
NAMES = ("boot", "load", "send", "recv", "arch")


def h(*parts):
    return hashlib.sha256("|".join(str(p) for p in parts).encode()).hexdigest()


def tapes(state):
    """Ten tape hashes for one state, or for a per-tape dict of states."""
    if isinstance(state, dict):
        return {k: h("tape", k, state[k]) for k in KEYS}
    return {k: h("tape", k, state) for k in KEYS}


def round_proofs(r, t):
    """One proof per kind in round r, each parent taken from round r-1."""
    digest = rg.tuple_digest(t, KEYS)

    def proof(name, kind, parents):
        return {"id": h("proof", r, name), "kind": kind, "tape_set": digest,
                "parents": [{"role": role, "id": h("proof", r - 1, src)}
                            for role, src in parents]}

    return [
        proof("boot", "Bootstrap", []),
        proof("load", "LoadControl", [("own", "boot")]),
        proof("send", "Send", [("own", "load")]),
        proof("recv", "Receive", [("own", "boot"), ("incoming", "send")]),
        proof("arch", "ArchiveSent", [("own", "send"), ("incoming", "recv")]),
    ]


def make_rounds(states, first=1):
    out = []
    for i, s in enumerate(states):
        t = tapes(s)
        out.append({"round": first + i, "tapes": t,
                    "proofs": round_proofs(first + i, t)})
    return out


def seeds(first=1):
    return [h("proof", first - 1, n) for n in NAMES]


def closing_run(t):
    """Two wallets, every proof under the final tapes, depth 4."""
    digest = rg.tuple_digest(t, KEYS)

    def proof(name, kind, parents):
        return {"id": h("closing", name), "kind": kind, "tape_set": digest,
                "parents": [{"role": role, "id": h("closing", src)}
                            for role, src in parents]}

    proofs = [
        proof("B1", "Bootstrap", []),
        proof("B2", "Bootstrap", []),
        proof("L1", "LoadControl", [("own", "B1")]),
        proof("S1", "Send", [("own", "L1")]),
        proof("R2", "Receive", [("own", "B2"), ("incoming", "S1")]),
        proof("A1", "ArchiveSent", [("own", "S1"), ("incoming", "R2")]),
        proof("S2", "Send", [("own", "R2")]),
    ]
    return {
        "installed_tapes": dict(t),
        "recompiled_tapes": dict(t),
        "required_depth": 4,
        "alternate_tapes_removed": True,
        "proofs": proofs,
        "verifier": {"independent": True, "key_source": "manifest",
                     "decisions": {p["id"]: [True] * 4 for p in proofs}},
    }


def rejected(check, **extra):
    return dict(expected_check=check, observed_check=check, rejected=True, **extra)


def controls(t):
    a, b = "vk_commitment_mismatch", "parent_binding_unsatisfied"
    return {
        "A": {"positive_control_passed": True, "cases": [
            rejected(a, kind="Send", side="primary", next_round_changed=True),
            rejected(a, kind="Receive", side="secondary", next_round_changed=True),
        ]},
        "B": {"positive_control_passed": True, "cases": [
            rejected(b, variant="pre_convergence_parent", kind="Send"),
            rejected(b, variant="swapped_parents", kind="Receive"),
            rejected(b, variant="swapped_parents", kind="ArchiveSent"),
            rejected(b, variant="foreign_incoming", kind="Receive"),
            rejected(b, variant="foreign_incoming", kind="ArchiveSent"),
        ]},
        "C": {"positive_control_passed": True,
              "fresh_chain": {"tapes": dict(t),
                              "proof_ids": [h("fresh", i) for i in range(7)]},
              "replay": rejected("lineage_stale_parent")},
    }


def recommended_slices(values=None):
    """Eight slices of 2^-35: six assigned, two held in reserve."""
    values = values or {}
    spec = [("algebraic", None), ("fiat_shamir_extraction", None),
            ("dl_generator_binding", "dl"), ("application_hashes", "hash"),
            ("certificate_signatures", None), ("capacity_collisions", "capacity")]
    out = []
    for name, rule in spec:
        s = {"name": name, "slice_log2": -35, "value_log2": None}
        if rule:
            s["derive"] = rule
        s.update(values.get(name, {}))
        out.append(s)
    out.append({"name": "reserve", "slice_log2": -34, "reserve": True})
    return out


ALGEBRAIC = {"value_log2": -38.41, "basis": "derived",
             "model": "specified transcript and finite extracted DAG, as stated"}


def bundle(states=(0, 1, 2, 3, 3, 3, 3)):
    """A complete synthetic bundle in which every gate passes."""
    rounds = make_rounds(states)
    final = rounds[-1]["tapes"]
    return {
        "cap": 12,
        "seed_proofs": seeds(),
        "rounds": rounds,
        "determinism": {"runs": [
            {"seed": s, "input_tuple_digest": h("input tuple"),
             "output_tapes": dict(final),
             "proof_ids": [h("det", s, i) for i in range(5)]}
            for s in ("a", "b")]},
        "closing_run": closing_run(final),
        "controls": controls(final),
        "sizes": {"caps": {"payment_peer": 12000, "payment_envelope": 10034,
                           "receive_status_peer": 10084,
                           "later_send_status_peer": 10084}, "objects": [
            {"label": "Payment", "type": "payment_peer", "bytes": 10615,
             "measured_on": "closing_run", "analytic_bound": 10700},
            {"label": "Payment envelope", "type": "payment_envelope",
             "bytes": 9382, "measured_on": "closing_run",
             "analytic_bound": 9500},
            {"label": "Receive receipt", "type": "receive_status_peer",
             "bytes": 9925, "measured_on": "closing_run",
             "analytic_bound": 10000},
            {"label": "later-Send receipt", "type": "later_send_status_peer",
             "bytes": 9985, "measured_on": "closing_run",
             "analytic_bound": 10050},
        ]},
        "budget": {"target_log2": -32, "queries_log2": 80,
                   "params": {"capacity_bits": 256, "hash_collision_bits": 256,
                              "group_order_log2": 255,
                              "extractor_time_log2": 100},
                   "slices": recommended_slices({
                       "algebraic": ALGEBRAIC,
                       "fiat_shamir_extraction": {"value_log2": -40,
                                                  "basis": "assumed"},
                       "certificate_signatures": {"value_log2": -92,
                                                  "basis": "derived",
                                                  "model": "synthetic"},
                   })},
        "authority": {"issuer_selected": True, "funding_reserve_selected": True,
                      "budget_and_target_accepted": True,
                      "manifest_tuple_digest": rg.tuple_digest(final, KEYS)},
    }


def candidate(b, revision="a" * 40):
    """Bind a bundle to one named candidate revision and final bundle digest."""
    digest = h("program bundle", revision)
    b["candidate"] = {
        "source_revision": revision,
        "program_bundle_sha256": digest,
        "tuple_digest": rg.tuple_digest(b["rounds"][-1]["tapes"], KEYS),
        "build_tree": {"compared": True, "compared_files": 3,
                       "differing_paths": []},
        "sources": [
            {"role": "source revision", "kind": "git", "object": revision,
             "check": "commit contains the compiler", "outcome": "verified",
             "branch": {"name": "optimizations", "contains_revision": True,
                        "head_has_compiler": False}},
            {"role": "final program bundle", "sha256": digest,
             "check": "strict decode", "outcome": "verified"},
        ] + [
            {"role": role, "sha256": h(role), "check": "synthetic",
             "outcome": "verified"}
            for role in rg.REQUIRED_SOURCES
            if role not in ("source revision", "final program bundle")
        ],
    }
    b["closing_run"]["candidate_bundle_sha256"] = digest
    for o in b["sizes"]["objects"]:
        o["candidate_bundle_sha256"] = digest
    return b


def complete_bundle():
    """A non-synthetic bundle in which every gate, the candidate included, passes."""
    b = candidate(bundle())
    b["synthetic"] = False
    return b


def todays_bundle():
    """Synthetic tapes, but the size and budget figures quoted so far."""
    b = bundle()
    # The recovered example predates the input-tuple field; keep it as it is.
    for run in b["determinism"]["runs"]:
        del run["input_tuple_digest"]
    b["synthetic"] = True
    b["_note"] = ("Tape hashes, proof hashes, control outcomes and decisions "
                  "are synthetic placeholders that show the schema. Sizes and "
                  "error-budget figures are the ones quoted in the "
                  "conversation, and owner inputs are as stated there.")
    b["sizes"] = {"caps": {"receipt": 10084, "payment": None},
                  "element_bytes": 32, "objects": [
        {"label": "fresh Send Payment", "type": "payment", "bytes": 10615,
         "measured_on": "candidate", "analytic_bound": None},
        {"label": "max-depth Receive receipt", "type": "receipt", "bytes": 9925,
         "measured_on": "candidate", "analytic_bound": None},
        {"label": "max-depth later-Send receipt", "type": "receipt",
         "bytes": 9985, "measured_on": "candidate", "analytic_bound": None},
    ]}
    b["budget"] = {"target_log2": -32, "queries_log2": 80,
                   "params": {"capacity_bits": None, "hash_collision_bits": None,
                              "group_order_log2": None,
                              "extractor_time_log2": None},
                   "slices": recommended_slices({"algebraic": ALGEBRAIC})}
    b["authority"] = {"issuer_selected": False, "funding_reserve_selected": False,
                      "budget_and_target_accepted": False,
                      "manifest_tuple_digest": None}
    return b


def gate(report, name):
    return next(g for g in report["gates"] if g.name == name)


def text(g):
    return " | ".join(g.failures + g.missing + g.notes + g.attested)


class FixedPoint(unittest.TestCase):
    def run_states(self, states, cap=12):
        return rg.analyze_rounds(make_rounds(states), KEYS, cap)

    def test_genuine_fixed_point(self):
        g, res = self.run_states([0, 1, 2, 3, 3, 3])
        self.assertEqual(g.status, rg.PASS)
        self.assertEqual((res["outcome"], res["round"]), ("fixed_point", 4))

    def test_round_ten_is_the_latest_acceptable_start(self):
        g, res = self.run_states(list(range(9)) + [9, 9, 9])
        self.assertEqual(g.status, rg.PASS)
        self.assertEqual(res["round"], 10)

    def test_first_equality_at_the_cap_is_unconfirmed(self):
        g, res = self.run_states(list(range(10)) + [10, 10])
        self.assertEqual(g.status, rg.FAIL)
        self.assertEqual(res["outcome"], "unconfirmed")

    def test_one_equality_before_the_cap_needs_another_round(self):
        g, res = self.run_states([0, 1, 2, 2])
        self.assertEqual(g.status, rg.INCOMPLETE)
        self.assertEqual(res["outcome"], "unconfirmed")

    def test_no_convergence_at_the_cap_fails(self):
        g, res = self.run_states(list(range(12)))
        self.assertEqual(g.status, rg.FAIL)
        self.assertEqual(res["outcome"], "not_converged")

    def test_not_converged_yet_is_incomplete(self):
        g, _ = self.run_states(list(range(5)))
        self.assertEqual(g.status, rg.INCOMPLETE)

    def test_extra_rounds_do_not_raise_the_cap(self):
        g, res = self.run_states(list(range(11)) + [11, 11, 11])
        self.assertEqual(g.status, rg.FAIL)
        self.assertNotEqual(res["outcome"], "fixed_point")

    def test_period_two_cycle_fails_closed(self):
        g, res = self.run_states([0, 1, 2, 1])
        self.assertEqual(g.status, rg.FAIL)
        self.assertEqual((res["outcome"], res["period"], res["round"]),
                         ("cycle", 2, 4))
        self.assertIn("reproduces the tuple of round 2", text(g))

    def test_non_consecutive_rounds_are_invalid(self):
        rounds = make_rounds([0, 1, 1, 1])
        rounds[2]["round"] = 7
        g, res = rg.analyze_rounds(rounds, KEYS, 12)
        self.assertEqual((g.status, res["outcome"]), (rg.FAIL, "invalid"))

    def test_per_tape_periods_three_and_four_are_caught_early(self):
        x, y = KEYS[0], KEYS[3]
        states = []
        for r in range(12):
            s = {k: "const" for k in KEYS}
            s[x], s[y] = f"x{r % 3}", f"y{r % 4}"
            states.append(s)
        rounds = make_rounds(states)
        digests = {rg.tuple_digest(r["tapes"], KEYS) for r in rounds}
        self.assertEqual(len(digests), 12)  # the tuple never repeats in 12 rounds
        g, res = rg.analyze_rounds(rounds, KEYS, 12)
        self.assertEqual(g.status, rg.FAIL)
        self.assertEqual((res["outcome"], res["round"], res["period"]),
                         ("cycle", 4, 3))
        self.assertEqual(res["tapes_recurring"], [x])

    def test_leaving_a_stable_state_fails(self):
        g, res = self.run_states([0, 1, 1, 2])
        self.assertEqual(g.status, rg.FAIL)
        self.assertEqual(res["outcome"], "unstable")

    def test_missing_tape_is_invalid(self):
        rounds = make_rounds([0, 1, 1, 1])
        del rounds[2]["tapes"][KEYS[4]]
        g, res = rg.analyze_rounds(rounds, KEYS, 12)
        self.assertEqual((g.status, res["outcome"]), (rg.FAIL, "invalid"))

    def test_prediction_mismatch_needs_explaining(self):
        g, _ = rg.analyze_rounds(make_rounds([0, 1, 1, 1]), KEYS, 12, predicted=5)
        self.assertEqual(g.status, rg.INCOMPLETE)


class Determinism(unittest.TestCase):
    def setUp(self):
        self.runs = bundle()["determinism"]["runs"]

    def check(self):
        return rg.check_determinism({"runs": self.runs}, KEYS)

    def test_two_independent_runs_pass(self):
        self.assertEqual(self.check().status, rg.PASS)

    def test_single_run_is_incomplete(self):
        self.runs.pop()
        self.assertEqual(self.check().status, rg.INCOMPLETE)

    def test_same_seed_twice_fails(self):
        self.runs[1]["seed"] = self.runs[0]["seed"]
        self.assertIn("distinct randomness", text(self.check()))

    def test_shared_proof_objects_fail(self):
        self.runs[1]["proof_ids"][0] = self.runs[0]["proof_ids"][0]
        g = self.check()
        self.assertEqual(g.status, rg.FAIL)
        self.assertIn("independent randomness", text(g))

    def test_different_outputs_fail(self):
        self.runs[1]["output_tapes"][KEYS[6]] = h("other")
        self.assertIn("depend on the witness", text(self.check()))

    def test_missing_output_tape_fails(self):
        del self.runs[0]["output_tapes"][KEYS[1]]
        self.assertIn("no hash for " + KEYS[1], text(self.check()))

    def test_runs_from_different_input_tapes_fail(self):
        self.runs[1]["input_tuple_digest"] = h("other input tuple")
        g = self.check()
        self.assertEqual(g.status, rg.FAIL)
        self.assertIn("different input tape tuples", text(g))

    def test_known_disagreement_fails_despite_a_missing_digest(self):
        self.runs.append(dict(self.runs[0], seed="c"))
        self.runs[1]["input_tuple_digest"] = h("other input tuple")
        del self.runs[2]["input_tuple_digest"]
        self.assertEqual(self.check().status, rg.FAIL)

    def test_unnamed_input_tapes_are_incomplete(self):
        for run in self.runs:
            del run["input_tuple_digest"]
        g = self.check()
        self.assertEqual(g.status, rg.INCOMPLETE)
        self.assertIn("input tape tuple it started from", text(g))


class Lineage(unittest.TestCase):
    def setUp(self):
        self.rounds = make_rounds([0, 1, 2, 3, 3, 3])

    def check(self):
        return rg.check_lineage(self.rounds, KEYS, ROLES, seeds())

    def test_clean_ledger_passes(self):
        self.assertEqual(self.check().status, rg.PASS)

    def test_stale_parent_fails(self):
        send = self.rounds[3]["proofs"][2]
        send["parents"][0]["id"] = self.rounds[1]["proofs"][1]["id"]
        g = self.check()
        self.assertEqual(g.status, rg.FAIL)
        self.assertIn("stale object", text(g))

    def test_same_captured_object_in_two_rounds_fails(self):
        self.rounds[4]["proofs"][0] = copy.deepcopy(self.rounds[3]["proofs"][0])
        g = self.check()
        self.assertEqual(g.status, rg.FAIL)
        self.assertIn("reused", text(g))

    def test_proof_under_another_rounds_tapes_fails(self):
        self.rounds[2]["proofs"][1]["tape_set"] = self.rounds[1]["proofs"][1]["tape_set"]
        self.assertEqual(self.check().status, rg.FAIL)

    def test_receive_without_incoming_parent_fails(self):
        self.rounds[2]["proofs"][3]["parents"].pop()
        self.assertEqual(self.check().status, rg.FAIL)

    def test_one_object_in_two_parent_roles_fails(self):
        recv = self.rounds[2]["proofs"][3]
        recv["parents"][1]["id"] = recv["parents"][0]["id"]
        g = self.check()
        self.assertIn("two parent roles", text(g))

    def test_parent_missing_from_ledger_fails(self):
        self.rounds[2]["proofs"][1]["parents"][0]["id"] = h("nowhere")
        self.assertIn("is not in the ledger", text(self.check()))

    def test_unknown_kind_fails(self):
        self.rounds[2]["proofs"][1]["kind"] = "Mint"
        self.assertIn("unknown kind 'Mint'", text(self.check()))

    def test_non_integer_round_fails(self):
        self.rounds[0]["round"] = "one"
        self.assertEqual(self.check().status, rg.FAIL)

    def test_missing_ledger_is_incomplete(self):
        del self.rounds[5]["proofs"]
        self.assertEqual(self.check().status, rg.INCOMPLETE)


class ClosingRun(unittest.TestCase):
    def setUp(self):
        self.b = bundle()
        self.cr = self.b["closing_run"]

    def result(self):
        return gate(rg.evaluate(self.b), "closing run")

    def proof(self, name):
        return next(p for p in self.cr["proofs"] if p["id"] == h("closing", name))

    def test_clean_closing_run_passes(self):
        g = self.result()
        self.assertEqual(g.status, rg.PASS)
        self.assertIn("depth 4", text(g))

    def test_retained_parent_fails(self):
        self.proof("S2")["parents"][0]["id"] = self.b["rounds"][-1]["proofs"][3]["id"]
        g = self.result()
        self.assertEqual(g.status, rg.FAIL)
        self.assertIn("retained proof", text(g))

    def test_missing_kind_fails(self):
        gone = self.proof("A1")
        self.cr["proofs"].remove(gone)
        del self.cr["verifier"]["decisions"][gone["id"]]
        g = self.result()
        self.assertIn("no ArchiveSent proof", text(g))

    def test_missing_decisions_are_incomplete(self):
        del self.cr["verifier"]["decisions"][h("closing", "R2")]
        g = self.result()
        self.assertEqual(g.status, rg.INCOMPLETE)
        self.assertIn("Receive", text(g))

    def test_failed_decision_fails(self):
        self.cr["verifier"]["decisions"][h("closing", "A1")][2] = False
        self.assertEqual(self.result().status, rg.FAIL)

    def test_recompile_mismatch_fails(self):
        self.cr["recompiled_tapes"][KEYS[5]] = h("other")
        self.assertEqual(self.result().status, rg.FAIL)

    def test_installed_tapes_mismatch_fails(self):
        self.cr["installed_tapes"][KEYS[0]] = h("other")
        self.assertEqual(self.result().status, rg.FAIL)

    def test_proof_under_other_tapes_fails(self):
        self.proof("S1")["tape_set"] = h("other")
        self.assertEqual(self.result().status, rg.FAIL)

    def test_too_shallow_fails(self):
        self.cr["required_depth"] = 9
        self.assertEqual(self.result().status, rg.FAIL)

    def test_parent_outside_the_chain_fails(self):
        self.proof("S2")["parents"][0]["id"] = h("nowhere")
        self.assertIn("is not in the closing chain", text(self.result()))

    def test_duplicate_proof_fails(self):
        self.cr["proofs"].append(copy.deepcopy(self.proof("B1")))
        self.assertIn("listed twice", text(self.result()))

    def test_proof_carried_over_from_a_compile_round_fails(self):
        old = h("closing", "B2")
        new = self.b["rounds"][-1]["proofs"][0]["id"]
        self.proof("R2")["parents"][0]["id"] = new
        self.proof("B2")["id"] = new
        dec = self.cr["verifier"]["decisions"]
        dec[new] = dec.pop(old)
        self.assertIn("the chain is not fresh", text(self.result()))

    def test_parent_loop_fails(self):
        self.proof("L1")["parents"][0]["id"] = h("closing", "S1")
        self.assertIn("form a loop", text(self.result()))

    def test_depth_one_chain_fails(self):
        keep = [self.proof("B1"), self.proof("L1")]
        self.cr["proofs"] = keep
        self.cr["required_depth"] = 1
        self.assertIn("closing chain depth is 1", text(self.result()))

    def test_wrong_number_of_decisions_fails(self):
        self.cr["verifier"]["decisions"][h("closing", "S1")] = [True] * 3
        self.assertIn("expected 4", text(self.result()))

    def test_malformed_recompiled_tapes_fail(self):
        del self.cr["recompiled_tapes"][KEYS[0]]
        self.assertIn("no hash for " + KEYS[0], text(self.result()))

    def test_unattested_verifier_is_incomplete(self):
        self.cr["verifier"]["key_source"] = "build tree"
        self.assertEqual(self.result().status, rg.INCOMPLETE)


class Controls(unittest.TestCase):
    def setUp(self):
        self.b = bundle()
        self.c = self.b["controls"]

    def result(self):
        return gate(rg.evaluate(self.b), "substitution controls")

    def test_clean_controls_pass(self):
        self.assertEqual(self.result().status, rg.PASS)

    def test_failing_for_the_wrong_reason_does_not_count(self):
        self.c["A"]["cases"][0]["observed_check"] = "io_error"
        g = self.result()
        self.assertEqual(g.status, rg.FAIL)
        self.assertIn("another reason", text(g))

    def test_tape_swap_with_no_effect_fails(self):
        self.c["A"]["cases"][1]["next_round_changed"] = False
        self.assertIn("not reading the installed tapes", text(self.result()))

    def test_accepted_bad_parent_is_a_soundness_failure(self):
        self.c["B"]["cases"][3]["rejected"] = False
        g = self.result()
        self.assertEqual(g.status, rg.FAIL)
        self.assertIn("soundness failure", text(g))

    def test_missing_coverage_is_incomplete(self):
        self.c["A"]["cases"].pop()           # drops secondary and Receive
        self.c["B"]["cases"].pop()           # drops foreign_incoming/ArchiveSent
        g = self.result()
        self.assertEqual(g.status, rg.INCOMPLETE)
        self.assertEqual(len(g.missing), 3)

    def test_witness_dependent_tapes_fail(self):
        self.c["C"]["fresh_chain"]["tapes"][KEYS[2]] = h("other")
        self.assertIn("witness-dependent", text(self.result()))

    def test_malformed_fresh_chain_tapes_fail(self):
        del self.c["C"]["fresh_chain"]["tapes"][KEYS[0]]
        self.assertIn("control C: no hash for " + KEYS[0], text(self.result()))

    def test_fresh_chain_must_be_fresh(self):
        self.c["C"]["fresh_chain"]["proof_ids"][0] = h("closing", "S1")
        self.assertEqual(self.result().status, rg.FAIL)

    def test_broken_positive_control_fails(self):
        self.c["B"]["positive_control_passed"] = False
        self.assertEqual(self.result().status, rg.FAIL)


class Sizes(unittest.TestCase):
    def test_quoted_figures(self):
        g = rg.check_sizes(todays_bundle()["sizes"])
        self.assertEqual(g.status, rg.INCOMPLETE)
        joined = text(g)
        self.assertIn("159 spare", joined)
        self.assertIn("99 spare (3.1 elements", joined)
        self.assertIn("+531 bytes against the receipt cap", joined)

    def test_over_cap_fails(self):
        g = rg.check_sizes({"caps": {"receipt": 10084}, "objects": [
            {"type": "receipt", "bytes": 10085, "measured_on": "closing_run",
             "analytic_bound": 10085}]})
        self.assertIn("exceeds the receipt cap of 10,084 by 1", text(g))

    def test_worst_case_above_cap_fails(self):
        g = rg.check_sizes({"caps": {"receipt": 10084}, "objects": [
            {"type": "receipt", "bytes": 9985, "measured_on": "closing_run",
             "analytic_bound": 10100}]})
        self.assertEqual(g.status, rg.FAIL)
        self.assertIn("worst case of 10,100 bytes exceeds the cap", text(g))

    def test_every_required_object_type_must_be_measured(self):
        b = complete_bundle()
        b["sizes"]["objects"] = [o for o in b["sizes"]["objects"]
                                 if o["type"] != "later_send_status_peer"]
        g = rg.check_sizes(b["sizes"])
        self.assertEqual(g.status, rg.INCOMPLETE)
        self.assertIn("no later_send_status_peer object measured", g.missing)
        self.assertEqual(rg.check_sizes(complete_bundle()["sizes"]).status,
                         rg.PASS)

    def test_measurement_above_claimed_worst_case_fails(self):
        g = rg.check_sizes({"caps": {"receipt": 10084}, "objects": [
            {"type": "receipt", "bytes": 9985, "measured_on": "closing_run",
             "analytic_bound": 9980}]})
        self.assertEqual(g.status, rg.FAIL)


class Budget(unittest.TestCase):
    def budget(self, params=None, values=None):
        p = {"capacity_bits": None, "hash_collision_bits": None,
             "group_order_log2": None, "extractor_time_log2": None}
        p.update(params or {})
        v = {"algebraic": ALGEBRAIC}
        v.update(values or {})
        return {"target_log2": -32, "queries_log2": 80, "params": p,
                "slices": recommended_slices(v)}

    def test_recommended_slices_sum_to_the_target(self):
        g = rg.check_budget(self.budget())
        self.assertIn("slices sum to 2^-32.000", text(g))
        self.assertEqual(g.failures, [])

    def test_todays_figures(self):
        g = rg.check_budget(self.budget())
        joined = text(g)
        self.assertEqual(g.status, rg.INCOMPLETE)
        self.assertIn("algebraic: 2^-38.41, 3.41 bits inside its slice, "
                      "1.18% of the target", joined)
        self.assertIn("capacity of at least 194 bits", joined)
        self.assertIn("at least 194 bits of collision-resistant output", joined)
        self.assertIn("5 term(s) unquantified", joined)
        self.assertIn("2^-32.65 (64% of the target)", joined)

    def test_over_allocation_fails(self):
        b = self.budget()
        b["slices"].append({"name": "extra", "slice_log2": -35, "reserve": True})
        self.assertEqual(rg.check_budget(b).status, rg.FAIL)

    def test_capacity_192_misses_its_slice(self):
        g = rg.check_budget(self.budget({"capacity_bits": 192}))
        self.assertIn("capacity_collisions: 2^-33.00 exceeds its slice", text(g))

    def test_capacity_256_clears_it(self):
        g = rg.check_budget(self.budget({"capacity_bits": 256}))
        self.assertIn("capacity_collisions: 2^-97.00", text(g))

    def test_extractor_time_threshold(self):
        ok = rg.check_budget(self.budget({"group_order_log2": 255,
                                          "extractor_time_log2": 110}))
        self.assertIn("dl_generator_binding: 2^-35.00, 0.00 bits inside",
                      text(ok))
        bad = rg.check_budget(self.budget({"group_order_log2": 255,
                                           "extractor_time_log2": 111}))
        self.assertIn("dl_generator_binding: 2^-33.00 exceeds", text(bad))
        hint = rg.check_budget(self.budget({"group_order_log2": 255}))
        self.assertIn("at most 2^110 group operations", text(hint))

    def test_value_without_basis_is_incomplete(self):
        g = rg.check_budget(self.budget(values={
            "certificate_signatures": {"value_log2": -92}}))
        self.assertIn("derived or assumed", text(g))

    def test_total_above_target_is_reported(self):
        b = bundle()["budget"]
        b["slices"][1]["value_log2"] = -30
        joined = text(rg.check_budget(b))
        self.assertIn("fiat_shamir_extraction: 2^-30.00 exceeds its slice", joined)
        self.assertIn("total acceptance error 2^-30.00 exceeds the target", joined)

    def test_omitted_term_is_incomplete(self):
        b = bundle()["budget"]
        b["slices"] = [s for s in b["slices"]
                       if s["name"] != "fiat_shamir_extraction"]
        g = rg.check_budget(b)
        self.assertEqual(g.status, rg.INCOMPLETE)
        self.assertIn("no slice for the fiat_shamir_extraction term",
                      g.missing)

    def test_term_with_two_slices_fails(self):
        b = bundle()["budget"]
        b["slices"].append(dict(b["slices"][0]))
        self.assertEqual(rg.check_budget(b).status, rg.FAIL)

    def test_fully_quantified_budget_passes(self):
        g = rg.check_budget(bundle()["budget"])
        self.assertEqual(g.status, rg.PASS)
        self.assertIn("total acceptance error", text(g))


class EndToEnd(unittest.TestCase):
    def test_complete_bundle_passes_but_is_never_authorised(self):
        rep = rg.evaluate(complete_bundle())
        self.assertEqual(rep["exit_code"], 0)
        self.assertTrue(rep["fixed_point_verified"])
        self.assertTrue(rep["release_eligible"])
        self.assertEqual(rep["release_blockers"], [])
        self.assertEqual(rep["fixed_point_round"], 4)
        self.assertIn("Production: not authorised by this tool", rg.render(rep))

    def test_todays_bundle_is_incomplete(self):
        rep = rg.evaluate(todays_bundle())
        self.assertEqual(rep["exit_code"], 2)
        for name in ("size fit", "error budget", "owner inputs"):
            self.assertEqual(gate(rep, name).status, rg.INCOMPLETE)
        self.assertEqual(len(gate(rep, "owner inputs").missing), 4)

    def test_synthetic_bundle_is_never_reported_as_verified(self):
        b = complete_bundle()
        b["synthetic"] = True
        rep = rg.evaluate(b)
        out = rg.render(rep)
        self.assertNotIn("VERIFIED at round", out)
        self.assertIn("marked synthetic", out)
        self.assertTrue(rep["fixed_point_consistent"])
        self.assertFalse(rep["fixed_point_verified"])
        self.assertFalse(rep["release_eligible"])
        self.assertEqual(rep["exit_code"], 2)
        self.assertEqual(gate(rep, "candidate").status, rg.INCOMPLETE)

    def test_manifest_over_other_bytes_fails(self):
        b = bundle()
        b["authority"]["manifest_tuple_digest"] = h("other tuple")
        rep = rg.evaluate(b)
        self.assertEqual(gate(rep, "owner inputs").status, rg.FAIL)
        self.assertEqual(rep["exit_code"], 1)

    def test_same_object_iteration_is_not_a_fixed_point(self):
        b = bundle()
        for r in b["rounds"][4:]:            # later rounds re-record round 4's proofs
            r["proofs"] = copy.deepcopy(b["rounds"][3]["proofs"])
        rep = rg.evaluate(b)
        self.assertEqual(gate(rep, "fixed point").status, rg.PASS)  # bytes agree
        self.assertEqual(gate(rep, "lineage").status, rg.FAIL)      # but stale
        self.assertFalse(rep["fixed_point_verified"])

    def test_witness_dependence_blocks_verification(self):
        b = bundle()
        b["determinism"]["runs"][1]["output_tapes"][KEYS[7]] = h("other")
        rep = rg.evaluate(b)
        self.assertFalse(rep["fixed_point_verified"])
        self.assertEqual(rep["exit_code"], 1)

    def test_empty_bundle_is_incomplete_not_a_crash(self):
        rep = rg.evaluate({})
        self.assertEqual(rep["exit_code"], 2)
        self.assertFalse(rep["fixed_point_verified"])


class Candidate(unittest.TestCase):
    def setUp(self):
        self.b = complete_bundle()

    def result(self):
        return gate(rg.evaluate(self.b), "candidate")

    def test_bound_candidate_passes(self):
        g = self.result()
        self.assertEqual(g.status, rg.PASS, text(g))
        self.assertIn("as recorded by the adapter", text(g))

    def test_missing_candidate_is_incomplete(self):
        del self.b["candidate"]
        self.assertEqual(self.result().status, rg.INCOMPLETE)

    def test_short_revision_fails(self):
        self.b["candidate"]["source_revision"] = "a" * 10
        self.assertEqual(self.result().status, rg.FAIL)

    def test_other_tuple_fails(self):
        self.b["candidate"]["tuple_digest"] = h("other tuple")
        self.assertEqual(self.result().status, rg.FAIL)

    def test_patched_build_tree_fails(self):
        self.b["candidate"]["build_tree"]["differing_paths"] = ["src/full.rs"]
        g = self.result()
        self.assertEqual(g.status, rg.FAIL)
        self.assertIn("does not cover that revision", text(g))

    def test_uncompared_build_tree_is_incomplete(self):
        del self.b["candidate"]["build_tree"]
        self.assertEqual(self.result().status, rg.INCOMPLETE)

    def test_failed_source_check_fails(self):
        self.b["candidate"]["sources"][1]["outcome"] = "differs"
        self.assertEqual(self.result().status, rg.FAIL)

    def test_unrun_source_check_is_incomplete(self):
        self.b["candidate"]["sources"][1]["outcome"] = "not_run"
        self.assertEqual(self.result().status, rg.INCOMPLETE)

    def test_source_without_digest_fails(self):
        del self.b["candidate"]["sources"][1]["sha256"]
        self.assertEqual(self.result().status, rg.FAIL)

    def test_measurement_of_another_bundle_fails(self):
        self.b["sizes"]["objects"][0]["candidate_bundle_sha256"] = h("other")
        self.assertEqual(self.result().status, rg.FAIL)

    def test_unbound_closing_measurement_is_incomplete(self):
        del self.b["sizes"]["objects"][0]["candidate_bundle_sha256"]
        self.assertEqual(self.result().status, rg.INCOMPLETE)

    def test_every_required_check_must_be_recorded(self):
        for role in rg.REQUIRED_SOURCES:
            b = complete_bundle()
            b["candidate"]["sources"] = [
                x for x in b["candidate"]["sources"] if x["role"] != role]
            g = gate(rg.evaluate(b), "candidate")
            self.assertEqual(g.status, rg.INCOMPLETE, role)
            self.assertIn(f"no {role!r} check recorded", g.missing)

    def test_candidate_digest_must_match_its_source_record(self):
        self.b["candidate"]["program_bundle_sha256"] = h("other bundle")
        for o in self.b["sizes"]["objects"]:
            o["candidate_bundle_sha256"] = h("other bundle")
        self.b["closing_run"]["candidate_bundle_sha256"] = h("other bundle")
        g = self.result()
        self.assertEqual(g.status, rg.FAIL)
        self.assertIn("program_bundle_sha256 differs from the final bundle's "
                      "source record", g.failures)

    def test_candidate_revision_must_match_its_source_record(self):
        self.b["candidate"]["source_revision"] = "b" * 40
        self.assertEqual(self.result().status, rg.FAIL)

    def test_revision_off_the_branch_fails(self):
        self.b["candidate"]["sources"][0]["branch"]["contains_revision"] = False
        self.assertEqual(self.result().status, rg.FAIL)

    def test_unrecorded_branch_ancestry_is_incomplete(self):
        del self.b["candidate"]["sources"][0]["branch"]
        self.assertEqual(self.result().status, rg.INCOMPLETE)

    def test_all_paths_changed_and_none_compared_fails(self):
        tree = self.b["candidate"]["build_tree"]
        tree.update(compared_files=0, differing_paths=["Cargo.toml"])
        self.assertEqual(self.result().status, rg.FAIL)

    def test_non_object_source_fails(self):
        self.b["candidate"]["sources"].append("verified")
        self.assertEqual(self.result().status, rg.FAIL)

    def test_tree_with_no_compared_files_is_incomplete(self):
        self.b["candidate"]["build_tree"]["compared_files"] = 0
        self.assertEqual(self.result().status, rg.INCOMPLETE)

    def test_absent_or_added_build_paths_fail(self):
        for key in ("missing_paths", "extra_paths"):
            b = complete_bundle()
            b["candidate"]["build_tree"][key] = ["Cargo.toml"]
            self.assertEqual(gate(rg.evaluate(b), "candidate").status,
                             rg.FAIL, key)

    def test_unrun_check_without_a_digest_is_incomplete(self):
        self.b["candidate"]["sources"].append(
            {"role": "authenticated originals receipt", "sha256": None,
             "check": "none supplied", "outcome": "not_run"})
        self.assertEqual(self.result().status, rg.INCOMPLETE)

    def test_failed_candidate_means_no_verified_fixed_point(self):
        self.b["candidate"]["build_tree"]["differing_paths"] = ["src/a.rs"]
        rep = rg.evaluate(self.b)
        self.assertTrue(rep["fixed_point_consistent"])
        self.assertFalse(rep["fixed_point_verified"])
        self.assertNotIn("VERIFIED at round", rg.render(rep))
        self.assertIn("not bound to a verified candidate", rg.render(rep))

    def test_unbound_closing_run_is_incomplete(self):
        del self.b["closing_run"]["candidate_bundle_sha256"]
        self.assertEqual(self.result().status, rg.INCOMPLETE)


HERE = Path(__file__).resolve().parent
EXAMPLE = HERE / "evidence.example.json"


def run_gate(path, *flags):
    """Run the gate as a release pipeline would: a fresh isolated interpreter."""
    return subprocess.run(
        [sys.executable, "-I", "-B", str(HERE / "release_gate.py"), str(path),
         *flags], capture_output=True, text=True, check=False)


class ConsumerContract(unittest.TestCase):
    """What a machine consumer sees: exit status and the JSON fields."""

    def report(self, path):
        proc = run_gate(path, "--json")
        return proc.returncode, json.loads(proc.stdout)

    def write(self, bundle_doc):
        fd, path = tempfile.mkstemp(suffix=".json")
        with os.fdopen(fd, "w", encoding="utf-8") as fh:
            json.dump(bundle_doc, fh)
        self.addCleanup(os.unlink, path)
        return path

    def test_example_is_the_fixture_writer_output(self):
        written = json.dumps(todays_bundle(), indent=2) + "\n"
        self.assertEqual(EXAMPLE.read_text(encoding="utf-8"), written)

    def test_example_stays_incomplete_and_ineligible(self):
        code, doc = self.report(EXAMPLE)
        self.assertEqual(code, 2)
        self.assertEqual(doc["exit_code"], 2)
        self.assertIs(doc["synthetic"], True)
        # Its determinism runs name no input tuple, so the recorded
        # fixed-point gates are not all consistent either.
        self.assertIs(doc["fixed_point_consistent"], False)
        self.assertIs(doc["fixed_point_verified"], False)
        self.assertIs(doc["release_eligible"], False)
        self.assertIn("synthetic bundle", doc["release_blockers"])
        status = {g["name"]: g["status"] for g in doc["gates"]}
        self.assertEqual(status["candidate"], rg.INCOMPLETE)
        for name in ("size fit", "error budget", "owner inputs"):
            self.assertEqual(status[name], rg.INCOMPLETE)

    def test_example_console_exit_is_incomplete(self):
        proc = run_gate(EXAMPLE)
        self.assertEqual(proc.returncode, 2)
        self.assertIn("Release evidence: INELIGIBLE", proc.stdout)
        self.assertNotIn("VERIFIED at round", proc.stdout)

    def test_synthetic_bundle_whose_gates_all_pass_never_exits_zero(self):
        b = complete_bundle()
        b["synthetic"] = True
        code, doc = self.report(self.write(b))
        self.assertEqual(code, 2)
        self.assertIs(doc["fixed_point_verified"], False)
        self.assertIs(doc["release_eligible"], False)
        self.assertEqual(doc["release_blockers"],
                         ["synthetic bundle", "candidate: INCOMPLETE"])

    def test_non_boolean_synthetic_flag_fails_closed(self):
        for value in ("yes", "false", 0, None):
            b = complete_bundle()
            b["synthetic"] = value
            code, doc = self.report(self.write(b))
            self.assertIs(doc["synthetic"], True, value)
            self.assertIs(doc["release_eligible"], False, value)
            self.assertEqual(code, 1, value)

    def test_absent_flag_is_treated_as_synthetic(self):
        b = complete_bundle()
        del b["synthetic"]
        code, doc = self.report(self.write(b))
        self.assertEqual(code, 2)
        self.assertIs(doc["synthetic"], True)
        self.assertIs(doc["release_eligible"], False)
        status = {g["name"]: g for g in doc["gates"]}
        self.assertIn("does not declare", status["candidate"]["missing"][0])

    def test_explicit_false_counts_as_real(self):
        b = complete_bundle()
        b["synthetic"] = False
        code, doc = self.report(self.write(b))
        self.assertEqual(code, 0)
        self.assertIs(doc["synthetic"], False)

    def test_malformed_evidence_fails_closed(self):
        for doc in ([], {"sizes": {"objects": [{"type": "payment",
                                                "bytes": None}]}}):
            proc = run_gate(self.write(doc))
            self.assertEqual(proc.returncode, 1, doc)
            self.assertIn("FAIL: malformed evidence", proc.stdout)

    def test_complete_real_bundle_is_eligible_but_not_authorised(self):
        path = self.write(complete_bundle())
        code, doc = self.report(path)
        self.assertEqual(code, 0)
        self.assertIs(doc["release_eligible"], True)
        console = run_gate(path)
        self.assertEqual(console.returncode, 0)
        self.assertIn("Release evidence: complete", console.stdout)
        self.assertIn("Production: not authorised by this tool",
                      console.stdout)


if __name__ == "__main__":
    if len(sys.argv) == 3 and sys.argv[1] == "--write-example":
        with open(sys.argv[2], "w", encoding="utf-8") as fh:
            json.dump(todays_bundle(), fh, indent=2)
            fh.write("\n")
        print(f"wrote {sys.argv[2]}")
    else:
        unittest.main()
