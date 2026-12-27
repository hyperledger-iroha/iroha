#!/usr/bin/env python3
"""Collect fresh canonical ballot evidence on an idle Apple silicon Mac.

Run from the checkout with cached locked dependencies and Xcode installed.
WORKERS must be a fresh path outside the repository. Keep that directory
private. Cargo and the native compiler run serially. Before each command
the driver waits for known builds and workers to finish. A process snapshot
cannot reserve the host. No stage overwrites data or retries a launched job.

    python3.12 -B scripts/prepare_parliament_ballot_workers.py --workers WORKERS

For separate runs use --stage build, counter, fixtures, capture, registration,
check in order. Registration builds the standalone diagnostics if absent.
--stage cold --samples N is independent of instrumented capture and only
requires build and fixtures. Retain fixtures.json (worker inputs), mining.json
(generator build and mining transcripts) and the raw files they bind.
A successful diagnostic grants no authority.
"""
from __future__ import annotations

import argparse
import os
from pathlib import Path
import platform
import re
import subprocess
import sys
import time

if __package__:
    from . import parliament_ballot_worker_fixtures as mining
    from . import (check_parliament_ballot_canonical_resources as probe, check_parliament_ballot_cold as cold,
                   parliament_ballot_site_counts as sites, parliament_ballot_worker_obligations as ledger)
else:
    import check_parliament_ballot_canonical_resources as probe
    import check_parliament_ballot_cold as cold
    import parliament_ballot_worker_fixtures as mining
    import parliament_ballot_site_counts as sites
    import parliament_ballot_worker_obligations as ledger

ROOT = Path(__file__).resolve().parents[1]
WORKER = "canonical_resource_probe"
GENERATOR = mining.GENERATOR
REGISTRATION = ledger.REGISTRATION
BALLOT = "iroha_parliament_ballot"
PROOF = "iroha_parliament_ballot_proof"
TARGET = ledger.TARGET
COUNTER = "site_counter.dylib"
GATES = ("parliament_ballot_worker_obligations", "check_parliament_ballot_resource_accounting",
         "parliament_ballot_context_owners", "parliament_ballot_diagnostic_accounting")
STAGES = ("build", "counter", "fixtures", "capture", "registration", "check")
PYTHON = [sys.executable, "-B"]
require = ledger.require
unchanged = mining.unchanged

# A linker, build script or native counter can outlive its driver. Use executable
# names only, since the command line of an unrelated process may contain secrets.
BUILD_TOOLS = {
    "cargo", "cargo-clippy", "cargo-nextest", "cargo-fmt", "rustc", "rustdoc", "rustfmt", "rust-lld", "clippy-driver",
    "clang", "clang++", "cc", "c++", "gcc", "g++", "cc1", "cc1plus", "ld", "ld64", "ld.lld", "lld",
    "ar", "ranlib", "libtool", "dsymutil", "make", "gmake", "cmake", "ninja",
    "lean", "leanc", "leanchecker", "leanexport", "lake", "xcrun", "xcodebuild",
    "swift", "swiftc", "swift-frontend", "swift-driver", "swift-build", "swift-test",
    "gradle", "gradlew", "javac", "kotlinc", "kotlinc-jvm",
    *ledger.BUILD_EXAMPLES, "site_counter_test", "parliament_ballot_qualify", "resource_contract",
}
BUILD_VARIANTS = re.compile(
    r"build[-_]script[-_][\w-]+|(?:clang\+\+|clang|gcc|g\+\+)-\d+(?:\.\d+)*"
    r"|(?:release|deploy)-(?:accel|portable)-(?:resource_contract|parliament_ballot_qualify)"
)


class BuildBusy(ValueError):
    """A live build or worker prevents a new measurement from starting."""


def idle() -> None:
    """Check for known builds and ballot workers just before launch. This snapshot cannot reserve the host."""
    listing = subprocess.check_output(["/bin/ps", "-axww", "-o", "comm="], text=True)
    require(listing.strip(), "empty process listing, cannot establish an idle host")
    # Darwin can report a short parenthesized comm such as "(rustc)" during process churn.
    names = {Path(line.strip()).name.strip("()") for line in listing.splitlines()}
    busy = {name for name in names if name in BUILD_TOOLS or BUILD_VARIANTS.fullmatch(name)}
    if busy:
        raise BuildBusy(f"build in progress ({', '.join(sorted(busy))}), wait for an idle host")


