#!/usr/bin/env python3
"""Derive the two resource terms from the finished canonical workers.

Prerequisites: Python 3.11+, macOS on Apple silicon with Xcode's llvm-objdump and
dyld_info, and one directory with the evidence of a build of the current checkout:

    DIR/{accel,portable}/canonical_resource_probe   the finished worker
    DIR/{accel,portable}/build-record.json          its build, source.sha256 and features.json
    DIR/{accel,portable}/canonical_resource_fixtures the retained fixture generators
    DIR/fixtures/, fixtures.json, mining.json       shared paired inputs and generation receipts
    DIR/mine-CASE.*                                commands, exits and raw generator output
    DIR/{rustc,cargo,tree-MODE,build-MODE}.*        raw command.json, stdout, stderr and exit
    DIR/{accel,portable}/campaign/                  check_parliament_ballot_canonical_resources.py
    DIR/{accel,portable}/sites.json                 parliament_ballot_site_counts.py
    DIR/timing/build.json and raw release binaries  measure_parliament_ballot_cold.py --stage build
    DIR/{accel,portable}/registration/              parliament_ballot_registration_sites.py
    DIR/{accel,portable}/canonical_registration     signed V1 diagnostic
    DIR/{accel,portable}/signed-registration/       parliament_ballot_signed_sites.py
    DIR/{accel,portable}/refusals/                  parliament_ballot_worker_refusals.py
    DIR/{accel,portable}/shapes.json                parliament_ballot_worker_shapes.py
    DIR/site_counter.dylib                          the library that counted

Nothing is built or run. Every obligation is recomputed from those files and the
checkout. One that cannot be derived stays open with its reason. No option, field
or environment variable can close one. --require-complete fails while any is open.

    parliament_ballot_worker_obligations.py --workers DIR [--require-complete]
"""
from __future__ import annotations

import argparse
from collections import Counter
from functools import cached_property
import json
from pathlib import Path
import re
import stat
import struct
import subprocess
import tomllib

if __package__:
    from . import (check_parliament_ballot_canonical_resources as probe,
                   check_parliament_ballot_cold as cold,
                   check_parliament_ballot_resource_accounting as model,
                   parliament_ballot_site_counts as counts,
                   parliament_ballot_verifier_schedule as schedule,
                   parliament_ballot_worker_allocations as allocations,
                   parliament_ballot_worker_fixtures as mining,
                   parliament_ballot_worker_image as worker_image,
                   parliament_ballot_worker_refusals as refusals,
                   parliament_ballot_worker_shapes as worker_shapes)
else:
    import check_parliament_ballot_canonical_resources as probe
    import check_parliament_ballot_cold as cold
    import check_parliament_ballot_resource_accounting as model
    import parliament_ballot_site_counts as counts
    import parliament_ballot_verifier_schedule as schedule
    import parliament_ballot_worker_allocations as allocations
    import parliament_ballot_worker_fixtures as mining
    import parliament_ballot_worker_image as worker_image
    import parliament_ballot_worker_refusals as refusals
    import parliament_ballot_worker_shapes as worker_shapes

ROOT = Path(__file__).resolve().parents[1]
MODES = mining.MODES
FIXTURES = {name: int(name[1:].partition("-")[0]) for name in cold.FULL}
WORKER = "crates/iroha_parliament_ballot/examples/canonical_resource_probe"
REGISTRATION = "canonical_registration"
BUILD_EXAMPLES = {
    Path(WORKER).name: "worker_sha256",
    mining.GENERATOR: "generator_sha256",
    REGISTRATION: "registration_sha256",
}
EXAMPLE_SOURCES = tuple(f"crates/iroha_parliament_ballot/examples/{name}.rs" for name in BUILD_EXAMPLES)
TARGET = "aarch64-apple-darwin"
BUILD_PATHS = ("HOME", "PATH", "TMPDIR", "CARGO_HOME", "RUSTUP_HOME", "DEVELOPER_DIR")
GUARD = 16384  # One native page of an Apple ARM64 system on each side of the stack.
# Imports requiring storage analysis. The Darwin callbacks observe a subset
# after the request. An import inventory alone does not bound that storage.
ACQUIRES = {
    "_malloc", "_realloc", "_posix_memalign", "_mmap", "_opendir", "_pthread_create", "_pthread_mutex_init",
    "_dispatch_semaphore_create", "__tlv_bootstrap", "__tlv_atexit", "__Unwind_RaiseException",
    "__Unwind_Backtrace", "__Unwind_Resume", "_getcwd", "_strerror_r", "_pthread_attr_init",
}
# Other reviewed interfaces. Their native implementations still need a bound.
NEUTRAL = {
    "__NSGetArgc", "__NSGetArgv", "__Unwind_DeleteException", "__Unwind_GetDataRelBase", "__Unwind_GetIP",
    "__Unwind_GetIPInfo", "__Unwind_GetLanguageSpecificData", "__Unwind_GetRegionStart", "__Unwind_GetTextRelBase",
    "__Unwind_SetGR", "__Unwind_SetIP", "___error", "__dyld_get_image_header", "__dyld_get_image_name",
    "__dyld_get_image_vmaddr_slide", "__dyld_image_count", "__exit", "_abort", "_bzero", "_clock_gettime", "_close",
    "_closedir", "_dirfd", "_dispatch_release", "_dispatch_semaphore_signal", "_dispatch_semaphore_wait", "_dup",
    "_exit", "_fcntl", "_free", "_fstat", "_getenv", "_geteuid", "_memcmp", "_memcpy", "_memmove", "_memset",
    "_mprotect", "_munmap", "_open", "_pause", "_pthread_attr_destroy", "_pthread_attr_setstack",
    "_pthread_get_stackaddr_np", "_pthread_get_stacksize_np", "_pthread_join", "_pthread_mutex_destroy",
    "_pthread_mutex_lock", "_pthread_mutex_trylock", "_pthread_mutex_unlock", "_pthread_mutexattr_destroy",
    "_pthread_mutexattr_init", "_pthread_mutexattr_settype", "_pthread_self", "_pthread_setname_np",
    "_pthread_threadid_np", "_read", "_readdir", "_sigaction", "_sigaltstack", "_signal", "_strlen", "_sysconf",
    "_write", "_writev", "dyld_stub_binder",
}
HOOKS = {"_malloc_logger", "___syscall_logger"}
TRUSTED_BASE = (
    "rustc, LLVM and the linker preserve the reviewed source on inputs that no fixture executes.",
    "The ARM64 instructions, their hardware breakpoints and guard pages behave as documented.",
    "llvm-objdump, llvm-nm and dyld_info decode the executable correctly.",
    "The local recording host and build tools are trusted. File digests detect drift, not forged executions.",
    "The accounting covers macOS on Apple silicon. Other targets have no native meter and stay open.",
)
require = worker_image.require


class Unproven(ValueError):
    """Preserve valid observations even when the stronger conclusion is unavailable."""

    def __init__(self, reason: str, facts: dict):
        super().__init__(reason)
        self.facts = facts


def evidence_root(path: Path) -> Path:
    """Reject aliases of the worker directory before deriving paths for child processes."""
    root = Path(path).absolute()
    # The build stage creates a fresh final directory. Resolve every existing
    # component strictly, since non-strict resolution can leave a cycle intact.
    try:
        try:
            root.lstat()
        except FileNotFoundError:
            existing = root.parent
        else:
            existing = root
        require(existing.resolve(strict=True) == existing, "linked or ambiguous worker root")
    except (OSError, RuntimeError) as error:
        raise ValueError("unresolvable worker root") from error
    return root


def evidence_member(path: Path, message: str | None = None, *, nonempty: bool = False) -> Path:
    """Require an independent regular file before reading a retained worker or receipt."""
    try:
        info = path.lstat()
    except FileNotFoundError as error:
        if message is None:
            raise
        raise ValueError(message) from error
    require(stat.S_ISREG(info.st_mode) and info.st_nlink == 1 and path.resolve() == path.absolute()
            and (not nonempty or info.st_size > 0), message or f"linked or invalid evidence member: {path}")
    return path


