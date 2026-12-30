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

    def control(self):
        return dict(
            self.row(), surplus_deposits_xor="2.50", owner_deposits_xor="0.25",
            reserve_draws_xor="0.50", reserve_released_xor="0.25", reserve_close_xor="2.00",
            unrestricted_unpaid_imports_usd="0", unrestricted_passed="false",
            gdp_vs_previous_pct="1", power_vs_previous_pct="0.1", fx_vs_previous_pp="2",
            earnings_vs_previous_usd="3",
        )

    def test_g04_reconciles_exits_and_direct_comparisons_separately(self):
        delayed = dict(self.control(), oldest_open_quarters="0")
        cleared = dict(
            delayed, seed="43", open_exits_xor="0", power_vs_previous_pct="-0.2",
            gdp_vs_previous_pct="0", unrestricted_passed="true", unrestricted_min_equity_xor="0.01",
        )
        result = stress.paired_controls([delayed, cleared])
        self.assertEqual(result["delayed_withdrawals"], [42, 43])
        self.assertEqual(result["fully_cleared_delays"], [43])
        self.assertEqual(result["delayed_filled_later_xor"], "8.77")
        self.assertEqual(result["flows"]["reserve_close_xor"], "4.00")
        self.assertEqual(result["higher_on_all_four_vs_previous"], 1)
        self.assertEqual(result["unrestricted_reported_joint_passes"], 1)
        self.assertEqual(result["paired_changes"]["gdp_vs_previous_pct"]["tied"], 1)
        self.assertEqual(result["paired_changes"]["power_vs_previous_pct"], {
            "mean": "-0.05", "higher": 1, "lower": 1, "tied": 0,
        })

    def test_g04_cannot_net_mismatched_reserves_across_histories(self):
        row = self.control()
        with self.assertRaisesRegex(ValueError, "unreconciled reserve"):
            stress.paired_controls([
                dict(row, reserve_close_xor="2.01"), dict(row, seed="43", reserve_close_xor="1.99"),
            ])
        for invalid in (
            {"reserve_draws_xor": "-0.01"}, {"gdp_vs_previous_pct": "Infinity"},
            {"open_exits_xor": "6"}, {"open_exits_xor": "0"}, {"oldest_open_quarters": "-1"},
            {"unrestricted_passed": "unknown"}, {"unrestricted_passed": "true"},
            {"unrestricted_passed": "true", "unrestricted_min_equity_xor": "1",
             "unrestricted_unpaid_imports_usd": "0.01"},
        ):
            with self.subTest(invalid=invalid), self.assertRaises(ValueError):
                stress.paired_controls([dict(row, **invalid)])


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

    def test_g06_liquid_and_capital_constraints_bind_independently(self):
        # 50 cash floor, 5 arrears, 10 next coupon, 20 queued. Capital is
        # already net of arrears. The four fresh requests imply 110 more.
        def room(cash, equity):
            return stress.investment_room(cash, equity, 5, 10, 20, [0, 0, 10, 30])

        self.assertEqual(room(295, 340), (210, 100))
        self.assertEqual(room(245, 340), (160, 50))
        self.assertEqual(room(295, 290), (210, 50))
        self.assertEqual(room(295, 240), (210, 0))
        self.assertEqual(room(195, 340), (110, 0))
        self.assertEqual(room(84, 340), (-1, 0))
        self.assertEqual(room(295, -1), (210, 0))
        self.assertEqual(stress.investment_room(55, 200, 0, 0, 0, [1, 0, 0, 0]), (5, 2))
        for history in ([], [-1], [1] * 5):
            with self.assertRaises(ValueError):
                stress.investment_room(55, 200, 0, 0, 0, history)

    def test_g06_accounting_at_all_stress_levels(self):
        for scenario in stress.SCENARIOS:
            for shock in (0, *stress.INTENSITIES, 100):
                for protected in (True, False):
                    row = stress.simulate(scenario, shock, 1001, protected)
                    self.assertEqual(row["exit_requests"], row["actual_exits"] + row["pending_exits"])
                    self.assertLessEqual(row["owner_deposits"], stress.TERMS.invoice_owner)
                    self.assertLessEqual(row["operating_released"], stress.TERMS.invoice_operating)
                    self.assertLessEqual(row["hard_stops"], row["paused_closes"])
                    self.assertLessEqual(row["oldest_pending_quarters"], row["max_exit_age"])
                    self.assertLessEqual(row["pending_exits"], row["peak_pending_exits"])
                    self.assertEqual(
                        row["closing_cash"] + row["custody_loss"] + row["coupons_paid"] + row["actual_exits"],
                        stress.TERMS.cash + row["repaid_principal"] + row["realized_loan_fees"],
                    )
                    self.assertEqual(
                        row["liquid_fx_outside_units"] + row["fx_loss_outside_units"] + row["invoice_draws"],
                        stress.TERMS.private_fx,
                    )
                    self.assertEqual(
                        row["owner_deposits"] + row["operating_deposits"]
                        + row["operating_released"] + row["invoice_draws"],
                        stress.TERMS.invoice_owner + stress.TERMS.invoice_operating,
                    )
                    if protected:
                        self.assertEqual(row["hidden_loss"], 0)
        with self.assertRaises(ValueError):
            stress.simulate("unknown", 10, 1, True)

    def test_g06_unpaid_imports_block_release_even_after_four_good_quotes(self):
        expired = stress.simulate("expired_fx", 80, 1001, True)
        self.assertEqual(expired["unpaid_imports_outside_units"], 100)
        self.assertEqual(expired["hard_stops"], stress.TERMS.quarters - 1)
        self.assertEqual(expired["invoice_draws"], 0)
        self.assertEqual(expired["operating_released"], 0)
        self.assertEqual(expired["operating_deposits"], stress.TERMS.invoice_operating)
        self.assertEqual(expired["owner_deposits"], stress.TERMS.invoice_owner)
        self.assertGreater(stress.simulate("baseline", 0, 1001, True)["operating_released"], 0)

    def test_g06_solvency_and_liquidity_are_distinct(self):
        loss = stress.simulate("correlated_defaults", 100, 1001, True)
        self.assertEqual(loss["loan_loss"], 1000)
        self.assertEqual(loss["peak_junior_impairment"], 400)
        self.assertEqual(loss["realized_loan_fees"], 0)
        self.assertEqual(
            loss["peak_senior_shortfall"], 600 + loss["coupons_paid"] + loss["senior_arrears"],
        )
        self.assertGreater(loss["minimum_liquidity_margin"], 0)
        self.assertEqual(loss["peak_discretionary_headroom"], 0)
        run = stress.simulate("xor_run", 100, 1001, True)
        self.assertEqual(run["peak_senior_shortfall"], 0)
        self.assertLess(run["minimum_liquidity_margin"], 0)
        self.assertGreater(run["peak_pending_exits"], 0)
        self.assertGreater(run["max_exit_age"], 0)
        self.assertEqual(run["pending_exits"], 0)
        self.assertEqual(run["oldest_pending_quarters"], 0)
        self.assertGreater(run["hard_stops"], 0)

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

    def test_exceptions_remain_traceable_in_each_regime(self):
        seeds = range(1001, 1005)
        hidden = stress.comparison("refinancing", 100, seeds)
        self.assertEqual(hidden["unrestricted_exceptions"]["hidden_loss"], list(seeds))
        self.assertEqual(hidden["protected_exceptions"]["hidden_loss"], [])
        self.assertEqual(hidden["protected_exceptions"]["negative_equity"], list(seeds))
        self.assertEqual(hidden["unrestricted_exceptions"]["negative_equity"], list(seeds))
        run = stress.comparison("external_short", 100, seeds)
        self.assertIn(1001, run["protected_exceptions"]["external_profit_less_cost"])


if __name__ == "__main__":
    unittest.main()
