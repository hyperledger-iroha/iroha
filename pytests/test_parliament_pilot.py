"""Article 18 field comparison diagnostics. Run with python3.12 -B pytests/test_parliament_pilot.py."""

import json
import subprocess
import sys
import unittest
from dataclasses import replace
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
from scripts import parliament_pilot as pilot


class Comparisons(unittest.TestCase):
    def setUp(self):
        self.p = pilot.Procedure()
        self.reply = pilot.Reply(pilot.BANK.name, self.p.identity())

    def test_common_invitation_and_independent_roles(self):
        bank = pilot.BANK
        service = pilot.SERVICE
        for providers in (
            (bank,),
            (bank, bank),
            (bank, replace(service, group=bank.group)),
            (bank, replace(service, group=self.p.applicant_group)),
            (bank, replace(service, authorized=False)),
            (bank, replace(service, participate=False)),
            (bank, replace(service, service=False)),
            (bank, service, pilot.Provider("another-service", "another-group", True)),
        ):
            with self.assertRaises(ValueError):
                replace(self.p, providers=providers).identity()
        for change in (
            {"applicant_consent": False},
            {"alternative": ""},
            {"reviewer_group": bank.group},
            {"opened": self.p.deadline},
            {"rate": 0},
            {"expense_budget": 17},
        ):
            with self.assertRaises(ValueError):
                replace(self.p, **change).identity()
        new = replace(self.p, deadline=11)
        self.assertNotEqual(self.p.identity(), new.identity())
        self.assertEqual(self.reply.status(new), "different-invitation")

    def test_replies_have_exact_identity_and_costs(self):
        r = self.reply
        with self.assertRaisesRegex(ValueError, "duplicate"):
            pilot.compare(self.p, [r, r], None)
        with self.assertRaisesRegex(ValueError, "uninvited"):
            pilot.compare(self.p, [replace(r, provider="other")], None)
        for change, expected in (
            ({"refusal": ""}, "missing-reason"),
            ({"valid_until": 9}, "expired"),
            ({"received": 0}, "different-invitation"),
            ({"received": 11}, "late"),
            ({"checked_by": pilot.BANK.group}, "missing-independent-review"),
            ({"checked_cost": 39}, "unreconciled-cost"),
            ({"subsidy": 5}, "unreconciled-cost"),
            ({"fee": -1}, "invalid-cost"),
            ({"principal": 799}, "different-principal"),
            ({"dealer": 599}, "missing-dealer"),
            ({"rights_requested": True, "rights_offer": 400}, "unconsented-title"),
            ({"rights_requested": True, "title_consent": True, "rights_offer": 400},
             "different-instrument"),
        ):
            bad = replace(r, **change)
            self.assertEqual(bad.status(self.p), expected)
            with self.assertRaisesRegex(ValueError, "ineligible-choice"):
                pilot.compare(self.p, [bad], r.provider)

    def test_reference_bank_is_frozen_before_replies_arrive(self):
        other = pilot.Provider("another-bank", "unrelated", False)
        p = replace(self.p, providers=(pilot.SERVICE, pilot.BANK, other))
        first = replace(self.reply, invitation=p.identity(), fee=45, checked_cost=45)
        extra = replace(first, provider=other.name, fee=95, checked_cost=95)
        winner = pilot.Reply(pilot.SERVICE.name, p.identity())
        a = pilot.compare(p, [extra, first, winner], winner.provider)
        self.assertEqual(a, pilot.compare(p, [winner, first, extra], winner.provider))
        self.assertEqual(a["reference_bank"], first.provider)
        self.assertEqual(a["quoted_saving_against_bank"], 5)
        for replies in ([extra, winner], [extra, winner, replace(first, received=11)]):
            result = pilot.compare(p, replies, winner.provider)
            self.assertIsNone(result["quoted_saving_against_bank"])
        self.assertIsNone(pilot.scenario("withheld_consent")["reference_bank"])

    def test_quote_must_survive_the_inclusive_reply_deadline(self):
        last = self.p.deadline
        on_time = replace(self.reply, received=last, valid_until=last)
        self.assertEqual(on_time.status(self.p), "expired")
        live = replace(on_time, valid_until=last + 1)
        self.assertEqual(live.status(self.p), "eligible")
        with self.assertRaisesRegex(ValueError, "preregistration"):
            replace(self.p, due=last + 1).identity()

    def test_shadow_price_must_be_executable_at_selection(self):
        for expiry, expected in [(10, None), (11, 800)]:
            quote = replace(self.reply, fx=pilot.Fx(expires=expiry))
            receipts = pilot.compare(self.p, [quote], None)["receipts"]
            row = next(r for r in receipts if r["provider"] == quote.provider)
            self.assertEqual(row["shadow_xor_for_1600_outside_units"], expected)

    def test_an_incomplete_comparison_cannot_settle(self):
        late = pilot.scenario("late_quote")
        self.assertNotIn("settlement", late)
        self.assertEqual(late["outcome"], "insufficient-responses")
        other = pilot.Provider("second-bank", "another-group", False)
        p = replace(self.p, providers=(pilot.BANK, other, pilot.SERVICE))
        bank = replace(self.reply, invitation=p.identity())
        second = replace(bank, provider=other.name)
        service = replace(bank, provider=pilot.SERVICE.name)
        for excluded in ([], [replace(service, received=11, refusal="capacity")],
                         [replace(service, valid_until=10)], [replace(service, refusal="")]):
            with self.assertRaisesRegex(ValueError, "insufficient-responses"):
                pilot.FundedOrder(p, [bank, second, *excluded], bank.provider)
        refusal = replace(service, received=p.deadline, refusal="capacity")
        order = pilot.FundedOrder(p, [bank, refusal], bank.provider)
        self.assertEqual(order.accepted_at, p.deadline + 1)
        order.prefund()
        order.samples(True)
        order.report(True, True)
        with self.assertRaises(ValueError):
            order.settle(p.deadline)
        self.assertEqual(order.settle(order.accepted_at)["new_supply"], 0)

    def test_incumbent_win_refusals_and_rejected_offers(self):
        bank = pilot.scenario("bank_wins")
        self.assertEqual(bank["receipts"][0]["provider"], pilot.BANK.name)
        self.assertTrue(bank["receipts"][0]["chosen"])
        self.assertFalse(bank["receipts"][1]["chosen"])
        self.assertEqual(bank["settlement"]["provider_charge"], 30)
        early, late = pilot.scenario("late_quote")["receipts"]
        self.assertTrue(early["chosen"])
        self.assertEqual((late["status"], late["days_late"]), ("late", 1))
        for case in ("refusals", "decline_all", "missing_dealer"):
            result = pilot.scenario(case)
            self.assertTrue(result["reporting_complete"])
            self.assertEqual(result["applicant_time_paid"], 10)
            self.assertEqual(result["independent_review_paid"], 8)
            self.assertNotIn("settlement", result)
            self.assertFalse(result["evidence_of_real_benefit"])
        self.assertFalse(pilot.scenario("unanswered")["reporting_complete"])
        self.assertEqual(pilot.scenario("decline_all")["outcome"], "declined-all")
        self.assertEqual(pilot.scenario("refusals")["outcome"], "no-eligible-offer")
        dealer = pilot.scenario("missing_dealer")["receipts"]
        self.assertIn("missing-dealer", {x["status"] for x in dealer})

    def test_loan_does_not_confer_design_title(self):
        case = pilot.scenario("rights_requested")
        losing = case["receipts"][1]
        self.assertEqual(losing["provider"], "cooperative")
        self.assertEqual(losing["status"], "unconsented-title")
        self.assertEqual(losing["interest"], "design rights buyer")
        service = case["receipts"][2]
        self.assertEqual((service["provider"], service["status"]), (pilot.SERVICE.name, "refused"))
        self.assertEqual((losing["principal"], losing["fee"], losing["designer_asks"]), (800, 20, 400))
        self.assertEqual(case["settlement"]["design_rights"], "designer")
        self.assertIsNone(case["quoted_saving_against_bank"])

    def test_missing_currency_and_disclosure_permission(self):
        fx = pilot.Fx()
        for change in ({"firm": False}, {"expires": 9}, {"price": 0}, {"available_xor": 799}):
            self.assertIsNone(replace(fx, **change).shadow(1600, 10))
        self.assertEqual(fx.shadow(1599, 10), 800)
        missing = pilot.scenario("missing_fx")["receipts"][0]
        self.assertIsNone(missing["shadow_xor_for_1600_outside_units"])
        self.assertIsNone(missing["outside_units_per_xor"])
        private = pilot.scenario("withheld_consent")
        self.assertEqual(private["receipts"][1], {"status": "withheld"})
        self.assertIsNone(private["quoted_saving_against_bank"])

    def test_no_early_or_duplicate_draw_or_report(self):
        service = pilot.Reply(pilot.SERVICE.name, self.p.identity())
        order = pilot.FundedOrder(self.p, [self.reply, service], self.reply.provider)
        with self.assertRaises(ValueError):
            order.samples(True)
        order.prefund()
        self.assertEqual((order.balances["supplier"], order.balances["escrow"]), (400, 800))
        for action in (order.prefund, lambda: order.samples(False), lambda: order.report(True, True)):
            with self.assertRaises(ValueError):
                action()
        self.assertEqual((order.balances["supplier"], order.balances["escrow"]), (400, 800))
        order.samples(True)
        self.assertEqual((order.balances["supplier"], order.balances["escrow"]), (900, 300))
        with self.assertRaises(ValueError):
            order.report(False, True)
        order.report(True, False)
        self.assertEqual((order.balances["inspector"], order.balances["escrow"]), (300, 0))
        with self.assertRaises(ValueError):
            order.report(True, True)
        with self.assertRaises(ValueError):
            order.settle(1)
        order.settle(self.p.due)
        with self.assertRaises(ValueError):
            order.settle(self.p.due)
        self.assertEqual(sum(order.balances.values()), order.initial)

    def test_existing_money_success_failure_and_late_payment(self):
        success = pilot.scenario("service_wins")
        self.assertEqual(success["quoted_saving_against_bank"], 5)
        row = success["settlement"]
        self.assertEqual(row["supplier_before_work"], 400)
        self.assertEqual((row["owner_receipt"], row["owner_net"]), (160, -40))
        self.assertEqual(row["new_supply"], 0)
        self.assertEqual(row["usable_parts"], 6)
        self.assertIsNone(row["verified_import_replacement"])
        delayed = pilot.scenario("late_payment")["settlement"]
        self.assertEqual((delayed["owner_receipt"], delayed["payment_days_late"]), (155, 30))
        failure = pilot.scenario("negative_report")
        self.assertTrue(failure["reporting_complete"])
        self.assertFalse(failure["evidence_of_real_benefit"])
        loss = failure["settlement"]
        self.assertEqual(loss["new_supply"], 0)
        self.assertEqual(loss["report_paid"], 300)
        self.assertTrue(loss["results_recorded"])
        self.assertEqual(loss["existing_principal_loss"], 800)
        self.assertEqual(loss["provider_charge"], 0)

    def test_cli_emits_synthetic_reports_only(self):
        output = subprocess.check_output(
            [sys.executable, "-B", pilot.__file__], text=True,
        )
        report = json.loads(output)
        self.assertEqual(set(report["comparisons"]), set(pilot.CASES))
        self.assertIn("Synthetic only", report["scope"])
        for case in report["comparisons"].values():
            self.assertFalse(case["evidence_of_real_benefit"])


