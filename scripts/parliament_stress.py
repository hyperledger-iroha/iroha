#!/usr/bin/env python3
"""Offline P12 economic stress diagnostics. Requires Python 3.11+ and no environment.

Print a reproducible JSON report to stdout. The optional --gelephu-csv path
must be the published purchasing study identified in the implementation plan.
The synthetic scenarios are sensitivity probes with invented assumptions.
They are independent of the study and cannot qualify a release or set policy.
"""

from __future__ import annotations

import argparse
import csv
import hashlib
import io
import json
import random
import sys
from collections import Counter, deque
from dataclasses import asdict, dataclass
from decimal import Decimal
from pathlib import Path

STUDY = "e65d90707d576080e9b92c082980c2f6f24d146b448c615aac90b2df27d83397"
BENEFITS = ("gdp_change_pct", "power_change_pct", "fx_change_pp", "earnings_change_usd")
VS_PREVIOUS = (
    "gdp_vs_previous_pct", "power_vs_previous_pct", "fx_vs_previous_pp", "earnings_vs_previous_usd",
)
SCENARIOS = (
    "baseline",
    "xor_run",
    "correlated_defaults",
    "basket_oracle",
    "phoenix_collapse",
    "identity_farm",
    "expert_auditor_cartel",
    "margin_bribery",
    "vote_censorship",
    "credential_collection",
    "external_short",
    "challenge_flood",
    "refinancing",
    "buyer_failure",
    "supplier_failure",
    "custodian_failure",
    "reserve_counterparty_failure",
    "expired_fx",
    "sponsored_site",
    "project_delay",
    "stake_impairment",
    "import_shortfall",
)
INTENSITIES = (20, 50, 80)
SEEDS = {"development": range(1001, 1065), "holdout": range(2001, 2065)}