def checked_manifest(raw: bytes, root: Path, *, exhaustive: bool) -> dict[str, str]:
    """Verify a relative SHA256SUMS list without following links or accepting aliases."""
    members = {}
    for line in raw.decode().splitlines():
        value, sep, name = line.partition("  ")
        path = root / name
        require(sep and re.fullmatch("[0-9a-f]{64}", value) and name and name not in members
                and not Path(name).is_absolute() and ".." not in Path(name).parts
                and Path(name).as_posix() == name and path.resolve() == root.resolve() / name,
                f"invalid or duplicate manifest path: {name}")
        if exhaustive:
            evidence_member(path, f"missing or changed file: {name} (linked evidence is invalid)")
        require(path.is_file() and probe.digest(path.read_bytes()) == value, f"missing or changed file: {name}")
        members[name] = value
    require(members, "empty evidence manifest")
    if exhaustive:
        require(evidence_member(root / "SHA256SUMS", "missing or linked campaign manifest").read_bytes() == raw,
                "campaign manifest differs from the recorded bytes")
        files = set()
        for p in root.rglob("*"):
            require(not p.is_symlink() and (p.is_dir() or p.is_file()),
                    f"campaign inventory omits or aliases an entry: {p}")
            if p.is_file():
                files.add(p.relative_to(root).as_posix())
        require(files == members.keys() | {"SHA256SUMS"} and "SHA256SUMS" not in members,
                "campaign inventory omits evidence or contains unexpected files")
    return members


def check_features(mode: str, rows: list[dict]) -> None:
    """Bind exact feature lists to the local packages that supplied the example and providers."""
    require(mode in MODES and isinstance(rows, list) and all(isinstance(r, dict) for r in rows),
            "invalid Cargo feature evidence")
    for target in (*BUILD_EXAMPLES, "iroha_parliament_ballot",
                   "iroha_parliament_ballot_proof", "iroha_zkp_vole", "aes"):
        package = "iroha_parliament_ballot" if target.startswith("canonical_") else target
        manifest = f"crates/{package}/Cargo.toml"
        expected = ["accel"] if mode == "accel" else []
        if package == "aes":
            manifest = "vendor/aes/Cargo.toml"
            expected = ["hardware", "zeroize"] if mode == "accel" else ["zeroize"]
        found = [(row["manifest"], row["features"]) for row in rows if row["target"] == target]
        require(found == [(manifest, expected)], f"{mode}: {target} provider or features differ")


def check_invocation(invocation: dict, case: probe.Case, manifest: dict, folder: Path,
                     *, worker: Path | None = None) -> None:
    """Derive every argument again, including options that induce the refusal."""
    options = {"--network": manifest["network_id"], "--body": manifest["body_instance_id"]}
    options.update(zip(case.options[::2], case.options[1::2]))
    options["--journal"] = str(folder / "journal.bin")
    arguments = [str(worker or folder.parents[1] / "canonical_resource_probe")]
    for name, content in (("envelope", case.envelope), ("context", case.context)):
        arguments.append("--borrowed-oversize" if content is None else str(folder / (name + ".norito")))
    arguments.extend(part for pair in options.items() for part in pair)
    expected = {"command": arguments, "input_lengths": list(case.lengths), "expected_exit": case.code,
                "expected_outcome": case.outcome, "expected_stage": case.stage}
    require(json.dumps(invocation, sort_keys=True) == json.dumps(expected, sort_keys=True),
            f"{folder.name}: invocation differs from the required case")


def replay_case(case_root: Path, case: probe.Case, manifest: dict, worker: Path) -> tuple[dict, Path | None]:
    """Check a retained child against the expected executable, inputs and command."""
    for part, content in (("envelope", case.envelope), ("context", case.context)):
        path = case_root / f"{part}.norito"
        require(not path.is_symlink(), f"{case_root}: input alias")
        if content is None or (part == case.staging_input and case.stage == "staging_open"):
            require(not path.exists(), f"{case_root}: unexpected input")
        elif part == case.staging_input and case.stage == "staging_not_regular":
            require(path.is_dir() and not any(path.iterdir()), f"{case_root}: expected an empty directory")
        else:
            require(path.is_file() and path.read_bytes() == content, f"{case_root}: input differs")
    check_invocation(probe.strict_json((case_root / "invocation.json").read_text()),
                     case, manifest, case_root, worker=worker)
    raw = probe.strict_json((case_root / "raw.json").read_text())
    result = worker_shapes.replay_child(raw, case)
    require(result.stdout == (case_root / "stdout.txt").read_text()
            and result.stderr == (case_root / "stderr.txt").read_text(), "changed supervisor output")
    report = probe.validate(case, result)
    journal = case_root / "journal.bin"
    if case.code not in (3, 73):
        trace = journal.read_bytes()
        probe.validate_journal(report, trace)
        worker_shapes.input_lifetimes(trace, case)
    else:
        require(not journal.exists(), "unexpected partial journal")
    saved = probe.strict_json((case_root / "result.json").read_text())
    require(saved["pass"] is True and type(saved["returncode"]) is int
            and saved["returncode"] == case.code and saved["case"] == case.name
            and counts.canonical(saved["report"]) == counts.canonical(report),
            f"{case_root}: result differs from raw observation")
    return saved, journal if journal.is_file() else None


