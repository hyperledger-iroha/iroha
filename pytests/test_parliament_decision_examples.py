"""Independent C4–C6 decision checks. Each vector tests one gate, never a grant."""

import json
import unittest
from fractions import Fraction
from pathlib import Path


ROOT = Path(__file__).resolve().parents[1]
FIXTURE = ROOT / "fixtures/governance/parliament_decision_examples_v1.json"
VECTORS = json.loads(FIXTURE.read_text(encoding="utf-8"))


def tally(row):
    seats, aye, nay = row["seats"], row["aye"], row["nay"]
    turnout = aye + nay + row["abstain"]
    policy = row["body"] == "policy"
    if not 3 <= seats <= 1000:
        outcome = "SeatsOutOfRange"
    elif turnout < 3 or Fraction(turnout, seats) < Fraction(2, 3):
        outcome = "NoQuorum"
    elif aye <= nay or (
        policy and row["tier"] == "emergency" and Fraction(aye, seats) < Fraction(2, 3)
    ):
        outcome = "Rejected"
    else:
        outcome = "Approved"
    narrow = outcome == "Approved" and Fraction(aye - nay, aye + nay) < Fraction(1, 20)
    return {"outcome": outcome, "narrow": narrow, "confirmation": policy and narrow}


def link(case, row):
    earlier, later = row["from"], row["to"]
    gaps = {("first", "second"): case["interval_ms"], ("second", "assent"): case["notice_ms"]}
    if earlier == "none":
        status = "Ok" if later == "first" else "Evidence"
    elif row["changed_annex"]:
        status = "Stale"
    elif (earlier, later) not in gaps:
        status = "Unauthorized"
    elif row["created_ms"] - row["receipt_ms"] < gaps[earlier, later]:
        status = "Pending"
    else:
        status = "Ok"
    return {"link": status, "final": status == "Ok" and later == "assent"}


class DecisionExamples(unittest.TestCase):
    def check(self, rows, count, project):
        self.assertEqual(len(rows), count)
        for row in rows:
            with self.subTest(row=row):
                self.assertEqual(
                    json.dumps(project(row), sort_keys=True),
                    json.dumps(row["expect"], sort_keys=True),
                )

    def test_C4_ballot(self):
        self.assertEqual(VECTORS["schema"], "iroha.governance.parliament.decision_examples.v1")
        self.check(VECTORS["C4"], 13, tally)

    def test_C5_succession(self):
        case = VECTORS["C5"]
        self.check(case["links"], 9, lambda row: link(case, row))

        def roll(row):
            citizens = row["citizens"]
            # A decision needs three ballots and two thirds of the seats. Find the smallest
            # jury that still has enough without one person, then room for two of them in a
            # third of the citizens.
            jury = next(
                seats
                for seats in range(3, 1001)
                if seats - 1 >= 3 and Fraction(seats - 1, seats) >= Fraction(2, 3)
            )
            people = citizens // 3
            if people < 2 * jury:
                return {"roll": "TooFew"}
            if citizens > 1000:
                return {"roll": "TooMany"}
            confirmation = max(jury, people // 3)
            quorum = next(b for b in range(citizens + 1) if Fraction(b, citizens) >= Fraction(2, 3))
            return {
                "roll": "Ok",
                "people": people,
                "policy": people - confirmation,
                "confirmation": confirmation,
                "vote_quorum": quorum,
            }

        self.check(case["rolls"], 9, roll)

        def present(row):
            if Fraction(row["present"], row["citizens"]) < Fraction(2, 3):
                return "TooFewLeft"
            if Fraction(row["present"], row["eligible"]) < Fraction(2, 3):
                return "Unrepresentative"
            return "Ok"

        self.check(case["present"], 6, present)

        def opening(row):
            window = 90 * 24 * 60 * 60 * 1000
            elapsed = row["after_ms"]
            if row["kind"] == "next_round":
                return "Ok" if elapsed >= window else "Pending"
            inside = elapsed < window if row["kind"] == "retry_first" else elapsed <= window
            return "Ok" if inside else "Expired"

        self.check(case["openings"], 6, opening)

    def test_C6_authority(self):
        case = VECTORS["C6"]
        self.assertIsNone(case["qualified_record"])
        self.check(
            case["purposes"],
            3,
            lambda row: row["purpose"] == "qualified" and case["qualified_record"] is not None,
        )

        def next_head(row):
            predecessor = "current" if row["version"] else "absent"
            return row["predecessor"] == predecessor and row["sequence"] == row["version"] + 1

        def upgrade(row):
            if row["at"] > case["receipt_height"] or row["status"] in {"missing", "scheduled"}:
                return "Pending"
            return {"activated": "Ok", "lapsed": "Expired", "cancelled": "Closed"}[row["status"]]

        self.check(case["heads"], 5, next_head)
        self.check(case["upgrades"], 7, upgrade)


if __name__ == "__main__":
    unittest.main()
