#!/usr/bin/env python3
"""Replay the checked numeric debit selectors against the Lean route model.

The standalone Rust host supplies compact account and permission records.
It projects the hint reads, custody checks, admission and partition checks
to their results. Rust executes the original source selectors, scope resolver,
user authorization and grant traversal. The two interpreters receive only
the same input rows. Observations are the returned source and the ordered
user checks, including the last check on refusal.
"""
from __future__ import annotations

import argparse
import itertools
import os
from pathlib import Path
import re
import subprocess
import tempfile
from typing import NamedTuple

from fastpq_inline_span import item
from fastpq_manifest_replay import ROOT, TOOLS, build_output


ASSET = "crates/iroha_core/src/smartcontracts/isi/asset.rs"
STATE = "crates/iroha_core/src/state.rs"


def between(source: str, start: str, stop: str) -> str:
    """Select whole unchanged lines within the prepared plan, failing on drift."""
    if source.count(start) != 1:
        raise ValueError(f"expected one selector beginning {start!r}")
    first = source.index(start)
    if source.count(stop, first) != 1:
        raise ValueError(f"expected one selector end {stop!r}")
    last = source.index(stop, first)
    return source[source.rindex("\n", 0, first) + 1:source.rindex("\n", 0, last) + 1]


def pieces() -> dict[str, str]:
    """Resolve each production item and the two contiguous gate sequences."""
    asset_source = (ROOT / ASSET).read_text(encoding="utf-8")
    state_source = (ROOT / STATE).read_text(encoding="utf-8")

    def asset(name: str) -> str:
        return item(asset_source, name) + "\n"

    def state(name: str) -> str:
        return item(state_source, name) + "\n"

    plan = asset("impl PreparedNumericTransferPlan {")
    return {
        "mode": asset("enum NumericAssetTransferScopePolicy {"),
        "debit": asset("enum NumericMovementDebitAuthorization {"),
        "policy": asset("enum NumericAssetTransferAuthorityPolicy<'a> {"),
        "authorize": asset("fn authority_policy("),
        "check": asset("pub(in crate::smartcontracts::isi) fn ensure_user_numeric_asset_source_authority("),
        "confined": state("fn ensure_confined_asset_route("),
        "scope": state("pub(crate) fn resolve_asset_scope_for_hint("),
        "hinted": state("pub fn resolve_asset_id_for_scope_hint("),
        "current": state("pub fn resolve_asset_id_for_current_scope("),
        "resolve": asset("fn resolve_numeric_asset_transfer_scope("),
        "selection": between(
            plan, "if scope_policy == NumericAssetTransferScopePolicy::Ambient {",
            "if source_policy != NumericAssetTransferSourcePolicy::FeeSponsorCustody {"),
        "final": between(
            plan, "let reuse_source =", "crate::retail_fee::settle_balance("
            "&mut state_transaction.world, &source_id)"),
    }


def render(template: str, parts: dict[str, str]) -> str:
    """Every source marker has exactly one production fragment and vice versa."""
    pattern = r"(?m)^ *// @extract (\w+)\n"
    if sorted(re.findall(pattern, template)) != sorted(parts):
        raise ValueError("incorrect selector template markers")
    return re.sub(pattern, lambda match: parts[match[1]], template)


def compile_probe(folder: Path) -> Path:
    """Use rustc alone, outside the Cargo target directories."""
    template = (TOOLS / "FastpqRoutedAuthority.rs").read_text(encoding="utf-8")
    source = folder / "routed.rs"
    source.write_text(render(template, pieces()), encoding="utf-8")
    binary = folder / "routed"
    build_output(["rustc", "--edition=2024", "-Dwarnings", str(source), "-o", str(binary)])
    return binary


class Case(NamedTuple):
    """One source leg. Definition 7 and the two account identities persist.

    Entry 0/1/2 is a typed exact user, initial genesis, or protocol leg.
    Entry 3/4 uses UserSource or ProtocolAuthorized directly. The user is
    actor for 0 and transcript for 3. Requested and ambient scope codes
    are 0 for absent and n+1 for data space n. Hint results add one more
    level, where 0 means refusal. Policy codes denote missing, global,
    restricted and confined to data space 1. Admission is refused, existing,
    or newly created. Grants 1 and 2 are direct and role definition grants.
    Grants 3+2*s and 4+2*s name the exact holding at scope code s.
    Custody flags are the user check's private-fee custody read.
    """

    entry: int = 0
    actor: int = 1
    transcript: int = 2
    account: int = 3
    requested: int = 0
    policy: int = 2
    ambient: int = 1
    first: int = 3
    common: int = 1
    route: int = 1
    admit: int = 1
    post_policy: int = 2
    post_ambient: int = 1
    second: int = 3
    post_route: int = 1
    bilateral: int = 0
    partition: int = 1
    genesis: int = 0
    pre_grant: int = 1
    post_grant: int = 1
    pre_custody: int = 0
    post_custody: int = 0