class Mode:
    """The evidence of one build mode. Nothing is cached outside this object."""

    def __init__(self, root: Path, mode: str, repo: Path = ROOT):
        self.repo = repo
        self.name, self.directory = mode, evidence_root(root) / mode
        self.worker = evidence_member(self.directory / "canonical_resource_probe", nonempty=True).read_bytes()

    def json(self, name: str) -> dict:
        """Read one evidence file and refuse duplicate keys."""
        return probe.strict_json(evidence_member(self.directory / name).read_text())

    @cached_property
    def image(self) -> worker_image.Image:
        """The parsed executable, bound to the build record."""
        expected = self.json("build-record.json")["worker_sha256"]
        require(probe.digest(self.worker) == expected, f"{self.name}: worker differs from its build record")
        image = worker_image.Image.load(self.directory / "canonical_resource_probe")
        require(image.sha256 == expected,
                f"{self.name}: worker differs from its build record")
        return image

    @cached_property
    def sites(self) -> list[counts.Site]:
        """All kernel blocks of the executable."""
        return counts.inventory(self.image, self.name)

    @cached_property
    def stamp_sweep(self) -> dict:
        """Reconstruct the stamp refusals from the same campaign as the accepted input."""
        base = next(row["case"] for row in self.campaign
                    if row["fixture"] == "s3-valid" and row["case"].name == "original")
        return worker_shapes.check(self.json("shapes.json"), self.image.sha256, base.context, base.envelope)

    def checked_pairs(self) -> dict:
        """Bind both campaigns to the one generator and its original six public outputs."""
        root = self.directory.parent
        originals = {}
        for mode in MODES:
            path = root / mode / "build-record.json"
            raw = evidence_member(path).read_bytes()
            originals[path] = probe.digest(raw)
            record = probe.strict_json(raw.decode())
            require(record["mode"] == mode, "mining receipt names the wrong build")
            if mode == "accel":
                originals[path.parent / mining.GENERATOR] = record["generator_sha256"]
        return mining.fixture_inputs(root, self.repo, originals, build_environment)

    @cached_property
    def campaign(self) -> list[dict]:
        """Check every retained case again from its raw evidence."""
        root = self.directory / "campaign"
        members = checked_manifest(evidence_member(root / "SHA256SUMS").read_bytes(), root, exhaustive=True)
        require((root / "canonical_resource_probe").read_bytes() == self.worker, f"{self.name}: campaign of another worker")
        require((root / "build-record.json").read_bytes() == (self.directory / "build-record.json").read_bytes(),
                f"{self.name}: campaign records another build")
        summary = self.json("campaign/summary.json")
        require(summary["schema"] == "parliament-canonical-resource-campaign-v1"
                and all(summary[key] is False for key in ("all_inputs_covered", "all_native_allocations_covered",
                        "complete_workspace_certificate", "chain_history_authenticated", "protocol_effect"))
                and summary["validity_only"] is True and summary["supplied_cases_pass"] is True
                and summary["pass"] is True and summary["worker_sha256"] == probe.digest(self.worker)
                and summary["build_mode_label"] == self.name and summary["worker_unchanged"] is True
                and summary["complete_required_fixture_set"] is True and summary["profile_qualified"] is False,
                f"{self.name}: incomplete or inconsistent campaign summary")
        fixtures = self.checked_pairs()
        rows = []
        for name, seats in FIXTURES.items():
            folder = root / name
            manifest = probe.strict_json((folder / "manifest.json").read_text())
            inputs = [(folder / "original" / part).read_bytes() for part in ("envelope.norito", "context.norito")]
            probe.validate_fixture(manifest, *inputs)
            _, raw_manifest, _, original = fixtures[name]
            require((folder / "manifest.json").read_bytes() == raw_manifest
                    and inputs == [original.envelope, original.context], f"{self.name}: mismatched fixture {name}")
            require(manifest["seats"] == seats and name == f"s{seats}-{manifest['variant']}", "fixture is mislabeled")
            for case in probe.cases(*inputs, manifest["variant"], manifest["alternate_network_id"]):
                case_root = folder / case.name
                require(all(f"{name}/{case.name}/{part}" in members for part in ("raw.json", "stdout.txt", "invocation.json")),
                        f"{self.name}: missing case {name}/{case.name}")
                saved, journal = replay_case(case_root, case, manifest, root / "canonical_resource_probe")
                require(counts.canonical(summary["cases"][len(rows)]) == counts.canonical({"fixture": name, **saved}),
                        f"{self.name}: {name}/{case.name} differs from campaign summary")
                rows.append({"fixture": name, "seats": seats, "case": case, "report": saved["report"],
                             "journal": journal})
        require(len(rows) == summary["observations"] == len(summary["cases"]), "campaign count differs")
        return rows

    @cached_property
    def boundaries(self) -> list[dict]:
        """Replay supplementary semantic refusals and exact allocation boundaries."""
        root = self.directory / "refusals"
        checked_manifest(evidence_member(root / "SHA256SUMS").read_bytes(), root, exhaustive=True)
        summary = self.json("refusals/summary.json")
        require(summary["mode"] == self.name and summary["worker_sha256"] == probe.digest(self.worker)
                and summary["pass"] is True and summary["profile_qualified"] is False,
                "supplementary controls for another worker or incomplete capture")
        rows = []
        for name, manifest, original, controls in refusals.inputs(self):
            for case in controls:
                folder = root / name / case.name
                saved, journal = replay_case(folder, case, manifest, self.directory / "canonical_resource_probe")
                if case.name == "exact_peak":
                    require(journal is not None and journal.read_bytes() == original,
                            "exact peak changed the allocation sequence")
                rows.append({"fixture": name, "case": case, "report": saved["report"], "journal": journal})
        require({row["fixture"] for row in rows if row["case"].name == "exact_peak"} == set(FIXTURES),
                "supplementary fixture coverage differs")
        return rows


class Evidence:
    """Both modes, the counting library and the checkout they are compared with."""

    def __init__(self, root: Path | None, repo: Path):
        require(root is not None, "no worker executables were supplied (--workers DIR)")
        self.root, self.repo = evidence_root(root), repo.resolve()
        self.modes = [Mode(self.root, mode, self.repo) for mode in MODES]

    @cached_property
    def permutations(self) -> dict[int, dict[str, int]]:
        """Scheduled Keccak permutations by list size and outcome. Refuses unreviewed source."""
        return {seats: schedule.canonical_vote_permutations(self.repo, seats) for seats in set(FIXTURES.values())}


# Obligations. Each returns its facts or raises with the reason why it is open. ---------


def build_commands(mode: str) -> dict[str, list[str]]:
    """Exact toolchain, dependency inventory and serialized release invocations."""
    require(mode in MODES, "unknown build mode")
    features = ["--features", "accel"] if mode == "accel" else []
    return {"rustc": ["rustc", "-vV"], "cargo": ["cargo", "-Vv"],
            f"tree-{mode}": ["cargo", "tree", "--locked", "-p", "iroha_parliament_ballot",
                             "--prefix", "none", "--format", "{p}", *features],
            f"build-{mode}": ["cargo", "build", "--jobs", "1", "--locked", "--release", "-p",
                              "iroha_parliament_ballot", *(arg for name in BUILD_EXAMPLES for arg in ("--example", name)),
                              "--message-format", "json", *features]}


def build_environment(root: Path, inherited) -> dict[str, str]:
    """Reconstruct the approved environment without inheriting flags or compiler overrides."""
    env = {key: inherited[key] for key in BUILD_PATHS if key in inherited}
    require({"HOME", "PATH"} <= env.keys() and all(isinstance(value, str) and value and "\0" not in value
            and all(Path(item).is_absolute() for item in value.split(":")) for value in env.values()),
            "missing or relative build environment path")
    return dict(env, CARGO_BUILD_JOBS="1", CARGO_NET_OFFLINE="true",
                CARGO_TARGET_DIR=str(root.resolve() / "target"), RUSTUP_AUTO_INSTALL="0")


def checked_compiler(repo: Path, rustc: str, cargo: str) -> None:
    """Require unambiguous version output, a pinned Rust revision and a matching host."""
    channel = tomllib.loads((repo / "rust-toolchain.toml").read_text())["toolchain"]["channel"]
    for tool, output in (("rustc", rustc), ("cargo", cargo)):
        lines = output.splitlines()
        require(lines and lines[0].startswith(tool + " "), f"missing {tool} version output")
        fields = {}
        for line in lines[1:]:
            key, sep, value = line.partition(": ")
            require(sep and key not in fields, f"ambiguous {tool} version")
            fields[key] = value
        version, revision = fields.get("release", ""), fields.get("commit-hash", "")
        require(fields.get("host") == TARGET and re.fullmatch(r"[0-9a-f]{40}", revision)
                and lines[0].startswith(f"{tool} {version} ({revision[:9]} ")
                and re.fullmatch(r"\d+\.\d+\.\d+", version)
                and version.split(".")[:2] == channel.split(".")[:2], f"wrong {tool} release or host")
        if tool == "rustc":
            require(version == channel and revision == model.RUST_REVISION and fields.get("binary") == "rustc",
                    "compiler differs from the reviewed Rust target or revision")


def build_transcript(root: Path, repo: Path, mode: str) -> tuple[dict[str, str], dict[str, bytes]]:
    """Replay the toolchain and build commands, retaining a digest of every raw log."""
    hashes, outputs = {}, {}
    environment = None
    root = root.resolve()
    for label, argv in build_commands(mode).items():
        parts = {}
        for suffix in ("command.json", "exit", "out", "err"):
            path = root / f"{label}.{suffix}"
            evidence_member(path, f"missing or linked build evidence: {path.name}")
            parts[suffix] = path.read_bytes()
            hashes[path.name] = probe.digest(parts[suffix])
        command = probe.strict_json(parts["command.json"].decode())
        if environment is None:
            environment = build_environment(root, command["env"])
        require(command == {"argv": argv, "cwd": str(repo.resolve()), "env": environment},
                f"{label}: command, working directory or environment differs")
        require(parts["exit"] == b"0\n" and parts["out"], f"{label}: unsuccessful or empty build step")
        outputs[label] = parts["out"]
    checked_compiler(repo, outputs["rustc"].decode(), outputs["cargo"].decode())
    return hashes, outputs


