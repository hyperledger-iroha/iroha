#!/usr/bin/env python3
"""Build the complete selected node test graph once and run its original Cargo test harnesses."""

from __future__ import annotations

import argparse
import hashlib
import json
import os
from pathlib import Path
import re
import subprocess
import sys
import tempfile

GROUPS = ("core", "torii", "other")
CORE_WORKERS = 6
OUTPUT = Path("target/ci/node")
SCRIPT = Path(__file__).resolve()
RUN_ENV = {"CARGO", "CARGO_MANIFEST_DIR", "CARGO_MANIFEST_PATH", "OUT_DIR", "LD_LIBRARY_PATH",
           "DYLD_FALLBACK_LIBRARY_PATH"}


def digest(path: Path) -> str:
    with path.open("rb") as stream:
        return hashlib.file_digest(stream, "sha256").hexdigest()


def unique_keys(pairs):
    result = {}
    for key, value in pairs:
        if key in result:
            raise ValueError(f"duplicate JSON key: {key}")
        result[key] = value
    return result


def load(path: Path):
    return json.loads(path.read_text(), object_pairs_hook=unique_keys)


def save(path: Path, data) -> None:
    path.write_text(json.dumps(data, sort_keys=True) + "\n")


def identity() -> dict:
    def output(*args):
        return subprocess.check_output(args, text=True).strip()

    return {"commit": output("git", "rev-parse", "HEAD"), "tree": output("git", "rev-parse", "HEAD^{tree}"),
            "lock": digest(Path("Cargo.lock")), "root": str(Path.cwd()), "rustc": output("rustc", "-vV")}


def owner(binary: str, package: str, kind: str) -> str:
    if package == "iroha_core" and kind == "lib":
        if binary != "iroha_core":
            raise ValueError(f"unexpected Core library identity {binary}")
        return "core"
    return "torii" if package == "iroha_torii" else "other"


def inventory(data: dict, packages: list[str]) -> dict:
    result = {}
    count = 0
    for binary, suite in data["rust-suites"].items():
        package = suite["package-name"]
        if suite["status"] != "listed" or suite["binary-id"] != binary or package not in packages:
            raise ValueError(f"unexpected suite {binary} from {package}")
        cases = {}
        for name, case in suite["testcases"].items():
            ignored = case["ignored"]
            expected = {"status": "mismatch", "reason": "ignored"} if ignored else {"status": "matches"}
            if type(ignored) is not bool or case["kind"] != "test" or case["filter-match"] != expected:
                raise ValueError(f"unexpected test selection for {binary}::{name}")
            cases[name] = "ignored" if ignored else "ok"
        count += len(cases)
        generated = data["rust-build-meta"]["build-script-info"].get(suite["package-id"], {}).get("envs", {})
        result[binary] = {"package": package, "kind": suite["kind"], "group": owner(binary, package, suite["kind"]),
                          "cwd": suite["cwd"], "path": suite["binary-path"], "build_env": generated, "cases": cases}
    if not result or count != data["test-count"]:
        raise ValueError("incomplete native test inventory")
    return result


def capture(record: Path, args: list[str]) -> None:
    if len(args) != 1 or not Path(args[0]).is_absolute():
        raise ValueError(f"expected an unfiltered native Cargo test invocation, got {args!r}")
    generated = load(record.with_suffix(".env.json"))[args[0]]
    env = {key: value for key, value in os.environ.items() if key in RUN_ENV or key in generated
           or key.startswith(("CARGO_PKG_", "CARGO_BIN_EXE_"))}
    if any(env.get(key) != value for key, value in generated.items()):
        raise ValueError(f"Cargo build-script environment differs for {args[0]}")
    with record.open("a", encoding="utf-8") as stream:
        print(json.dumps({"path": args[0], "cwd": os.getcwd(), "env": env}), file=stream)


def group_names(suites: dict) -> list[str]:
    return [group for group in GROUPS if any(s["group"] == group for s in suites.values())]


def worker_plan(suites: dict) -> dict[str, tuple[str, dict | None]]:
    """Map each worker to its archive and, only for the Core library, exact cases."""
    plan = {}
    for group in group_names(suites):
        if group != "core":
            plan[group] = (group, None)
            continue
        cases = suites["iroha_core"]["cases"]
        # Distribute adjacent expensive fixtures. Place runnable names first so
        # each worker runs tests even if a module contains many ignored cases.
        count = min(CORE_WORKERS, sum(value == "ok" for value in cases.values()))
        if count < 2:
            plan[group] = (group, None)
            continue
        names = sorted(cases, key=lambda name: (cases[name] == "ignored", name))
        for index in range(count):
            selected = {name: cases[name] for name in names[index::count]}
            plan[f"core-{index + 1}"] = (group, selected)
    return plan