def wait_for_idle() -> None:
    """Wait for a clear process listing without consuming an observation."""
    while True:
        try:
            idle()
            return
        except BuildBusy:
            time.sleep(5)


def run(log: Path, command: list, *, observer: dict | None = None, expected: int = 0) -> Path:
    """Record one exact argv and its exit. Only the native self-test needs an observer."""
    idle()
    env = ledger.build_environment(log.parent, os.environ)
    if observer:
        require(ledger.counter_commands(log.parent, ROOT).get(log.name) == (command, observer, expected),
                "unexpected native counter command or observer environment")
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


def run_when_idle(log: Path, command: list, **options) -> Path:
    """Queue a command only on the pre-launch refusal, before any receipt exists."""
    while True:
        try:
            return run(log, command, **options)
        except BuildBusy:
            time.sleep(5)


def source_manifest(packages: set[Path]) -> bytes:
    """Snapshot every local dependency before compilation, including dirty and new source files."""
    inputs = {ROOT / name for name in ("Cargo.lock", "Cargo.toml", "rust-toolchain.toml", ".cargo/config.toml",
                                      *ledger.EXAMPLE_SOURCES)}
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
    """Read feature selection and all three executable paths from this build's Cargo stream."""
    return ledger.build_artifacts(output.read_bytes(), output.parent, ROOT, mode, packages)


def compiler_identity(root: Path) -> str:
    """Record the installed tools and require the reviewed compiler and target."""
    commands = ledger.build_commands(ledger.MODES[0])
    compiler = run_when_idle(root / "rustc", commands["rustc"]).read_text()
    cargo = run_when_idle(root / "cargo", commands["cargo"]).read_text()
    ledger.checked_compiler(ROOT, compiler, cargo)
    return compiler


def build(root: Path) -> None:
    """Copy each mode's probe, generator and registration worker before reusing the private target."""
    compiler = compiler_identity(root)
    trees = {}
    for mode in ledger.MODES:
        tree = run_when_idle(root / f"tree-{mode}", ledger.build_commands(mode)[f"tree-{mode}"])
        trees[mode] = ledger.tree_packages(ROOT, tree.read_text())
    packages = set.union(*trees.values())
    before = source_manifest(packages)
    retained = {}
    for mode in ledger.MODES:
        folder = root / mode
        folder.mkdir()
        command = compile_command(mode)
        log = run_when_idle(root / f"build-{mode}", command)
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
            with (folder / name).open("xb") as destination:
                destination.write(data)
            (folder / name).chmod(0o500)
            hashes[ledger.BUILD_EXAMPLES[name]] = probe.digest(data)
        retained[mode] = hashes
        probe.save_json(folder / "build-record.json", {
            "mode": mode, "build": command, "profile": "release", "compiler": compiler, "target": TARGET,
            "qualification": False, **hashes,
            "features_sha256": probe.digest((folder / "features.json").read_bytes()),
            "source_manifest_sha256": probe.digest(before), "cargo_output_sha256": transcript[log.name],
            "build_inputs_sha256": transcript,
        })
    ledger.check_example_identities(retained)