def tree_packages(repo: Path, tree: str) -> set[Path]:
    """Recover the local build roots from Cargo's unindented package list."""
    roots = set()
    for line in tree.splitlines():
        _, sep, tail = line.removesuffix(" (*)").partition(f" ({repo}/")
        if sep:
            require(tail.endswith(")"), "malformed local cargo tree entry")
            path = repo / tail[:-1]
            require(path.resolve() == path and path.is_relative_to(repo), "ambiguous package path")
            roots.add(path)
    require({repo / "crates" / name for name in ("iroha_parliament_ballot", "iroha_parliament_ballot_proof",
            "iroha_zkp_vole", "iroha_data_model", "norito")} | {repo / "vendor/aes"} <= roots,
            "incomplete local cargo tree")
    return roots


def build_artifacts(log: bytes, root: Path, repo: Path, mode: str,
                    packages: set[Path]) -> tuple[list[dict], dict[str, Path]]:
    """Derive the feature table and all three fresh release binaries from Cargo's raw stream."""
    artifacts = [probe.strict_json(line) for line in log.decode().splitlines()]
    require(artifacts and all(isinstance(e, dict) for e in artifacts)
            and all(e.get("reason") in ("compiler-artifact", "compiler-message", "build-script-executed")
                    for e in artifacts[:-1])
            and artifacts[-1].get("reason") == "build-finished" and artifacts[-1]["success"] is True,
            "unsuccessful or truncated Cargo build")
    observed, binaries = [], {}
    for event in artifacts:
        if event["reason"] != "compiler-artifact":
            continue
        path = Path(event["manifest_path"])
        local = path.is_relative_to(repo)
        if local:
            require(path.parent in packages and path.name == "Cargo.toml"
                    and event["package_id"].partition("#")[0] == "path+" + path.parent.as_uri(),
                    "artifact package differs from local dependency inventory")
        else:
            require(path.is_absolute() and event["package_id"].startswith("registry+"),
                    "unrecorded external dependency")
        name = event["target"]["name"]
        observed.append({"target": name, "package": event["package_id"],
                         "manifest": str(path.relative_to(repo)) if local else None,
                         "features": event["features"]})
        if name in BUILD_EXAMPLES:
            profile = event["profile"]
            require(profile["opt_level"] == "3" and profile["debug_assertions"] is False
                    and profile["overflow_checks"] is False and profile["test"] is False,
                    "unexpected example release profile")
            executable = root.resolve() / "target/release/examples" / name
            require(name not in binaries and event["fresh"] is False and event["target"]["kind"] == ["example"]
                    and event["target"]["src_path"] == str(path.parent / "examples" / (name + ".rs"))
                    and event["executable"] == str(executable), "stale or mismatched example")
            binaries[name] = executable
        else:
            require("example" not in event["target"]["kind"], "unrequested example in Cargo stream")
    check_features(mode, observed)
    return observed, binaries


def current_executables(evidence: Evidence) -> dict:
    """Both modes retain their original probe, fixture generator and registration worker."""
    facts = {}
    for mode in evidence.modes:
        for name in ("build-record.json", "source.sha256", "features.json", *BUILD_EXAMPLES):
            path = mode.directory / name
            evidence_member(path, f"{mode.name}: missing, empty or linked build member: {name}", nonempty=True)
        record = mode.json("build-record.json")
        command = build_commands(mode.name)[f"build-{mode.name}"]
        require(record.keys() == {"mode", "build", "profile", "compiler", "target", "qualification",
                                  *BUILD_EXAMPLES.values(), "source_manifest_sha256",
                                  "features_sha256", "cargo_output_sha256", "build_inputs_sha256"}
                and record["mode"] == mode.name and record["build"] == command and record["profile"] == "release",
                f"{mode.name}: unexpected build")
        raw = (mode.directory / "source.sha256").read_bytes()
        features = (mode.directory / "features.json").read_bytes()
        require(probe.digest(raw) == record["source_manifest_sha256"]
                and probe.digest(features) == record["features_sha256"], f"{mode.name}: build record is incomplete")
        hashes, outputs = build_transcript(evidence.root, evidence.repo, mode.name)
        require(record["build_inputs_sha256"] == hashes, f"{mode.name}: changed build transcript")
        require(record["target"] == TARGET and record["qualification"] is False
                and record["compiler"] == outputs["rustc"].decode(),
                f"{mode.name}: wrong compiler or target")
        packages = tree_packages(evidence.repo, outputs[f"tree-{mode.name}"].decode())
        digests = {field: probe.digest((mode.directory / name).read_bytes())
                   for name, field in BUILD_EXAMPLES.items()}
        for field, digest in digests.items():
            require(digest == record[field], f"{mode.name}: {field.removesuffix('_sha256')} changed")
        log = outputs[f"build-{mode.name}"]
        require(probe.digest(log) == record["cargo_output_sha256"], f"{mode.name}: changed Cargo log")
        observed, _ = build_artifacts(log, evidence.root, evidence.repo, mode.name, packages)
        require(counts.canonical(observed) == counts.canonical(probe.strict_json(features.decode())),
                f"{mode.name}: feature evidence differs from Cargo")
        listed = checked_manifest(raw, evidence.repo, exhaustive=False)
        needed = {*model.SOURCE_MANIFESTS, *cold.REQUIRED_SOURCES, ".cargo/config.toml", *EXAMPLE_SOURCES,
                  WORKER + "/site_counter.c", WORKER + "/site_counter_test.c"}
        for package in packages:
            needed.add(str((package / "Cargo.toml").relative_to(evidence.repo)))
            if (package / "build.rs").is_file():
                needed.add(str((package / "build.rs").relative_to(evidence.repo)))
            directories = ["src", "native"]
            if package.name in ("iroha_parliament_ballot", "iroha_parliament_ballot_proof"):
                directories.append("examples")
            for folder in directories:
                needed.update(str(p.relative_to(evidence.repo)) for p in (package / folder).rglob("*") if p.is_file())
        for directory in (*model.SOURCE_DIRECTORIES, WORKER, "crates/iroha_parliament_ballot/src",
                          "crates/iroha_data_model/src", "crates/norito/src"):
            needed |= {str(path.relative_to(evidence.repo)) for path in (evidence.repo / directory).rglob("*.rs")}
        require(needed <= listed.keys(), f"{mode.name}: build record omits {sorted(needed - listed.keys())[:3]}")
        require(mode.image.sha256 == digests["worker_sha256"], f"{mode.name}: worker changed during replay")
        facts[mode.name] = {**digests, "source_files": len(listed)}
    require(len({(mode.directory / "source.sha256").read_bytes() for mode in evidence.modes}) == 1,
            "workers have different source inventories")
    check_example_identities(facts)
    return facts


def check_example_identities(facts: dict[str, dict]) -> None:
    """Reject copies of a different role or mode even when a build record was rehashed."""
    require(facts.keys() == set(MODES), "incomplete build modes")
    hashes = [facts[mode][field] for mode in MODES for field in BUILD_EXAMPLES.values()]
    require(len(set(hashes)) == len(hashes), "repeated executable across build modes or roles")


def kernel_inventory(evidence: Evidence) -> dict:
    """The whole executable has one Keccak kernel and one verifier, and only reviewed AES providers."""
    facts = {}
    for mode in evidence.modes:
        units = Counter()
        for site in mode.sites:
            units.update(site.units.keys())
        facts[mode.name] = {"kernel_blocks": len(mode.sites), "blocks_by_unit": dict(sorted(units.items()))}
    return facts


def counter_commands(root: Path, repo: Path) -> dict[str, tuple[list, dict, int]]:
    """Exact compiler and self-test commands. Only the three observed calls load the library."""
    clang = ["xcrun", "clang", "-arch", "arm64", "-std=gnu11", "-Wall", "-Wextra", "-Werror", "-O2"]
    library, test = root / "site_counter.dylib", root / "site_counter_test"
    observer = {"SITE_COUNTER_FILE": str(root / "counter-test.bin"), "DYLD_INSERT_LIBRARIES": str(library)}
    branch = {**observer, "SITE_COUNTER_FILE": str(root / "counter-branch.bin")}
    return {
        "clang": (["xcrun", "clang", "--version"], {}, 0),
        "compile-counter": ([*clang, "-dynamiclib", repo / WORKER / "site_counter.c", "-o", library], {}, 0),
        "compile-test": ([*clang, repo / WORKER / "site_counter_test.c", "-o", test], {}, 0),
        "test-address": ([test], {}, 0),
        "counter-test": ([test], observer, 0),
        "reject-stale": ([test], observer, 75),
        "reject-branch": ([test], branch, 76),
    }