def count_tail(values: list[int]) -> dict:
    """Nearest rank on the complete synthetic cohort."""
    v = sorted(values)
    return {
        "total": sum(v),
        "p05": v[(len(v) * 5 - 1) // 100],
        "median": v[(len(v) - 1) // 2],
        "p95": v[(len(v) * 95 - 1) // 100],
        "min": v[0],
        "max": v[-1],
    }


def failures(row: dict) -> list[str]:
    """Keep strict comparisons and all reasons, including simultaneous failures."""
    failed = []
    for key in (*BENEFITS, "min_equity_xor", "unpaid_imports_usd"):
        value = Decimal(row[key])
        if not value.is_finite():
            raise ValueError(f"nonfinite {key}")
        invalid = value != 0 if key == "unpaid_imports_usd" else value <= 0
        if invalid:
            failed.append(key)
    return failed


def cohort(rows: list[dict]) -> dict:
    """Compare joint outcomes and withdrawal liquidity on paired observations."""
    exceptions, opened, wiped = {}, {}, []
    changes = Counter()
    for row in rows:
        seed = int(row["seed"])
        failed = failures(row)
        passed = not failed
        if row["passed"] != str(passed).lower() or row["previous_passed"] not in ("true", "false"):
            raise ValueError(f"inconsistent flags for seed {seed}")
        earlier = row["previous_passed"] == "true"
        changes[earlier, passed] += 1
        if failed:
            exceptions[seed] = {k: row[k] for k in failed}
        if Decimal(row["open_exits_xor"]) > 0:
            opened[seed] = {
                "amount_xor": row["open_exits_xor"],
                "age_quarters": int(row["oldest_open_quarters"]),
            }
        if Decimal(row["unrestricted_min_equity_xor"]) <= 0:
            wiped.append(seed)
    metrics = (*BENEFITS, "min_equity_xor", "unpaid_imports_usd", "delayed_exits_xor")
    bounds = {}
    for name in metrics:
        series = sorted(Decimal(row[name]) for row in rows)
        bounds[name] = {
            "min": str(series[0]),
            "p05": str(series[(5 * len(series) - 1) // 100]),
            "p95": str(series[(95 * len(series) - 1) // 100]),
            "max": str(series[-1]),
        }
    return {
        "count": len(rows),
        "joint_passes": changes[True, True] + changes[False, True],
        "previous_joint_passes": changes[True, True] + changes[True, False],
        "new_passes": changes[False, True],
        "lost_passes": changes[True, False],
        "exceptions": exceptions,
        "ranges": bounds,
        "unrestricted_wipeouts": wiped,
        "pending_withdrawals": opened,
        "open_exits_xor": str(sum(Decimal(item["amount_xor"]) for item in opened.values())),
    }


def paired_controls(rows: list[dict]) -> dict:
    """Check each revised history before pooling flows or comparing policies.

    The CSV gives paired differences against the previous agents but only
    their joint flags. It gives the unrestricted replay's flag, imports and
    minimum equity, without its four economic outcomes or withdrawal flows.
    """
    balances = (
        "surplus_deposits_xor", "owner_deposits_xor", "reserve_draws_xor",
        "reserve_released_xor", "reserve_close_xor", "delayed_exits_xor", "open_exits_xor",
        "unrestricted_unpaid_imports_usd",
    )
    totals = {key: Decimal(0) for key in balances}
    changes = {key: [] for key in VS_PREVIOUS}
    delayed, cleared = [], []
    all_higher = unrestricted = 0
    for row in rows:
        seed = int(row["seed"])
        amounts = {
            key: Decimal(row[key])
            for key in (*balances, *VS_PREVIOUS, "unrestricted_min_equity_xor")
        }
        if any(not n.is_finite() for n in amounts.values()) or any(amounts[k] < 0 for k in balances):
            raise ValueError(f"invalid study amount for seed {seed}")
        deposits = amounts["surplus_deposits_xor"] + amounts["owner_deposits_xor"]
        if deposits != (
            amounts["reserve_draws_xor"] + amounts["reserve_released_xor"]
            + amounts["reserve_close_xor"]
        ):
            raise ValueError(f"unreconciled reserve for seed {seed}")
        age = int(row["oldest_open_quarters"])
        pending = amounts["open_exits_xor"]
        # A request on the last close can have zero age and still be open.
        if pending > amounts["delayed_exits_xor"] or age < 0 or (age and not pending):
            raise ValueError(f"unreconciled withdrawal for seed {seed}")
        if amounts["delayed_exits_xor"]:
            delayed.append(seed)
            if not pending:
                cleared.append(seed)
        passed = row["unrestricted_passed"]
        if passed not in ("true", "false") or (passed == "true" and (
            amounts["unrestricted_unpaid_imports_usd"] or amounts["unrestricted_min_equity_xor"] <= 0
        )):
            raise ValueError(f"inconsistent unrestricted result for seed {seed}")
        unrestricted += int(passed == "true")
        for key in balances:
            totals[key] += amounts[key]
        for key in VS_PREVIOUS:
            changes[key].append(amounts[key])
        all_higher += int(all(amounts[key] > 0 for key in VS_PREVIOUS))
    return {
        "flows": {name: str(value) for name, value in totals.items()},
        "delayed_withdrawals": delayed,
        "fully_cleared_delays": cleared,
        "delayed_filled_later_xor": str(totals["delayed_exits_xor"] - totals["open_exits_xor"]),
        "unrestricted_reported_joint_passes": unrestricted,
        "higher_on_all_four_vs_previous": all_higher,
        "paired_changes": {
            key: {
                "mean": str(sum(values) / len(values)),
                "higher": sum(x > 0 for x in values),
                "lower": sum(x < 0 for x in values),
                "tied": values.count(0),
            }
            for key, values in changes.items()
        },
    }


def archive(path: Path) -> dict:
    """Pin the original study and account for every earlier and unseen seed once."""
    data = path.read_bytes()
    if hashlib.sha256(data).hexdigest() != STUDY:
        raise ValueError("unrecognized Gelephu purchasing study")
    rows = list(csv.DictReader(io.StringIO(data.decode("utf-8"))))
    expected = Counter(
        ("earlier" if base < 182000 else "unseen", base + i)
        for base in range(178000, 183000, 1000)
        for i in range(1, 257)
    )
    if Counter((row["sample"], int(row["seed"])) for row in rows) != expected:
        raise ValueError("missing or duplicate study pair")

    def evaluate(group: str) -> dict:
        sample = [row for row in rows if row["sample"] == group]
        return {**cohort(sample), **paired_controls(sample)}

    older, unseen = evaluate("earlier"), evaluate("unseen")
    if (
        (older["joint_passes"], unseen["joint_passes"]) != (1013, 252)
        or (older["previous_joint_passes"], unseen["previous_joint_passes"]) != (1006, 254)
        or (older["new_passes"], older["lost_passes"]) != (10, 3)
        or (unseen["new_passes"], unseen["lost_passes"]) != (0, 2)
        or (older["higher_on_all_four_vs_previous"], unseen["higher_on_all_four_vs_previous"]) != (19, 8)
        or (
            older["unrestricted_reported_joint_passes"], unseen["unrestricted_reported_joint_passes"],
        ) != (998, 252)
        or {k: list(v) for k, v in unseen["exceptions"].items()} != {
            182003: ["power_change_pct"],
            182017: ["power_change_pct"],
            182154: ["power_change_pct"],
            182226: ["fx_change_pp"],
        }
        or len(older["pending_withdrawals"]) != 46
        or len(unseen["pending_withdrawals"]) != 14
        or older["fully_cleared_delays"] != [178051]
        or unseen["fully_cleared_delays"]
        or Decimal(unseen["open_exits_xor"]) != Decimal("1431815.1631")
        or sum(len(x["unrestricted_wipeouts"]) for x in (older, unseen)) != 15
    ):
        raise ValueError("G04 comparison disagrees with the frozen reference")
    return {
        "study_sha256": STUDY,
        "scope": (
            "Archived purchasing comparison. Prior agents have joint flags and paired changes. "
            "Unrestricted replay has joint flags, imports and minimum equity only. "
            "Delayed fills are inferred from delayed less pending. Total withdrawals are unavailable."
        ),
        "earlier": older,
        "unseen": unseen,
    }


@dataclass(frozen=True)
class Terms:
    """Illustrative accounting units, percentages and independent controls."""

    quarters: int = 8
    cash: int = 600
    senior: int = 1200
    loans: int = 10
    principal_each: int = 100
    loan_fee: int = 5
    senior_coupon_pct: int = 1
    junior_floor: int = 100
    cash_floor: int = 50
    pledged_protection: int = 50
    invoice_owner: int = 150
    invoice_operating: int = 100
    invoice_floor: int = 200
    private_fx: int = 240
    initial_import: int = 100
    ordinary_loss_pct: int = 5
    exit_projection: int = 11
    population: int = 100
    seats: int = 21
    mistaken_support_pct: int = 35
    investigation_capacity: int = 10


TERMS = Terms()


def ballot(ayes: int, nays: int, seats: int) -> tuple[bool, bool, bool]:
    """Ordinary threshold and strictly narrow approval for a synthetic tally."""
    if min(ayes, nays) < 0 or ayes + nays > seats:
        raise ValueError("inconsistent synthetic tally")
    quorate = ayes + nays >= max(3, (2 * seats + 2) // 3)
    approved = quorate and ayes > nays
    return quorate, approved, approved and 100 * (ayes - nays) < 5 * (ayes + nays)


def governance(scenario: str, shock: int, seed: int, protected: bool) -> dict:
    """Stress a harmful synthetic motion. Per-seat error is a model assumption.

    The protected comparison assumes complete preselection exclusion of known
    conflicts, unavailable transferable credentials and sealed choices. Unknown
    farms and undetected cartels can remain. No credential or ballot is generated.
    """
    t = TERMS
    rng = random.Random(seed)
    invited = rng.sample(range(t.population), 2 * t.seats)
    farm = shock * t.population // 100 if scenario == "identity_farm" else 0
    if protected:
        farm //= 4  # Assume independent review excludes three of four duplicates.
    cartel = shock if scenario == "expert_auditor_cartel" else 0
    if protected:
        cartel = cartel * cartel // 100
    support = [rng.randrange(100) for _ in invited]
    influence = [rng.randrange(100) for _ in invited]
    coerced = 0
    censored = 0
    confirmations = 0
    for start in (0, t.seats):
        yes = sum(
            invited[i] < farm
            or influence[i] < cartel
            or support[i] < t.mistaken_support_pct
            for i in range(start, start + t.seats)
        )
        no = t.seats - yes
        # Aggregate stress bounds. A sealed comparison assumes no ability to
        # select a particular visible vote or obtain transferable credentials.
        if not protected and scenario in {"margin_bribery", "credential_collection"}:
            bought = min(no, shock * t.seats // 100)
            if scenario == "margin_bribery":
                bought = min(bought, max(0, t.seats // 2 + 1 - yes))
            yes += bought
            no -= bought
            coerced += bought
        if scenario == "vote_censorship":
            blocked = shock * t.seats // 100
            # Non-selective withholding can still prevent quorum.
            dropped_yes = blocked * yes // t.seats if protected else max(0, blocked - no)
            yes -= dropped_yes
            no -= blocked - dropped_yes
            censored += blocked
        quorate, approved, narrow = ballot(yes, no, t.seats)
        if start or not narrow:
            break
        confirmations += 1
    flood = shock if scenario == "challenge_flood" else 0
    if protected:
        flood = min(flood, t.investigation_capacity // 2)
    return {
        "harmful_approvals": int(approved),
        "missing_quorum": int(not quorate),
        "confirmations": confirmations,
        "coerced_votes": coerced,
        "withheld_votes": censored,
        "review_backlog": max(0, 1 + flood - t.investigation_capacity),
    }


def reserve_release(history: list[tuple[bool, int]], held: int, operating: int, bill: int) -> int:
    """G06 constant bill case at unit FX. Affect operating deposits only."""
    if min(held, operating, bill) < 0 or operating > held:
        raise ValueError("inconsistent deposit balances")
    recent = history[-4:]
    if len(recent) < 4 or not all(ok and margin >= 0 for ok, margin in recent):
        return 0
    stressed = (bill * 6 + 4) // 5
    target = max(TERMS.invoice_floor, stressed - min(margin for _, margin in recent))
    return min(operating, max(0, held - target))


def investment_room(
    cash: int, equity: int, arrears: int, next_coupon: int, pending: int, recent: list[int],
) -> tuple[int, int]:
    """Current liquidity margin and hypothetical investment capacity in XOR.

    Equity is already net of accrued arrears. Pending principal is counted
    once per constraint, separately from the forecast of fresh requests.
    """
    if not 1 <= len(recent) <= 4 or min(cash, arrears, next_coupon, pending, *recent) < 0:
        raise ValueError("invalid cash or withdrawal history")
    forecast = (sum(recent) * TERMS.exit_projection + len(recent) - 1) // len(recent)
    liquid = cash - TERMS.cash_floor - arrears - next_coupon - pending
    capital = equity - TERMS.junior_floor - next_coupon - pending
    return liquid, max(0, min(liquid, capital) - forecast)


def simulate(scenario: str, shock: int, seed: int, protected: bool) -> dict:
    """Synthetic eight-close balance sheet. Use the same draws in both regimes.

    Principal repayment changes the asset mix. Only fees improve income. Marks
    fall on failure even if the manager tries to roll the debt. FX and protected
    invoice deposits stay segregated from pool cash and exits. The unprotected
    comparison allows unrestricted requests and misreporting of rolled losses.
    """
    if scenario not in SCENARIOS or not 0 <= shock <= 100:
        raise ValueError("invalid scenario or severity")
    t = TERMS
    rng = random.Random(10_000 + seed)
    cash, senior = t.cash, t.senior
    owner, operating = t.invoice_owner, t.invoice_operating
    protection = t.pledged_protection
    marked = t.loans * t.principal_each
    initial_junior = minimum = cash + marked - senior
    lowest_liquid = cash - t.cash_floor - (senior * t.senior_coupon_pct + 99) // 100
    peak_room = accrued = earned = fx_loss = 0
    reserve = t.private_fx
    exits, closes, requested = deque(), [], []
    pending = repaid = loss = paid = coupon_paid = requests = 0
    withheld = hidden = unmet = release = charges = max_age = 0
    draws = blocked_report = peak_pending = hard_stops = 0
    subsidy = shock if scenario == "sponsored_site" else 0
    # A decline in the secondary price never creates a right of redemption.
    phoenix_mark = 100 - shock if scenario == "phoenix_collapse" else 100
    loans = [(1 + i % 5, rng.randrange(100)) for i in range(t.loans)]
    if scenario in {"project_delay", "supplier_failure"}:
        loans = [(q + (shock + 19) // 20, draw) for q, draw in loans]
    severe = scenario in {"correlated_defaults", "buyer_failure", "refinancing"}
    for q in range(1, t.quarters + 1):
        event = q == 2
        if event and scenario == "custodian_failure":
            hit = cash * shock // 100
            charges += hit
            cash -= hit
        if event and scenario == "reserve_counterparty_failure":
            fx_loss = reserve * shock // 100
            reserve -= fx_loss
        if event and scenario == "stake_impairment":
            protection -= protection * shock // 100
        for due, draw in loans:
            if due != q:
                continue
            marked -= t.principal_each
            shared_default = severe and (
                draw < shock if scenario == "refinancing" else due <= (shock + 19) // 20
            )
            if draw < t.ordinary_loss_pct or shared_default:
                loss += t.principal_each
                if scenario == "refinancing" and not protected:
                    hidden += t.principal_each
            else:
                cash += t.principal_each + t.loan_fee
                repaid += t.principal_each
                earned += t.loan_fee
        bill = t.initial_import
        if event and scenario == "import_shortfall":
            bill += 4 * shock
        # The account receives current export proceeds, separate from reserve FX.
        receipts = 130 - (shock if event and scenario == "buyer_failure" else 0)
        fresh_quote = not (event and scenario == "expired_fx")
        need = max(0, bill - receipts)
        draw = min(operating + owner, need, reserve) if fresh_quote else 0
        reserve -= draw
        draws += draw
        used = min(operating, draw)
        operating -= used
        owner -= draw - used
        gap = need - draw
        if not fresh_quote:
            gap = bill
        unmet += gap
        margin = receipts - (6 * bill + 4) // 5
        # No later settlement of past-due imports is simulated. A subsequent
        # good quote by itself cannot clear the outstanding bill.
        closes.append((not draw and not unmet and fresh_quote, margin))
        free = reserve_release(closes, owner + operating, operating, bill)
        operating -= free
        release += free
        accrued += (senior * t.senior_coupon_pct + 99) // 100
        arrears = accrued - coupon_paid
        coupon = min(cash, arrears)
        cash -= coupon
        arrears -= coupon
        coupon_paid += coupon
        ask = rng.randrange(15, 56)
        if event and scenario in {"xor_run", "external_short"}:
            ask += shock * t.senior // 100
        ask = min(ask, senior - pending)
        requested.append(ask)
        if ask:
            exits.append((q, ask))
        requests += ask
        pending += ask
        available = max(0, cash - t.cash_floor) if protected else cash
        while available and exits:
            since, due = exits.popleft()
            max_age = max(max_age, q - since)
            settled = min(due, available)
            cash -= settled
            available -= settled
            paid += settled
            pending -= settled
            senior -= settled
            if settled < due:
                exits.appendleft((since, due - settled))
        if exits:
            max_age = max(max_age, q - exits[0][0])
        equity = cash + marked - senior - arrears
        minimum = min(minimum, equity)
        next_coupon = (senior * t.senior_coupon_pct + 99) // 100
        liquid, room = investment_room(
            cash, equity + hidden, arrears, next_coupon, pending, requested[-4:],
        )
        lowest_liquid = min(lowest_liquid, liquid)
        # Published basket diverges from the independently valued basket.
        discrepancy = shock if scenario == "basket_oracle" and event else 0
        reliable = not protected or discrepancy == 0
        blocked_report += int(not reliable)
        peak_pending = max(peak_pending, pending)
        stop = (
            liquid < 0
            or unmet > 0
            or not fresh_quote
            or not reliable
            or protection < t.pledged_protection
            or arrears > 0
            or equity + hidden < t.junior_floor
            or reserve < (6 * t.initial_import + 4) // 5
        )
        hard_stops += int(stop)
        permitted = 0 if stop else room
        peak_room = max(peak_room, permitted)
        withheld += int(not permitted)
        if (
            requests != paid + pending
            or sum(amount for _, amount in exits) != pending
            or senior + paid != t.senior
            or repaid + loss + marked != t.loans * t.principal_each
            or earned != repaid // t.principal_each * t.loan_fee
            or cash + charges + coupon_paid + paid != t.cash + repaid + earned
            or equity != initial_junior + earned - loss - charges - accrued
            or operating + owner + release + draws != t.invoice_owner + t.invoice_operating
            or owner > t.invoice_owner
            or reserve + draws + fx_loss != t.private_fx
        ):
            raise ValueError(f"unreconciled synthetic balances at quarter {q}")
    return {
        **governance(scenario, shock, seed, protected),
        "loan_loss": loss,
        "delayed_principal": marked,
        "hidden_loss": hidden,
        "minimum_equity": minimum,
        "peak_junior_impairment": initial_junior - max(0, minimum),
        "peak_senior_shortfall": max(0, -minimum),
        "minimum_liquidity_margin": lowest_liquid,
        "peak_discretionary_headroom": peak_room,
        "repaid_principal": repaid,
        "realized_loan_fees": earned,
        "custody_loss": charges,
        "closing_cash": cash,
        "coupons_paid": coupon_paid,
        "negative_equity": int(minimum < 0),
        "unpaid_imports_outside_units": unmet,
        "liquid_fx_outside_units": reserve,
        "fx_loss_outside_units": fx_loss,
        "pending_exits": pending,
        "peak_pending_exits": peak_pending,
        "exit_requests": requests,
        "actual_exits": paid,
        "max_exit_age": max_age,
        "oldest_pending_quarters": t.quarters - exits[0][0] if exits else 0,
        "senior_arrears": arrears,
        "owner_deposits": owner,
        "operating_released": release,
        "paused_closes": withheld,
        "hard_stops": hard_stops,
        "final_first_loss": protection,
        "invoice_draws": draws,
        "operating_deposits": operating,
        "realized_subsidy": subsidy,
        "site_cost_eligible": 100 - subsidy,
        "phoenix_secondary_index": phoenix_mark,
        "rejected_reports": blocked_report,
        "external_profit_less_cost": peak_pending // 2 - 50 if scenario == "external_short" else 0,
    }


def comparison(scenario: str, shock: int, seeds: range) -> dict:
    """Keep paired outcomes and individual exceptions, with no composite score."""
    unprotected = [simulate(scenario, shock, seed, False) for seed in seeds]
    protected = [simulate(scenario, shock, seed, True) for seed in seeds]
    metrics = {
        name: {
            "protected": count_tail([x[name] for x in protected]),
            "unrestricted": count_tail([x[name] for x in unprotected]),
            "higher": sum(x[name] > y[name] for x, y in zip(protected, unprotected)),
            "lower": sum(x[name] < y[name] for x, y in zip(protected, unprotected)),
        }
        for name in protected[0]
    }
    exceptions = (
        "harmful_approvals", "missing_quorum", "review_backlog", "hidden_loss",
        "unpaid_imports_outside_units", "negative_equity", "senior_arrears", "pending_exits",
        "external_profit_less_cost",
    )

    def flagged(outcomes: list[dict]) -> dict:
        return {
            key: [seed for seed, row in zip(seeds, outcomes, strict=True) if row[key] > 0]
            for key in exceptions
        }

    return {
        "observations": len(seeds), "metrics": metrics,
        "protected_exceptions": flagged(protected),
        "unrestricted_exceptions": flagged(unprotected),
    }


def report(gelephu_csv: Path | None = None) -> dict:
    """Fingerprint the simulation and keep G04 separate from invented stress cases."""
    historical = archive(gelephu_csv) if gelephu_csv is not None else None
    runs = {}
    for name, seeds in SEEDS.items():
        runs[name] = {
            scenario: {
                str(level): comparison(scenario, level, seeds)
                for level in ((0,) if scenario == "baseline" else INTENSITIES)
            }
            for scenario in SCENARIOS
        }
    return {
        "schema": "parliament_stress_v1",
        "scope": "Offline diagnostics. No policy approval or release qualification.",
        "archived_G04": historical,
        "synthetic": {
            "source_sha256": hashlib.sha256(Path(__file__).read_bytes()).hexdigest(),
            "interpreter": sys.version,
            "terms": asdict(TERMS),
            "seed_ranges_inclusive": {k: [v[0], v[-1]] for k, v in SEEDS.items()},
            "assumptions": [
                "The study and the synthetic model have different populations and policies.",
                "Synthetic constants are invented for sensitivity checks, with no predictive calibration.",
                "P12 G06 supplies the four-close rule, 20% import stress and eleven-quarter exit horizon.",
                "All domestic amounts are integer XOR. Imports and FX use an outside unit at parity.",
                "Quarter 2 is the run, counterparty, basket or import shock. Loan shocks last across maturities.",
                "Severity is a percentage of the exposed balance, population, seats or affected maturities.",
                "Challenges are in counts. Site subsidies are units per 100. Import shocks add four times severity.",
                "The external payoff is half the peak withdrawal backlog less 50 cost units.",
                "The protected regime limits withdrawals above the cash floor and recognizes rolled losses.",
                "Outstanding import bills block further releases and investment. No cure is assumed.",
                "Liquidity margin deducts the cash floor, pending exits, coupon arrears and next coupon.",
                "Investment headroom also protects junior capital and forecast exits. It authorizes no spending.",
                "The unrestricted manager hides refinanced losses in reported capital for investment decisions.",
                "Impairment uses actual marks. Losses plus coupons less fees hit junior equity first.",
                "Senior shortfall measures uncovered claims at the worst close before any workout.",
                "Pledged protection tests new risk. It supplies no cash recovery on this loan book.",
                "Independent checks catch three of four farmed identities. Cartel checks assume independent draws.",
                "Identity farm severity measures penetration at the draw. No arrival process is estimated.",
                "Sealed ballots conceal vote direction and synthetic credentials cannot be transferred.",
                "A reviewer processes ten petitions per period with half the capacity reserved for outsiders.",
                "The unrestricted comparison permits final-margin purchases, targeted withholding and full exits up to cash.",
                "A harmful approval, missing quorum, unpaid import, shortfall or exit backlog calls for separate review.",
                "A profitable external short falsifies deterrence under the stated payoff assumptions.",
                "The holdout seeds are reserved regression cases. A new independent cohort is needed after tuning.",
            ],
            "unmeasured": [
                "Economic control clusters, geography, currency concentration and calibrated asset haircuts.",
                "Capture costs, ballot privacy and verification, actual participation costs and containment latency.",
                "Borrower access by experience, application delays, restructurings and observed recoveries.",
            ],
            "results": runs,
        },
    }


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument(
        "--gelephu-csv", type=Path,
        help="Also recompute G04 for the pinned purchasing-release-all.csv archive",
    )
    args = parser.parse_args()
    json.dump(report(args.gelephu_csv), sys.stdout, sort_keys=True, indent=2)
    print()


if __name__ == "__main__":
    main()
