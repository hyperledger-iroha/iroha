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
            if not 3 <= len(row["seated"]) <= 1000:
                return "Capacity"
            return "Ok" if sorted(row["seated"]) == sorted(case["electorate"]) else "Stale"

        self.check(case["assent_rolls"], 4, roll)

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
