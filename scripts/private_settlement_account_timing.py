"""Measure public-account settlement at applied block boundaries on sixteen validators.

The caller identifies the funding, private settlement and redemption blocks from
verified successful transactions and balance changes. This reader supplies the
local timing evidence for those exact blocks. It cannot certify monetary effects.
"""

from __future__ import annotations

import argparse
import json
from dataclasses import dataclass
from pathlib import Path

from sumeragi_soak_logs import split_event


@dataclass(frozen=True)
class AppliedBlock:
    """Identity of an application certified for one consensus instance."""

    instance: str
    height: int
    block: str
    result: str


@dataclass(frozen=True)
class ValidatorBoot:
    """Validator identity, expected process and its single-boot audit stream."""

    validator: str
    pid: int
    stdout: Path


def account_settlement_intervals(
    boots: list[ValidatorBoot],
    funded: list[AppliedBlock],
    settled: AppliedBlock,
    redeemed: list[AppliedBlock],
    *, same_host: bool = False,
) -> dict[str, dict[str, dict[str, int]]]:
    """Return same-clock intervals from the first debit through the last credit."""
    if len(boots) != 16 or len({b.validator for b in boots}) != 16:
        raise ValueError("expected all sixteen distinct validators")
    if len({b.pid for b in boots}) != 16 or any(b.pid <= 0 for b in boots):
        raise ValueError("expected sixteen distinct local validator processes")
    if len({b.stdout.resolve() for b in boots}) != 16:
        raise ValueError("expected a separate boot log for each validator")
    if not funded or not redeemed:
        raise ValueError("missing public-account funding or redemption")
    if any(b.height >= settled.height for b in funded) or any(
        b.height < settled.height for b in redeemed
    ):
        raise ValueError("funding, settlement and redemption heights are out of order")
    expected: dict[int, AppliedBlock] = {}
    for block in [*funded, settled, *redeemed]:
        if block.instance != settled.instance or block.height <= 0:
            raise ValueError("endpoints must be certified on the same global chain")
        if expected.setdefault(block.height, block) != block:
            raise ValueError("conflicting certified application at the same height")

    timings = {}
    debits, credits = [], []
    for boot in boots:
        applied: set[int] = set()
        cuts: dict[int, tuple[int, int]] = {}
        with boot.stdout.open() as stream:
            for line in stream:
                event = split_event(line)
                if event is None or event[0] not in {
                    "sumeragi block applied", "native State balances published",
                }:
                    continue
                message, _, fields = event
                if int(fields["process_id"]) != boot.pid:
                    raise ValueError(f"{boot.validator}: log spans multiple processes")
                height = int(fields["height"])
                if height not in expected:
                    continue
                certified = expected[height]
                if message == "sumeragi block applied":
                    if fields["instance"] != settled.instance:
                        continue
                    if height in applied or (fields["block"], fields["result"]) != (certified.block, certified.result):
                        raise ValueError(f"{boot.validator}: conflicting certified application at {height}")
                    applied.add(height)
                elif (fields["block"], fields["result"]) == (certified.block, certified.result):
                    if same_host and fields.get("clock") != "host_monotonic":
                        raise ValueError("cross-process measurement requires one host monotonic clock")
                    lower, upper = int(fields["visibility_lower_ns"]), int(fields["visibility_upper_ns"])
                    if height in cuts or not 0 <= lower <= upper < (1 << 64) - 1:
                        raise ValueError(f"{boot.validator}: invalid State publication at {height}")
                    cuts[height] = (lower, upper)
        if applied != expected.keys() or cuts.keys() != expected.keys():
            raise ValueError(f"{boot.validator}: missing State publication or applied certificate")
        ordered = [cuts[h] for h in sorted(cuts)]
        if any(b[0] <= a[1] for a, b in zip(ordered, ordered[1:])):
            raise ValueError(f"{boot.validator}: unordered State publications")

        first = min(b.height for b in funded)
        last_debit = max(b.height for b in funded)
        last_credit = max(b.height for b in redeemed)
        def duration(start: int, finish: int) -> dict[str, int]:
            if start == finish:
                return {"lower_ns": 0, "upper_ns": 0}
            return {
                "lower_ns": cuts[finish][0] - cuts[start][1],
                "upper_ns": cuts[finish][1] - cuts[start][0],
            }

        debits.append(cuts[first])
        credits.append(cuts[last_credit])
        timings[boot.validator] = {
            "first_to_last_debit": duration(first, last_debit),
            "last_debit_to_private_application": duration(last_debit, settled.height),
            "private_application_to_last_credit": duration(settled.height, last_credit),
            "first_debit_to_last_credit": duration(first, last_credit),
        }
    if same_host:
        lower = max(c[0] for c in credits) - min(d[1] for d in debits)
        upper = max(c[1] for c in credits) - min(d[0] for d in debits)
        timings["all_validators"] = {"first_debit_to_last_credit": {"lower_ns": lower, "upper_ns": upper}}
    return timings


def read_campaign_intervals(manifest: Path) -> dict[str, dict[str, dict[str, int]]]:
    """Read validator boot logs for the certified monetary boundaries of one campaign."""
    campaign = json.loads(manifest.read_text())
    boots = [
        ValidatorBoot(row["validator"], row["pid"], manifest.parent / row["stdout"])
        for row in campaign["boots"]
    ]
    return account_settlement_intervals(
        boots,
        [AppliedBlock(**block) for block in campaign["funded"]],
        AppliedBlock(**campaign["settled"]),
        [AppliedBlock(**block) for block in campaign["redeemed"]],
        same_host=campaign.get("clock_domain") == "single_host_boot",
    )


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("manifest", type=Path, help="verified block identities and validator boot logs")
    print(json.dumps(read_campaign_intervals(parser.parse_args().manifest), indent=2))
