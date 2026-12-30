#!/usr/bin/env python3
"""Build authenticated query and full-image erasure benchmarks."""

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


def _artifact_identity(
    root: Path, target_dir: Path, fixture: Path, messages: Path, *, name: str,
    source: Path, features: set[str],
) -> dict[str, object]:
    """Bind the Cargo executable and its sole rustc source to the same measurement."""
    from check_kotodama_perf import _sha256_regular_file

    records = []
    with messages.open(encoding="utf-8") as stream:
        for line in stream:
            record = json.loads(line)
            if record.get("reason") == "build-finished":
                if record.get("success") is not True:
                    raise SystemExit("unsuccessful Cargo benchmark build")
                break
            records.append(record)
        else:
            raise SystemExit("missing successful Cargo build result")
    matches = [
        record for record in records
        if record.get("reason") == "compiler-artifact"
        and record["target"]["name"] == name
        and record["target"]["kind"] == ["bench"]
    ]
    if len(matches) != 1:
        raise SystemExit(f"expected exactly one Cargo {name} bench artifact")
    artifact = matches[0]
    package = root / source.parents[1]
    if (
        artifact.get("fresh") is not False
        or artifact.get("manifest_path") != str(package / "Cargo.toml")
        or artifact["target"].get("src_path") != str(root / source)
        or artifact["target"].get("crate_types") != ["bin"]
        or not features.issubset(artifact["features"])
        or artifact.get("executable") is None
        or artifact["filenames"] != [artifact["executable"]]
    ):
        raise SystemExit("stale or mismatched frozen benchmark artifact")
    binary = Path(artifact["executable"])
    if (
        binary.parent != target_dir.resolve(strict=True) / "release/deps"
        or re.fullmatch(rf"{name}-[0-9a-f]{{16}}", binary.name) is None
        or binary.resolve(strict=True) != binary
        or not os.access(binary, os.X_OK)
    ):
        raise SystemExit("incorrect frozen benchmark executable path")
    dep_info = binary.with_suffix(".d")
    dep_hash = _sha256_regular_file(dep_info, "frozen benchmark compiler dep-info")
    # The authenticated benchmark source contains no module or include files.
    # rustc escapes spaces in Make prerequisites, but prints the target verbatim.
    prerequisite = str(fixture).replace(" ", r"\ ")
    rule = f"{binary}: {prerequisite}"
    executable_rules = [line for line in dep_info.read_text().splitlines()
                        if line.startswith(f"{binary}:")]
    if executable_rules != [rule]:
        raise SystemExit("benchmark executable dep-info does not name the exact fixture")
    return {
        "package_id": artifact["package_id"],
        "features": artifact["features"],
        "profile": artifact["profile"],
        "executable": str(binary),
        "executable_sha256": _sha256_regular_file(binary, "frozen benchmark executable"),
        "dep_info_sha256": dep_hash,
    }


ERASURE_SOURCE = Path("crates/ivm/benches/bench_kotodama.rs")
ERASURE_TELEMETRY_SOURCE = Path("crates/iroha_telemetry_derive/src/lib.rs")
ERASURE_TELEMETRY_SHA256 = "7dd5c888769da8a3a64a9ae60158c24082650a33c21e4334df76c43a24ac7ae3"
ERASURE_TELEMETRY_MANIFEST_SHA256 = "4b7b6c5a26a7d372ec555b47fde0cf15fe4aa07255d5f34861218fe199c0d360"


def erasure_fixture(root: Path, path: Path, *, create: bool = False) -> None:
    """Create or verify the pinned IVM benchmark outside its historical checkout."""
    from check_kotodama_perf import validate_erasure_baseline_provenance

    if not path.is_absolute() or path.resolve() != path or path.is_relative_to(root.resolve()):
        raise SystemExit("expected an absolute erasure fixture outside the checkout")
    data = validate_erasure_baseline_provenance(root)
    if create:
        with path.open("xb") as stream:
            stream.write(data)
    elif not path.is_file() or path.read_bytes() != data:
        raise SystemExit("effective erasure fixture mismatch")


