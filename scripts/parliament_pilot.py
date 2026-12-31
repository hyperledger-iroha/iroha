#!/usr/bin/env python3
"""Rehearse Article 18 using only synthetic existing money and synthetic participants.

Run from any directory with Python 3.11+ and the repository's P12 numerical
fixture. No environment variables or services are required. No field data,
payments, external messages or publication are supported. The printed JSON
is a diagnostic report, without signing or settlement authority.
"""

from __future__ import annotations

import argparse
import hashlib
import json
import random
import sys
from collections import Counter
from dataclasses import asdict, dataclass, replace
from pathlib import Path

FIXTURE = Path(__file__).resolve().parents[1] / "fixtures/governance/parliament_economics_v1.json"
ORDER = json.loads(FIXTURE.read_text(encoding="utf-8"))["I18"]["given"]
BOAT_DEPOSITS = ORDER["boats"] * ORDER["per_boat_xor"]
UPFRONT = ORDER["owner_xor"] + BOAT_DEPOSITS
FIRST = ORDER["samples_xor"] - UPFRONT
REPORT = ORDER["test_xor"]
ADVANCE = FIRST + REPORT
DEALER = ORDER["samples_xor"] - ORDER["supplier_keeps_xor"]
CASES = (
    "service_wins", "bank_wins", "decline_all", "refusals", "late_quote",
    "late_payment", "missing_fx", "negative_report", "missing_dealer",
    "rights_requested", "unanswered", "withheld_consent",
)


@dataclass(frozen=True)
class Provider:
    """One synthetic institution and the rights it granted the comparison."""

    name: str
    group: str
    service: bool
    authorized: bool = True
    participate: bool = True
    disclose: bool = True


BANK = Provider("ordinary-bank", "bank-group", False)
SERVICE = Provider("evidence-service", "service-group", True)


@dataclass(frozen=True)
class Procedure:
    """An immutable invitation shared by the providers before submissions."""

    providers: tuple[Provider, ...] = (BANK, SERVICE)
    applicant_group: str = "designer"
    reviewer_group: str = "independent-checker"
    procedure: str = "same-order-same-deadline-v1"
    alternative: str = "existing bank credit"
    opened: int = 1
    deadline: int = 10
    due: int = 105
    hours: int = 2
    rate: int = 5
    investigation: int = 8
    expense_budget: int = 18
    applicant_consent: bool = True
    disclose: bool = True

    @property
    def selection_day(self) -> int:
        """The first synthetic decision after the inclusive reply window."""
        return self.deadline + 1

    def validate(self) -> None:
        groups = {self.applicant_group, self.reviewer_group, *(p.group for p in self.providers)}
        names = {p.name for p in self.providers}
        if not self.applicant_consent or any(not p.participate for p in self.providers):
            raise ValueError("consent-required")
        if (len(self.providers) < 2 or len(names) != len(self.providers)
                or len(groups) != len(self.providers) + 2 or "" in groups or "" in names):
            raise ValueError("independence-required")
        if not all(p.authorized for p in self.providers) or sum(p.service for p in self.providers) != 1:
            raise ValueError("authorized-comparison-required")
        if (not self.procedure or not self.alternative
                or not 0 <= self.opened < self.deadline < self.selection_day < self.due):
            raise ValueError("preregistration-required")
        if min(self.hours, self.rate, self.investigation) <= 0:
            raise ValueError("unpaid-procedure")
        if self.hours * self.rate + self.investigation > self.expense_budget:
            raise ValueError("insufficient-expense-cover")

    def identity(self) -> str:
        """Offline procedure commitment. Protocol frames remain the Rust model's job."""
        self.validate()
        terms = {**asdict(self), "selection_day": self.selection_day}
        raw = json.dumps([terms, ORDER], sort_keys=True, separators=(",", ":"))
        return hashlib.sha256(raw.encode("utf-8")).hexdigest()


@dataclass(frozen=True)
class Fx:
    """Synthetic outside minor units per XOR. Only executable coverage counts."""

    price: int = 2
    available_xor: int = ADVANCE
    expires: int = 12
    firm: bool = True

    def shadow(self, outside: int, decision: int) -> int | None:
        if self.price <= 0 or self.expires < decision or not self.firm:
            return None
        needed = (outside + self.price - 1) // self.price
        return needed if needed <= self.available_xor else None


