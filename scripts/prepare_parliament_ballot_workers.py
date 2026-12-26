#!/usr/bin/env python3
"""Collect fresh canonical ballot evidence on an idle Apple silicon Mac.

Run from the checkout with cached locked dependencies and Xcode installed.
WORKERS must be a fresh path outside the repository. Keep that directory
private. Cargo and the native compiler run serially. No stage overwrites data.

    python3.12 -B scripts/prepare_parliament_ballot_workers.py --workers WORKERS

For separate runs use --stage build, counter, fixtures, capture, check in order.
--stage cold --samples N is independent of instrumented capture and only
requires build and fixtures. A successful diagnostic grants no authority.
"""
from __future__ import annotations

import argparse
import os
from pathlib import Path
import platform
import subprocess
import sys
import tomllib

if __package__:
    from . import (check_parliament_ballot_canonical_resources as probe, check_parliament_ballot_cold as cold,
                   parliament_ballot_site_counts as sites, parliament_ballot_worker_obligations as ledger)
else:
    import check_parliament_ballot_canonical_resources as probe
    import check_parliament_ballot_cold as cold
    import parliament_ballot_site_counts as sites
    import parliament_ballot_worker_obligations as ledger

ROOT = Path(__file__).resolve().parents[1]
WORKER = "canonical_resource_probe"
GENERATOR = "canonical_resource_fixtures"
BALLOT = "iroha_parliament_ballot"
PROOF = "iroha_parliament_ballot_proof"
TARGET = "aarch64-apple-darwin"
COUNTER = "site_counter.dylib"
GATES = ("parliament_ballot_worker_obligations", "check_parliament_ballot_resource_accounting",
         "parliament_ballot_context_owners", "parliament_ballot_diagnostic_accounting")
STAGES = ("build", "counter", "fixtures", "capture", "check")
PYTHON = [sys.executable, "-B"]
require = ledger.require


def idle() -> None:
    """Refuse to start over another build. Inspect executable names only."""
    names = {"cargo", "cargo-clippy", "rustc", "clippy-driver", "clang", "clang++", "cc1", "cc1plus",
             "lean", "lake", "swift", "swiftc", "swift-frontend", "xcodebuild", "gradle", "kotlinc"}
    listing = subprocess.check_output(["ps", "-axo", "comm="], text=True)
    busy = {Path(line.strip()).name for line in listing.splitlines()} & names
    require(not busy, f"build in progress ({', '.join(sorted(busy))}), wait for an idle host")


def run(log: Path, command: list, *, observer: dict | None = None, expected: int = 0) -> Path:
    """Record one exact argv and its exit. Only the native self-test needs an observer."""
    idle()
    env = {k: os.environ[k] for k in ("HOME", "PATH", "TMPDIR", "CARGO_HOME", "RUSTUP_HOME",
                                       "DEVELOPER_DIR") if k in os.environ}
    env.update(CARGO_BUILD_JOBS="1", CARGO_NET_OFFLINE="true", CARGO_TARGET_DIR=str(log.parent / "target"),
               RUSTUP_AUTO_INSTALL="0")
    if observer:
        env.update(observer)
    argv = list(map(str, command))
    print(log.name, flush=True)
    probe.save_json(log.with_suffix(".command.json"), {"argv": argv, "cwd": str(ROOT), "env": env})
    out = log.with_suffix(".out")
    with out.open("xb") as stdout, log.with_suffix(".err").open("xb") as stderr:
        try:
            result = subprocess.run(argv, cwd=ROOT, stdout=stdout, stderr=stderr, env=env, check=False)
        except OSError:
            log.with_suffix(".exit").write_text("launch failed\n")
            raise
    log.with_suffix(".exit").write_text(f"{result.returncode}\n")
    if result.returncode != expected:
        raise subprocess.CalledProcessError(result.returncode, argv)
    return out


def package_roots(tree: str) -> set[Path]:
    """Collect Cargo's local path packages, including patched providers."""
    roots = set()
    for line in tree.splitlines():
        _, sep, tail = line.removesuffix(" (*)").partition(f" ({ROOT}/")
        if sep:
            require(tail.endswith(")"), "malformed local cargo tree entry")
            path = ROOT / tail[:-1]
            require(path.resolve() == path and path.is_relative_to(ROOT), "ambiguous package path")
            roots.add(path)
    require({ROOT / "crates" / name for name in (BALLOT, PROOF, "iroha_zkp_vole",
            "iroha_data_model", "norito")} | {ROOT / "vendor/aes"} <= roots, "incomplete local cargo tree")
    return roots