def nextest_list(args: list[str], packages: list[str]) -> dict:
    data = subprocess.check_output(["cargo", "nextest", "list", "--profile", "default",
                                    "--ignore-default-filter", "--message-format", "json", *args])
    return inventory(json.loads(data, object_pairs_hook=unique_keys), packages)


def bind_invocations(suites: dict, launches: list[dict]) -> list[str]:
    paths = {s["path"]: binary for binary, s in suites.items()}
    if len(paths) != len(suites):
        raise ValueError("multiple test suites claim the same executable")
    order = []
    for launch in launches:
        binary = paths.get(launch["path"])
        if binary is None or binary in order or suites[binary]["cwd"] != launch["cwd"]:
            raise ValueError(f"unexpected, duplicate or relocated Cargo test invocation: {launch['path']}")
        if suites[binary]["package"] != launch["env"]["CARGO_PKG_NAME"]:
            raise ValueError(f"Cargo package identity mismatch for {binary}")
        suites[binary]["env"] = launch["env"]
        suites[binary]["sha256"] = digest(Path(launch["path"]))
        order.append(binary)
    if set(order) != set(suites):
        raise ValueError("missing native Cargo test invocations")
    return order


def sample_archive_args(suites: dict) -> list[str]:
    """Carry the exact nested IVM fixtures that nextest's shallow OUT_DIR copy omits."""
    if "iroha_test_samples" not in suites:
        return []
    out_dir = Path(suites["iroha_test_samples"]["env"]["OUT_DIR"])
    ivm = (out_dir / "ivm").resolve(strict=True).relative_to(Path.cwd() / "target")
    config = OUTPUT / "ivm-samples.toml"
    config.write_text(
        '[[profile.default.archive.include]]\n'
        f'path = {json.dumps(ivm.as_posix())}\n'
        'relative-to = "target"\ndepth = 2\non-missing = "error"\n'
    )
    return ["--tool-config-file", f"iroha:{config.resolve()}"]


def build(packages: list[str]) -> None:
    sys.path.insert(0, str(SCRIPT.parents[1] / "scripts"))
    from rust_ci import commands_for_checks

    if not all(packages) or len(set(packages)) != len(packages):
        raise ValueError("expected unique nonempty node packages")
    command, = commands_for_checks(packages, ["test"])
    if command[:4] != ["cargo", "test", "--locked", "--no-fail-fast"]:
        raise ValueError("unexpected Cargo test command")
    source = identity()
    args = ["--locked", *command[4:]]
    OUTPUT.mkdir(parents=True, exist_ok=True)
    subprocess.run([*command, "--doc"], check=True)
    suites = nextest_list(args, packages)
    # Cargo's native test runner supplies the real executable, package cwd and Cargo-created
    # environment. --tests excludes Rustdoc, whose real tests ran above without any runner.
    log = (OUTPUT / "cargo-invocations.jsonl").resolve()
    log.write_text("")
    save(log.with_suffix(".env.json"), {suite["path"]: suite["build_env"] for suite in suites.values()})
    host = next(line.removeprefix("host: ") for line in source["rustc"].splitlines() if line.startswith("host: "))
    runner = json.dumps([sys.executable, "-I", "-S", str(SCRIPT), "--capture", str(log)])
    subprocess.run([*command, "--tests", "--config", f"target.{host}.runner={runner}"], check=True)
    order = bind_invocations(suites, [json.loads(line) for line in log.read_text().splitlines()])
    # Other groups can consume the same compiled sample paths through a dependency.
    sample_args = sample_archive_args(suites)
    archives = {}
    for group in group_names(suites):
        selected = [binary for binary in order if suites[binary]["group"] == group]
        selector = " | ".join(f"binary_id(={binary})" for binary in selected)
        path = OUTPUT / f"{group}.tar.zst"
        subprocess.run(["cargo", "nextest", "archive", "--profile", "default", *sample_args, *args,
                        "--filterset", selector, "--archive-file", str(path)], check=True)
        archives[group] = digest(path)
        print(f"{group}: {len(selected)} whole harnesses, {path.stat().st_size:,} archived bytes", flush=True)
    save(OUTPUT / "complete.json", {"source": source, "packages": packages, "order": order,
                                     "suites": suites, "archives": archives})


def native_case_results(path: Path, expected: dict) -> dict:
    """Read libtest's private result file, independent of concurrent node stdout."""
    ignored_names = {name for name, outcome in expected.items() if outcome == "ignored"}
    cases = {}
    for line in path.read_text().splitlines():
        outcome, separator, name = line.partition(" ")
        if outcome == "ignored:":
            # Rust writes the reason verbatim before the final test name.
            matches = [test for test in ignored_names if name.endswith(" " + test)]
            if len(matches) != 1:
                raise ValueError(f"unexpected ignored libtest record: {line}")
            name, = matches
            outcome = "ignored"
        if not separator or outcome not in ("ok", "ignored") or name in cases:
            raise ValueError(f"invalid or duplicate libtest record: {line}")
        cases[name] = outcome
    return cases