@dataclass(frozen=True)
class Reply:
    """The provider's dated decision, including independently checked terms."""

    provider: str
    invitation: str
    received: int = 5
    valid_until: int = 15
    refusal: str | None = None
    principal: int = ADVANCE
    dealer: int = DEALER
    fee: int = ORDER["fee_xor"]
    inspection: int = 4
    subsidy: int = 4
    monthly_late_fee: int = 5
    fx: Fx | None = Fx()
    rights_requested: bool = False
    rights_offer: int = 0
    title_consent: bool = False
    checked_by: str = "independent-checker"
    checked_cost: int = ORDER["fee_xor"]
    disagreement: str | None = None

    def status(self, p: Procedure) -> str:
        if self.invitation != p.identity() or self.received < p.opened:
            return "different-invitation"
        if self.checked_by != p.reviewer_group:
            return "missing-independent-review"
        if self.received > p.deadline:
            return "late"
        if self.refusal is not None:
            return "refused" if self.refusal else "missing-reason"
        if self.valid_until < p.selection_day:
            return "expired"
        if min(self.inspection, self.subsidy, self.fee, self.monthly_late_fee, self.rights_offer) < 0:
            return "invalid-cost"
        if self.subsidy > self.inspection or self.checked_cost != self.fee + self.inspection - self.subsidy:
            return "unreconciled-cost"
        if self.principal != ADVANCE:
            return "different-principal"
        if self.rights_requested:
            if not self.title_consent or self.rights_offer < 400:
                return "unconsented-title"
            # A sale of rights would need its own procedure and cost comparison.
            return "different-instrument"
        if self.dealer < DEALER:
            return "missing-dealer"
        return "eligible"


def compare(p: Procedure, replies: list[Reply], choice: str | None) -> dict:
    """Pay for time before comparison. Only the applicant chooses among admissible replies."""
    p.validate()
    invited = {i.name: i for i in p.providers}
    if len({r.provider for r in replies}) != len(replies):
        raise ValueError("duplicate-reply")
    if any(r.provider not in invited for r in replies):
        raise ValueError("uninvited-provider")
    by_name = {r.provider: r for r in replies}
    statuses = {k: by_name[k].status(p) if k in by_name else "unanswered" for k in invited}
    if choice is not None and statuses.get(choice) != "eligible":
        raise ValueError("ineligible-choice")
    selected = by_name.get(choice)
    categories = Counter(statuses.values())
    eligible = [r for r in replies if statuses[r.provider] == "eligible"]
    # As in Loan::Choose, the designated service has to answer. A timely
    # reasoned refusal counts as an answer, never as an offer of finance.
    responses = {name for name, status in statuses.items() if status in {"eligible", "refused"}}
    service = next(i.name for i in p.providers if i.service)
    if selected is None:
        outcome = "declined-all" if eligible else "no-eligible-offer"
    elif len(responses) < 2 or service not in responses:
        outcome = "insufficient-responses"
    else:
        outcome = "accepted"
    # The first ordinary lender in the frozen invitation is the comparator.
    # A missing or late quote leaves the comparison unknown, even if a
    # different bank offered dearer credit that would make the service look good.
    benchmark = next(provider.name for provider in p.providers if not provider.service)
    incumbent = by_name[benchmark] if statuses[benchmark] == "eligible" else None
    # No outside price is inferred from a domestic loan or another provider.
    rows = []
    for name in sorted(invited, key=lambda n: (n != choice, n)):
        provider = invited[name]
        if not p.disclose or not provider.disclose:
            rows.append({"status": "withheld"})
            continue
        row = {"provider": name, "status": statuses[name], "chosen": name == choice}
        r = by_name.get(name)
        if r is not None:
            row.update({
                "delay_days": r.received - p.opened,
                "days_late": max(0, r.received - p.deadline),
                "refusal": r.refusal,
                "interest": (
                    "design rights buyer" if r.rights_requested else
                    "service operator" if provider.service else
                    "incumbent lender" if name == benchmark else "competing lender"
                ),
                "disagreement": r.disagreement,
            })
            if r.refusal is None:
                shadow = (
                    r.fx.shadow(1600, p.selection_day) if r.fx and statuses[name] == "eligible" else None
                )
                row.update({
                    "principal": r.principal, "fee": r.fee, "inspection": r.inspection,
                    "subsidy": r.subsidy, "late_fee_per_30_days": r.monthly_late_fee,
                    "net_cost": r.fee + r.inspection - r.subsidy,
                    "usable_funds": r.principal if statuses[name] == "eligible" else 0,
                    "firm_dealer": r.dealer,
                    "shadow_xor_for_1600_outside_units": shadow,
                    "outside_units_per_xor": r.fx.price if shadow is not None else None,
                })
                if r.rights_requested:
                    row.update({"rights_offer": r.rights_offer, "designer_asks": 400})
        rows.append(row)
    # Record rejected cases even with missing evidence. They cannot be used as
    # completed cost comparisons. No provider is inferred for an unanswered call.
    complete = not any(status in {
        "unanswered", "unreconciled-cost", "different-invitation", "missing-reason", "invalid-cost",
        "missing-independent-review",
    } for status in statuses.values())
    comparable = (
        p.disclose and selected and incumbent and selected != incumbent
        and invited[selected.provider].disclose and invited[incumbent.provider].disclose
    )
    return {
        "procedure_sha256": p.identity(),
        "terms": {
            "method": p.procedure, "alternative": p.alternative, "invited_day": p.opened,
            "reply_deadline": p.deadline, "selection_day": p.selection_day, "repayment_due_day": p.due,
        } if p.disclose else None,
        "outcome": outcome,
        "reporting_complete": complete,
        "applicant_time_paid": p.hours * p.rate,
        "independent_review_paid": p.investigation,
        "remaining_expense_budget": p.expense_budget - p.hours * p.rate - p.investigation,
        "receipts": rows,
        "response_count": sum(categories.values()) - categories["unanswered"],
        "reference_bank": benchmark if p.disclose and invited[benchmark].disclose else None,
        "quoted_saving_against_bank": (
            incumbent.checked_cost - selected.checked_cost if comparable else None
        ),
        "evidence_of_real_benefit": False,
    }