def erasure_benchmark_artifact(messages: Path) -> dict[str, object]:
    """Identify both source forms and the executable used for the September comparison."""
    from check_kotodama_perf import (
        ERASURE_BASELINE_SHA, ERASURE_BASELINE_CARGO_LOCK_SHA256,
        ERASURE_ORIGINAL_BENCH_SHA256, ERASURE_EFFECTIVE_BENCH_SHA256,
    )

    root = Path(os.environ["KOTODAMA_BASELINE_ROOT"]).resolve(strict=True)
    fixture = Path(os.environ["KOTODAMA_ERASURE_BENCH_FIXTURE"])
    erasure_fixture(root, fixture)
    artifact = _artifact_identity(
        root, Path(os.environ["CARGO_TARGET_DIR"]), fixture, messages, name="bench_kotodama",
        source=ERASURE_SOURCE, features={"default", "metal"},
    )
    if set(artifact["features"]) != {"default", "metal"} or artifact["profile"] != {
        "opt_level": "3", "debug_assertions": False, "overflow_checks": False,
        "debuginfo": 0, "test": True,
    }:
        raise SystemExit("historical IVM features or benchmark profile differ from the verified reference")
    return {
        "revision": ERASURE_BASELINE_SHA,
        "cargo_lock_sha256": ERASURE_BASELINE_CARGO_LOCK_SHA256,
        "original_input_sha256": ERASURE_ORIGINAL_BENCH_SHA256,
        "compiled_input_sha256": ERASURE_EFFECTIVE_BENCH_SHA256,
        **artifact,
    }


def measure_erasure_benchmark(messages: Path, receipt: Path) -> None:
    """Measure the verified historical IVM executable once and bind its identity."""
    root = Path(os.environ["KOTODAMA_BASELINE_ROOT"]).resolve(strict=True)
    record = erasure_benchmark_artifact(messages)
    pattern = "^kotodama_runtime_phase_(dirty_reset|execute_prepared)$"
    # A second Cargo invocation may rebuild the substituted compiler input.
    # Match Cargo's package directory and Criterion benchmark mode directly.
    subprocess.run(
        [record["executable"], pattern, "--save-baseline", "erasure-base", "--bench"],
        cwd=root / ERASURE_SOURCE.parents[1],
        check=True,
    )
    if erasure_benchmark_artifact(messages) != record:
        raise SystemExit("frozen benchmark artifact changed during measurement")
    with receipt.open("x", encoding="utf-8") as output:
        json.dump(record, output, sort_keys=True, indent=2)
        output.write("\n")


def erasure_compiler_args(rustc: str, args: list[str], fixture: Path) -> list[str]:
    """Compile the September graph with its exact fixture and telemetry lint adjustment."""
    from check_kotodama_perf import _sha256_regular_file

    if "KOTODAMA_BASELINE_QUERY_FIXTURE" in os.environ:
        raise SystemExit("unexpected query fixture for the erasure comparison")
    options = set(zip(args, args[1:]))
    bench = ("--crate-name", "bench_kotodama") in options
    telemetry = {("--crate-name", "iroha_telemetry_derive"), ("--crate-type", "proc-macro")} <= options
    if not bench and not telemetry:
        return args

    root = Path(os.environ["KOTODAMA_BASELINE_ROOT"]).resolve(strict=True)
    source = root / (ERASURE_SOURCE if bench else ERASURE_TELEMETRY_SOURCE)
    package = source.parents[1]
    inputs = [Path(arg).resolve() for arg in args if arg.endswith(".rs")]
    if (inputs != [source] or Path(os.environ["CARGO_MANIFEST_DIR"]).resolve() != package
            or (bench and ("--cfg", "test") not in options)):
        raise SystemExit("unexpected historical IVM compiler input")
    if subprocess.check_output([rustc, "--version"], text=True).split()[:2] != ["rustc", "1.99.1"]:
        raise SystemExit("unexpected historical IVM compiler version")
    erasure_fixture(root, fixture)
    if bench:
        return [str(fixture) if arg.endswith(".rs") else arg for arg in args]
    if (_sha256_regular_file(source, "historical telemetry macro") != ERASURE_TELEMETRY_SHA256
            or _sha256_regular_file(package / "Cargo.toml", "historical telemetry manifest")
            != ERASURE_TELEMETRY_MANIFEST_SHA256):
        raise SystemExit("unexpected historical telemetry macro or manifest")
    return [*args, WARNINGS["iroha_telemetry_derive", "proc-macro"]]


def compiler_args(rustc: str, args: list[str]) -> list[str]:
    """Apply the adjustment for the authenticated package, source and compiler."""
    options = list(zip(args, args[1:]))
    erasure = os.environ.get("KOTODAMA_ERASURE_BENCH_FIXTURE")
    if erasure is not None:
        return erasure_compiler_args(rustc, args, Path(erasure))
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
    if len(sys.argv) == 4 and sys.argv[1] == "--prepare-erasure-fixture":
        erasure_fixture(Path(sys.argv[2]), Path(sys.argv[3]), create=True)
        sys.exit(0)
    if len(sys.argv) == 4 and sys.argv[1] == "--measure-erasure-artifact":
        measure_erasure_benchmark(Path(sys.argv[2]), Path(sys.argv[3]))
        sys.exit(0)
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