def counter_transcript(root: Path, repo: Path) -> dict[str, str]:
    """Bind the native counter and both controls to one build environment and observer."""
    hashes = {}
    environment = None
    for stage, (command, observer, status) in counter_commands(root, repo).items():
        parts = {}
        for suffix in ("command.json", "exit", "out", "err"):
            path = root / f"{stage}.{suffix}"
            evidence_member(path, f"missing or linked counter record: {path.name}")
            parts[suffix] = path.read_bytes()
            hashes[path.name] = probe.digest(parts[suffix])
        recorded = probe.strict_json(parts["command.json"].decode())
        if environment is None:
            environment = build_environment(root, recorded["env"])
        require(recorded == {"argv": list(map(str, command)), "cwd": str(repo), "env": {**environment, **observer}},
                f"counter command or environment differs: {stage}")
        require(parts["exit"] == f"{status}\n".encode(), f"failed counter control: {stage}")
        if stage == "clang":
            require(parts["out"].startswith(b"Apple clang version "), "missing Apple clang version")
        elif stage == "test-address":
            require(re.fullmatch(rb"[0-9a-f]{1,16}\n", parts["out"]), "invalid test address")
        else:
            require(not parts["out"], f"unexpected output from {stage}")
    return hashes


def checked_counter(root: Path, repo: Path) -> str:
    """Require known hits and independent refusals of stale and non-fall-through observations."""
    hashes = counter_transcript(root, repo)
    for name in ("site_counter.dylib", "site_counter_test", "counter.json", "counter-test.bin", "counter-branch.bin"):
        path = root / name
        evidence_member(path, f"missing, linked or empty counter member: {name}", nonempty=True)
    start = int((root / "test-address.out").read_text(), 16)
    require(0 < start < 1 << 64 and start % 4 == 0, "invalid test address")
    addresses = [start + 4 * i for i in range(counts.SLOTS)]
    hits = counts.read_page((root / "counter-test.bin").read_bytes(), addresses)
    branch = start + 4 * counts.SLOTS
    require(counts.read_page((root / "counter-branch.bin").read_bytes(), [branch]) == {branch: 0},
            "counter credited a non-fall-through step")
    counter = probe.strict_json((root / "counter.json").read_text())
    library = probe.digest((root / "site_counter.dylib").read_bytes())
    require(hits == dict.fromkeys(addresses, 9)
            and counts.canonical(counter["counts"]) == counts.canonical({str(a): c for a, c in hits.items()})
            and counter["counter_sha256"] == library
            and counter["transcript_sha256"] == hashes
            and counter["source_sha256"] == probe.digest((repo / WORKER / "site_counter.c").read_bytes())
            and counter["test_source_sha256"] == probe.digest((repo / WORKER / "site_counter_test.c").read_bytes())
            and counter["test_sha256"] == probe.digest((root / "site_counter_test").read_bytes()),
            "counter self-test or source differs")
    return library


def fixture_permutations(case: probe.Case, seats: int, upper: dict[str, int],
                         *, original: probe.Case | None = None) -> dict[str, int]:
    """Specialize the maximum-policy schedule to the counted call's actual frame lengths."""
    stage = case.stage
    if stage is None:
        require(case.name == "empty_arena", "no exact kernel schedule for a partial allocation failure")
        return upper
    checked = case
    skipped = 0
    if stage == "context_check":
        # Reconstruct the exact mutation before using the original shape.
        # A context_check label alone does not identify a hash prefix.
        field = case.name.removeprefix("bad_")
        require(original is not None and field in refusals.DIGEST_FIELDS
                and case in refusals.semantic_cases(original), "unrecognized derived digest refusal")
        checked = original
        require(worker_shapes.Context.read(checked.context).shape[0] == seats, "counted context has another roster size")
        frames, _, _ = schedule._canonical("vote", seats)
        require([f["tag"] for f in frames[3:7]] ==
                ["PARL/BODY/v1", "PARL/LIST/v1", "PARL/POLICY/v1", "PARL/SCOPE/v1"],
                "context refusal hash order changed")
        end = {"body_digest": 4, "list_digest": 5, "policy_hash": 6}[field]
        skipped = sum(model.sponge_permutations(frame["frame_bytes"], 64, 72) for frame in frames[end:7])
        require(0 < skipped < upper[stage], "inconsistent context refusal schedule")
        if field != "policy_hash":
            return {**upper, stage: upper[stage] - skipped}
    if upper[stage] == 0:
        return upper
    # The primary campaign has a complete context by this point. In
    # particular a malformed envelope still follows the whole context check.
    stamped = stage in ("stamp", "proof", "complete")
    require(stamped or stage in ("context_check", "envelope_decode", *allocations.BEFORE_STAMP),
            f"no exact kernel schedule for {stage}")
    context = worker_shapes.Context.read(checked.context)
    roster, bodies, bond, _ = context.shape
    require(roster == seats, "counted context has another roster size")
    policy = worker_shapes.frame("FrozenBallotPolicyV1", worker_shapes.join(list(context.policy)))
    require(len(policy) == allocations.policy_bytes(bodies, bond)
            and len(checked.context) == allocations.wire.context_bytes(seats, bodies, bond),
            "counted context or policy width differs from its shape")

    def variable_work(body_count: int, bond_width: int) -> int:
        width = allocations.policy_bytes(body_count, bond_width)
        policy_frame = schedule.front.frame_charge(b"PARL/POLICY/v1", (16, width), "hash")
        work = model.sponge_permutations(policy_frame["frame_bytes"], 64, 72)
        if stamped:
            size = allocations.wire.context_bytes(seats, body_count, bond_width)
            payload = schedule.front.frame_charge(b"PARL/STAMP-PAYLOAD/v1", (allocations.AUTHORIZATION, size), "hash")
            work += model.sponge_permutations(payload["frame_bytes"], 64, 72)
        return work

    widest = variable_work(allocations.BODIES[-1], allocations.BOND[-1])
    actual = variable_work(bodies, bond)
    require(0 < actual <= widest <= upper[stage] - skipped, "inconsistent canonical hash schedule")
    return {**upper, stage: upper[stage] - skipped - widest + actual}


