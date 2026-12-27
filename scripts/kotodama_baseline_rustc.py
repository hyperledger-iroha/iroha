#!/usr/bin/env python3
"""Build the frozen benchmark with its reviewed compiler and query fixture adjustments."""

import hashlib
import json
import os
from pathlib import Path
import re
import subprocess
import sys

WARNINGS = {
    ("iroha_telemetry_derive", "proc-macro"): "-Wsemicolon-in-expressions-from-non-local-macros",
    ("iroha_version_derive", "proc-macro"): "-Wsemicolon-in-expressions-from-non-local-macros",
    ("iroha_core", "lib"): "-Wsemicolon-in-expressions-from-non-local-macros",
    ("iroha_data_model", "lib"): "-Wambiguous-import-visibilities",
}

QUERY_SOURCE = Path("crates/iroha_core/benches/queries.rs")
ORIGINAL_QUERY_SHA256 = "7b6618080a1d36d1be8d7f9ff217fe6d6946f9b988b547fd8e80939ced8a7fc2"
EFFECTIVE_QUERY_SHA256 = "098785c25d59eab8b0ff0401daa232418bc709ff682a307cf3f17ebdaedc60be"
ORIGINAL_SETUP = b"""    let state = State::try_new(
        World::with_assets(domains, accounts, asset_definitions, assets, nfts),
"""
AUTHORIZED_SETUP = b"""    let mut world = World::with_assets(domains, accounts, asset_definitions, assets, nfts);
    // The five full pages exercise the ledger-wide reader, including accounts
    // independent of the fixture authority.
    world.account_permissions_mut_for_testing().insert(
        authority.clone(),
        [iroha_executor_data_model::permission::query::CanReadAllLedgerData.into()]
            .into_iter()
            .collect(),
    );
    let state = State::try_new(
        world,
"""


def authenticated_query_source(root: Path) -> bytes:
    """Read the pinned benchmark from the clean query revision and locked graph."""
    from check_kotodama_perf import (
        QUERY_BASELINE_CARGO_LOCK_SHA256, QUERY_BASELINE_SHA,
        _authenticated_baseline_root,
    )

    checkout = _authenticated_baseline_root(
        root, QUERY_BASELINE_SHA, QUERY_BASELINE_CARGO_LOCK_SHA256
    )
    source = checkout / QUERY_SOURCE
    if source.is_symlink() or not source.is_file():
        raise SystemExit("expected the original regular query benchmark source")
    original = source.read_bytes()
    if hashlib.sha256(original).hexdigest() != ORIGINAL_QUERY_SHA256:
        raise SystemExit("original query fixture mismatch")
    return original


def checked_query_fixture(root: Path, fixture: Path) -> str:
    """Reject replacement, aliasing and a compiler input inside the historical tree."""
    from check_kotodama_perf import _sha256_regular_file

    if not fixture.is_absolute() or fixture.resolve() != fixture or fixture.is_relative_to(root):
        raise SystemExit("expected an absolute regular query fixture outside the checkout")
    digest = _sha256_regular_file(fixture, "effective query fixture")
    if digest != EFFECTIVE_QUERY_SHA256:
        raise SystemExit("effective query fixture mismatch")
    return digest


def prepare_query_fixture(root: Path, destination: Path) -> None:
    """Materialize the frozen query bench with the candidate's untimed reader grant."""
    from check_kotodama_perf import _typed_query_bodies

    if destination.resolve().is_relative_to(root.resolve()):
        raise SystemExit("expected a fixture outside the checkout")
    original = authenticated_query_source(root)
    if original.count(ORIGINAL_SETUP) != 1:
        raise SystemExit("original query fixture mismatch")
    effective = original.replace(ORIGINAL_SETUP, AUTHORIZED_SETUP, 1)
    if hashlib.sha256(effective).hexdigest() != EFFECTIVE_QUERY_SHA256:
        raise SystemExit("effective query fixture mismatch")
    if _typed_query_bodies(original.decode(), "original query fixture") != _typed_query_bodies(
        effective.decode(), "effective query fixture"
    ):
        raise SystemExit("typed query benchmark workload changed")
    with destination.open("xb") as output:
        output.write(effective)