def vectors() -> list[Case]:
    """Sweep source resolution, then isolate permission, creation and order."""
    rows: dict[Case, None] = {}

    def add(row: Case) -> None:
        rows[row] = None

    for entry in range(5):
        base = Case(entry=entry, account=1 if entry == 1 else 3, genesis=int(entry == 1))
        for key in ("common", "route", "first", "admit", "second"):
            add(base._replace(**{key: 0}))
        for policy, ambient, requested, hint in itertools.product(
                range(4), range(4), range(4), range(5)):
            add(base._replace(policy=policy, ambient=ambient, requested=requested,
                              post_policy=policy, post_ambient=ambient, first=hint, second=hint))
        for policy, requested, route in ((1, 0, 1), (2, 2, 1), (2, 3, 3), (3, 2, 2)):
            for partition, grant, custody in itertools.product((0, 1), (0, 1, 2, 7, 8), (0, 1)):
                add(base._replace(bilateral=1, requested=requested, policy=policy, ambient=route,
                                  post_policy=policy, post_ambient=route, first=0, second=0,
                                  partition=partition, post_grant=grant, post_custody=custody))
        for owner, initial, custody in itertools.product((1, 2, 3), (0, 1), (0, 1)):
            add(base._replace(account=owner, genesis=initial, pre_grant=0, pre_custody=custody))
        for post_policy, post_ambient, second in itertools.product(range(4), range(4), range(5)):
            add(base._replace(admit=2, post_policy=post_policy,
                              post_ambient=post_ambient, second=second))
        for created in (1, 2):
            add(base._replace(admit=created, post_route=0))
            add(base._replace(admit=created, second=0))
    for entry in (0, 3):
        for first, second in ((3, 3), (2, 4), (1, 3), (3, 4)):
            for pre, post in itertools.product(range(11), repeat=2):
                add(Case(entry=entry, first=first, second=second, admit=2,
                         pre_grant=pre, post_grant=post))
        for owner in (1, 2, 3):
            for before, after in itertools.product((0, 1), repeat=2):
                add(Case(entry=entry, account=owner, admit=2, second=4,
                         pre_custody=before, post_custody=after))
        for grant in range(11):
            add(Case(entry=entry, pre_grant=grant))
            add(Case(entry=entry, pre_grant=grant, policy=1, post_policy=1))
    return list(rows)


def encode(rows: list[Case]) -> str:
    return "".join(" ".join(map(str, row)) + "\n" for row in rows)


def validate(rows: list[Case], rust: str, lean: str) -> tuple[int, int]:
    """Compare every decision and every call, including checks that refused."""
    accepted = calls = 0
    if not rows:
        raise ValueError("empty routed authority replay")
    for row, a, b in zip(rows, rust.splitlines(), lean.splitlines(), strict=True):
        if a != b:
            raise ValueError(f"route mismatch on {row}\nRust {a}\nLean {b}")
        fields = a.split(" ")
        if len(fields) != 10 or any(not n.isascii() or not n.isdecimal() for n in fields):
            raise ValueError(f"bad routed observation {a!r}")
        final, *trace = map(int, fields)
        if final > 4:
            raise ValueError("invalid final key")
        expected = {0: row.actor, 3: row.transcript}.get(row.entry)
        closed = False
        for actor, scope, post in zip(trace[::3], trace[1::3], trace[2::3], strict=True):
            if actor == 0:
                if scope or post:
                    raise ValueError("nonempty padding")
                closed = True
            elif closed or actor != expected or scope > 3 or post > 1:
                raise ValueError(f"invalid user call {a!r}")
            else:
                calls += 1
                closed = bool(post)
        if final and expected:
            actual = [trace[i+1] for i in (0, 3, 6) if trace[i]]
            if not actual or final != actual[-1] + 1:
                raise ValueError("returned source lacks its user check")
        accepted += int(final != 0)
    return accepted, calls


def compare(out: Path | None = None) -> None:
    rows = vectors()
    text = encode(rows)
    with tempfile.TemporaryDirectory(prefix="fastpq-routed-") as tmp:
        folder = Path(tmp)
        source = folder / "routed-input.txt"
        source.write_text(text, encoding="ascii")
        binary = compile_probe(folder)
        rust = subprocess.check_output([binary], input=text, text=True)
        lean = subprocess.check_output(
            ["lean", "-j1", str(TOOLS / "FastpqRoutedReplay.lean")],
            env={**os.environ, "FASTPQ_ROUTED_ROWS": str(source)}, text=True)
        passed, calls = validate(rows, rust, lean)
        report = (f"Matched {len(rows)} routed authority selections, {passed} accepted, "
                  f"{len(rows) - passed} refused, and {calls} ordered user checks.")
        if out is not None:
            out.mkdir(parents=True, exist_ok=True)
            for name, data in (("input.txt", text), ("rust.txt", rust), ("lean.txt", lean),
                               ("comparison.log", report + "\n")):
                (out / f"routed-{name}").write_text(data, encoding="ascii")
        print(report)


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--output", type=Path, help="preserve input, decisions and comparison")
    args = parser.parse_args()
    if not os.environ.get("LEAN_PATH"):
        parser.error("set LEAN_PATH to the compiled routed debit modules")
    compare(args.output)


if __name__ == "__main__":
    main()