# Snapshot replay authenticates an entire prefix within the node's real deadline.
# Run it alone on its assigned worker so other Core tests cannot starve the replay.
ELECTION_REPLAY = (
    "sumeragi::pq_beacon::tests::rotation::snapshot::"
    "a_restart_continues_past_a_snapshot_that_cannot_apply_the_next_election"
)


def run_harness(binary: str, suite: dict, selected: dict | None = None) -> dict:
    """Run the original executable and account for every assigned case once."""
    if binary != "iroha_core" or selected is None or ELECTION_REPLAY not in selected or len(selected) == 1:
        return run_batch(binary, suite, selected)
    rest = dict(selected)
    replay = {ELECTION_REPLAY: rest.pop(ELECTION_REPLAY)}
    result = run_batch(binary, suite, replay)
    other = run_batch(binary, suite, rest)
    result["cases"].update(other["cases"])
    if result["cases"] != selected:
        raise ValueError(f"incomplete isolated Core results: {binary}")
    return result


def run_batch(binary: str, suite: dict, selected: dict | None) -> dict:
    executable = Path(suite["path"])
    if digest(executable) != suite["sha256"]:
        raise ValueError(f"wrong executable for {binary}")
    env = {**os.environ, **suite["env"]}
    expected = suite["cases"] if selected is None else selected
    filters = [] if selected is None else ["--exact", *expected]
    ignored = sum(value == "ignored" for value in expected.values())
    expected_summary = (len(expected) - ignored, 0, ignored, 0, len(suite["cases"]) - len(expected))
    # The pinned libtest writes the heading, verdict, and complete count tuple
    # separately. Concurrent stdout writers can add text between these chunks.
    marker = "test result: "
    tokens = re.compile(r"test result: |ok|FAILED|\. (\d+) passed; (\d+) failed; (\d+) ignored; "
                        r"(\d+) measured; (\d+) filtered out")
    markers = count_tuples = 0
    saw_ok = saw_failure = False
    counts = None
    with tempfile.TemporaryDirectory() as directory:
        # The pinned stable libtest writes one result per test here. Iroha's logger
        # also writes to stdout and can interleave with libtest's pretty formatter.
        logfile = Path(directory) / "libtest.log"
        with subprocess.Popen([str(executable), "--logfile", str(logfile), *filters],
                              cwd=suite["cwd"], env=env,
                              stdout=subprocess.PIPE, text=True, errors="replace", bufsize=1) as process:
            for line in process.stdout:
                # A real Log instruction can emit a multi-MiB message on one
                # line. Bound only its console preview. Libtest may interleave
                # a verdict with that line, so always parse the original below.
                display = line
                if len(line) > 16_384 and "log_isi" in line:
                    omitted = len(line) - 8192
                    display = f"{line[:4096]} ... [{omitted} characters omitted] ... {line[-4096:]}"
                print(display, end="", flush=True)
                if not markers and marker not in line:
                    continue
                for token in tokens.finditer(line):
                    value = token[0]
                    if value == marker:
                        markers += 1
                    elif not markers:
                        continue
                    elif token[1] is not None:
                        count_tuples += 1
                        counts = tuple(map(int, token.groups()))
                    elif not count_tuples:
                        saw_ok |= value == "ok"
                        saw_failure |= value == "FAILED"
            status = process.wait()
        if (status or markers != 1 or count_tuples != 1 or not saw_ok or saw_failure
                or counts != expected_summary or not logfile.is_file()):
            raise ValueError(f"failed or incomplete original test harness: {binary} (exit {status}, counts {counts})")
        cases = native_case_results(logfile, expected)
    if cases != expected:
        raise ValueError(f"native test results differ from the planned inventory: {binary}")
    return {"binary": binary, "sha256": suite["sha256"], "cases": cases}


def check_manifest(manifest: dict) -> None:
    suites = manifest["suites"]
    for binary, suite in suites.items():
        if (suite["package"] not in manifest["packages"] or suite["group"] != owner(binary, suite["package"], suite["kind"])
                or suite["env"].get("CARGO_PKG_NAME") != suite["package"]
                or any(key not in RUN_ENV and key not in suite["build_env"]
                       and not key.startswith(("CARGO_PKG_", "CARGO_BIN_EXE_")) for key in suite["env"])
                or any(suite["env"].get(key) != value for key, value in suite["build_env"].items())
                or set(suite["cases"].values()) - {"ok", "ignored"}
                or not re.fullmatch(r"[0-9a-f]{64}", suite["sha256"])):
            raise ValueError(f"invalid planned test harness: {binary}")
    if (not suites or len(manifest["order"]) != len(suites) or set(manifest["order"]) != set(suites)
            or set(manifest["archives"]) != set(group_names(suites))
            or any(s["group"] not in GROUPS for s in suites.values())):
        raise ValueError("invalid harness plan")


