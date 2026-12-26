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
TARGET = ledger.TARGET
COUNTER = "site_counter.dylib"
GATES = ("parliament_ballot_worker_obligations", "check_parliament_ballot_resource_accounting",
         "parliament_ballot_context_owners", "parliament_ballot_diagnostic_accounting")
STAGES = ("build", "counter", "fixtures", "capture", "check")
PYTHON = [sys.executable, "-B"]
require = ledger.require


def idle() -> None:
    """Refuse to start over another build. Inspect executable names only."""
    names = {"cargo", "cargo-clippy", "rustc", "clippy-driver", "clang", "clang++", "cc1", "cc1plus",
             "lean", "leanchecker", "lake", "swift", "swiftc", "swift-frontend", "xcodebuild", "gradle", "kotlinc"}
    listing = subprocess.check_output(["ps", "-axo", "comm="], text=True)
    busy = {Path(line.strip()).name for line in listing.splitlines()} & names
    require(not busy, f"build in progress ({', '.join(sorted(busy))}), wait for an idle host")


def run(log: Path, command: list, *, observer: dict | None = None, expected: int = 0) -> Path:
    """Record one exact argv and its exit. Only the native self-test needs an observer."""
    idle()
    env = ledger.build_environment(log.parent, os.environ)
    if observer:
        env.update(observer)
    argv = list(map(str, command))
    for suffix in (".command.json", ".out", ".err", ".exit"):
        member = log.with_suffix(suffix)
        if member.exists() or member.is_symlink():
            raise FileExistsError(member)
    print(log.name, flush=True)
    probe.save_json(log.with_suffix(".command.json"), {"argv": argv, "cwd": str(ROOT), "env": env})
    out = log.with_suffix(".out")
    with out.open("xb") as stdout, log.with_suffix(".err").open("xb") as stderr:
        try:
            result = subprocess.run(argv, cwd=ROOT, stdout=stdout, stderr=stderr, env=env, check=False)
        except OSError:
            with log.with_suffix(".exit").open("x") as status:
                status.write("launch failed\n")
            raise
    with log.with_suffix(".exit").open("x") as status:
        status.write(f"{result.returncode}\n")
    if result.returncode != expected:
        raise subprocess.CalledProcessError(result.returncode, argv)
    return out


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
    return ledger.build_commands(mode)[f"build-{mode}"]


def artifacts(output: Path, mode: str, packages: set[Path]) -> tuple[list[dict], dict[str, Path]]:
    """Read feature selection and both executable paths from this build's Cargo stream."""
    return ledger.build_artifacts(output.read_bytes(), output.parent, ROOT, mode, packages)


def compiler_identity(root: Path) -> str:
    """Record the installed tools and require the reviewed compiler and target."""
    commands = ledger.build_commands(ledger.MODES[0])
    compiler = run(root / "rustc", commands["rustc"]).read_text()
    cargo = run(root / "cargo", commands["cargo"]).read_text()
    ledger.checked_compiler(ROOT, compiler, cargo)
    return compiler


def build(root: Path) -> None:
    """Build and retain both examples in each mode before reusing the private target."""
    compiler = compiler_identity(root)
    trees = {}
    for mode in ledger.MODES:
        tree = run(root / f"tree-{mode}", ledger.build_commands(mode)[f"tree-{mode}"])
        trees[mode] = ledger.tree_packages(ROOT, tree.read_text())
    packages = set.union(*trees.values())
    before = source_manifest(packages)
    for mode in ledger.MODES:
        folder = root / mode
        folder.mkdir()
        command = compile_command(mode)
        log = run(root / f"build-{mode}", command)
        features, binaries = artifacts(log, mode, trees[mode])
        transcript, outputs = ledger.build_transcript(root, ROOT, mode)
        require(outputs["rustc"].decode() == compiler and
                ledger.tree_packages(ROOT, outputs[f"tree-{mode}"].decode()) == trees[mode],
                "compiler or dependency list changed during build")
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
            "source_manifest_sha256": probe.digest(before), "cargo_output_sha256": transcript[log.name],
            "build_inputs_sha256": transcript,
        })


