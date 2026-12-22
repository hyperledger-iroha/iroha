#!/usr/bin/env python3
"""Recompute the Taira testnet ballot profile of the Parliament B6 ballot.

The strict ledger (scripts/check_parliament_ballot_security_ledger.py) stays
unqualified: at its lifetime T = 2^44 and q = 2^64 queries no bound meets the
written 2^-64 target, and 17 reduction, review and device obligations are open.
That ledger, and PARLIAMENT_BALLOT_QUALIFICATION_V1 = None, keep production
(mainnet) Parliament ballots unavailable.

A testnet profile is a different, explicitly smaller claim, valid only on the
networks the release names (Taira). It shrinks the usage ceilings so that the
same written formulas really meet the same 2^-64 target, and it records every
open obligation with its kind and why a testnet may run without it. It is not a
qualification and grants nothing on any other network.

--json writes the canonical profile record; the release pins the SHA-256 of
those exact bytes (TAIRA_TESTNET_BALLOT_PROFILE_V1 in
crates/iroha_data_model/src/governance/anonymous_ballot/purpose.rs).
--check FILE fails unless FILE holds exactly those bytes.
Requires Python 3.11+ and only its standard library.
"""

from __future__ import annotations

import argparse
from decimal import localcontext
from fractions import Fraction
import importlib.util
import json
from pathlib import Path
import sys

_LEDGER_PATH = Path(__file__).with_name("check_parliament_ballot_security_ledger.py")
_spec = importlib.util.spec_from_file_location("b6_ledger", _LEDGER_PATH)
ledger = importlib.util.module_from_spec(_spec)
_spec.loader.exec_module(ledger)

# Usage ceilings of the testnet profile: at most 2^40 registration and ballot
# transcripts over the network's life, against an adversary of at most 2^40
# oracle queries. Taira admits at most 3 ballot reservations per block at a
# 1 s cadence (gov.parliament_ballot at height 17,133), fewer than 2^37 a year,
# so the transcript ceiling cannot be reached in the testnet's lifetime.
T_TESTNET = 1 << 40
Q_TESTNET = 1 << 40
TARGET = ledger.pow2(-64)

TAIRA_CHAIN = "fc56984b-2be7-431d-840e-21514d1883f0"
TAIRA_NETWORK = "4978D0BD15FC32B834672B27BBD8A03653B1DF060A1EEE7E9374D29AF3886D91"

# Kind and disposition of each obligation the strict ledger leaves open.
REDUCTION = "unproven reduction or primitive bound"
REVIEW = "independent review"
OWNER = "owner acceptance"
RESOURCE = "resource accounting"
TESTNET_REASON = {
    REDUCTION: (
        "open on the testnet; the profile does not claim it. A failure of this term could let an "
        "attacker forge, link or duplicate Taira testnet ballots; Taira ballots decide only "
        "testnet governance and protect no value of consequence, and every outcome is public"
    ),
    REVIEW: "not applicable to the testnet profile; required before any production qualification",
    OWNER: (
        "replaced on Taira by the owner's signed authorization of the Parliament activation "
        "certificate, whose digest the testnet authority records"
    ),
    RESOURCE: (
        "not applicable at the testnet ceilings: every listed known term is evaluated at "
        "T = q = 2^40 and meets the 2^-64 target"
    ),
}
OBLIGATION_KINDS = {
    "complete_reduction_resource_vector": RESOURCE,
    "concrete_backend_oracle_justification": REDUCTION,
    "credential_P": REDUCTION,
    "explicit_owner_contract_acceptance": OWNER,
    "frame_REG": REDUCTION,
    "frame_VOTE": REDUCTION,
    "frame_VOTE_batch": REDUCTION,
    "generator_correlated_nine_block_leaf": REDUCTION,
    "generator_expanded_rows": REDUCTION,
    "generator_hidden_tree": REDUCTION,
    "generator_joint_root": REDUCTION,
    "independent_attack_cost_assessment": REVIEW,
    "reviewed_adaptive_soundness_embedding": REVIEW,
    "reviewed_extended_CRT_and_joint_simulation": REVIEW,
    "uniqueness_Com_seal": REDUCTION,
    "uniqueness_Com_target": REDUCTION,
    "uniqueness_tag_target": REDUCTION,
}
NOT_APPLICABLE = {
    "device_qualification": (
        "not applicable: Taira voters use the reference Rust wallet on hosts the operator "
        "chooses; no device class is qualified"
    ),
    "archive_horizon_years": "not applicable: a testnet's ballots carry no archival secrecy claim",
}


