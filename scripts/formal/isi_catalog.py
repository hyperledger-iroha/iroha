#!/usr/bin/env python3
"""Check and export the Lean catalog of Iroha Special Instructions.

`formal/lean` contains a model and theorems for every registered instruction, entered into the
catalog with the `isi` command. This script is the drift guard between that catalog and the Rust
sources, and the exporter of the catalog report that Mochi shows. It fails when:

* a wire identifier of the built-in instruction registry has no catalog entry, a catalog entry names
  an identifier that is not registered, or a boxed instruction misses one of its variants;
* an entry has no exact characterization (or refusal) or no effect class, an entry that can succeed
  has no authority theorem or no success witness (so its characterization could be vacuous), a
  characterization is stated in terms of its own model, a theorem rests on an axiom other than
  Lean's own `propext`, `Quot.sound` and `Classical.choice`, or a source file of the project contains
  `sorry`, `axiom`, `native_decide` or `unsafe`;
* a Rust anchor does not resolve to exactly one item, or the item's source differs from the digest
  pinned in `formal/lean/anchors.json` (the model must be re-reviewed, then `--refresh`);
* a production write to the numeric balance tables or definition totals appears outside the pinned
  list of primitive write sites, so the conservation theorems of `Iroha.Core` would no longer speak
  about every instruction.

Usage: isi_catalog.py [--check] [--refresh] [--no-build]
`--refresh` rewrites the pinned digests, the write-site list and `formal/lean/report.json`.
"""

from __future__ import annotations

import argparse
import hashlib
import json
import re
import subprocess
import sys
from pathlib import Path

if __package__:
    from .rust_text import mask_rust_comments
else:
    from rust_text import mask_rust_comments

ROOT = Path(__file__).resolve().parents[2]
LEAN = ROOT / "formal" / "lean"
ANCHORS = LEAN / "anchors.json"
REPORT = LEAN / "report.json"
WIRE_IDS = ROOT / "crates/iroha_data_model/src/isi/registry/wire_ids.rs"
ALLOWED_AXIOMS = {"propext", "Quot.sound", "Classical.choice"}
FORBIDDEN = re.compile(r"\b(sorry|native_decide|unsafe)\b|^\s*axiom\b", re.MULTILINE)
REGISTRATION = re.compile(
    r"(?:built_in_wire_id|governance_wire_id)!\(\s*([^=]+?)\s*=>\s*\"([^\"]+)\"", re.DOTALL
)
#: Boxed instructions, whose variants are executed by separate handlers.
BOXES = {
    "iroha.register": "RegisterBox",
    "iroha.unregister": "UnregisterBox",
    "iroha.mint": "MintBox",
    "iroha.burn": "BurnBox",
    "iroha.transfer": "TransferBox",
    "iroha.set_key_value": "SetKeyValueBox",
    "iroha.remove_key_value": "RemoveKeyValueBox",
    "iroha.grant": "GrantBox",
    "iroha.revoke": "RevokeBox",
    "iroha.rwa": "RwaInstructionBox",
    "iroha.defi": "DeFiInstructionBox",
    "iroha.repo": "RepoInstructionBox",
    "iroha.settlement": "SettlementInstructionBox",
    "iroha.bond": "BondInstructionBox",
}
#: Instructions that carry an operation enum: every operation is a catalog variant.
OPERATIONS = {
    "iroha.asset.fi.context.assert.v1": "AssetFiContextTargetV1",
    "iroha.asset.retail_day.monetary_movement.v1": "RetailMonetaryPurposeV1",
    "iroha.consensus.threshold-key-lifecycle.apply.v1": "ThresholdKeyLifecycleActionV1",
    "iroha.custom": "MultisigInstructionBox",
    "iroha.governance.economics.execute.v1": "ActionV1",
    "iroha.governance.parliament.anonymous.transition.submit.v1": "AnonymousParliamentTransitionV1",
    "iroha.governance.parliament.transition.submit.v1": "ParliamentLifecycleTransitionV1",
    "iroha.instruction.v1::oracle::ResolveOracleDispute": "OracleDisputeOutcome",
    "iroha.instruction.v1::sorafs::ApplySorafsRepairTaskAction": "SorafsRepairTaskActionV1",
    "iroha.instruction.v1::sorafs::MutateSorafsFinalPromotionAccountCustody": (
        "FinalPromotionAccountCustodyActionV1"
    ),
    "iroha.instruction.v1::sorafs::MutateSorafsFinalPromotionAuthority": (
        "FinalPromotionAuthorityActionV1"
    ),
    "iroha.instruction.v1::sorafs::MutateSorafsStreamTokenAuthority": "StreamTokenAuthorityActionV1",
    "iroha.instruction.v1::sorafs::MutateSorafsStreamTokenCustody": "SorafsStreamTokenCustodyActionV1",
    "iroha.instruction.v1::sorafs::MutateSorafsStreamTokenGateway": "StreamTokenGatewayActionV1",
    "iroha.instruction.v1::sorafs::SubmitSorafsProofOutcome": "SorafsProofOutcomeSubmissionV1",
    "iroha.kagemusha.wallet.ledger.v1": "KagemushaWalletLedgerActionV1",
    "iroha.privacy.bootstrap_proof_managed_pool.v1": "PrivacyProofManagedPoolBootstrapV1",
    "iroha.runtime.child_admin.authorize.v1": "ChildRuntimeAdminActionV1",
    "iroha.set_parameter": "Parameter",
}
#: Files whose production code may write numeric balances or definition totals.
WRITE_PATTERNS = {
    "balance": re.compile(
        r"\.assets\s*\.\s*(?:insert|remove|get_mut|get_or_insert_with|entry|write_balance)\s*\("
    ),
    "supply": re.compile(r"\.total_quantity\s*=[^=]|\.write_supply\s*\("),
}


