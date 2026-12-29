"""Offline P12 stress tests. Run with python3.12 -B pytests/test_parliament_stress.py."""

import sys
import tempfile
import unittest
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
from scripts import parliament_stress as stress


class PurchasingStudy(unittest.TestCase):
    def row(self):
        return dict(
            seed="42",
            passed="true",
            previous_passed="false",
            gdp_change_pct="1",
            power_change_pct="0.0000000000000000000001",
            fx_change_pp="2",
            earnings_change_usd="3",
            min_equity_xor="4",
            unpaid_imports_usd="0",
            delayed_exits_xor="5",
            open_exits_xor="1.23",
            oldest_open_quarters="4",
            unrestricted_min_equity_xor="0",
        )

    def test_g04_all_six_conditions_are_strict(self):
        row = self.row()
        self.assertEqual(stress.failures(row), [])
        for key in (*stress.BENEFITS, "min_equity_xor", "unpaid_imports_usd"):
            bad = dict(row)
            bad[key] = "1" if key == "unpaid_imports_usd" else "0"
            self.assertEqual(stress.failures(bad), [key])
        with self.assertRaises(ValueError):
            stress.failures(dict(row, gdp_change_pct="NaN"))

    def test_g04_flags_are_checked_and_exits_remain_independent(self):
        good = self.row()
        bad = dict(good, seed="43", fx_change_pp="0", previous_passed="true", passed="false")
        result = stress.cohort([good, bad])
        self.assertEqual(result["new_passes"], 1)
        self.assertEqual(result["lost_passes"], 1)
        self.assertEqual(result["exceptions"], {43: {"fx_change_pp": "0"}})
        self.assertEqual(result["open_exits_xor"], "2.46")
        self.assertEqual(result["unrestricted_wipeouts"], [42, 43])
        self.assertEqual(result["pending_withdrawals"][42]["age_quarters"], 4)
        with self.assertRaises(ValueError):
            stress.cohort([dict(bad, passed="true")])

    def test_g04_rejects_unpinned_study_before_parsing(self):
        with tempfile.TemporaryDirectory() as temp:
            path = Path(temp, "archive.csv")
            path.write_bytes(b"seed,passed\n42,true\n")
            with self.assertRaisesRegex(ValueError, "unrecognized Gelephu"):
                stress.archive(path)


class SyntheticStress(unittest.TestCase):
    def test_ballot_boundaries(self):
        for ayes, nays, narrow in [(11, 10, True), (11, 9, False), (21, 19, False), (70, 30, False)]:
            self.assertEqual(stress.ballot(ayes, nays, ayes + nays), (True, True, narrow))
        self.assertEqual(stress.ballot(13, 0, 21), (False, False, False))
        with self.assertRaises(ValueError):
            stress.ballot(20, 2, 21)

    def test_g06_four_close_target_and_deterioration(self):
        clean = [(True, 0)] * 4
        self.assertEqual(stress.reserve_release(clean[:3], 250, 100, 100), 0)
        self.assertEqual(stress.reserve_release(clean, 250, 100, 100), 50)
        self.assertEqual(stress.reserve_release(clean, 250, 10, 100), 10)
        self.assertEqual(stress.reserve_release(clean, 250, 100, 200), 10)
        self.assertEqual(stress.reserve_release(clean + [(False, 10)], 250, 100, 100), 0)
        self.assertEqual(stress.reserve_release(clean + [(True, -1)], 250, 100, 100), 0)
        with self.assertRaises(ValueError):
            stress.reserve_release(clean, 10, 20, 100)

    def test_g06_accounting_at_all_stress_levels(self):
        for scenario in stress.SCENARIOS:
            for shock in (0, *stress.INTENSITIES, 100):
                for protected in (True, False):
                    row = stress.simulate(scenario, shock, 1001, protected)
                    self.assertEqual(row["exit_requests"], row["actual_exits"] + row["pending_exits"])
                    self.assertLessEqual(row["owner_deposits"], stress.TERMS.invoice_owner)
                    self.assertLessEqual(row["operating_released"], stress.TERMS.invoice_operating)
                    self.assertLessEqual(row["hard_stops"], row["paused_closes"])
                    self.assertEqual(
                        row["owner_deposits"] + row["operating_deposits"]
                        + row["operating_released"] + row["invoice_draws"],
                        stress.TERMS.invoice_owner + stress.TERMS.invoice_operating,
                    )
                    if protected:
                        self.assertEqual(row["hidden_loss"], 0)
        with self.assertRaises(ValueError):
            stress.simulate("unknown", 10, 1, True)

    def test_g06_stress_channels(self):
        def probe(case, protected=True):
            return stress.simulate(case, 80, 1001, protected)

        base = probe("baseline")
        self.assertGreater(probe("correlated_defaults")["loan_loss"], base["loan_loss"])
        self.assertGreater(probe("buyer_failure")["invoice_draws"], 0)
        self.assertGreater(probe("supplier_failure")["delayed_principal"], 0)
        self.assertGreater(probe("import_shortfall")["unpaid_imports_outside_units"], 0)
        self.assertEqual(probe("expired_fx")["unpaid_imports_outside_units"], 100)
        self.assertGreater(probe("stake_impairment")["hard_stops"], 0)
        self.assertGreater(probe("reserve_counterparty_failure")["hard_stops"], 0)
        self.assertLess(probe("custodian_failure")["minimum_equity"], base["minimum_equity"])
        self.assertEqual(probe("sponsored_site")["site_cost_eligible"], 20)
        self.assertGreater(probe("project_delay")["delayed_principal"], 0)
        self.assertGreater(probe("xor_run")["exit_requests"], base["exit_requests"])
        self.assertGreater(probe("refinancing", False)["hidden_loss"], 0)
        self.assertEqual(probe("basket_oracle")["rejected_reports"], 1)
        collapse = probe("phoenix_collapse")
        self.assertLess(collapse.pop("phoenix_secondary_index"), base.pop("phoenix_secondary_index"))
        self.assertEqual(collapse, base)

    def test_institutional_pressure_and_replay(self):
        for scenario in ("margin_bribery", "credential_collection"):
            self.assertEqual(stress.governance(scenario, 80, 1001, True)["coerced_votes"], 0)
            self.assertGreater(stress.governance(scenario, 80, 1001, False)["coerced_votes"], 0)
        self.assertEqual(stress.governance("vote_censorship", 80, 1001, True)["missing_quorum"], 1)
        self.assertEqual(stress.governance("challenge_flood", 80, 1001, True)["review_backlog"], 0)
        self.assertGreater(stress.governance("challenge_flood", 80, 1001, False)["review_backlog"], 0)
        for case in ("identity_farm", "expert_auditor_cartel"):
            a = stress.comparison(case, 80, range(1, 10))
            self.assertEqual(a, stress.comparison(case, 80, range(1, 10)))
            self.assertEqual(a["observations"], 9)
            self.assertGreater(a["metrics"]["harmful_approvals"]["unrestricted"]["total"], 0)
        self.assertTrue(any(
            stress.simulate("external_short", 80, seed, True)["external_profit_less_cost"] > 0
            for seed in range(1001, 1065)
        ))

    def test_pinned_cohorts_and_nearest_ranks(self):
        self.assertFalse(set(stress.SEEDS["development"]) & set(stress.SEEDS["holdout"]))
        self.assertEqual(stress.count_tail([3, 2, 1]), {
            "min": 1, "max": 3, "total": 6, "p05": 1, "median": 2, "p95": 3,
        })


if __name__ == "__main__":
    unittest.main()