def counter(root: Path) -> None:
    """Verify all six counters, stale-page refusal and the single-step successor check."""
    commands = ledger.counter_commands(root, ROOT)

    def execute(name: str) -> Path:
        command, observer, status = commands[name]
        return run(root / name, command, observer=observer or None, expected=status)

    source = ROOT / ledger.WORKER
    library, test = root / COUNTER, root / "site_counter_test"
    inputs = {source / name: probe.digest((source / name).read_bytes())
              for name in ("site_counter.c", "site_counter_test.c")}
    require(not library.exists() and not test.exists(), "existing native helper")
    execute("clang")
    execute("compile-counter")
    execute("compile-test")
    inputs.update({path: probe.digest(path.read_bytes()) for path in (library, test)})
    start = int(execute("test-address").read_text(), 16)
    addresses = [start + 4 * i for i in range(sites.SLOTS)]
    page = root / "counter-test.bin"
    page.write_bytes(sites.page(addresses))
    page.chmod(0o600)
    execute("counter-test")
    found = sites.read_page(page.read_bytes(), addresses)
    require(found == dict.fromkeys(addresses, 9), f"wrong self-test counts: {found}")
    execute("reject-stale")
    branch = root / "counter-branch.bin"
    address = start + 4 * sites.SLOTS
    branch.write_bytes(sites.page([address]))
    branch.chmod(0o600)
    execute("reject-branch")
    require(sites.read_page(branch.read_bytes(), [address]) == {address: 0},
            "counter credited a non-fall-through step")
    transcript = ledger.counter_transcript(root, ROOT)
    require(cold.unchanged(inputs), "native counter inputs changed during compilation or self-test")
    probe.save_json(root / "counter.json", {"counter_sha256": inputs[library],
                    "source_sha256": inputs[source / "site_counter.c"],
                    "test_source_sha256": inputs[source / "site_counter_test.c"], "transcript_sha256": transcript,
                    "test_sha256": inputs[test], "counts": found})
    ledger.checked_counter(root, ROOT)


def bound_inputs(root: Path) -> dict[Path, str]:
    """Verify all build inputs again before running local code."""
    originals, dependencies = {}, set()
    for mode in ledger.MODES:
        folder = root / mode
        record = folder / "build-record.json"
        data = probe.strict_json(record.read_text())
        require(data["mode"] == mode and data["build"] == compile_command(mode) and data["qualification"] is False,
                f"{mode}: build identity changed")
        originals[record] = probe.digest(record.read_bytes())
        originals[folder / WORKER] = data["worker_sha256"]
        originals[folder / GENERATOR] = data["generator_sha256"]
        hashes, outputs = ledger.build_transcript(root, ROOT, mode)
        require(data["build_inputs_sha256"] == hashes and data["compiler"] == outputs["rustc"].decode()
                and hashes[f"build-{mode}.out"] == data["cargo_output_sha256"], "changed build transcript")
        originals.update({root / name: digest for name, digest in hashes.items()})
        files = cold.build_inputs(record, data, originals)
        packages = ledger.tree_packages(ROOT, outputs[f"tree-{mode}"].decode())
        dependencies.update(packages)
        features, _ = ledger.build_artifacts(outputs[f"build-{mode}"], root, ROOT, mode, packages)
        require(features == probe.strict_json(files["features.json"].decode()), "Cargo feature table changed")
        require(data["target"] == TARGET and data["profile"] == "release" and
                f"commit-hash: {ledger.model.RUST_REVISION}" in data["compiler"].splitlines(),
                "wrong compiler or profile")
    require(len({originals[root / mode / "source.sha256"] for mode in ledger.MODES}) == 1,
            "worker source inventories differ")
    require(probe.digest(source_manifest(dependencies)) == originals[root / ledger.MODES[0] / "source.sha256"],
            "worker source inventory changed or incomplete")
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
                (f"refusals-{mode}", ["scripts/parliament_ballot_worker_refusals.py", *worker]),
                (f"shapes-{mode}", ["scripts/parliament_ballot_worker_shapes.py", *worker,
                                    "--fixture", root / "fixtures/s3-valid", "--output", folder / "shapes.json"]),
                (f"sites-{mode}", ["scripts/parliament_ballot_site_counts.py", *worker, "--mode", mode,
                                   "--counter", root / COUNTER, *paths, "--output", folder / "sites.json"]),
            ])
    failures = 0
    for name, command in jobs:
        try:
            if name.startswith("sites-"):
                digest = ledger.checked_counter(root, ROOT)
                require(originals.setdefault(root / COUNTER, digest) == digest, "observer changed between modes")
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