def kernel_counts(evidence: Evidence) -> dict:
    """Compiled providers implement the reviewed work for registration and voting in both modes."""
    facts = {}
    library = checked_counter(evidence.root, evidence.repo)
    for mode in evidence.modes:
        data = mode.json("sites.json")
        require(data["schema"] == "parliament-ballot-site-counts-v2"
                and data["worker_sha256"] == mode.image.sha256 and data["mode"] == mode.name,
                f"{mode.name}: counts of another worker")
        require(data["counter_sha256"] == library, f"{mode.name}: counts of another library")
        listed = [{**row, "address": int(row["address"], 16)} for row in data["sites"]]
        actual = [{"address": s.address, "function": s.function, "depth": s.depth, "units": s.units}
                  for s in mode.sites]
        require(counts.canonical(listed) == counts.canonical(actual),
                f"{mode.name}: counted sites differ from the executable")
        rows = {(row["fixture"], row["case"]): row for row in data["cases"]}
        expected = {(row["fixture"], row["case"].name): row for row in mode.campaign}
        require(expected.keys() <= rows.keys() and len(rows) == len(data["cases"]),
                f"{mode.name}: cases are missing or duplicated")
        for primary in mode.campaign:
            original = primary["case"]
            if original.code == 0:
                for child in refusals.semantic_cases(original):
                    key = (primary["fixture"], child.name)
                    require(key not in expected, "duplicate semantic control")
                    expected[key] = {"case": child, "seats": primary["seats"], "original": original}
        require(rows.keys() == expected.keys(), f"{mode.name}: semantic controls missing or extra cases")
        seen = {}
        for key, row in rows.items():
            case = expected[key]["case"]
            for part in ("envelope", "context"):
                content = getattr(case, part)
                require(row[f"{part}_sha256"] == (None if content is None else probe.digest(content)),
                        f"{mode.name}: {'/'.join(key)} counted another input")
            require(row["outcome"] == case.outcome and row["stage"] == case.stage
                    and row["seats"] == expected[key]["seats"], "counted case or outcome differs")
            require(all(address == f"{int(address, 16):#x}" for address in row["counts"]), "noncanonical site address")
            measured = counts.totals(mode.sites, counts.verify_pages(row, mode.sites, case, data))
            seats = expected[key]["seats"]
            permutations = fixture_permutations(case, seats, evidence.permutations[seats],
                                                original=expected[key].get("original"))
            wanted = counts.required(case, permutations)
            try:
                seen["/".join(key)] = counts.compare(mode.name, measured, wanted)
            except ValueError as error:
                raise ValueError(f"{mode.name}: {'/'.join(key)}: {error}") from error
        facts[mode.name] = seen
    return registration_counts(evidence, facts)


def registration_counts(evidence: Evidence, votes: dict) -> dict:
    """Require matching signed inputs as well as both standalone campaigns."""
    facts = dict(votes)
    if __package__:
        from . import parliament_ballot_registration_sites as registration
    else:
        import parliament_ballot_registration_sites as registration
    if not all((evidence.root / mode / "registration/SHA256SUMS").is_file() for mode in MODES):
        raise Unproven("Compiled registration lacks correspondence evidence.", facts)
    require(evidence.repo == ROOT and votes.keys() == set(MODES),
            "registration requires both vote builds from this checkout")
    facts["registration_test_record"] = {
        mode: registration.campaign(evidence.root, mode) for mode in MODES
    }
    # A TEST_RECORD has different statement widths and no signed transaction.
    if not all((evidence.root / mode / "signed-registration/SHA256SUMS").is_file() for mode in MODES):
        raise Unproven("Canonical signed registration framing lacks compiled evidence.", facts)
    if __package__:
        from . import parliament_ballot_signed_sites as signed
    else:
        import parliament_ballot_signed_sites as signed
    typed = {mode: signed.campaign(evidence.root, mode) for mode in MODES}
    require(len({row["inputs"] for row in typed.values()}) == 1,
            "signed registration inputs differ between modes")
    facts["signed_registration"] = typed
    return facts