class CatalogError(Exception):
    """A catalog rule is violated."""


def registered_wire_ids() -> dict[str, str]:
    """Return every production wire identifier with its Rust payload type."""
    source = WIRE_IDS.read_text(encoding="utf-8")
    body = source[source.index("pub(super) const ALL") :]
    end = re.search(r"^\];", body, re.MULTILINE)
    if end is None:
        raise CatalogError("the wire identifier table has no end")
    found = {wire: " ".join(ty.split()) for ty, wire in REGISTRATION.findall(body[: end.start()])}
    if not found:
        raise CatalogError("no wire identifier was found")
    return found


def enum_variants(body: str) -> list[str]:
    """Return the variant names of an enum from the text after its opening brace."""
    body = re.sub(r"//[^\n]*", "", body)
    names: list[str] = []
    depth = 0
    index = 0
    expecting = True
    while index < len(body):
        char = body[index]
        if depth == 0 and char == "}":
            break
        if depth == 0 and char == "#":
            # Skip an attribute, whose argument may contain braces and commas.
            index = body.index("[", index)
            level = 0
            while True:
                level += {"[": 1, "]": -1}.get(body[index], 0)
                if level == 0:
                    break
                index += 1
        elif char in "({":
            depth += 1
        elif char in ")}":
            depth -= 1
        elif depth == 0 and char == ",":
            expecting = True
        elif depth == 0 and expecting and (char.isalpha() or char == "_"):
            name = re.match(r"\w+", body[index:]).group(0)
            names.append(name)
            expecting = False
            index += len(name) - 1
        index += 1
    return names


def boxed_variants() -> dict[str, list[str]]:
    """Return the variants of boxed and operation-enum instructions from their declarations."""
    sources = [
        path
        for crate in ("iroha_data_model", "iroha_executor_data_model")
        for path in sorted((ROOT / "crates" / crate / "src").rglob("*.rs"))
    ]
    texts = [path.read_text(encoding="utf-8") for path in sources]
    found: dict[str, list[str]] = {}
    for wire, name in {**BOXES, **OPERATIONS}.items():
        for text in texts:
            match = re.search(rf"\benum\s+{name}\b[^{{]*\{{", text)
            if match is None:
                continue
            variants = enum_variants(text[match.end() :])
            if variants:
                found[wire] = variants
                break
        else:
            raise CatalogError(f"enum {name} of {wire} was not found")
    return found


def strip_comments(text: str) -> str:
    """Remove Lean comments, keeping line structure."""
    out: list[str] = []
    depth = 0
    index = 0
    while index < len(text):
        if text.startswith("/-", index):
            depth += 1
            index += 2
        elif depth and text.startswith("-/", index):
            depth -= 1
            index += 2
        elif depth:
            out.append("\n" if text[index] == "\n" else " ")
            index += 1
        elif text.startswith("--", index):
            end = text.find("\n", index)
            index = len(text) if end < 0 else end
        else:
            out.append(text[index])
            index += 1
    return "".join(out)


