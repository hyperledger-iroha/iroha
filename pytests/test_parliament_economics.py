"""Reference calculations for the SORA Parliament plan. No node or funds required.

The fixtures express expected business outcomes. These checks exercise the arithmetic
independently of Core and the validator tests.
"""

import csv
import hashlib
import io
import json
import sys
import unittest
from collections import Counter
from decimal import Decimal
from fractions import Fraction
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
CASES = json.loads(
    (ROOT / "fixtures/governance/parliament_economics_v1.json").read_text(encoding="utf-8")
)


class Examples(unittest.TestCase):
    """Each test owns one article or model example, keyed by its method name."""

    def setUp(self):
        self.case = CASES[self.id().split(".")[-1].split("_")[1]]
        self.x = self.case["given"]

    def check(self, **result):
        # Keep receipt shapes and boolean types exact. True == 1 in Python.
        self.assertEqual(
            json.dumps(result, sort_keys=True),
            json.dumps(self.case["expect"], sort_keys=True),
        )

    def test_I01_repriced_cold_store(self):
        x = self.x
        bill = x["monthly_boxes"] * x["new_yen"]
        self.check(
            new_monthly_yen=bill,
            annual_savings_yen=12 * (x["monthly_boxes"] * x["old_yen"] - bill),
            new_builds=x["new_builds"],
        )

    def test_I02_performance_waterfall(self):
        x = self.x
        cases = []
        for loss in x["loss_yen"]:
            installer = min(loss, x["warranty_yen"])
            tranche = min(loss - installer, x["shared_layer_yen"])
            pool = tranche * x["pool_percent"] // 100
            cases.append([installer, pool, loss - installer - pool])
        self.check(installer_pool_lender_yen=cases)

    def test_I03_incremental_crossings(self):
        x = self.x
        extra = [x["boardings"] - baseline for baseline in x["would_travel"]]
        self.check(
            additional=extra,
            per_boarding_yen=x["paid_yen"] // x["boardings"],
            per_additional_yen=[x["paid_yen"] // n if n > 0 else None for n in extra],
        )

    def test_I04_paid_loan_and_residual_supply(self):
        x = self.x
        ratio = Fraction(
            x["collected_yen"] * 100, x["advanced_yen"] * (100 + x["price_rise_percent"])
        )
        self.assertEqual((ratio * 100).denominator, 1)
        retired = [int(100 * ratio) if bid else 0 for bid in x["bid_available"]]
        self.check(
            yen_principal_due=max(0, x["advanced_yen"] - x["collected_yen"]),
            retired_percent=retired,
            unretired_percent=[100 - percent for percent in retired],
            unspent_yen=[0 if bid else x["collected_yen"] for bid in x["bid_available"]],
        )

    def test_I05_egg_order(self):
        x = self.x
        delta = x["cost_yen"] - x["merchant_yen"] - x["collections_yen"]
        self.check(
            principal_loss_yen=max(0, delta),
            contract_shortfall_yen=max(0, delta + x["fee_yen"]),
        )

    def test_I06_conditional_orders(self):
        x = self.x
        private = x["yards"] * x["per_yard_yen"]
        needed = max(0, x["required_yen"] - private)
        self.assertLessEqual(needed, x["public_cap_yen"])
        self.check(
            private_yen=private,
            public_needed_yen=needed,
            expected_net_yen=[
                x["required_yen"] * p // 100 - x["project_cost_yen"] for p in x["success_percent"]
            ],
        )

    def test_I07_discounted_receivable(self):
        x = self.x
        gap = x["invoice_yen"] - x["advance_yen"]
        self.check(short_yen=gap, short_shells=gap // x["yen_per_shell"])

    def test_I08_threshold_and_match(self):
        x = self.x
        size = x["first_xor"] + x["second_xor"]
        offers, issue = [], []
        for price, match in zip(x["second_hundredths"], x["matched_shells"], strict=True):
            proceeds = (x["first_xor"] * x["first_hundredths"] + x["second_xor"] * price) // 100
            accept = (
                proceeds >= x["minimum_shells"]
                and size <= x["issuance_cap_xor"]
                and match >= x["match_required_shells"]
            )
            offers.append(proceeds)
            issue.append(size if accept else 0)
        self.check(net_offered_shells=offers, issue_xor=issue)

    def test_I09_public_purchase(self):
        x = self.x
        gap = x["quote_yen"] - x["orders_yen"] - x["fund_yen"]
        self.assertGreater(x["accepted_xor"], 0)
        self.check(
            gap_yen=gap,
            additional_yen_needed=[gap if required else 0 for required in x["buyback_required"]],
            automatic_retirement_xor=0,
        )

    def test_I10_gauges(self):
        x = self.x
        minted = x["advance_xor"] - x["junior_xor"]
        pay = x["junior_xor"] + x["fee_xor"]
        retired = min(minted, x["recovery_xor"])
        loss = max(0, x["junior_xor"] - (x["recovery_xor"] - retired))
        self.check(
            term_allowed=[t <= x["term_cap_days"] for t in x["terms_days"]],
            success_burn_junior_producer_xor=[minted, pay, x["order_xor"] - minted - pay],
            failure_burn_junior_loss_residual_xor=[retired, loss, minted - retired],
        )

    def test_I11_existing_holders_first(self):
        x = self.x
        remaining = x["bid_xor"] - x["existing_first_xor"]
        cash = remaining * x["price_hundredths"] // 100
        gap = max(0, x["required_shells"] - cash)
        self.check(
            existing_paid_shells=x["existing_first_xor"] * x["price_hundredths"] // 100,
            remaining_bid_shells=cash,
            primary_short_shells=gap,
            new_issue_xor=0 if gap else remaining,
        )

    def test_I12_selection_bias(self):
        x = self.x
        numerator = x["seats"] * x["bank_available"]
        available = x["bank_available"] + x["others_available"]
        self.assertEqual(numerator % x["citizens"], 0)
        self.assertEqual(numerator % available, 0)
        self.check(
            expected_bank_full=numerator // x["citizens"],
            expected_bank_available=numerator // available,
            sponsored_places=x["subscriptions_xor"] // x["illustrative_bond_xor"],
        )

    def test_I13_separate_mandates(self):
        x = self.x
        self.check(
            outside_gap_crowns=x["invoice_crowns"] - x["substituted_crowns"] - x["shipping_crowns"],
            still_due_shells=x["local_shells"],
            authority_complete=[local and common for local, common in x["separate_authorities"]],
        )

    def test_I14_rationing(self):
        x = self.x
        capacity = min(x["offered_xor"], x["available_shells"] // x["shells_per_xor"])
        fill = capacity * x["owner_offer_xor"] // x["offered_xor"]
        self.check(
            total_fill_xor=capacity,
            owner_fill_xor=fill,
            owner_paid_shells=fill * x["shells_per_xor"],
            owner_remaining_xor=x["owner_offer_xor"] - fill,
        )

    def test_I15_netting(self):
        x = self.x
        offset = x["parts_xor"] + x["time_adjustment_xor"]
        self.check(
            remaining_invoice_xor=[
                x["invoice_xor"] - (offset if accepted and free else 0)
                for accepted, free in x["accepted_unassigned"]
            ],
            new_issue_xor=0,
        )

    def test_I16_loss_capacity(self):
        x = self.x
        loss = x["issued_xor"] - sum(x["retirements_xor"])
        self.assertLessEqual(loss, x["reserved_xor"])
        initial = x["loss_limit_xor"] - x["prior_xor"]
        remaining = initial - loss
        free = remaining
        reservations = []
        for request in x["ordered_requests_xor"]:
            reserved = request if request <= free else 0
            reservations.append(reserved)
            free -= reserved
        self.check(
            unretired_xor=loss,
            before_close_xor=initial - x["reserved_xor"],
            after_close_xor=remaining,
            individually_allowed=[n <= remaining for n in x["next_exposures_xor"]],
            ordered_reservations_xor=reservations,
            unreserved_xor=free,
        )

    def test_I17_succession(self):
        x = self.x
        free = x["balance_xor"] - x["custody_xor"] - x["contracts_xor"] - x["wind_down_xor"]
        self.check(unencumbered_xor=free, transferable_xor=free if x["assent_to_transfer"] else 0)

    def test_I18_samples(self):
        x = self.x
        deposits = x["boats"] * x["per_boat_xor"]
        draws = [x["samples_xor"] - x["owner_xor"] - deposits, x["test_xor"]]
        principal = sum(draws)
        exposure = principal - x["locked_first_loss_xor"]
        collected = x["order_xor"] - deposits
        residual = collected - x["additional_cost_xor"] - principal - x["fee_xor"]
        self.check(
            maximum_uncovered_xor=exposure,
            approved_issuance_xor=[principal if room >= exposure else 0 for room in x["loss_room_xor"]],
            approved_draws_xor=draws,
            firm_dealer_bid_xor=x["samples_xor"] - x["supplier_keeps_xor"],
            success_residual_xor=residual,
            owner_net_xor=residual - x["owner_xor"],
            failure_remaining_supply_xor=principal - x["locked_first_loss_xor"],
        )

    def test_G01_guidance(self):
        x = self.x
        active = False
        states, factors = [], []
        for value in x["inflation_bp"]:
            active = value > x["ceiling_bp"] - (x["band_bp"] if active else 0)
            states.append(active)
        span = x["pause_bp"] - x["brake_start_bp"]
        for gap in x["gap_bp"]:
            factors.append(max(0, min(10000, 10000 * (x["pause_bp"] + gap) // span)))
        self.check(
            path_before_clamp=(x["target"] - x["trailing"]) * x["coefficient_percent"] // 100,
            brake_active=states,
            xor_factor_bp=factors,
            coverage_factor_bp=min(10000, 10000 * x["reserve"] // x["required"]),
        )

    def test_G02_commitments(self):
        x = self.x
        debt, overshoot, available = 0, [], []
        for budget, due in zip(x["budgets_xor"], x["committed_due_xor"], strict=True):
            net = budget - debt - due
            available.append(max(0, net))
            debt = max(0, -net)
            overshoot.append(debt)
        self.check(overshoot_xor=overshoot, room_before_new_approvals_xor=available)

    def test_G03_working_capital_first(self):
        x = self.x
        grants = []
        for budget in x["backed_capacity_xor"]:
            allocation = [0] * len(x["requests_xor"])
            for purpose in ("running", "plant"):
                asks = [
                    v if k == purpose else 0
                    for k, v in zip(x["purposes"], x["requests_xor"], strict=True)
                ]
                total = sum(asks)
                spend = min(total, budget)
                # These cases divide evenly. A production rule must specify residual units.
                for index, amount in enumerate(asks):
                    share, residue = divmod(spend * amount, total)
                    self.assertEqual(residue, 0)
                    allocation[index] += share
                budget -= spend
            grants.append(allocation)
        self.check(grants_xor=grants)


def passes_study(row):
    """Six joint conditions in the archived Gelephu purchasing-release comparison."""
    benefits = ("gdp_change_pct", "power_change_pct", "fx_change_pp", "earnings_change_usd")
    return (
        all(Decimal(row[key]) > 0 for key in benefits)
        and Decimal(row["unpaid_imports_usd"]) == 0
        and Decimal(row["min_equity_xor"]) > 0
    )


PURCHASING = ROOT / "fixtures/governance/parliament_purchase_study_v1.tsv"
STUDY_FIELDS = (
    "sample", "seed", "previous_passed", "gdp_change_pct", "power_change_pct",
    "fx_change_pp", "earnings_change_usd", "unpaid_imports_usd", "min_equity_xor",
    "delayed_exits_xor", "open_exits_xor", "oldest_open_quarters",
    "unrestricted_min_equity_xor", "passed",
)


def study_projection(rows):
    """Lossless inputs and an independent check flag from the pinned purchasing study."""
    lines = ["\t".join(STUDY_FIELDS)]
    for row in rows:
        values = [row[key] for key in STUDY_FIELDS]
        # Spell out any exponents for Rust's exact decimal parser.
        values[3:-1] = [format(Decimal(value), "f") for value in values[3:-1]]
        lines.append("\t".join(values))
    return ("\n".join(lines) + "\n").encode("ascii")


class Coverage(unittest.TestCase):
    def test_all_cases_have_one_calculation(self):
        ids = [name.split("_")[1] for name in unittest.defaultTestLoader.getTestCaseNames(Examples)]
        self.assertCountEqual(ids, CASES.keys())
        self.assertEqual(set(ids), {f"I{i:02}" for i in range(1, 19)} | {"G01", "G02", "G03"})

    def test_G04_ties_and_insolvency_fail(self):
        good = dict(
            gdp_change_pct="1",
            power_change_pct="1",
            fx_change_pp="1",
            earnings_change_usd="1",
            unpaid_imports_usd="0",
            min_equity_xor="1",
        )
        self.assertTrue(passes_study(good))
        for key in good:
            value = "1" if key == "unpaid_imports_usd" else "0"
            self.assertFalse(passes_study({**good, key: value}), key)

    def test_G04_archived_pairs_and_withdrawals(self):
        data = PURCHASING.read_bytes()
        self.assertEqual(hashlib.sha256(data).hexdigest(), "00b5cc06cdfd86aaf1f2e8f1b28145000e81b032350f1f03b7656511ef9816ff")
        rows = list(csv.DictReader(io.StringIO(data.decode("ascii")), delimiter="\t"))
        self.assertEqual(data, study_projection(rows))
        self.assertEqual(len(rows), 1280)
        by_sample = Counter()
        pending = Counter()
        for index, row in enumerate(rows):
            group, offset = divmod(index, 256)
            sample = "earlier" if group < 4 else "unseen"
            self.assertEqual((row["sample"], int(row["seed"])), (sample, 178001 + group * 1000 + offset))
            self.assertIn(row["previous_passed"], ("true", "false"))
            revised = passes_study(row)
            self.assertEqual(row["passed"], str(revised).lower())
            by_sample[sample, row["previous_passed"] == "true", revised] += 1
            pending[sample] += Decimal(row["open_exits_xor"])
        self.assertEqual(by_sample, {
            ("earlier", True, True): 1003, ("earlier", False, False): 8,
            ("earlier", False, True): 10, ("earlier", True, False): 3,
            ("unseen", True, True): 252, ("unseen", False, False): 2,
            ("unseen", True, False): 2,
        })
        self.assertEqual(pending, {
            "earlier": Decimal("10367292.2182"), "unseen": Decimal("1431815.1631"),
        })


def verify_history(path):
    """Optional archived cross-check. Ordinary Iroha tests need no sibling checkout."""
    data = path.read_bytes()
    digest = "e65d90707d576080e9b92c082980c2f6f24d146b448c615aac90b2df27d83397"
    if hashlib.sha256(data).hexdigest() != digest:
        raise ValueError("Different Gelephu study. Review its provenance and expectations separately.")
    rows = list(csv.DictReader(io.StringIO(data.decode("utf-8"))))
    checks = unittest.TestCase()
    if study_projection(rows) != PURCHASING.read_bytes():
        raise ValueError("G04 vector differs from the pinned archive")
    checks.assertCountEqual(
        (int(r["seed"]) for r in rows),
        (base + i for base in range(178000, 183000, 1000) for i in range(1, 257)),
    )
    counts = Counter()
    exceptions = {}
    for row in rows:
        passed = passes_study(row)
        checks.assertEqual(passed, row["passed"] == "true", row["seed"])
        counts[row["sample"], passed] += 1
        if row["sample"] == "unseen" and not passed:
            exceptions[int(row["seed"])] = {
                key for key in ("power_change_pct", "fx_change_pp") if Decimal(row[key]) < 0
            }
    checks.assertEqual(
        counts,
        {("earlier", True): 1013, ("earlier", False): 11, ("unseen", True): 252, ("unseen", False): 4},
    )
    checks.assertEqual(
        exceptions,
        {
            182003: {"power_change_pct"},
            182017: {"power_change_pct"},
            182154: {"power_change_pct"},
            182226: {"fx_change_pp"},
        },
    )
    # The archive supplies flags for the previous agents, not their six raw outcomes.
    checks.assertEqual(
        Counter(r["sample"] for r in rows if r["previous_passed"] == "true"),
        {"earlier": 1006, "unseen": 254},
    )
    open_exits = [r for r in rows if Decimal(r["open_exits_xor"]) > 0]
    checks.assertEqual(Counter(r["sample"] for r in open_exits), {"earlier": 46, "unseen": 14})
    checks.assertEqual(
        sum(Decimal(r["open_exits_xor"]) for r in open_exits if r["sample"] == "unseen"),
        Decimal("1431815.1631"),
    )
    checks.assertEqual(sum(Decimal(r["unrestricted_min_equity_xor"]) <= 0 for r in rows), 15)
    print("G04 archived cohort verified: 1013/1024 earlier, 252/256 unseen, 60 with pending exits.")


if __name__ == "__main__":
    if len(sys.argv) > 1 and sys.argv[1] == "--gelephu-csv":
        verify_history(Path(sys.argv[2]))
        del sys.argv[1:3]
    unittest.main()
