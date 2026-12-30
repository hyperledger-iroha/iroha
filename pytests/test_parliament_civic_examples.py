"""Independent accounting and timing checks for the I01, I17 and C1–C3 civic examples."""

import json
import unittest
from itertools import product
from pathlib import Path


CASES = json.loads(
    (Path(__file__).resolve().parents[1] / "fixtures/governance/parliament_civic_examples_v1.json")
    .read_text(encoding="utf-8")
)


class CivicExamples(unittest.TestCase):
    def test_I01_I17_compelled_hearing_after_intake(self):
        case = CASES["I01_I17"]
        g = case["given"]
        # Capacity refusal on the last filing block starts the inclusive appeal period.
        appeal_end = g["filing_end"] + g["appeal_blocks"] - 1
        review_end = appeal_end + g["completion_blocks"]
        self.assertLess(g["filing_end"], g["hearing_height"])
        self.assertLessEqual(g["hearing_height"], review_end)
        due = g["hearing_height"] + g["completion_blocks"]
        deposit = max(0, g["investigation_cost"] - g["free_cash"])
        cash = g["free_cash"] + deposit
        # With no other proceeding, the two mutually exclusive exits each
        # discharge the same cash, to different owners.
        paid = g["investigation_cost"]
        self.assertEqual({
            "appeal_until": appeal_end,
            "review_by": review_end,
            "hearing_by": due,
            "earliest_lapse": due + 1,
            "treasury_deposit": deposit,
            "unattested_refund": cash,
            "attested_payment": paid,
            "remaining": cash - paid,
        }, case["expect"])

    def test_C1_substitution(self):
        g = CASES["C1"]["given"]
        # One block per day is illustrative. One winner replaces the pool
        # with personal backing and has a live hold at the withdrawal boundary.
        maturity = g["slot"] + g["pooled_blocks"]
        principal = g["registration_floor"]
        pooled = min(g["applicants"], g["pool"] // principal)
        eligible_from = g["slot"] + g["tenure"]
        self.assertGreaterEqual(pooled, 1)
        self.assertLess(eligible_from, maturity)
        custody = g["pool"] + principal
        sponsor_refund = g["pool"]
        held = custody - sponsor_refund
        self.assertEqual({
            "pooled": pooled,
            "eligible_from": eligible_from,
            "personal_since": g["slot"],
            "withdraw_from": maturity + g["withdrawal_delay"],
            "eligible_at_maturity": held // principal,
            "sponsor_refund": sponsor_refund,
            "held_principal": held,
            "final_escrow": held - principal,
        }, CASES["C1"]["expect"])

    def test_C2_last_boat(self):
        g = CASES["C2"]["given"]
        n = g["invitations"]
        unit = sum(g["costs"].values())
        budget = unit * (n + g["alternates"])
        results = []
        self.assertCountEqual(
            [(t["advisory"], t["leave_before_seal"]) for t in g["trials"]],
            list(product([False, True], repeat=2)),
        )
        for trial in g["trials"]:
            # One original advance recipient leaves with a question open.
            # If replaced before sealing, the replacement also leaves after
            # attendance in the advisory trial, with no unanswered question.
            early = int(trial["leave_before_seal"])
            late_replacement = int(trial["advisory"])
            substitutes = early + late_replacement
            self.assertLessEqual(substitutes, g["alternates"])
            prepaid = (n // 2 - early) * unit + early * g["advance"]
            ordinary = (n - n // 2) * unit
            extra = substitutes * unit
            results.append({
                "invited": n, "completed": n - 1, "unanswered": 1,
                "before_seal": early, "after_seal": late_replacement,
                "prepaid_cost": prepaid, "ordinary_cost": ordinary,
                "published_alternate_cost": extra if substitutes >= g["cohort_floor"] else None,
                "refund": budget - prepaid - ordinary - extra,
            })
        self.assertEqual(results, CASES["C2"]["expect"])

    def test_C3_two_attempts(self):
        g = CASES["C3"]["given"]
        deadline = g["proposed_wait"]

        def observe(elapsed, bound=None, offset=None):
            # Relative heights start at the exact selected slot.
            if offset is not None:
                return "Ready" if offset == 0 else "Stale"
            return "Expired" if bound is not None and elapsed >= bound else "Pending"

        baseline = observe(2**64 - 1)
        absent = observe(deadline, deadline)
        live = [baseline, observe(deadline)]
        review = [baseline, absent]
        self.assertEqual({
            "before_deadline": observe(deadline - 1, deadline),
            "wrong_slot": observe(deadline, deadline, g["wrong_slot_offset"]),
            "exact_at_deadline": observe(deadline, deadline, 0),
            "absent_at_deadline": absent,
            "baseline": baseline,
            "live_holds": live.count("Pending"),
            "review_holds": review.count("Pending"),
            # One successor generation was registered. Expiry neither gives
            # that unit back nor registers a replacement generation.
            "redraws_used": g["inherited_redraws"] + 1,
        }, CASES["C3"]["expect"])


if __name__ == "__main__":
    unittest.main()