class FundedOrder:
    """Double-entry synthetic payments, with no method for issue or burning."""

    def __init__(self, procedure: Procedure, replies: list[Reply], choice: str):
        comparison = compare(procedure, replies, choice)
        if comparison["outcome"] != "accepted":
            raise ValueError(comparison["outcome"])
        self.reply = next(r for r in replies if r.provider == choice)
        self.due = procedure.due
        self.accepted_at = procedure.selection_day
        self.phase = "agreed"
        self.balances = {
            "owner": ORDER["owner_xor"], "boats": BOAT_DEPOSITS,
            "provider": ADVANCE, "supplier": 0, "inspector": 0,
            "buyer": ORDER["order_xor"] - BOAT_DEPOSITS,
            "production": 0, "escrow": 0, "sales": 0,
        }
        self.initial = sum(self.balances.values())
        self.entries = []

    def _transfer(self, source: str, target: str, amount: int) -> None:
        if amount < 0 or amount > self.balances[source]:
            raise ValueError("insufficient-existing-cash")
        self.balances[source] -= amount
        self.balances[target] += amount
        self.entries.append((source, target, amount))

    def prefund(self) -> None:
        if self.phase != "agreed":
            raise ValueError("duplicate-prefunding")
        self._transfer("provider", "escrow", ADVANCE)
        self._transfer("owner", "supplier", ORDER["owner_xor"])
        self._transfer("boats", "supplier", BOAT_DEPOSITS)
        self.phase = "funded"

    def samples(self, accepted: bool) -> None:
        if self.phase != "funded" or self.balances["supplier"] != UPFRONT or not accepted:
            raise ValueError("samples-not-accepted")
        self._transfer("escrow", "supplier", FIRST)
        self.phase = "report-due"

    def report(self, verified: bool, passed: bool) -> None:
        if self.phase != "report-due" or not verified:
            raise ValueError("missing-or-duplicate-report")
        self._transfer("escrow", "inspector", REPORT)
        self.phase = "sale" if passed else "loss"

    def settle(self, day: int) -> dict:
        if self.phase not in {"sale", "loss"} or day < self.accepted_at:
            raise ValueError("settlement-not-due")
        loss = self.phase == "loss"
        late = 0 if loss else max(0, day - self.due)
        charge = 0 if loss else self.reply.checked_cost + self.reply.monthly_late_fee * ((late + 29) // 30)
        if not loss:
            collected = self.balances["buyer"]
            cost = ORDER["additional_cost_xor"]
            if cost + ADVANCE + charge > collected:
                raise ValueError("insufficient-sale-proceeds")
            self._transfer("buyer", "sales", collected)
            self._transfer("sales", "production", cost)
            self._transfer("sales", "provider", ADVANCE + charge)
            self._transfer("sales", "owner", self.balances["sales"])
        self.phase = "closed"
        if sum(self.balances.values()) != self.initial or self.balances["escrow"] != 0:
            raise ValueError("unreconciled-order")
        return {
            "synthetic": True, "new_supply": sum(self.balances.values()) - self.initial,
            "outcome": "honest-negative" if loss else "completed",
            "results_recorded": True, "design_rights": "designer",
            "supplier_before_work": self.entries[1][2] + self.entries[2][2],
            "report_paid": self.balances["inspector"],
            "owner_receipt": self.balances["owner"],
            "owner_net": self.balances["owner"] - ORDER["owner_xor"],
            "existing_principal_loss": ADVANCE if loss else 0,
            "provider_charge": charge, "payment_days_late": late,
            "usable_parts": 0 if loss else 6,
            "verified_import_replacement": None,
        }


@dataclass(frozen=True)
class Application:
    """Private synthetic follow-up row. Declines never supply repayment labels."""

    number: int
    decision: str
    outcome: str | None
    review_consent: bool = False
    reapplied: bool = False
    alternative_credit: bool = False
    contacted: bool = False

    def may_underwrite(self, other: int, meets_terms: bool) -> bool:
        """An earlier refusal has no effect on independent underwriting eligibility."""
        return meets_terms and other != self.number


def review_sample(rows: list[Application], count: int, seed: int) -> list[int]:
    """Sample only consenting refusals. Identifiers stay outside public results."""
    pool = sorted(row.number for row in rows if row.decision == "declined" and row.review_consent)
    if not 0 <= count <= len(pool) or len(set(pool)) != len(pool):
        raise ValueError("review-capacity")
    return random.Random(seed).sample(pool, count)


@dataclass(frozen=True)
class RefusalReview:
    """Private procedural review. No finding supplies a repayment outcome."""

    application: int
    reviewer_group: str
    evidence: str
    finding: str


def incidence(
    rows: list[Application],
    sample_size: int,
    seed: int,
    reviews: tuple[RefusalReview, ...] = (),
    procedure: Procedure = Procedure(),
) -> dict:
    """Preserve unknown counterfactuals instead of scoring refused borrowers."""
    if len({r.number for r in rows}) != len(rows):
        raise ValueError("duplicate-application")
    for row in rows:
        if row.decision not in ("approved", "declined", "abandoned"):
            raise ValueError("invalid-decision")
        if row.outcome is not None and (
            row.decision != "approved" or row.outcome not in ("repaid", "default")
        ):
            raise ValueError("unobserved-outcome")
        if row.alternative_credit and not row.contacted:
            raise ValueError("unknown-alternative-credit")
    known = Counter(r.outcome for r in rows)
    decisions = Counter(r.decision for r in rows)
    refused = [r for r in rows if r.decision == "declined"]
    procedure.validate()
    sampled = set(review_sample(rows, sample_size, seed))
    reviewed = set()
    evidence = set()
    findings = Counter()
    for review in reviews:
        if review.application not in sampled:
            raise ValueError("outside-consented-sample")
        if review.reviewer_group != procedure.reviewer_group:
            raise ValueError("missing-independent-review")
        if review.application in reviewed or review.evidence in evidence:
            raise ValueError("duplicate-review")
        if not review.evidence.strip() or review.finding not in {"upheld", "reopen", "inconclusive"}:
            raise ValueError("invalid-review")
        reviewed.add(review.application)
        evidence.add(review.evidence)
        findings[review.finding] += 1
    return {
        "applications": len(rows),
        "approved": decisions["approved"],
        "declined": len(refused),
        "abandoned": decisions["abandoned"],
        "repaid": known["repaid"],
        "defaults": known["default"],
        "unknown": known[None],
        "sampled_for_review": len(sampled),
        "independent_reviews": len(reviewed),
        "awaiting_review": len(sampled - reviewed),
        "review_findings": dict(findings),
        "consenting_refusals": sum(r.review_consent for r in refused),
        "reapplications": sum(r.reapplied for r in refused),
        "alternative_credit": sum(r.alternative_credit for r in refused),
        "missing_follow_up": sum(not r.contacted for r in refused),
        "overall_decision_accuracy": None,
    }


def applications() -> list[Application]:
    """Illustrate the 1,000 applications. Follow-up fractions are synthetic."""
    rows = [Application(i, "approved", "repaid" if i < 98 else "default") for i in range(100)]
    rows.extend(
        Application(
            i, "declined", None, review_consent=i % 5 == 0,
            reapplied=i % 12 == 0, alternative_credit=i % 25 == 0, contacted=i % 5 == 0,
        )
        for i in range(100, 1000)
    )
    return rows


def scenario(name: str) -> dict:
    """Exercise one named synthetic comparison without a payment interface."""
    if name not in CASES:
        raise ValueError("unknown-synthetic-case")
    bank = replace(BANK, disclose=name != "withheld_consent")
    cooperative = Provider("cooperative", "cooperative-group", False)
    provider = cooperative if name == "rights_requested" else SERVICE
    providers = (bank, SERVICE, cooperative) if name == "rights_requested" else (bank, SERVICE)
    rules = Procedure(providers=providers)
    invitation = rules.identity()
    incumbent = Reply(bank.name, invitation, fee=45, checked_cost=45)
    challenger = Reply(provider.name, invitation)
    choice = challenger.provider
    if name == "bank_wins":
        incumbent = replace(incumbent, fee=30, checked_cost=30)
        choice = bank.name
    elif name == "decline_all":
        choice = None
    elif name == "refusals":
        incumbent = replace(incumbent, refusal="capacity")
        challenger = replace(challenger, refusal="unconfirmed-order")
        choice = None
    elif name == "late_quote":
        challenger = replace(challenger, received=rules.deadline + 1)
        choice = bank.name
    elif name == "missing_fx":
        challenger = replace(challenger, fx=None)
    elif name == "missing_dealer":
        challenger = replace(challenger, dealer=0)
        choice = None
    elif name == "rights_requested":
        challenger = replace(
            challenger, fee=20, checked_cost=20, rights_requested=True,
            disagreement="no consent to transfer manufacturing rights",
        )
        choice = bank.name
    by_provider = {r.provider: r for r in (challenger, incumbent)}
    if name == "rights_requested":
        # The separate rights offer cannot supply the missing loan response.
        by_provider[SERVICE.name] = Reply(SERVICE.name, invitation, refusal="capacity")
    if name == "unanswered":
        del by_provider[bank.name]
        choice = None
    replies = list(by_provider.values())
    result = compare(rules, replies, choice)
    if choice and result["outcome"] == "accepted":
        order = FundedOrder(rules, replies, choice)
        order.prefund()
        order.samples(accepted=True)
        order.report(verified=True, passed=name != "negative_report")
        result["settlement"] = order.settle(rules.due + (30 if name == "late_payment" else 0))
    return result


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--case", choices=CASES, help="Limit output to one synthetic comparison")
    args = parser.parse_args()
    names = (args.case,) if args.case else CASES
    payload = {
        "schema": "parliament_pilot_v1",
        "scope": "Synthetic only. No authority for a field pilot, external publication or payment.",
        "source_sha256": hashlib.sha256(Path(__file__).read_bytes()).hexdigest(),
        "fixture_sha256": hashlib.sha256(FIXTURE.read_bytes()).hexdigest(),
        "units": "Whole XOR for domestic amounts. Elapsed days are synthetic.",
        "assumptions": [
            "Synthetic invitations, review costs, servicing charges and price quotes.",
            "The dealer bid is a required firm commitment, not another loan or a settled trade.",
            "The funded lender bears the principal risk. No first-loss issuance experiment is run.",
            "Refusal contact, reapplication and alternative credit are illustrative follow-up rates.",
        ],
        "follow_up": incidence(applications(), 20, seed=18),
        "comparisons": {k: scenario(k) for k in names},
    }
    json.dump(payload, sys.stdout, indent=2, sort_keys=True)
    print()


if __name__ == "__main__":
    main()