class Incidence(unittest.TestCase):
    def test_no_credit_for_unknown_outcomes(self):
        rows = pilot.applications()
        report = pilot.incidence(rows, sample_size=20, seed=18)
        self.assertEqual((report["applications"], report["approved"], report["unknown"]), (1000, 100, 900))
        self.assertEqual((report["repaid"], report["defaults"]), (98, 2))
        self.assertEqual(report["sampled_for_review"], 20)
        self.assertEqual(report["independent_reviews"], 0)
        self.assertEqual(report["awaiting_review"], 20)
        self.assertIsNone(report["overall_decision_accuracy"])
        for key in ("alternative_credit", "reapplications", "missing_follow_up"):
            self.assertGreater(report[key], 0)
        with self.assertRaisesRegex(ValueError, "unobserved"):
            pilot.incidence([replace(rows[-1], outcome="default")], 0, 1)
        with self.assertRaisesRegex(ValueError, "duplicate"):
            pilot.incidence([rows[0], rows[0]], 0, 1)

    def test_review_requires_consent_independence_and_unique_evidence(self):
        rows = pilot.applications()
        one, two = pilot.review_sample(rows, 2, seed=18)
        review = pilot.RefusalReview(one, pilot.Procedure().reviewer_group, "review-1", "reopen")
        result = pilot.incidence(rows, 2, 18, (review,))
        self.assertEqual(result["independent_reviews"], 1)
        self.assertEqual(result["awaiting_review"], 1)
        self.assertEqual(result["review_findings"], {"reopen": 1})
        self.assertEqual(result["unknown"], 900)
        self.assertIsNone(result["overall_decision_accuracy"])
        self.assertNotIn("review-1", json.dumps(result))
        for invalid in (
            (replace(review, application=0),),
            (replace(review, reviewer_group=pilot.BANK.group),),
            (replace(review, evidence=""),),
            (replace(review, finding="repaid"),),
            (review, replace(review, evidence="other")),
            (review, replace(review, application=two)),
        ):
            with self.assertRaises(ValueError):
                pilot.incidence(rows, 2, 18, invalid)

    def test_consent_recusal_and_equal_treatment(self):
        applications = pilot.applications()
        drawn = pilot.review_sample(applications, 20, 17)
        self.assertEqual(drawn, pilot.review_sample(list(reversed(applications)), 20, 17))
        self.assertEqual(len(set(drawn)), 20)
        for i in drawn:
            row = applications[i]
            self.assertTrue(row.review_consent)
            self.assertEqual(row.decision, "declined")
            self.assertFalse(row.may_underwrite(i, True))
            self.assertTrue(row.may_underwrite(42, True))
            self.assertFalse(row.may_underwrite(42, False))
        with self.assertRaisesRegex(ValueError, "review-capacity"):
            pilot.review_sample(applications, 900, 1)


if __name__ == "__main__":
    unittest.main()