def counter(root: Path) -> None:
    """Verify all six counters, stale-page refusal and the single-step successor check."""
    commands = ledger.counter_commands(root, ROOT)

    def execute(name: str) -> Path:
        require(unchanged(inputs), "native counter input changed before " + name)
        command, observer, status = commands[name]
        return run_when_idle(root / name, command, observer=observer or None, expected=status)

    source = ROOT / ledger.WORKER
    library, test = root / COUNTER, root / "site_counter_test"
    inputs = {source / name: probe.digest((source / name).read_bytes())
              for name in ("site_counter.c", "site_counter_test.c")}
    page, branch = root / "counter-test.bin", root / "counter-branch.bin"
    for member in (library, test, page, branch, root / "counter.json"):
        if member.exists() or member.is_symlink():
            raise FileExistsError(member)
    execute("clang")
    execute("compile-counter")
    execute("compile-test")
    inputs.update({path: probe.digest(path.read_bytes()) for path in (library, test)})
    start = int(execute("test-address").read_text(), 16)
    addresses = [start + 4 * i for i in range(sites.SLOTS)]
    with page.open("xb") as output:
        output.write(sites.page(addresses))
    page.chmod(0o600)
    execute("counter-test")
    found = sites.read_page(page.read_bytes(), addresses)
    require(found == dict.fromkeys(addresses, 9), f"wrong self-test counts: {found}")
    execute("reject-stale")
    address = start + 4 * sites.SLOTS
    with branch.open("xb") as output:
        output.write(sites.page([address]))
    branch.chmod(0o600)
    execute("reject-branch")
    require(sites.read_page(branch.read_bytes(), [address]) == {address: 0},
            "counter credited a non-fall-through step")
    transcript = ledger.counter_transcript(root, ROOT)
    require(unchanged(inputs), "native counter inputs changed during compilation or self-test")
    probe.save_json(root / "counter.json", {"counter_sha256": inputs[library],
                    "source_sha256": inputs[source / "site_counter.c"],
                    "test_source_sha256": inputs[source / "site_counter_test.c"], "transcript_sha256": transcript,
                    "test_sha256": inputs[test], "counts": found})
    ledger.checked_counter(root, ROOT)


def retained_inputs(root: Path) -> tuple[dict[Path, str], set[Path]]:
    """Replay raw build evidence offline. Only bound_inputs permits a current launch."""
    originals, dependencies = {}, set()
    retained = {}
    for mode in ledger.MODES:
        folder = root / mode
        record = folder / "build-record.json"
        for name in (record.name, *ledger.BUILD_EXAMPLES, "source.sha256", "features.json"):
            path = folder / name
            ledger.evidence_member(path, f"{mode}: missing, empty or linked build member: {name}", nonempty=True)
        raw = record.read_bytes()
        data = probe.strict_json(raw.decode())
        require(isinstance(data, dict) and data.keys() == {
                    "mode", "build", "profile", "compiler", "target", "qualification", *ledger.BUILD_EXAMPLES.values(),
                    "source_manifest_sha256", "features_sha256", "cargo_output_sha256",
                    "build_inputs_sha256"}
                and data["mode"] == mode and data["build"] == compile_command(mode) and data["qualification"] is False,
                f"{mode}: build identity changed")
        originals[record] = probe.digest(raw)
        retained[mode] = data
        for name, field in ledger.BUILD_EXAMPLES.items():
            originals[folder / name] = data[field]
        hashes, outputs = ledger.build_transcript(root, ROOT, mode)
        require(data["build_inputs_sha256"] == hashes and data["compiler"] == outputs["rustc"].decode()
                and hashes[f"build-{mode}.out"] == data["cargo_output_sha256"], "changed build transcript")
        originals.update({root / name: digest for name, digest in hashes.items()})
        originals[folder / "features.json"] = data["features_sha256"]
        originals[folder / "source.sha256"] = data["source_manifest_sha256"]
        packages = ledger.tree_packages(ROOT, outputs[f"tree-{mode}"].decode())
        dependencies.update(packages)
        features, _ = ledger.build_artifacts(outputs[f"build-{mode}"], root, ROOT, mode, packages)
        require(sites.canonical(features) == sites.canonical(probe.strict_json((folder / "features.json").read_text())),
                "Cargo feature table changed")
        require(data["target"] == TARGET and data["profile"] == "release" and
                f"commit-hash: {ledger.model.RUST_REVISION}" in data["compiler"].splitlines(),
                "wrong compiler or profile")
    require(len({originals[root / mode / "source.sha256"] for mode in ledger.MODES}) == 1,
            "worker source inventories differ")
    require(unchanged(originals), "worker, generator, registration or build output changed")
    ledger.check_example_identities(retained)
    return originals, dependencies