def kernel_maximum(evidence: Evidence) -> dict:
    """The reviewed schedule bounds the cipher, hash and field work of every admitted input."""
    facts = {}
    report = schedule.report(evidence.repo)
    for role in ("registration", "vote"):
        case, = (row for row in report["cases"] if (row["row"], row["role"]) == ("candidate", role))
        backend = case["backend"]
        parts = model.work_components("candidate", role)
        nodes, revealed = parts["leaf_slots"] - 2, parts["reconstructed_leaves"]
        phases = counts.field_products.verification("candidate", role, case["seats"] or 3)
        arithmetic = {"scalar_clmul64_calls_upper_bound": counts.field_products.scalar_word_products(phases),
                      "vector_clmul64_calls_upper_bound": counts.field_products.word_products(phases)}
        bounds = {"aes256_keys": nodes + 2 * revealed,
                  "aes256_blocks": 4 * nodes + revealed * (9 + -(-parts["column_bytes"] // 16)),
                  "field_word_products": arithmetic["vector_clmul64_calls_upper_bound"]}
        require(bounds["aes256_keys"] <= backend["prg"]["aes256_keys_upper_bound"]
                and bounds["aes256_blocks"] <= backend["prg"]["aes256_input_blocks_upper_bound"]
                and arithmetic == backend["arithmetic"], f"{role}: schedule differs from the derived maximum")
        canonical, = (path for path in case["paths"] if path["entry"] == "canonical_v1")
        ceiling = canonical["all_hashes_including_backend"]["keccak_f1600"]
        facts[role] = {**bounds, **arithmetic, "keccak_f1600": ceiling}
        if role == "registration":
            continue
        require(bounds == counts.maximum(), "counted vote schedule differs")
        # The candidate backend sponge inputs depend on the proof row and
        # role. Only front-end framing depends on the roster. Use the widest
        # policy at each size, including both sides of compact length changes.
        previous = {}
        for seats in allocations.SEATS:
            path = schedule._path("candidate", "vote", seats, "canonical_v1", backend)
            outcomes = path["diagnostic_worker"]["outcome_bounds"]
            work = {name: row["keccak_f1600"] for name, row in outcomes.items()}
            require(work["complete"] == path["all_hashes_including_backend"]["keccak_f1600"]
                    and max(work.values()) <= work["complete"] <= ceiling,
                    f"unbounded canonical hash work at {seats} seats")
            require(not previous or (work.keys() == previous.keys()
                    and all(value >= previous[key] for key, value in work.items())),
                    f"hash schedule changed or decreased at {seats} seats")
            if seats in evidence.permutations:
                require(evidence.permutations[seats] == work, f"fixture hash schedule differs at {seats} seats")
            previous = work
        require(previous["complete"] == ceiling, "maximum roster hash schedule differs")
        facts[role].update(roster_sizes_checked=len(allocations.SEATS), scheduled_outcomes=len(previous))
    return facts


def exceptional_paths(evidence: Evidence) -> dict:
    """The verifier has one call chain and runs once. No cleanup path can reach a kernel."""
    return {mode.name: single_entry(mode.image, mode.sites) for mode in evidence.modes}


def single_entry(image: worker_image.Image, sites: list[counts.Site]) -> dict:
    """Decide the control-flow part for one executable, for every input.

    An indirect call may reach any function whose address the executable takes. The
    only such function that leads to a kernel must be the start routine of the worker
    thread, and its address must go nowhere but to `pthread_create`.
    """
    kernels = {image.function_at(site.address) for site in sites
               if set(site.units) - {"checksum_clmul64", "sha256"}}
    verify, = (image.function_at(site.address) for site in sites if "proof_verifications" in site.units)
    callers = image.callers()
    reach, work = set(kernels), list(kernels)
    while work:
        for caller, _ in callers.get(work.pop(), ()):
            if caller not in reach:
                reach.add(caller)
                work.append(caller)
    # A branch into the middle of a function can bypass both the entry
    # breakpoint and the caller check. Include data fixups and direct edges.
    def check_target(address: int) -> None:
        if address in image.text:
            start = image.function_at(address)
            require(start not in reach or start == address,
                    f"unproved interior target {address:#x} on a kernel path")

    for target in image.pointers | image.references:
        check_target(target)
    for owner in image.functions.values():
        for _, target, _ in owner.calls:
            check_target(target)
    entries = reach & image.taken
    require(len(entries) == 1, f"{len(entries)} functions that lead to a kernel can be called indirectly: "
            + ", ".join(sorted(image.functions[start].name[:60] for start in entries)))
    entry, = entries
    require(not callers.get(entry), "the thread entry has direct callers")
    require(entry not in image.pointers, "the thread entry is stored in static data")
    uses = image.materialized(entry)
    require(len(uses) == 1, "the thread entry is used in more than one place")
    function, address = uses[0]
    # Proving that the block is outside a loop is insufficient if an outer
    # caller can execute the entire launch routine more than once.
    launch = function
    visited = set()
    while True:
        require(launch.start not in visited and launch.start not in image.taken,
                "recursive or address-taken thread launcher")
        visited.add(launch.start)
        sources = callers.get(launch.start, ())
        if not sources:
            require(launch.name in ("main", "_main"), "thread launch is not rooted at main")
            break
        require(len(sources) == 1, "multiple calls to the thread launcher")
        _, site = sources[0]
        launch, launch_block = image.block_of(site)
        require(worker_image.repeated(launch)[launch_block] == 0, "thread launcher called inside a loop")
    _, block = image.block_of(address)
    require(worker_image.repeated(function)[block] == 0, "thread creation is inside a loop")
    op, operands = image.code[address]
    parts = worker_image.split(operands)
    require(parts[0] == "x2", "the thread entry is not the third pthread_create argument")
    if op == "add":
        require(address > block and image.code[address - 4][0] == "adrp"
                and worker_image.split(image.code[address - 4][1])[0] == parts[1],
                "unproved thread entry address")
    targets = {site: image.stubs.get(target) for site, target, kind in function.calls if kind == "call"}
    for site in function.blocks[block]:
        if site <= address:
            continue
        if site in targets:
            require(targets[site] == "_pthread_create", "thread entry goes to another function")
            break
        opcode, arguments = image.code[site]
        require(opcode != "blr" and not re.search(r"\b[wx]2\b", arguments),
                "thread entry may escape or be overwritten")
    else:
        raise ValueError("no straight-line call to pthread_create")
    # The native stub has no function body in the call graph. Retain the
    # launch block so a cleanup cannot enter it without calling the wrapper.
    launch_block = block
    # One chain of calls from the thread entry down to the verifier, outside any loop.
    chain, current = [], verify
    while current != entry:
        found = callers.get(current, [])
        require(len(found) == 1 and len(chain) < 32, f"{image.functions[current].name[:60]} has {len(found)} callers")
        caller, site = found[0]
        owner, block = image.block_of(site)
        require(worker_image.repeated(owner)[block] == 0, f"{owner.name[:60]} calls the verifier in a loop")
        chain.append(image.functions[current].name.split("::<")[0])
        current = caller
    # Everything that can run after a landing pad was entered, in any function.
    after, work = set(), []

    def visit(address: int) -> None:
        start = image.function_at(address)
        if start not in after:
            after.add(start)
            work.append(start)

    pads = indirect = 0
    for owner in image.functions.values():
        pads += len(owner.pads)
        blocks = worker_image.reachable(owner, owner.pads)
        if owner.start == function.start:
            require(launch_block not in blocks, "a landing pad reaches the thread launch block")
        for site, target, _ in owner.calls:
            if target not in image.stubs and image.block_of(site)[1] in blocks:
                visit(target)
        indirect += sum(image.block_of(site)[1] in blocks for site in owner.indirect)
        for site in sites:
            if image.function_at(site.address) == owner.start and image.function_at(site.address) in kernels:
                require(image.block_of(site.address)[1] not in blocks, f"cleanup in {owner.name[:60]} runs a kernel")
    while work:
        cleanup = image.functions[work.pop()]
        indirect += len(cleanup.indirect)
        for site, target, _ in cleanup.calls:
            if target not in image.stubs:
                visit(target)
    require(not after & kernels, "a landing pad leads to a kernel")
    require(entry not in after, "a landing pad leads to the thread entry")
    require(not after & visited, "a landing pad leads to a thread launcher")
    require(not indirect, "unresolved indirect calls reachable after a landing pad")
    return {"call_chain": chain[::-1], "thread_entry": image.functions[entry].name, "landing_pads": pads,
            "functions_after_a_landing_pad": len(after), "indirect_calls_after_a_landing_pad": indirect}


def system_interface(evidence: Evidence) -> dict:
    """The workers reach the system only through reviewed imports. None enters the kernel by itself."""
    facts = {}
    for mode in evidence.modes:
        image = mode.image
        direct = sorted({op for op, _ in image.code.values()} & {"svc", "hvc", "smc"})
        require(not direct, f"{mode.name}: the executable contains {direct}")
        unknown = image.imports - ACQUIRES - NEUTRAL - HOOKS
        require(not unknown, f"{mode.name}: unreviewed imports {sorted(unknown)}")
        facts[mode.name] = {"imports": len(image.imports), "memory_sources": sorted(image.imports & ACQUIRES)}
    return facts


def native_storage(evidence: Evidence) -> dict:
    """Every native request, including TLS and direct mappings, fits before acquisition."""
    facts = {}
    for mode in evidence.modes:
        require(HOOKS <= mode.image.imports, f"{mode.name}: the native meter is not linked")
        rows = [row["report"] for row in (*mode.campaign, *mode.boundaries) if row["case"].code not in (3, 73)]
        require(rows, "missing native observations")
        charges = []
        for report in rows:
            values = report["native_malloc_bytes"], report["native_mapping_bytes"]
            allowance = probe.native_allowance(report)
            require(all(type(v) is int and v >= 0 for v in values) and sum(values) <= allowance,
                    "missing or inconsistent native observation")
            charges.append(sum(values))
        sweep = mode.stamp_sweep
        require(sweep["stamp_native_observations"] == sweep["shapes"] > 0,
                f"{mode.name}: missing native observations in stamp sweep")
        # The template is a static per-thread extent. A callback may already
        # include it in a larger allocation. Do not infer independent charges.
        tls = mode.image.thread_storage
        require(0 < tls["template_bytes"] <= rows[0]["native_allowance_bytes"],
                "one main-image TLS template exceeds the native allowance")
        facts[mode.name] = {"allowance_bytes": rows[0]["native_allowance_bytes"],
                            "largest_observed_bytes": max(max(charges), sweep["largest_stamp_native_bytes"]),
                            "observations": len(rows) + sweep["stamp_native_observations"],
                            "main_image_tls": tls}
    raise Unproven("Darwin callbacks run after acquisition. TLS, unreported storage and pre-admission remain unbounded.",
                   facts)


def heap_containment(evidence: Evidence) -> dict:
    """Replay every buddy transition and bound placement for the typed request grammar."""
    bound = allocations.report(evidence.repo)["maximum"]
    require(bound["prefix_upper_bytes"] <= 32 << 20, "typed buddy placement exceeds the heap")
    facts = {}
    for mode in evidence.modes:
        rows = [row["report"] for row in (*mode.campaign, *mode.boundaries) if row["case"].code not in (2, 3, 73)]
        require(rows and all(row["arena_max_block_end"] <= row["heap_reserved_bytes"] for row in rows),
                "observed arena prefix exceeds the reservation")
        sweep = mode.stamp_sweep
        prefix = max(sweep["largest_stamp_prefix_bytes"], max(report["arena_max_block_end"] for report in rows))
        require(prefix <= rows[0]["heap_reserved_bytes"], "stamp prefix exceeds the reservation")
        facts[mode.name] = {"reserved_bytes": rows[0]["heap_reserved_bytes"],
                            "typed_prefix_upper_bytes": bound["prefix_upper_bytes"],
                            "largest_prefix_bytes": prefix,
                            "largest_sum_of_requests_bytes": max(sweep["largest_stamp_total_block_bytes"],
                                                                 max(r["arena_total_block_bytes"] for r in rows))}
    return facts


def stack_graph(image: worker_image.Image) -> dict:
    """Compute a conservative direct depth. Never collapse recursion into a single frame."""
    graph = {start: image.callees(fn) for start, fn in image.functions.items()}
    depths = {}
    cycles = 0
    for group in worker_image.components(graph):
        if len(group) > 1 or group[0] in graph[group[0]]:
            cycles += 1
            continue
        head, = group
        # Components arrive callees first. A recursive sibling leaves its
        # own path unresolved but cannot erase a finite direct path.
        finite = (depths[c] for c in graph[head] if c in depths)
        depths[head] = image.functions[head].frame + max(finite, default=0)
    return {"recursive_components": cycles, "indirect_sites": sum(len(f.indirect) for f in image.functions.values()),
            "native_sites": sum(target in image.stubs for f in image.functions.values() for _, target, _ in f.calls),
            "maximum_acyclic_direct_bytes": max(depths.values(), default=0)}


def stack_containment(evidence: Evidence) -> dict:
    """All call paths, including recursive, native and indirect edges, fit the supplied stack."""
    facts = {}
    for mode in evidence.modes:
        largest = max(mode.image.functions.values(), key=lambda function: function.frame)
        require(largest.frame < GUARD, f"{mode.name}: {largest.name[:60]} needs {largest.frame} bytes in one step")
        rows = [row["report"] for row in (*mode.campaign, *mode.boundaries) if row["case"].code not in (3, 73)]
        require(rows and all(r["guard_bytes"] == 2 * GUARD for r in rows), "wrong guard size")
        observed = max(mode.stamp_sweep["largest_stamp_stack_sample_bytes"],
                       max(r["stack_observed_bytes"] for r in rows))
        usable = rows[0]["stack_usable_bytes"]
        graph = stack_graph(mode.image)
        require(0 < observed <= usable and graph["maximum_acyclic_direct_bytes"] <= usable, "stack size exceeded")
        facts[mode.name] = {"largest_frame_bytes": largest.frame, "guard_bytes": GUARD, "usable_bytes": usable,
                            "allocator_sample_bytes": observed, **graph}
    if any(row[key] for row in facts.values() for key in ("recursive_components", "indirect_sites", "native_sites")):
        raise Unproven("Allocator samples and guard pages do not bound recursion, indirect calls or native frames.", facts)
    return facts


def refusal_outcomes(evidence: Evidence) -> dict:
    """Every refusal is covered by a checked outcome or a proof of unreachability."""
    facts = {}
    for mode in evidence.modes:
        samples = [*mode.campaign, *mode.boundaries]
        outcomes = Counter(f"exit {row['case'].code} {row['case'].outcome}" for row in samples)
        stages = {row["case"].stage or row["case"].outcome for row in samples}
        if mode.stamp_sweep["shapes"]:
            stages.add("stamp")
        scheduled = set().union(*(table.keys() for table in evidence.permutations.values()))
        missing = sorted(scheduled - stages)
        facts[mode.name] = {"cases": len(samples), "boundary_cases": len(mode.boundaries),
                            "outcomes": dict(sorted(outcomes.items())),
                            "stamp_refusals": mode.stamp_sweep["shapes"],
                            "unwitnessed_campaign_stages": missing}
    if any(f["unwitnessed_campaign_stages"] for f in facts.values()):
        raise Unproven("Campaign controls do not cover all scheduled exits. See unwitnessed stages.", facts)
    return facts


def allocation_sequence(evidence: Evidence) -> dict:
    """Every admitted input follows the typed request sequence through its terminal stage."""
    allocations.report(evidence.repo)  # Refuses unreviewed source.
    facts = {}
    for mode in evidence.modes:
        complete, prefixes = {}, {}
        # The deliberately damaged derived fields are fixed-width mutations
        # reconstructed by boundaries from the same checked original.
        originals = {r["fixture"]: worker_shapes.Context.read(r["case"].context).shape
                     for r in mode.campaign if r["case"].name == "original"}
        require(originals.keys() == FIXTURES.keys(), "missing original fixture for allocation replay")
        for row in (*mode.campaign, *mode.boundaries):
            case = row["case"]
            stage = case.name.removeprefix("bad_") if case.stage == "context_check" else case.stage
            if stage not in allocations.STAGES:
                continue
            name = f"{row['fixture']}/{case.name}"
            require(row["journal"] is not None, f"{mode.name}: {name}: missing typed journal")
            shape = originals[row["fixture"]]
            require(shape[0] == FIXTURES[row["fixture"]], f"{mode.name}: {name}: wrong roster size")
            if stage not in refusals.DIGEST_FIELDS:
                require(worker_shapes.Context.read(case.context).shape == shape,
                        f"{mode.name}: {name}: context shape differs")
            wanted = allocations.requests(*shape, stage)
            found = worker_shapes.difference(row["journal"].read_bytes(), wanted)
            require(found is None, f"{mode.name}: {name}: {found}")
            target = complete if stage in ("proof", "complete") else prefixes
            target[name] = {"shape": shape, "stage": stage, "requests": len(wanted)}
        require(all(f"{name}/original" in complete for name in FIXTURES), f"{mode.name}: a fixture has no journal")
        facts[mode.name] = {"whole_inputs": complete, "refusal_prefixes": prefixes, **mode.stamp_sweep}
    if any(not row["all_shape_combinations_observed"] for row in facts.values()):
        raise Unproven("The shape sweep ends at stamp refusal. Full proof paths on the other shapes "
                       "and allocations on malformed paths still need correspondence evidence.", facts)
    return facts


def largest_ballot(evidence: Evidence) -> dict:
    """No admitted shape requests more than a fixture that completed inside the reservation."""
    bound = allocations.maximum()
    shape = tuple(bound["shape"].values())
    facts = {"derived_maximum_bytes": bound["bytes"], "shape": bound["shape"]}
    for mode in evidence.modes:
        rows = [row["report"] for row in mode.campaign if row["case"].stage == "complete"
                and worker_shapes.Context.read(row["case"].context).shape == shape]
        require(rows, f"{mode.name}: no fixture of the largest shape {shape} completed")
        total = {report["arena_total_block_bytes"] for report in rows}
        require(total == {bound["bytes"]}, f"{mode.name}: {sorted(total)} bytes differ from the derived {bound['bytes']}")
        require(max(bound["bytes"], bound["prefix_upper_bytes"]) <= rows[0]["heap_reserved_bytes"],
                "the largest ballot does not fit the reservation")
        facts[mode.name] = {"completed": len(rows), "headroom_bytes": rows[0]["heap_reserved_bytes"] - bound["prefix_upper_bytes"]}
    return facts


SCHEDULE, WORKSPACE = model.OPEN_TERMS
OBLIGATIONS = (
    (SCHEDULE, current_executables), (SCHEDULE, kernel_inventory), (SCHEDULE, kernel_counts),
    (SCHEDULE, kernel_maximum), (SCHEDULE, exceptional_paths),
    (WORKSPACE, current_executables), (WORKSPACE, system_interface), (WORKSPACE, native_storage),
    (WORKSPACE, heap_containment), (WORKSPACE, stack_containment), (WORKSPACE, refusal_outcomes),
    (WORKSPACE, allocation_sequence), (WORKSPACE, largest_ballot),
)


def evaluate(workers: Path | None, repo: Path = ROOT) -> dict:
    """Decide every obligation. A term remains while any of its obligations is open."""
    failures = (OSError, ValueError, LookupError, TypeError, AttributeError, ArithmeticError, RecursionError,
                struct.error, subprocess.CalledProcessError)
    try:
        evidence, missing = Evidence(workers, repo), None
    except failures as error:
        evidence, missing = None, error
    decided, rows = {}, []
    for term, check in OBLIGATIONS:
        if check not in decided:
            try:
                if missing is not None:
                    raise missing
                decided[check] = {"closed": True, "facts": check(evidence)}
            except Unproven as error:
                decided[check] = {"closed": False, "open_because": str(error), "facts": error.facts}
            except failures as error:
                decided[check] = {"closed": False, "open_because": str(error) or type(error).__name__}
        rows.append({"term": term, "obligation": check.__name__, "statement": check.__doc__.splitlines()[0],
                     **decided[check]})
    remaining = list(dict.fromkeys(row["term"] for row in rows if not row["closed"]))
    return {"schema": "parliament-ballot-worker-obligations-v1", "obligations": rows, "terms_remaining": remaining,
            "trusted_base": list(TRUSTED_BASE), "profile_qualified": False}


def main(argv: list[str] | None = None) -> int:
    """Print the ledger."""
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("--workers", type=Path, help="evidence directory of both finished workers")
    parser.add_argument("--require-complete", action="store_true", help="fail while an obligation is open")
    args = parser.parse_args(argv)
    result = evaluate(args.workers)
    print(json.dumps(result, indent=2, sort_keys=True))
    return int(args.require_complete and bool(result["terms_remaining"]))


if __name__ == "__main__":
    raise SystemExit(main())