def testnet_terms() -> dict:
    """Evaluate the strict ledger's own formulas at the testnet ceilings."""
    saved = ledger.T
    ledger.T = T_TESTNET
    try:
        terms = ledger.known_terms(Q_TESTNET)
        single = ledger.soundness(Q_TESTNET)
        batch = ledger.soundness(Q_TESTNET, batch=True)
        budget = ledger.oracle_budget(Q_TESTNET)
    finally:
        ledger.T = saved
    return {"terms": terms, "soundness_single": single, "soundness_batch": batch, "budget": budget}


def build_profile() -> dict:
    with localcontext() as context:
        context.prec = ledger.PRECISION
        evaluated = testnet_terms()
        terms = evaluated["terms"]
        target = ledger.dec(TARGET)
        p1_at_zero = ledger.dec(Fraction(3, 2) * T_TESTNET) * ledger.dec(T_TESTNET * ledger.pow2(-256)).sqrt()
        checks = {
            "P1_at_zero_below_target": p1_at_zero < target,
            "P1_at_q_below_target": terms["epsilon_P1"] < target,
            "known_C_with_direct_switching_below_target": terms["known_C_with_direct_switching"] < target,
            "listed_statistical_union_with_direct_switching_below_target": terms[
                "listed_statistical_union_with_direct_switching"
            ]
            < target,
            "D_sw_below_target": terms["D_sw"] < TARGET,
            "written_soundness_single_below_target": evaluated["soundness_single"] < TARGET,
            "written_soundness_batch_below_target": evaluated["soundness_batch"] < TARGET,
            "strict_ledger_still_unqualified": ledger.build_report()["qualified"] is False,
        }
        obligations = {
            name: {"kind": kind, "status": "open", "testnet_disposition": TESTNET_REASON[kind]}
            for name, kind in sorted(OBLIGATION_KINDS.items())
        }
        strict_open = sorted(ledger.unknown_bounds())
        return {
            "schema": "parliament-ballot-b6-testnet-profile-1",
            "profile": "taira-testnet-v1",
            "scope": (
                "Binding Parliament ballots on the Taira testnet only (chain "
                f"{TAIRA_CHAIN}, network {TAIRA_NETWORK}). Not a production qualification: "
                "PARLIAMENT_BALLOT_QUALIFICATION_V1 stays None and every other network keeps "
                "binding ballots unavailable."
            ),
            "production_qualification": False,
            "parameters": {
                "T_total_transcripts": T_TESTNET,
                "q_adversary_queries": Q_TESTNET,
                "U": ledger.U,
                "J": ledger.J,
                "M_ctr": ledger.COUNTERS,
                "Q_written_soundness": evaluated["budget"],
                "target": "2^-64",
            },
            "strict_ledger_parameters": {"T": ledger.T, "q": ledger.Q_ADVERSARY},
            "P1_at_zero_external_queries": ledger.display(p1_at_zero),
            "known_terms": {name: ledger.display(value) for name, value in sorted(terms.items())},
            "written_soundness": {
                "single": ledger.display(evaluated["soundness_single"]),
                "batch": ledger.display(evaluated["soundness_batch"]),
            },
            "checks": checks,
            "checks_pass": all(checks.values()),
            "obligations_match_strict_ledger": strict_open == sorted(OBLIGATION_KINDS),
            "obligations": obligations,
            "not_applicable": NOT_APPLICABLE,
            "diagnostics_above_target_not_adopted": {
                name: {
                    "value": ledger.display(terms[name]),
                    "note": (
                        "alternative leaf-switching allowance if the leaf game needs N0 = 256 "
                        "tweaks under one key; the strict ledger does not adopt it either. It "
                        "stays tied to the open generator_correlated_nine_block_leaf obligation"
                    ),
                }
                for name in ["N0_query_leaf_switching_diagnostic_not_adopted_bound"]
                if terms[name] >= target
            },
        }


def canonical_bytes(profile: dict) -> bytes:
    return (json.dumps(profile, sort_keys=True, indent=2) + "\n").encode()


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("--json", action="store_true", help="emit the canonical profile record")
    parser.add_argument("--check", type=Path, help="fail unless FILE holds exactly the canonical record")
    args = parser.parse_args(argv)
    profile = build_profile()
    data = canonical_bytes(profile)
    if args.json:
        sys.stdout.buffer.write(data)
    elif args.check is None:
        print(f"Testnet profile checks: {'PASS' if profile['checks_pass'] else 'FAIL'}")
        print(f"Obligations recorded: {len(profile['obligations'])} (all open, each with its testnet disposition)")
        print("Production qualification: false")
    if not profile["checks_pass"] or not profile["obligations_match_strict_ledger"]:
        return 1
    if args.check is not None and args.check.read_bytes() != data:
        print(f"{args.check} is not the canonical testnet profile record", file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
