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

GROUPS = ("core", "torii", "other")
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
    archives = {}
    for group in group_names(suites):
        selected = [binary for binary in order if suites[binary]["group"] == group]
        selector = " | ".join(f"binary_id(={binary})" for binary in selected)
        path = OUTPUT / f"{group}.tar.zst"
        subprocess.run(["cargo", "nextest", "archive", "--profile", "default", *args,
                        "--filterset", selector, "--archive-file", str(path)], check=True)
        archives[group] = digest(path)
        print(f"{group}: {len(selected)} whole harnesses, {path.stat().st_size:,} archived bytes", flush=True)
    save(OUTPUT / "complete.json", {"source": source, "packages": packages, "order": order,
                                     "suites": suites, "archives": archives})


def run_harness(binary: str, suite: dict) -> dict:
    executable = Path(suite["path"])
    if digest(executable) != suite["sha256"]:
        raise ValueError(f"wrong executable for {binary}")
    env = {**os.environ, **suite["env"]}
    cases = {}
    summary = None
    duplicate = False
    result_line = re.compile(r"^test (.+?) \.\.\. (ok|ignored(?:,.*)?|FAILED)$")
    summary_line = re.compile(r"^test result: ok\. (\d+) passed; (\d+) failed; (\d+) ignored; "
                              r"(\d+) measured; (\d+) filtered out;")
    with subprocess.Popen([str(executable)], cwd=suite["cwd"], env=env,
                          stdout=subprocess.PIPE, text=True, errors="replace", bufsize=1) as process:
        for line in process.stdout:
            print(line, end="", flush=True)
            if match := result_line.fullmatch(line.rstrip("\r\n")):
                name, outcome = match.groups()
                # Stable libtest adds this display annotation; nextest lists the Rust test name.
                if name not in suite["cases"]:
                    name = name.removesuffix(" - should panic")
                duplicate |= name in cases
                cases[name] = outcome.split(",", 1)[0]
            elif match := summary_line.match(line):
                duplicate |= summary is not None
                summary = tuple(map(int, match.groups()))
        status = process.wait()
    expected = suite["cases"]
    ignored = sum(value == "ignored" for value in expected.values())
    if status or duplicate or cases != expected or summary != (len(expected) - ignored, 0, ignored, 0, 0):
        raise ValueError(f"failed or incomplete original test harness: {binary} (exit {status}, summary {summary})")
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


def run_group(group: str, directory: Path, receipt: Path) -> None:
    source = directory / "complete.json"
    manifest = load(source)
    check_manifest(manifest)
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
            results.append(run_harness(binary, manifest["suites"][binary]))
        except (ValueError, OSError) as error:
            print(error, file=sys.stderr, flush=True)
            failures.append(binary)
    if failures:
        raise ValueError(f"failed native test harnesses: {', '.join(failures)}")
    receipt.parent.mkdir(parents=True, exist_ok=True)
    save(receipt, {"group": group, "complete": digest(source), "results": results})


def verify(directory: Path) -> None:
    path = directory / "complete.json"
    manifest = load(path)
    check_manifest(manifest)
    groups = group_names(manifest["suites"])
    if {p.name for p in directory.glob("receipt-*.json")} != {f"receipt-{g}.json" for g in groups}:
        raise ValueError("missing or unexpected native worker receipts")
    for group in groups:
        receipt = load(directory / f"receipt-{group}.json")
        expected = [{"binary": binary, "sha256": manifest["suites"][binary]["sha256"],
                     "cases": manifest["suites"][binary]["cases"]}
                    for binary in manifest["order"] if manifest["suites"][binary]["group"] == group]
        if receipt != {"group": group, "complete": digest(path), "results": expected}:
            raise ValueError(f"missing, extra, duplicate or unsuccessful coverage for {group}")
    print(f"Verified {len(manifest['order'])} original Cargo test harnesses")


if __name__ == "__main__":
    if sys.argv[1:2] == ["--capture"]:
        capture(Path(sys.argv[2]), sys.argv[3:])
        sys.exit(0)
    parser = argparse.ArgumentParser(description=__doc__)
    action = parser.add_mutually_exclusive_group(required=True)
    action.add_argument("--build", action="store_true")
    action.add_argument("--plan", type=Path)
    action.add_argument("--run", choices=GROUPS)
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
        print("matrix=" + json.dumps({"include": [{"group": g} for g in group_names(manifest["suites"])]}))
    elif options.run:
        if not options.receipt:
            parser.error("--run requires --receipt")
        run_group(options.run, options.input, options.receipt)
    else:
        verify(options.verify)