def lean_modules() -> list[Path]:
    """Return every instruction module."""
    # Match the checked-in module order even when the host compares paths
    # case-insensitively. A directory sorts before its same-stem .lean file.
    return sorted((LEAN / "Iroha" / "Isi").rglob("*.lean"), key=lambda path: path.parts)


def check_sources() -> list[str]:
    """Return forbidden constructs in the project's own sources."""
    problems = []
    for path in [*sorted((LEAN / "Iroha").rglob("*.lean")), *sorted((LEAN / "Kotodama").rglob("*.lean"))]:
        text = strip_comments(path.read_text(encoding="utf-8"))
        for match in FORBIDDEN.finditer(text):
            line = text.count("\n", 0, match.start()) + 1
            problems.append(f"{path.relative_to(ROOT)}:{line}: forbidden `{match.group(0).strip()}`")
    return problems


def root_module() -> str:
    """Return the text of `Iroha.lean`, which imports every instruction module."""
    lines = ["import Iroha.Core.Witness"]
    for path in lean_modules():
        module = ".".join(path.relative_to(LEAN).with_suffix("").parts)
        lines.append(f"import {module}")
    return "\n".join(lines) + "\n"


def export_entries(build: bool) -> list[dict]:
    """Build the project and return the catalog as Lean reports it."""
    if build:
        subprocess.run(["lake", "build", "Iroha"], cwd=LEAN, check=True)
    done = subprocess.run(
        ["lake", "env", "lean", "tools/Report.lean"],
        cwd=LEAN,
        check=True,
        capture_output=True,
        text=True,
    )
    for line in done.stdout.splitlines():
        if line.startswith("{"):
            return json.loads(line)["entries"]
    raise CatalogError(f"the catalog export printed no report: {done.stdout[-2000:]}")


def rust_item(anchor: str) -> tuple[str, int, str]:
    """Resolve `path::text` to the Rust item that starts on the matching line."""
    path_text, separator, needle = anchor.partition("::")
    if not separator:
        raise CatalogError(f"malformed anchor {anchor}")
    path = ROOT / path_text
    if not path.is_file():
        raise CatalogError(f"anchor file is missing: {anchor}")
    source = path.read_text(encoding="utf-8")
    wanted = " ".join(needle.split())
    lines = source.splitlines(keepends=True)
    hits = [index for index, line in enumerate(lines) if wanted in " ".join(line.split())]
    if len(hits) > 1:
        starts = [index for index in hits if " ".join(lines[index].split()).startswith(wanted)]
        hits = starts if len(starts) == 1 else hits
    if len(hits) > 1:
        exact = [index for index in hits if " ".join(lines[index].split()) == wanted]
        hits = exact if len(exact) == 1 else hits
    if len(hits) != 1:
        raise CatalogError(f"anchor matches {len(hits)} lines: {anchor}")
    start = hits[0]
    if re.match(r"\s*(?:pub(?:\([^)]*\))?\s+)?(?:const|static)\s+(?:mut\s+)?\w+\s*:", lines[start]):
        # An array may contain several braced records, and its type and
        # initializer can each contain semicolons. Only the outer one ends
        # the item. Use the mask for boundaries and hash the original bytes.
        pairs = {"(": ")", "[": "]", "{": "}"}
        pending = []
        masked = mask_rust_comments(source).splitlines(keepends=True)
        for end in range(start, len(masked)):
            for token in masked[end]:
                if token in pairs:
                    pending.append(pairs[token])
                elif token in ")]}":
                    if not pending or pending.pop() != token:
                        raise CatalogError(f"unbalanced Rust constant: {anchor}")
                elif token == ";" and not pending:
                    return path_text, start + 1, "".join(lines[start : end + 1])
        raise CatalogError(f"unterminated Rust constant: {anchor}")
    depth = 0
    opened = False
    end = start
    for index in range(start, len(lines)):
        code = re.sub(r"//.*|\"(?:\\.|[^\"\\])*\"|'(?:\\.|[^'\\])'", "", lines[index])
        depth += code.count("{") - code.count("}")
        opened = opened or "{" in code
        end = index
        if opened and depth <= 0:
            break
        if not opened and code.rstrip().endswith(";"):
            break
    text = "".join(lines[start : end + 1])
    return path_text, start + 1, text


