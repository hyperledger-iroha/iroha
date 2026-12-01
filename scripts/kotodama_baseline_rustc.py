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
ORIGINAL_QUERY_SHA256 = "12ecde82db17d21d9ba90285c1e18b06dc128884de66afff450b1c8633ef3299"
EFFECTIVE_QUERY_SHA256 = "4004cd523080cebe7b37fd1b02cde7981a4a5c7c338329dd0dc08ee6a04413e1"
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


def prepare_query_fixture(root: Path, destination: Path) -> None:
    """Materialize the frozen query bench with the candidate's untimed reader grant."""
    from check_kotodama_perf import (
        BASELINE_SHA, BENCHMARK_SOURCE_PATHS, _git_head, _require_git_paths_clean,
        validate_comparable_timed_bodies,
    )

    if _git_head(root) != BASELINE_SHA or destination.resolve().is_relative_to(root.resolve()):
        raise SystemExit("expected the frozen revision and a fixture outside the checkout")
    _require_git_paths_clean(root, [QUERY_SOURCE])
    source = root / QUERY_SOURCE
    if source.is_symlink() or not source.is_file():
        raise SystemExit("expected the original regular query benchmark source")
    original = source.read_bytes()
    if (
        hashlib.sha256(original).hexdigest() != ORIGINAL_QUERY_SHA256
        or original.count(ORIGINAL_SETUP) != 1
    ):
        raise SystemExit("original query fixture mismatch")
    effective = original.replace(ORIGINAL_SETUP, AUTHORIZED_SETUP, 1)
    if hashlib.sha256(effective).hexdigest() != EFFECTIVE_QUERY_SHA256:
        raise SystemExit("effective query fixture mismatch")
    with destination.open("xb") as output:
        output.write(effective)
    sources = [destination if path == QUERY_SOURCE else root / path for path in BENCHMARK_SOURCE_PATHS]
    validate_comparable_timed_bodies(sources, "authorized baseline fixture")


def query_benchmark_artifact(
    root: Path, target_dir: Path, fixture: Path, messages: Path, *, fresh: bool
) -> dict[str, str]:
    """Identify the newly built Cargo bench and verify its compiler input."""
    from check_kotodama_perf import _sha256_regular_file

    root = root.resolve(strict=True)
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
    if not fixture.is_absolute() or fixture.resolve(strict=True) != fixture:
        raise SystemExit("incorrect effective query fixture path")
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
    source_hash = _sha256_regular_file(fixture, "effective frozen query input")
    if source_hash != EFFECTIVE_QUERY_SHA256:
        raise SystemExit("effective frozen query input digest mismatch")
    return {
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

    if _git_head(root) != BASELINE_SHA:
        raise SystemExit(f"Kotodama baseline {name} revision mismatch")
    _require_git_paths_clean(root, (relative,))
    version = subprocess.check_output([rustc, "--version"], text=True).split()
    if version[:2] != ["rustc", "1.99.1"]:
        raise SystemExit(f"Kotodama baseline {name} compiler mismatch")
    if query_bench:
        from check_kotodama_perf import _sha256_regular_file

        fixture = Path(os.environ["KOTODAMA_BASELINE_QUERY_FIXTURE"])
        if _sha256_regular_file(fixture, "effective baseline query fixture") != EFFECTIVE_QUERY_SHA256:
            raise SystemExit("effective query fixture mismatch at compilation")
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