def source_manifest(packages: set[Path]) -> bytes:
    """Snapshot every local dependency before compilation, including dirty and new source files."""
    inputs = {ROOT / name for name in ("Cargo.lock", "Cargo.toml", "rust-toolchain.toml", ".cargo/config.toml")}
    directories = {ROOT / "crates" / name / "examples" for name in (BALLOT, PROOF)}
    for package in packages:
        inputs.add(package / "Cargo.toml")
        if (package / "build.rs").is_file():
            inputs.add(package / "build.rs")
        directories.update(package / name for name in ("src", "native"))
    for directory in directories:
        inputs.update(path for path in directory.rglob("*") if path.is_file())
    lines = []
    for path in sorted(inputs):
        name = path.relative_to(ROOT).as_posix()
        require(path.resolve() == path and "\n" not in name and "\r" not in name, f"unsafe source path {name}")
        lines.append(f"{probe.digest(path.read_bytes())}  {name}\n")
    return "".join(lines).encode()


def compile_command(mode: str) -> list[str]:
    """Use the actual command accepted by the worker ledger."""
    require(mode in ledger.MODES, "unknown mode")
    command = ledger.BUILD.split()
    require(command[2:4] == ["--jobs", "1"] and command[-2:] == ["--message-format", "json"],
            "expected a serial build with Cargo artifact messages")
    return command + (["--features", "accel"] if mode == "accel" else [])


def artifacts(output: Path, mode: str, packages: set[Path]) -> tuple[list[dict], dict[str, Path]]:
    """Read feature selection and both executable paths from this build's Cargo stream."""
    features, binaries = [], {}
    finished = False
    with output.open() as stream:
        for line in stream:
            event = probe.strict_json(line)
            require(not finished, "Cargo output after build-finished")
            if event["reason"] == "build-finished":
                require(event["success"] is True, "unsuccessful Cargo build")
                finished = True
            if event["reason"] != "compiler-artifact":
                continue
            path = Path(event["manifest_path"])
            manifest = None
            if path.is_relative_to(ROOT):
                require(path.parent in packages and path.name == "Cargo.toml", f"unrecorded dependency {path}")
                manifest = path.relative_to(ROOT).as_posix()
            else:
                require(event["package_id"].startswith("registry+"), "external path or git dependency")
            name = event["target"]["name"]
            features.append({"package": event["package_id"], "manifest": manifest, "target": name,
                             "features": event["features"]})
            if name in (WORKER, GENERATOR):
                require(name not in binaries and event["target"]["kind"] == ["example"] and
                        event["fresh"] is False, f"missing fresh example {name}")
                binaries[name] = Path(event["executable"])
    require(finished and binaries.keys() == {WORKER, GENERATOR}, "incomplete Cargo output")
    ledger.check_features(mode, features)
    return features, binaries


def compiler_identity(root: Path) -> str:
    """Record the installed tools and require the reviewed compiler and target."""
    compiler = run(root / "rustc", ["rustc", "-vV"]).read_text()
    channel = tomllib.loads((ROOT / "rust-toolchain.toml").read_text())["toolchain"]["channel"]
    require({f"host: {TARGET}", f"release: {channel}", f"commit-hash: {ledger.model.RUST_REVISION}"} <=
            set(compiler.splitlines()), "compiler differs from the reviewed Rust target or revision")
    run(root / "cargo", ["cargo", "-Vv"])
    return compiler


def build(root: Path) -> None:
    """Build and retain both examples in each mode before reusing the private target."""
    compiler = compiler_identity(root)
    trees = {}
    for mode in ledger.MODES:
        flags = ["--features", "accel"] if mode == "accel" else []
        tree = run(root / f"tree-{mode}", ["cargo", "tree", "--locked", "-p", BALLOT, "--prefix", "none",
                                           "--format", "{p}", *flags])
        trees[mode] = package_roots(tree.read_text())
    packages = set.union(*trees.values())
    before = source_manifest(packages)
    for mode in ledger.MODES:
        folder = root / mode
        folder.mkdir()
        command = compile_command(mode)
        log = run(root / f"build-{mode}", command)
        features, binaries = artifacts(log, mode, trees[mode])
        require(before == source_manifest(packages), "source changed during build")
        (folder / "source.sha256").write_bytes(before)
        probe.save_json(folder / "features.json", features)
        hashes = {}
        for name, path in binaries.items():
            require(path == root / "target/release/examples" / name and path.resolve() == path,
                    f"unexpected executable path {path}")
            data = path.read_bytes()
            require(data, "empty worker artifact")
            (folder / name).write_bytes(data)
            (folder / name).chmod(0o500)
            hashes[name] = probe.digest(data)
        probe.save_json(folder / "build-record.json", {
            "mode": mode, "build": command, "profile": "release", "compiler": compiler, "target": TARGET,
            "qualification": False, "worker_sha256": hashes[WORKER], "generator_sha256": hashes[GENERATOR],
            "features_sha256": probe.digest((folder / "features.json").read_bytes()),
            "source_manifest_sha256": probe.digest(before), "cargo_output_sha256": probe.digest(log.read_bytes()),
        })


