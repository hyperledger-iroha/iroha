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


CORE_SOURCE = Path("crates/iroha_core/src")
DECODER = Path("smartcontracts/isi/query/fast_iter_decode.rs")
ORIGINAL_DECODER_SHA256 = "d61fadc844838eb991607eab663b7a21489d0f68ae0a370b423d06ed8f35710a"
EFFECTIVE_DECODER_SHA256 = "cb9615d722c551a295186efb139e70a11ffe7b711701f871cc01e05279e421ba"
ORIGINAL_GUARD = b"""    // `decode_adaptive` pads undersized archives in an owned buffer. Reject
    // before that branch so every allocation belongs to the measured scope.
    if bytes.len() < norito::core::archived_payload_size::<T>() {
        return Err(Error::Conversion(
            "iterable query component is shorter than its archived layout".to_owned(),
        ));
    }
"""
MEASURED_GUARD = b"""    // Charge the backing storage that decode_adaptive allocates for compact
    // values. Decode and check the original logical bytes below.
    let minimum = norito::core::archived_payload_size::<T>();
    if !bytes.is_empty() && bytes.len() < minimum {
        norito::core::reserve_decode_allocation(minimum).map_err(|_| Error::CapacityLimit)?;
    }
"""


def query_core_source(root: Path, fixture: Path, *, create: bool) -> Path:
    """Mirror only the pinned core source tree, changing one verified decoder guard."""
    mirror = fixture.with_suffix(".core")
    if not mirror.is_absolute() or mirror.resolve() != mirror or mirror.is_relative_to(root):
        raise SystemExit("expected a regular query core directory outside the checkout")
    # Cargo may retry a failed compile. A previously created tree must still
    # match every input before it can be used again.
    create = create and not mirror.exists()
    if create:
        mirror.mkdir(mode=0o700)
    tracked = subprocess.check_output(
        ["git", "-C", str(root), "ls-files", "-z", "--", str(CORE_SOURCE)]
    )
    paths = {Path(os.fsdecode(path)).relative_to(CORE_SOURCE) for path in tracked.split(b"\0") if path}
    if not {DECODER, Path("lib.rs")} <= paths:
        raise SystemExit("incomplete frozen query core source tree")
    for path in paths:
        source = root / CORE_SOURCE / path
        if source.is_symlink() or not source.is_file():
            raise SystemExit(f"expected regular frozen core source: {path}")
        content = source.read_bytes()
        if path == DECODER:
            if (hashlib.sha256(content).hexdigest() != ORIGINAL_DECODER_SHA256
                    or content.count(ORIGINAL_GUARD) != 1):
                raise SystemExit("original query decoder mismatch")
            content = content.replace(ORIGINAL_GUARD, MEASURED_GUARD, 1)
            if hashlib.sha256(content).hexdigest() != EFFECTIVE_DECODER_SHA256:
                raise SystemExit("effective query decoder mismatch")
        target = mirror / path
        if create:
            target.parent.mkdir(parents=True, exist_ok=True)
            with target.open("xb") as output:
                output.write(content)
        elif target.resolve() != target or not target.is_file() or target.read_bytes() != content:
            raise SystemExit(f"frozen query core input drift: {path}")
    if any(path.is_symlink() or (not path.is_dir() and path.relative_to(mirror) not in paths)
           for path in mirror.rglob("*")):
        raise SystemExit("unexpected frozen query core input")
    return mirror / "lib.rs"