def bound_inputs(root: Path) -> dict[Path, str]:
    """Require both retained builds to match the complete current source tree before launch."""
    originals, dependencies = retained_inputs(root)
    for mode in ledger.MODES:
        record = root / mode / "build-record.json"
        cold.build_inputs(record, probe.strict_json(record.read_text()), originals)
    require(probe.digest(source_manifest(dependencies)) == originals[root / ledger.MODES[0] / "source.sha256"],
            "worker source inventory changed or incomplete")
    require(unchanged(originals), "worker, generator or build output changed")
    return originals


def fixture_inputs(root: Path, originals: dict[Path, str], *, mine: int | None = None) -> None:
    """The driver and strict ledger use the same receipt parser."""
    mining.fixture_inputs(root, ROOT, originals, ledger.build_environment, mine=mine,
                          run=run_when_idle if mine is not None else None)


def fixtures(root: Path, threads: int) -> None:
    """Mine both members of each public pair once and use identical inputs in both modes."""
    fixture_inputs(root, bound_inputs(root), mine=threads)


def collect(root: Path, samples: int | None) -> int:
    """Run the cold series or the instrumented ledger campaigns on the same six public cases."""
    originals = bound_inputs(root)
    fixture_inputs(root, originals)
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
    observer = {}
    for name, command in jobs:
        require(unchanged(originals), "input drift before " + name)
        try:
            if name.startswith("sites-"):
                try:
                    digest = ledger.checked_counter(root, ROOT)
                    require(observer.setdefault(root / COUNTER, digest) == digest, "observer changed between modes")
                except (ValueError, KeyError, TypeError) as error:
                    print(f"{name}: {error}", file=sys.stderr)
                    failures += 1
                    continue
            run_when_idle(root / name, [*PYTHON, *command])
        except (OSError, subprocess.CalledProcessError) as error:
            print(f"{name}: {error}", file=sys.stderr)
            failures += 1
    require(unchanged(originals) and unchanged(observer), "build, fixture or observer changed during collection")
    return int(bool(failures))


def registration(root: Path) -> int:
    """Count both the standalone and signed registrations on the retained release builds."""
    originals = bound_inputs(root)
    counter_sha = ledger.checked_counter(root, ROOT)
    originals[root / COUNTER] = counter_sha
    timing = root / "timing"
    if not timing.exists() and not timing.is_symlink():
        run_when_idle(root / "registration-build",
                      [*PYTHON, "scripts/measure_parliament_ballot_cold.py", "--workers", root, "--stage", "build"])
    require(timing.resolve() == timing and timing.is_dir(), "invalid standalone build directory")
    failed = False
    for stage, collector in (("registration", "registration"), ("signed-registration", "signed")):
        for mode in ledger.MODES:
            require(unchanged(originals), "registration worker inputs changed before " + mode)
            try:
                run_when_idle(root / f"{stage}-{mode}",
                              [*PYTHON, f"scripts/parliament_ballot_{collector}_sites.py",
                               "--workers", root, "--mode", mode])
            except (OSError, subprocess.CalledProcessError) as error:
                print(f"{stage}-{mode}: {error}", file=sys.stderr)
                failed = True
    require(unchanged(originals), "registration worker inputs changed during capture")
    return int(failed)


def check(root: Path) -> int:
    """Keep all four independent gate outputs and exits even when a gate fails."""
    passed = True
    inputs = {}
    try:
        inputs = bound_inputs(root)
        fixture_inputs(root, inputs)
    except (OSError, ValueError, KeyError, TypeError) as error:
        print(f"worker inputs: {error}", file=sys.stderr)
        passed = False
    for gate in GATES:
        try:
            run_when_idle(root / gate, [*PYTHON, f"scripts/{gate}.py", "--workers", root, "--require-complete"])
        except (OSError, subprocess.CalledProcessError) as error:
            print(f"{gate}: {error}", file=sys.stderr)
            passed = False
    require(unchanged(inputs), "build or fixture inputs changed during gate evaluation")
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
    try:
        root = ledger.evidence_root(args.workers)
        require(platform.system() == "Darwin" and platform.machine() == "arm64", "requires Apple silicon macOS")
        require(not root.is_relative_to(ROOT), "choose a fresh private directory outside the checkout")
        wait_for_idle()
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
                elif stage == "registration":
                    failed |= bool(registration(root))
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