def digest(text: str) -> str:
    """Digest of an item, insensitive to layout."""
    return hashlib.sha256(" ".join(text.split()).encode("utf-8")).hexdigest()


def cut_tests(source: str) -> str:
    """Blank out `#[cfg(test)]` items, keeping line structure."""
    lines = source.splitlines()
    index = 0
    while index < len(lines):
        stripped = lines[index].strip()
        if re.match(r"#\[cfg\((?:test|any\(test.*|all\(test.*)\)?\]", stripped) or stripped.startswith(
            "#[cfg(test)]"
        ):
            depth = 0
            opened = False
            while index < len(lines):
                code = re.sub(r"//.*|\"(?:\\.|[^\"\\])*\"", "", lines[index])
                depth += code.count("{") - code.count("}")
                opened = opened or "{" in code
                ends = (opened and depth <= 0) or (not opened and code.rstrip().endswith(";"))
                lines[index] = ""
                index += 1
                if ends:
                    break
        else:
            index += 1
    return "\n".join(lines)


def write_sites() -> list[dict]:
    """Return every production write to numeric balances or definition totals."""
    found: dict[tuple[str, str], int] = {}
    for path in sorted((ROOT / "crates/iroha_core/src").rglob("*.rs")):
        name = path.name
        if name.endswith(("_tests.rs", "tests.rs")) or "tests" in path.parts or name.startswith("test_"):
            continue
        source = path.read_text(encoding="utf-8")
        if ".assets" not in source and "total_quantity" not in source:
            continue
        text = cut_tests(source)
        for kind, pattern in WRITE_PATTERNS.items():
            count = len(pattern.findall(text))
            if count:
                found[(path.relative_to(ROOT).as_posix(), kind)] = count
    return [
        {"file": file, "kind": kind, "count": count} for (file, kind), count in sorted(found.items())
    ]


def coverage_problems(entries: list[dict], registered: dict[str, str], variants: dict) -> list[str]:
    """Return missing, unknown and incomplete catalog entries."""
    problems = []
    by_wire: dict[str, set[str]] = {}
    for entry in entries:
        by_wire.setdefault(entry["wire"], set()).add(entry["variant"])
        kinds = {fact["kind"] for fact in entry["facts"]}
        label = entry["wire"] + (f"/{entry['variant']}" if entry["variant"] else "")
        if not kinds & {"characterization", "refusal"}:
            problems.append(f"{label}: no characterization or refusal")
        if "effects" not in kinds:
            problems.append(f"{label}: no effect class")
        if "refusal" not in kinds:
            if "authority" not in kinds:
                problems.append(f"{label}: no authority theorem")
            if "witness" not in kinds:
                problems.append(f"{label}: no success witness")
        for fact in entry["facts"]:
            extra = sorted(set(fact["axioms"]) - ALLOWED_AXIOMS)
            if extra:
                problems.append(f"{label}: {fact['theorem']} uses {', '.join(extra)}")
            if fact.get("circular"):
                problems.append(f"{label}: {fact['theorem']} is stated in terms of its own model")
    for wire in sorted(set(registered) - set(by_wire)):
        problems.append(f"{wire}: not in the catalog")
    for wire in sorted(set(by_wire) - set(registered)):
        problems.append(f"{wire}: not a registered instruction")
    for wire, required in sorted(variants.items()):
        for variant in sorted(set(required) - by_wire.get(wire, set())):
            problems.append(f"{wire}/{variant}: variant is not in the catalog")
    return problems


def family_of(entry: dict) -> str:
    """Catalog family: the module directory below `Iroha.Isi`."""
    parts = entry["module"].split(".")
    return parts[2] if len(parts) > 2 else parts[-1]


