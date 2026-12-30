"""Independent integer calculations for the synthetic G05 and G06 examples.

The shared fixture uses the Phoenix replay's test series and a separate set of
reserve thresholds for productive credit. Neither authorizes a distribution.
"""

import json
import unittest
from pathlib import Path


FIXTURE = Path(__file__).resolve().parents[1] / "fixtures/governance/parliament_reserve_examples_v1.json"
EXAMPLES = json.loads(FIXTURE.read_text(encoding="utf-8"))
BASIS = 10_000


def ceil_div(numerator, denominator):
    return (numerator + denominator - 1) // denominator


def forecast(fresh):
    recent = fresh[-4:]
    return ceil_div(11 * sum(recent), len(recent))


def repayment(g, *, split=False, filled=False, default=False):
    principal = g["principal_xor"]
    collected = 0 if default else principal
    loss = min(principal - collected, g["stake_xor"])
    reward = collected * g["reward_bp"] // BASIS if split else 0
    if filled and not split:
        return "Unauthorized"
    spent = g["fill_xor"] if filled else 0
    if spent > collected * g["purchase_bp"] // BASIS:
        raise ValueError("purchase exceeds the cash allowance")
    return {
        "collected_xor": collected,
        "retired_xor": collected - reward - spent + loss,
        "reward_xor": reward,
        "spent_xor": spent,
        "retired_phoenix": g["fill_phoenix"] if filled else 0,
        "stake_lost_xor": loss,
        "uncovered_xor": principal - collected - loss,
        "protection_xor": g["protection_xor"] - loss,
    }


def withdrawals(g):
    """Charge coupons before exits, retaining next quarter's opening coupon."""
    senior = g["senior_xor"]
    cash = senior + g["junior_xor"]
    marked = arrears = 0
    fresh = []
    queue = []
    rows = []
    for q in range(1, g["repaid_at"] + 1):
        if q == 2:
            marked = g["funded_xor"]
            cash -= marked
        if q == g["repaid_at"]:
            cash += marked
            marked = 0
        if q == g["maturity"] + 1:
            queue = sorted(g["requests"], key=lambda item: item["id"])
            queue = [dict(item, settled=0) for item in queue]
            fresh.append(sum(item["amount"] for item in queue))
        else:
            fresh.append(0)
        coupon = ceil_div(senior * g["coupon_bp"], BASIS)
        paid = min(cash, arrears + coupon)
        arrears += coupon - paid
        cash -= paid
        for row in queue:
            settled = min(row["amount"] - row["settled"], max(0, cash - coupon))
            row["settled"] += settled
            cash -= settled
            senior -= settled
        if not queue:
            continue
        queued = sum(item["amount"] - item["settled"] for item in queue)
        age = q - g["maturity"] if queued else 0
        due = queued + arrears + ceil_div(senior * g["coupon_bp"], BASIS)
        stopped = age >= g["exit_age"] or arrears > 0 or cash < due
        rows.append({
            "quarter": q, "settled_by_id": [[r["id"], r["settled"]] for r in queue],
            "age": age, "cash": cash, "arrears": arrears, "queued": queued,
            "projected_exits": queued + forecast(fresh),
            "equity": cash + marked - senior - arrears, "liquid": max(0, cash - due),
            "regime": "Red" if stopped else "Green", "credit_bp": 0 if stopped else BASIS,
        })
    return rows