def query_benchmark_artifact(
    root: Path, target_dir: Path, fixture: Path, messages: Path, *, fresh: bool
) -> dict[str, str]:
    """Identify the newly built Cargo bench and verify its compiler input."""
    from check_kotodama_perf import (
        QUERY_BASELINE_CARGO_LOCK_SHA256, QUERY_BASELINE_SHA, _sha256_regular_file,
    )

    root = root.resolve(strict=True)
    authenticated_query_source(root)
    source_hash = checked_query_fixture(root, fixture)
    # Cargo's JSON stream ends before the Criterion process writes its own text.
    records = []
    with messages.open(encoding="utf-8") as stream:
        for line in stream:
            record = json.loads(line)
            if record.get("reason") == "build-finished":
                if record.get("success") is not True:
                    raise SystemExit("unsuccessful Cargo query build")
                break
            records.append(record)
        else:
            raise SystemExit("missing successful Cargo build result")
    matches = [
        record for record in records
        if record.get("reason") == "compiler-artifact"
        and record["target"]["name"] == "queries"
        and record["target"]["kind"] == ["bench"]
    ]
    if len(matches) != 1:
        raise SystemExit("expected exactly one Cargo queries bench artifact")
    artifact = matches[0]
    package = root / "crates/iroha_core"
    if (
        artifact.get("fresh") is not fresh
        or artifact.get("manifest_path") != str(package / "Cargo.toml")
        or artifact["target"].get("src_path") != str(root / QUERY_SOURCE)
        or artifact["target"].get("crate_types") != ["bin"]
        or not {"bench", "iroha-core-tests"}.issubset(artifact["features"])
        or artifact.get("executable") is None
        or artifact["filenames"] != [artifact["executable"]]
    ):
        raise SystemExit("stale or mismatched frozen query artifact")
    binary = Path(artifact["executable"])
    if (
        binary.parent != target_dir.resolve(strict=True) / "release/deps"
        or re.fullmatch(r"queries-[0-9a-f]{16}", binary.name) is None
        or binary.resolve(strict=True) != binary
        or not os.access(binary, os.X_OK)
    ):
        raise SystemExit("incorrect frozen query executable path")
    dep_info = binary.with_suffix(".d")
    dep_hash = _sha256_regular_file(dep_info, "frozen query compiler dep-info")
    # The authenticated queries.rs crate contains no module or include files.
    # rustc escapes spaces in Make prerequisites, but prints the target verbatim.
    prerequisite = str(fixture).replace(" ", r"\ ")
    rule = f"{binary}: {prerequisite}"
    executable_rules = [line for line in dep_info.read_text().splitlines()
                        if line.startswith(f"{binary}:")]
    if executable_rules != [rule]:
        raise SystemExit("query executable dep-info does not name the exact fixture")
    return {
        "revision": QUERY_BASELINE_SHA,
        "cargo_lock_sha256": QUERY_BASELINE_CARGO_LOCK_SHA256,
        "executable": str(binary),
        "executable_sha256": _sha256_regular_file(binary, "frozen query executable"),
        "dep_info_sha256": dep_hash,
        "compiled_input_sha256": source_hash,
        "original_input_sha256": ORIGINAL_QUERY_SHA256,
        "permission": "CanReadAllLedgerData",
    }


def verify_query_benchmark(messages: Path, receipt: Path, *, measured: bool) -> None:
    """Bind Cargo's measured artifact to its authenticated pre-run identity."""
    record = query_benchmark_artifact(
        Path(os.environ["KOTODAMA_BASELINE_ROOT"]), Path(os.environ["CARGO_TARGET_DIR"]),
        Path(os.environ["KOTODAMA_BASELINE_QUERY_FIXTURE"]), messages, fresh=measured,
    )
    if measured:
        if record != json.loads(receipt.read_text(encoding="utf-8")):
            raise SystemExit("frozen query artifact changed during measurement")
    else:
        with receipt.open("x", encoding="utf-8") as output:
            json.dump(record, output, sort_keys=True, indent=2)
            output.write("\n")


def compiler_args(rustc: str, args: list[str]) -> list[str]:
    """Apply the adjustment for the authenticated package, source and compiler."""
    options = list(zip(args, args[1:]))
    # Cargo passes --cfg test to a harness=false Criterion binary.
    query_bench = ("--crate-name", "queries") in options and ("--cfg", "test") in options
    if query_bench:
        name = "iroha_core"
        source_path = QUERY_SOURCE
    else:
        for (name, crate_type), warning in WARNINGS.items():
            if ("--crate-name", name) in options and ("--crate-type", crate_type) in options:
                break
        else:
            return args
        source_path = Path("crates", name, "src/lib.rs")

    root = Path(os.environ["KOTODAMA_BASELINE_ROOT"]).resolve(strict=True)
    relative = Path("crates", name)
    package = root / relative
    if Path(os.environ["CARGO_MANIFEST_DIR"]).resolve() != package:
        return args
    sources = [Path(arg).resolve() for arg in args if arg.endswith(".rs")]
    if sources != [root / source_path]:
        return args

    from check_kotodama_perf import BASELINE_SHA, _git_head, _require_git_paths_clean

    fixture_path = os.environ.get("KOTODAMA_BASELINE_QUERY_FIXTURE")
    if query_bench or fixture_path is not None:
        if not fixture_path:
            raise SystemExit("query benchmark requires the authenticated query fixture")
        authenticated_query_source(root)
        fixture = Path(fixture_path)
        checked_query_fixture(root, fixture)
    else:
        if _git_head(root) != BASELINE_SHA:
            raise SystemExit(f"Kotodama baseline {name} revision mismatch")
        _require_git_paths_clean(root, (relative,))
    version = subprocess.check_output([rustc, "--version"], text=True).split()
    if version[:2] != ["rustc", "1.99.1"]:
        raise SystemExit(f"Kotodama baseline {name} compiler mismatch")
    if query_bench:
        return [str(fixture) if arg.endswith(".rs") else arg for arg in args]
    return [*args, warning]


if __name__ == "__main__":
    if len(sys.argv) == 4 and sys.argv[1] == "--prepare-query-fixture":
        prepare_query_fixture(Path(sys.argv[2]), Path(sys.argv[3]))
        sys.exit(0)
    if len(sys.argv) == 4 and sys.argv[1] in {"--record-query-artifact", "--verify-measured-query"}:
        verify_query_benchmark(
            Path(sys.argv[2]), Path(sys.argv[3]), measured=sys.argv[1] == "--verify-measured-query"
        )
        sys.exit(0)
    compiler, *arguments = sys.argv[1:]
    os.execvp(compiler, [compiler, *compiler_args(compiler, arguments)])