def counter(root: Path) -> None:
    """Compile the observer, then verify all six counters and reject a stale control page."""
    run(root / "clang", ["xcrun", "clang", "--version"])
    clang = ["xcrun", "clang", "-arch", "arm64", "-std=gnu11", "-Wall", "-Wextra", "-Werror", "-O2"]
    source = ROOT / ledger.WORKER
    library, test = root / COUNTER, root / "site_counter_test"
    inputs = {source / name: probe.digest((source / name).read_bytes())
              for name in ("site_counter.c", "site_counter_test.c")}
    require(not library.exists() and not test.exists(), "existing native helper")
    run(root / "compile-counter", [*clang, "-dynamiclib", source / "site_counter.c", "-o", library])
    run(root / "compile-test", [*clang, source / "site_counter_test.c", "-o", test])
    start = int(run(root / "test-address", [test]).read_text(), 16)
    addresses = [start + 4 * i for i in range(sites.SLOTS)]
    page = root / "counter-test.bin"
    page.write_bytes(sites.page(addresses))
    page.chmod(0o600)
    env = {"SITE_COUNTER_FILE": str(page), "DYLD_INSERT_LIBRARIES": str(library)}
    run(root / "counter-test", [test], observer=env)
    found = sites.read_page(page.read_bytes(), addresses)
    require(found == dict.fromkeys(addresses, 9), f"wrong self-test counts: {found}")
    run(root / "reject-stale", [test], observer=env, expected=75)
    require(cold.unchanged(inputs), "native counter source changed during compilation or self-test")
    probe.save_json(root / "counter.json", {"counter_sha256": probe.digest(library.read_bytes()),
                    "source_sha256": probe.digest((source / "site_counter.c").read_bytes()),
                    "test_sha256": probe.digest(test.read_bytes()), "counts": found})


def bound_inputs(root: Path) -> dict[Path, str]:
    """Verify all build inputs again before running local code."""
    originals = {}
    for mode in ledger.MODES:
        folder = root / mode
        record = folder / "build-record.json"
        data = probe.strict_json(record.read_text())
        require(data["mode"] == mode and data["build"] == compile_command(mode) and data["qualification"] is False,
                f"{mode}: build identity changed")
        originals[record] = probe.digest(record.read_bytes())
        originals[folder / WORKER] = data["worker_sha256"]
        originals[folder / GENERATOR] = data["generator_sha256"]
        originals[root / f"build-{mode}.out"] = data["cargo_output_sha256"]
        files = cold.build_inputs(record, data, originals)
        ledger.check_features(mode, probe.strict_json(files["features.json"].decode()))
        require(data["target"] == TARGET and data["profile"] == "release" and
                f"commit-hash: {ledger.model.RUST_REVISION}" in data["compiler"].splitlines(),
                "wrong compiler or profile")
    require(len({originals[root / mode / "source.sha256"] for mode in ledger.MODES}) == 1,
            "worker source inventories differ")
    require(cold.unchanged(originals), "worker, generator or build output changed")
    require(len({originals[root / mode / WORKER] for mode in ledger.MODES}) == len(ledger.MODES),
            "modes use the same worker")
    return originals


def fixtures(root: Path, threads: int) -> None:
    """Mine both members of each public pair once and use identical inputs in both modes."""
    before = bound_inputs(root)
    directory = root / "fixtures"
    directory.mkdir()
    for name in cold.FULL:
        count, variant = name[1:].split("-", 1)
        extra = ["--max-context"] if count == "1000" else []
        run(root / f"mine-{name}", [root / "accel" / GENERATOR, directory / name, count, threads, variant, *extra])
    cold.load_fixtures([directory / name for name in cold.FULL], before)
    require(cold.unchanged(before), "build or fixture inputs changed while mining")
    probe.save_json(root / "fixtures.json", {str(p.relative_to(root)): h for p, h in before.items()
                                             if p.is_relative_to(directory)})