def query_library_identity(records: list[dict], root: Path, fixture: Path,
                           deps: Path) -> dict[str, str]:
    """Require the measured library's dep-info to include the adjusted decoder."""
    from check_kotodama_perf import _sha256_regular_file

    libraries = [
        record for record in records
        if record.get("reason") == "compiler-artifact"
        and record["target"]["name"] == "iroha_core"
        and record["target"]["kind"] == ["lib"]
        and record["target"]["src_path"] == str(root / CORE_SOURCE / "lib.rs")
        and record.get("manifest_path") == str(root / CORE_SOURCE.parent / "Cargo.toml")
        and {"bench", "iroha-core-tests"}.issubset(record["features"])
    ]
    if len(libraries) != 1 or libraries[0]["fresh"] is not False:
        raise SystemExit("stale or mismatched frozen query library")
    files = [Path(name) for name in libraries[0]["filenames"] if name.endswith(".rlib")]
    if (len(files) != 1 or files[0].parent != deps
            or not re.fullmatch(r"libiroha_core-[0-9a-f]{16}\.rlib", files[0].name)):
        raise SystemExit("incorrect frozen query library path")
    library = files[0]
    dep_info = deps / (library.stem.removeprefix("lib") + ".d")
    dep_hash = _sha256_regular_file(dep_info, "frozen query library dep-info")
    source = query_core_source(root, fixture, create=False)
    rules = [line for line in dep_info.read_text().splitlines() if line.startswith(f"{library}: ")]
    if len(rules) != 1:
        raise SystemExit("missing unique frozen query library dep-info rule")
    # rustc escapes spaces in Make prerequisites. Compare complete paths, including
    # the crate root and the reviewed module, even for a runner path with spaces.
    inputs = re.split(r"(?<!\\) ", rules[0].removeprefix(f"{library}: "))
    for path in (source, source.parent / DECODER):
        if inputs.count(str(path).replace(" ", r"\ ")) != 1:
            raise SystemExit("query library dep-info missing required compiler input")
    return {
        "library_sha256": _sha256_regular_file(library, "frozen query library"),
        "library_dep_info_sha256": dep_hash,
        "original_decoder_sha256": ORIGINAL_DECODER_SHA256,
        "compiled_decoder_sha256": EFFECTIVE_DECODER_SHA256,
    }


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
    root: Path, target_dir: Path, fixture: Path, messages: Path
) -> dict[str, str]:
    """Identify the newly built Cargo bench and verify its compiler input."""
    from check_kotodama_perf import _sha256_regular_file

    root = root.resolve(strict=True)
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
        artifact.get("fresh") is not False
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
        **query_library_identity(records, root, fixture, binary.parent),
        "executable": str(binary),
        "executable_sha256": _sha256_regular_file(binary, "frozen query executable"),
        "dep_info_sha256": dep_hash,
        "compiled_input_sha256": source_hash,
        "original_input_sha256": ORIGINAL_QUERY_SHA256,
        "permission": "CanReadAllLedgerData",
    }


def measure_query_benchmark(messages: Path, receipt: Path) -> None:
    """Run exactly the verified --no-run artifact and record its unchanged identity."""
    root = Path(os.environ["KOTODAMA_BASELINE_ROOT"])
    target = Path(os.environ["CARGO_TARGET_DIR"])
    fixture = Path(os.environ["KOTODAMA_BASELINE_QUERY_FIXTURE"])
    record = query_benchmark_artifact(root, target, fixture, messages)
    # A second Cargo invocation can rebuild the adjusted core and bench. Use
    # Cargo's package working directory and the --bench flag it would append.
    subprocess.run(
        [record["executable"], "typed_core_query_", "--save-baseline", "base", "--bench"],
        cwd=root / "crates/iroha_core",
        check=True,
    )
    if query_benchmark_artifact(root, target, fixture, messages) != record:
        raise SystemExit("frozen query artifact changed during measurement")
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
    if name == "iroha_core" and all(
        ("--cfg", f'feature="{feature}"') in options for feature in ("bench", "iroha-core-tests")
    ):
        fixture = Path(os.environ["KOTODAMA_BASELINE_QUERY_FIXTURE"])
        source = query_core_source(root, fixture, create=True)
        args = [str(source) if arg.endswith(".rs") else arg for arg in args]
    return [*args, warning]


if __name__ == "__main__":
    if len(sys.argv) == 4 and sys.argv[1] == "--prepare-query-fixture":
        prepare_query_fixture(Path(sys.argv[2]), Path(sys.argv[3]))
        sys.exit(0)
    if len(sys.argv) == 4 and sys.argv[1] == "--measure-query-artifact":
        measure_query_benchmark(Path(sys.argv[2]), Path(sys.argv[3]))
        sys.exit(0)
    compiler, *arguments = sys.argv[1:]
    os.execvp(compiler, [compiler, *compiler_args(compiler, arguments)])