def build_report(entries: list[dict], registered: dict[str, str]) -> dict:
    """Return the catalog as an `iroha.proof_report.v1` document."""
    units = []
    proved = 0
    for entry in sorted(entries, key=lambda item: (family_of(item), item["wire"], item["variant"])):
        obligations = []
        label = entry["wire"] + (f"/{entry['variant']}" if entry["variant"] else "")
        for fact in entry["facts"]:
            obligations.append(
                {
                    "id": fact["theorem"],
                    "kind": fact["kind"],
                    "status": "proved",
                    "title": fact["statement"],
                    "location": None,
                    "axioms": fact["axioms"],
                    "counterexample": None,
                    "detail": None,
                }
            )
            proved += 1
        units.append(
            {
                "name": label,
                "kind": family_of(entry),
                "model": entry["model"],
                "rust": entry["rust"],
                "obligations": obligations,
            }
        )
    toolchain = (LEAN / "lean-toolchain").read_text(encoding="utf-8").strip()
    return {
        "schema": "iroha.proof_report.v1",
        "subject": {
            "kind": "isi_catalog",
            "name": "Iroha Special Instructions",
            "registered": len(registered),
            "covered": len({entry["wire"] for entry in entries} & set(registered)),
        },
        "checkers": [{"name": "lean", "version": toolchain.rpartition(":v")[2], "status": "checked"}],
        "totals": {"proved": proved, "refuted": 0, "unknown": 0, "unsupported": 0},
        "units": units,
        "assumptions": [
            "theorems are about the Lean models in formal/lean; each model is tied to its Rust "
            "handler by a reviewed source digest, not by a refinement proof",
            "signatures, proofs, hashes and canonical encodings are abstract predicates",
        ],
    }


def main(argv: list[str] | None = None) -> int:
    """Entry point."""
    parser = argparse.ArgumentParser(description=__doc__.split("\n", 1)[0])
    parser.add_argument("--check", action="store_true", help="verify without writing (default)")
    parser.add_argument("--refresh", action="store_true", help="rewrite Iroha.lean, the pinned digests and the report")
    parser.add_argument("--no-build", action="store_true", help="use the already built Lean project")
    options = parser.parse_args(argv)
    problems = check_sources()
    registered = registered_wire_ids()
    root = LEAN / "Iroha.lean"
    current_root = root.read_text(encoding="utf-8") if root.exists() else None
    if current_root != root_module():
        if options.refresh:
            root.write_text(root_module(), encoding="utf-8", newline="\n")
        else:
            problems.append(
                "formal/lean/Iroha.lean does not import exactly the instruction modules; run with --refresh"
            )
    entries = export_entries(build=not options.no_build)
    problems += coverage_problems(entries, registered, boxed_variants())
    anchors: dict[str, dict] = {}
    for entry in entries:
        for anchor in entry["rust"]:
            if anchor in anchors:
                continue
            try:
                _, line, text = rust_item(anchor)
            except CatalogError as error:
                problems.append(str(error))
                continue
            anchors[anchor] = {"sha256": digest(text), "line": line}
    sites = write_sites()
    if options.refresh:
        pinned = {
            "schema": "iroha.isi_anchors.v1",
            "anchors": {key: anchors[key]["sha256"] for key in sorted(anchors)},
            "ledger_write_sites": sites,
        }
        ANCHORS.write_text(
            json.dumps(pinned, indent=1, sort_keys=False) + "\n", encoding="utf-8", newline="\n"
        )
        report = build_report(entries, registered)
        REPORT.write_text(
            json.dumps(report, indent=1, ensure_ascii=False) + "\n", encoding="utf-8", newline="\n"
        )
    else:
        pinned = json.loads(ANCHORS.read_text(encoding="utf-8")) if ANCHORS.exists() else {}
        known = pinned.get("anchors", {})
        for anchor in sorted(anchors):
            if anchor not in known:
                problems.append(f"anchor is not pinned: {anchor}")
            elif known[anchor] != anchors[anchor]["sha256"]:
                problems.append(f"handler changed since its model was reviewed: {anchor}")
        for anchor in sorted(set(known) - set(anchors)):
            problems.append(f"pinned anchor is no longer used: {anchor}")
        if pinned.get("ledger_write_sites") != sites:
            problems.append("the production write sites of the numeric ledger changed")
        expected = build_report(entries, registered)
        current = json.loads(REPORT.read_text(encoding="utf-8")) if REPORT.exists() else None
        if current != expected:
            problems.append("formal/lean/report.json is stale; run with --refresh")
    covered = {entry["wire"] for entry in entries} & set(registered)
    theorems = sum(len(entry["facts"]) for entry in entries)
    print(
        f"{len(covered)} of {len(registered)} instructions, {len(entries)} entries, "
        f"{theorems} theorems, {len(anchors)} Rust anchors"
    )
    for problem in problems:
        print(f"error: {problem}", file=sys.stderr)
    return 1 if problems else 0


if __name__ == "__main__":
    sys.exit(main())