def collect(root: Path, samples: int | None) -> int:
    """Run the cold series or the instrumented ledger campaigns on the same six public cases."""
    originals = bound_inputs(root)
    fresh = {}
    cold.load_fixtures([root / "fixtures" / name for name in cold.FULL], fresh)
    require({str(p.relative_to(root)): h for p, h in fresh.items()} ==
            probe.strict_json((root / "fixtures.json").read_text()), "fixtures changed after mining")
    originals.update(fresh)
    selected = cold.FULL if samples else ledger.FIXTURES
    paths = [arg for name in selected for arg in ("--fixture", root / "fixtures" / name)]
    jobs = []
    for mode in ledger.MODES:
        folder = root / mode
        worker = ["--worker", folder / WORKER]
        common = [*worker, "--build-record", folder / "build-record.json", *paths]
        if samples:
            jobs.append((f"cold-{mode}", ["scripts/check_parliament_ballot_cold.py", *common,
                                          "--samples", samples, "--output", folder / "cold"]))
        else:
            jobs.extend([
                (f"campaign-{mode}", ["scripts/check_parliament_ballot_canonical_resources.py", *common,
                                      "--output", folder / "campaign"]),
                (f"shapes-{mode}", ["scripts/parliament_ballot_worker_shapes.py", *worker,
                                    "--fixture", root / "fixtures/s3-valid", "--output", folder / "shapes.json"]),
                (f"sites-{mode}", ["scripts/parliament_ballot_site_counts.py", *worker, "--mode", mode,
                                   "--counter", root / COUNTER, *paths, "--output", folder / "sites.json"]),
            ])
    failures = 0
    for name, command in jobs:
        try:
            if name.startswith("sites-"):
                observer = probe.strict_json((root / "counter.json").read_text())
                originals[root / COUNTER] = observer["counter_sha256"]
                originals[ROOT / ledger.WORKER / "site_counter.c"] = observer["source_sha256"]
            require(cold.unchanged(originals), "input drift before " + name)
            run(root / name, [*PYTHON, *command])
        except (FileNotFoundError, subprocess.CalledProcessError) as error:
            print(error, file=sys.stderr)
            failures += 1
    require(cold.unchanged(originals), "build or fixture inputs changed during collection")
    return int(bool(failures))


def check(root: Path) -> int:
    """Keep all four independent gate outputs and exits even when a gate fails."""
    passed = True
    for gate in GATES:
        try:
            run(root / gate, [*PYTHON, f"scripts/{gate}.py", "--workers", root, "--require-complete"])
        except subprocess.CalledProcessError:
            passed = False
    return int(not passed)


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("--workers", type=Path, required=True)
    parser.add_argument("--stage", choices=("all", *STAGES, "cold"), default="all")
    parser.add_argument("--samples", type=int, help="explicit cold samples per case and mode")
    parser.add_argument("--threads", type=int, default=1, help="public stamp mining threads")
    args = parser.parse_args(argv)
    if args.threads < 1 or (args.stage == "cold") != (args.samples is not None) or (
            args.samples is not None and args.samples < 1):
        parser.error("positive threads required and positive --samples only with --stage cold")
    root = args.workers.resolve()
    try:
        require(platform.system() == "Darwin" and platform.machine() == "arm64", "requires Apple silicon macOS")
        require(not root.is_relative_to(ROOT), "choose a fresh private directory outside the checkout")
        idle()
        if args.stage in ("all", "build"):
            root.mkdir(mode=0o700)
        require(root.is_dir() and root.stat().st_uid == os.geteuid() and root.stat().st_mode & 0o077 == 0,
                "worker directory must be private and owned by the current user")
        failed = False
        for stage in STAGES if args.stage == "all" else [args.stage]:
            try:
                if stage == "build":
                    build(root)
                elif stage == "counter":
                    counter(root)
                elif stage == "fixtures":
                    fixtures(root, args.threads)
                elif stage == "check":
                    failed |= bool(check(root))
                else:
                    failed |= bool(collect(root, args.samples))
            except (OSError, ValueError, KeyError, TypeError, subprocess.CalledProcessError) as error:
                print(f"{stage} failed: {error}", file=sys.stderr)
                failed = True
        return int(failed)
    except (OSError, ValueError, subprocess.CalledProcessError) as error:
        print(error, file=sys.stderr)
        return 1


if __name__ == "__main__":
    raise SystemExit(main())