def run_group(worker: str, directory: Path, receipt: Path) -> None:
    source = directory / "complete.json"
    manifest = load(source)
    check_manifest(manifest)
    plan = worker_plan(manifest["suites"])
    if worker not in plan:
        raise ValueError(f"unexpected native worker: {worker}")
    group, cases = plan[worker]
    path = directory / f"{group}.tar.zst"
    if manifest["source"] != identity() or digest(path) != manifest["archives"].get(group):
        raise ValueError("wrong source, workspace, toolchain or test archive")
    selected = [binary for binary in manifest["order"] if manifest["suites"][binary]["group"] == group]
    # Compile-time CARGO_BIN_EXE_* paths in Kagami/Torii require extraction at the original
    # absolute target path. The archive also carries Cargo's linked libraries and build outputs.
    if any((Path("target") / build_input).exists() for build_input in ("debug", "nextest")):
        raise ValueError("expected a fresh worker target for executable and helper provenance")
    actual = nextest_list(["--archive-file", str(path), "--workspace-remap", str(Path.cwd()),
                           "--extract-to", str(Path.cwd()), "--extract-overwrite"], manifest["packages"])
    if set(actual) != set(selected):
        raise ValueError("archive has missing or extra native harnesses")
    for binary, observed in actual.items():
        expected = manifest["suites"][binary]
        if any(expected[key] != value for key, value in observed.items()):
            raise ValueError(f"archive inventory differs for {binary}")
    results, failures = [], []
    for binary in selected:
        try:
            results.append(run_harness(binary, manifest["suites"][binary], cases))
        except (ValueError, OSError) as error:
            print(error, file=sys.stderr, flush=True)
            failures.append(binary)
    if failures:
        raise ValueError(f"failed native test harnesses: {', '.join(failures)}")
    receipt.parent.mkdir(parents=True, exist_ok=True)
    save(receipt, {"group": worker, "complete": digest(source), "results": results})


def verify(directory: Path) -> None:
    path = directory / "complete.json"
    manifest = load(path)
    check_manifest(manifest)
    plan = worker_plan(manifest["suites"])
    if {p.name for p in directory.glob("receipt-*.json")} != {f"receipt-{worker}.json" for worker in plan}:
        raise ValueError("missing or unexpected native worker receipts")
    complete = digest(path)
    covered = {}
    for worker, (group, cases) in plan.items():
        receipt = load(directory / f"receipt-{worker}.json")
        expected = [{"binary": binary, "sha256": manifest["suites"][binary]["sha256"],
                     "cases": manifest["suites"][binary]["cases"] if cases is None else cases}
                    for binary in manifest["order"] if manifest["suites"][binary]["group"] == group]
        if receipt != {"group": worker, "complete": complete, "results": expected}:
            raise ValueError(f"missing, extra, duplicate or unsuccessful coverage for {worker}")
        # Also compare the union with the unsplit inventory independently of
        # the partition algorithm. Empty binaries still require a receipt.
        for result in receipt["results"]:
            seen = covered.setdefault(result["binary"], {})
            if seen.keys() & result["cases"].keys():
                raise ValueError(f"duplicate native test coverage for {worker}")
            seen.update(result["cases"])
    if covered != {binary: suite["cases"] for binary, suite in manifest["suites"].items()}:
        raise ValueError("incomplete native test coverage")
    print(f"Verified {len(manifest['order'])} original Cargo test harnesses")


if __name__ == "__main__":
    if sys.argv[1:2] == ["--capture"]:
        capture(Path(sys.argv[2]), sys.argv[3:])
        sys.exit(0)
    parser = argparse.ArgumentParser(description=__doc__)
    action = parser.add_mutually_exclusive_group(required=True)
    action.add_argument("--build", action="store_true")
    action.add_argument("--plan", type=Path)
    action.add_argument("--run", metavar="WORKER")
    action.add_argument("--verify", type=Path)
    parser.add_argument("--packages")
    parser.add_argument("--input", type=Path, default=OUTPUT)
    parser.add_argument("--receipt", type=Path)
    options = parser.parse_args()
    if options.build:
        if not options.packages:
            parser.error("--build requires --packages")
        build(options.packages.split(","))
    elif options.plan:
        manifest = load(options.plan)
        check_manifest(manifest)
        plan = worker_plan(manifest["suites"])
        print("matrix=" + json.dumps({"include": [{"group": g, "worker": w} for w, (g, _) in plan.items()]}))
    elif options.run:
        if not options.receipt:
            parser.error("--run requires --receipt")
        run_group(options.run, options.input, options.receipt)
    else:
        verify(options.verify)