def import_stress(g, case):
    """A constant bill and quote size isolate who actually paid the invoice.

    The bad quote is replaced at the next close. Any unpaid bill remains on
    each following report because none of these scenarios records a cure.
    """
    owner = case["owner_xor"]
    operating = g["ceiling_xor"] - owner
    incident = case["quarter"]
    clean = released = spent = 0
    margin = g["capacity"] - g["outward"] - ceil_div(g["invoice"], 5)
    stressed = max(0, ceil_div(g["invoice"] * 6, 5) - margin)
    for q in range(1, incident + 5):
        expired = q == incident and case["expired"]
        unpaid = q >= incident and case["unpaid"] > 0
        drawn = case["draw"] if q == incident and not expired else 0
        payment = drawn * case["xor_per_unit"]
        spent += payment
        owner -= max(0, payment - operating)
        operating = max(0, operating - payment)
        if expired or unpaid or drawn or not g["owner_proceeds"] or margin < 0:
            clean = 0
        else:
            clean += 1
        target = g["ceiling_xor"]
        if clean >= 4:
            target = min(target, max(g["ordinary_xor"], stressed * case["xor_per_unit"]))
        gap = max(0, target - owner - operating)
        free = min(operating, max(0, owner + operating - target))
        released += free
        operating -= free
        if owner < 0 or spent + owner + operating + released != g["ceiling_xor"]:
            raise ValueError("unreconciled invoice deposits")
        credit = 0 if expired or unpaid or gap else BASIS
        if q == incident:
            result = {
                "expired_refusal": expired and case["draw"] > 0,
                "spent_xor": spent, "owner_xor": owner, "operating_xor": operating,
                "gap_xor": gap, "released_xor": released, "credit_bp": credit,
            }
    result["four_closes_later"] = {
        "operating_xor": operating, "released_xor": released, "gap_xor": gap,
        "credit_bp": credit, "distributable": 0,
    }
    return result


def capital_closes(g):
    """Each row changes the base balance sheet for that quarter only."""
    terms = g["terms"]
    green, yellow, red, black = range(4)
    regime = green
    improving = clean = 0
    fresh = []
    for change in g["closes"]:
        c = g["base"] | change
        fresh.append(c["fresh"])
        future = forecast(fresh)
        projected = future + c["queued"]
        cash = c["cash"] - c["earmarks"] - c["arrears"]
        equity = cash + c["marked"] - max(c["queued"], c["senior"])
        margin = cash - c["coupon"] - c["queued"]
        if c["resolution"] or equity < 0:
            candidate = black
        elif (
            not c["healthy"] or c["import_gap"] or c["queued"] > c["senior"]
            or margin < terms["cash_floor"] or equity < terms["junior_floor"]
            or c["protection"] < terms["protection_floor"]
        ):
            candidate = red
        elif (
            margin <= terms["cash_floor"] + terms["cash_buffer"]
            or equity <= terms["junior_floor"] + terms["junior_buffer"]
        ):
            candidate = yellow
        else:
            candidate = green
        improving = improving + 1 if candidate <= yellow else 0
        clean = clean + 1 if candidate == green else 0
        regime = max(regime, candidate)
        if clean >= terms["recovery_closes"]:
            regime = green
        elif improving >= terms["recovery_closes"]:
            regime = min(regime, yellow)
        credit = (BASIS, terms["yellow_bp"], 0, 0)[regime]
        room = min(
            margin - terms["cash_floor"] - future,
            equity - terms["junior_floor"] - c["coupon"] - projected,
        )
        room = max(0, room) * credit // BASIS
        yield {
            "equity": equity, "liquid": max(0, margin), "projected_exits": projected,
            "regime": ("Green", "Yellow", "Red", "Black")[regime],
            "credit_bp": credit, "headroom": room,
            "distributable": min(room, c["surplus"]) if regime == green else 0,
        }


class ReserveExamples(unittest.TestCase):
    def test_g05_retirement_and_default(self):
        g = EXAMPLES["G05"]["given"]
        actual = {
            "fill_under_full": repayment(g, filled=True),
            "full": repayment(g),
            "split": repayment(g, split=True, filled=True),
            "unfilled": repayment(g, split=True),
            "write_off": repayment(g, split=True, default=True),
        }
        self.assertEqual(actual, EXAMPLES["G05"]["expect"])
        for case in ("full", "split", "unfilled", "write_off"):
            result = actual[case]
            self.assertEqual(
                result["retired_xor"] + result["reward_xor"] + result["spent_xor"]
                + result["uncovered_xor"], g["principal_xor"],
            )

    def test_g06_aged_queue(self):
        case = EXAMPLES["G06"]["queue"]
        self.assertEqual(withdrawals(case["given"]), case["expect"])

    def test_g06_imports(self):
        case = EXAMPLES["G06"]["imports"]
        g = case["given"]
        self.assertEqual([import_stress(g, row) for row in g["cases"]], case["expect"])

    def test_g06_regimes(self):
        case = EXAMPLES["G06"]["regimes"]
        self.assertEqual(list(capital_closes(case["given"])), case["expect"])


if __name__ == "__main__":
    unittest.main()
