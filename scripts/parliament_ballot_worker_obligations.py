#!/usr/bin/env python3
"""Derive the two resource terms from the finished canonical workers.

Prerequisites: Python 3.11+, macOS on Apple silicon with Xcode's llvm-objdump and
dyld_info, and one directory with the evidence of a build of the current checkout:

    DIR/{accel,portable}/canonical_resource_probe   the finished worker
    DIR/{accel,portable}/build-record.json          its build, source.sha256 and features.json
    DIR/{accel,portable}/campaign/                  check_parliament_ballot_canonical_resources.py
    DIR/{accel,portable}/sites.json                 parliament_ballot_site_counts.py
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
import struct
import subprocess
from types import SimpleNamespace

if __package__:
    from . import (check_parliament_ballot_canonical_resources as probe,
                   check_parliament_ballot_cold as cold,
                   check_parliament_ballot_resource_accounting as model,
                   parliament_ballot_site_counts as counts,
                   parliament_ballot_verifier_schedule as schedule,
                   parliament_ballot_worker_allocations as allocations,
                   parliament_ballot_worker_image as worker_image,
                   parliament_ballot_worker_shapes as worker_shapes)
else:
    import check_parliament_ballot_canonical_resources as probe
    import check_parliament_ballot_cold as cold
    import check_parliament_ballot_resource_accounting as model
    import parliament_ballot_site_counts as counts
    import parliament_ballot_verifier_schedule as schedule
    import parliament_ballot_worker_allocations as allocations
    import parliament_ballot_worker_image as worker_image
    import parliament_ballot_worker_shapes as worker_shapes

ROOT = Path(__file__).resolve().parents[1]
MODES = ("accel", "portable")
FIXTURES = {name: int(name[1:].partition("-")[0]) for name in cold.FULL}
WORKER = "crates/iroha_parliament_ballot/examples/canonical_resource_probe"
BUILD = ("cargo build --jobs 1 --locked --release -p iroha_parliament_ballot "
         "--example canonical_resource_probe --example canonical_resource_fixtures --message-format json")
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
        require(path.is_file() and probe.digest(path.read_bytes()) == value, f"missing or changed file: {name}")
        members[name] = value
    require(members, "empty evidence manifest")
    if exhaustive:
        files = {p.relative_to(root).as_posix() for p in root.rglob("*") if p.is_file()}
        require(files == members.keys() | {"SHA256SUMS"} and "SHA256SUMS" not in members,
                "campaign inventory omits evidence or contains unexpected files")
    return members


def check_features(mode: str, rows: list[dict]) -> None:
    """Bind exact feature lists to the local packages that supplied the example and providers."""
    require(mode in MODES and isinstance(rows, list) and all(isinstance(r, dict) for r in rows),
            "invalid Cargo feature evidence")
    for target in ("canonical_resource_probe", "canonical_resource_fixtures", "iroha_parliament_ballot",
                   "iroha_parliament_ballot_proof", "iroha_zkp_vole", "aes"):
        package = "iroha_parliament_ballot" if target.startswith("canonical_") else target
        manifest = f"crates/{package}/Cargo.toml"
        expected = ["accel"] if mode == "accel" else []
        if package == "aes":
            manifest = "vendor/aes/Cargo.toml"
            expected = ["hardware", "zeroize"] if mode == "accel" else ["zeroize"]
        found = [(row["manifest"], row["features"]) for row in rows if row["target"] == target]
        require(found == [(manifest, expected)], f"{mode}: {target} provider or features differ")


def check_invocation(invocation: dict, case: probe.Case, manifest: dict, folder: Path) -> None:
    """Derive every argument again, including options that induce the refusal."""
    options = {"--network": manifest["network_id"], "--body": manifest["body_instance_id"]}
    options.update(zip(case.options[::2], case.options[1::2]))
    options["--journal"] = str(folder / "journal.bin")
    arguments = [str(folder.parents[1] / "canonical_resource_probe")]
    for name, content in (("envelope", case.envelope), ("context", case.context)):
        arguments.append("--borrowed-oversize" if content is None else str(folder / (name + ".norito")))
    arguments.extend(part for pair in options.items() for part in pair)
    expected = {"command": arguments, "input_lengths": list(case.lengths), "expected_exit": case.code,
                "expected_outcome": case.outcome, "expected_stage": case.stage}
    require(json.dumps(invocation, sort_keys=True) == json.dumps(expected, sort_keys=True),
            f"{folder.name}: invocation differs from the required case")


class Mode:
    """The evidence of one build mode. Nothing is cached outside this object."""

    def __init__(self, root: Path, mode: str):
        self.name, self.directory = mode, root.resolve() / mode
        self.worker = (self.directory / "canonical_resource_probe").read_bytes()

    def json(self, name: str) -> dict:
        """Read one evidence file and refuse duplicate keys."""
        return probe.strict_json((self.directory / name).read_text())

    @cached_property
    def image(self) -> worker_image.Image:
        """The parsed executable, bound to the build record."""
        image = worker_image.Image.load(self.directory / "canonical_resource_probe")
        require(image.sha256 == probe.digest(self.worker) == self.json("build-record.json")["worker_sha256"],
                f"{self.name}: worker differs from its build record")
        return image

    @cached_property
    def sites(self) -> list[counts.Site]:
        """All kernel blocks of the executable."""
        return counts.inventory(self.image, self.name)

    @cached_property
    def campaign(self) -> list[dict]:
        """Check every retained case again from its raw evidence."""
        root = self.directory / "campaign"
        require((root / "canonical_resource_probe").read_bytes() == self.worker, f"{self.name}: campaign of another worker")
        require((root / "build-record.json").read_bytes() == (self.directory / "build-record.json").read_bytes(),
                f"{self.name}: campaign records another build")
        members = checked_manifest((root / "SHA256SUMS").read_bytes(), root, exhaustive=True)
        summary = self.json("campaign/summary.json")
        require(summary["pass"] is True and summary["worker_sha256"] == probe.digest(self.worker)
                and summary["build_mode_label"] == self.name and summary["worker_unchanged"] is True
                and summary["complete_required_fixture_set"] is True and summary["profile_qualified"] is False,
                f"{self.name}: incomplete or inconsistent campaign summary")
        fixtures = cold.load_fixtures([self.directory.parent / "fixtures" / name for name in FIXTURES], {})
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
                for part, content in (("envelope", case.envelope), ("context", case.context)):
                    require(content is None or (case_root / f"{part}.norito").read_bytes() == content,
                            f"{self.name}: {name}/{case.name} ran on other input")
                check_invocation(probe.strict_json((case_root / "invocation.json").read_text()),
                                 case, manifest, case_root)
                raw = probe.strict_json((case_root / "raw.json").read_text())
                result = SimpleNamespace(returncode=raw["raw_exit"], stdout=(case_root / "stdout.txt").read_text(),
                                         stderr=(case_root / "stderr.txt").read_text(), supervisor_evidence=raw)
                report = probe.validate(case, result)
                journal = case_root / "journal.bin"
                if case.code not in (3, 73):
                    probe.validate_journal(report, journal.read_bytes() if journal.is_file() else None)
                else:
                    require(not journal.exists(), "unexpected partial journal")
                saved = probe.strict_json((case_root / "result.json").read_text())
                require(saved["pass"] is True and saved["returncode"] == case.code and saved["case"] == case.name
                        and saved["report"] == report and summary["cases"][len(rows)] == {"fixture": name, **saved},
                        f"{self.name}: {name}/{case.name} result differs from raw observation")
                rows.append({"fixture": name, "seats": seats, "case": case, "report": report,
                             "journal": journal if journal.is_file() else None})
        require(len(rows) == summary["observations"] == len(summary["cases"]), "campaign count differs")
        return rows


class Evidence:
    """Both modes, the counting library and the checkout they are compared with."""

    def __init__(self, root: Path | None, repo: Path):
        require(root is not None, "no worker executables were supplied (--workers DIR)")
        self.root, self.repo = Path(root), repo
        self.modes = [Mode(self.root, mode) for mode in MODES]

    @cached_property
    def permutations(self) -> dict[int, dict[str, int]]:
        """Scheduled Keccak permutations by list size and outcome. Refuses unreviewed source."""
        return {seats: schedule.canonical_vote_permutations(self.repo, seats) for seats in set(FIXTURES.values())}


# Obligations. Each returns its facts or raises with the reason why it is open. ---------


def current_executables(evidence: Evidence) -> dict:
    """Both workers were built from exactly the files in this checkout, in the two reviewed ways."""
    facts = {}
    for mode in evidence.modes:
        record = mode.json("build-record.json")
        command = BUILD.split() + (["--features", "accel"] if mode.name == "accel" else [])
        require(record["mode"] == mode.name and record["build"] == command and record["profile"] == "release",
                f"{mode.name}: unexpected build")
        raw = (mode.directory / "source.sha256").read_bytes()
        features = (mode.directory / "features.json").read_bytes()
        require(probe.digest(raw) == record["source_manifest_sha256"]
                and probe.digest(features) == record["features_sha256"], f"{mode.name}: build record is incomplete")
        require(record["target"] == "aarch64-apple-darwin" and record["qualification"] is False
                and f"commit-hash: {model.RUST_REVISION}" in record["compiler"].splitlines()
                and "host: aarch64-apple-darwin" in record["compiler"].splitlines(),
                f"{mode.name}: wrong compiler or target")
        require(probe.digest((mode.directory / "canonical_resource_fixtures").read_bytes()) == record["generator_sha256"],
                f"{mode.name}: generator changed")
        log = (evidence.root / f"build-{mode.name}.out").read_bytes()
        require(probe.digest(log) == record["cargo_output_sha256"], f"{mode.name}: changed Cargo log")
        artifacts = [probe.strict_json(line) for line in log.decode().splitlines()]
        require((evidence.root / f"build-{mode.name}.exit").read_text() == "0\n"
                and artifacts and all(e.get("reason") != "build-finished" for e in artifacts[:-1])
                and artifacts[-1].get("reason") == "build-finished" and artifacts[-1]["success"] is True,
                "unsuccessful or truncated Cargo build")
        feature_rows = probe.strict_json(features.decode())
        check_features(mode.name, feature_rows)
        observed = []
        for event in artifacts:
            if event["reason"] != "compiler-artifact":
                continue
            path = Path(event["manifest_path"])
            local = path.is_relative_to(evidence.repo)
            require(local or event["package_id"].startswith("registry+"), "unrecorded external dependency")
            observed.append({"target": event["target"]["name"], "package": event["package_id"],
                             "manifest": str(path.relative_to(evidence.repo)) if local else None,
                             "features": event["features"]})
            if event["target"]["name"] in ("canonical_resource_fixtures", "canonical_resource_probe"):
                require(event["fresh"] is False and event["target"]["kind"] == ["example"]
                        and Path(event["executable"]) == evidence.root.resolve() / "target/release/examples" / event["target"]["name"],
                        "stale or mismatched example")
        require(observed == feature_rows, f"{mode.name}: feature evidence differs from Cargo")
        listed = checked_manifest(raw, evidence.repo, exhaustive=False)
        needed = {*model.SOURCE_MANIFESTS, *cold.REQUIRED_SOURCES, ".cargo/config.toml", WORKER + ".rs",
                  WORKER + "/site_counter.c", WORKER + "/site_counter_test.c",
                  "crates/iroha_parliament_ballot/examples/canonical_resource_fixtures.rs"}
        for row in feature_rows:
            if row["manifest"] is None:
                continue
            package = (evidence.repo / row["manifest"]).parent
            needed.add(row["manifest"])
            if (package / "build.rs").is_file():
                needed.add(str((package / "build.rs").relative_to(evidence.repo)))
            for folder in ("src", "native"):
                needed.update(str(p.relative_to(evidence.repo)) for p in (package / folder).rglob("*") if p.is_file())
        for directory in (*model.SOURCE_DIRECTORIES, WORKER, "crates/iroha_parliament_ballot/src",
                          "crates/iroha_data_model/src", "crates/norito/src"):
            needed |= {str(path.relative_to(evidence.repo)) for path in (evidence.repo / directory).rglob("*.rs")}
        require(needed <= listed.keys(), f"{mode.name}: build record omits {sorted(needed - listed.keys())[:3]}")
        facts[mode.name] = {"worker_sha256": mode.image.sha256, "source_files": len(listed)}
    require(len({(mode.directory / "source.sha256").read_bytes() for mode in evidence.modes}) == 1,
            "workers have different source inventories")
    require(len({row["worker_sha256"] for row in facts.values()}) == 2, "both modes name the same executable")
    return facts


def kernel_inventory(evidence: Evidence) -> dict:
    """The whole executable has one Keccak kernel and one verifier, and only reviewed AES providers."""
    facts = {}
    for mode in evidence.modes:
        units = Counter()
        for site in mode.sites:
            units.update(site.units.keys())
        facts[mode.name] = {"kernel_blocks": len(mode.sites), "blocks_by_unit": dict(sorted(units.items()))}
    return facts


def counter_test(evidence: Evidence) -> str:
    """Replay all six counts, including the refusal to reuse an armed page."""
    root = evidence.root
    for stage in ("compile-counter", "compile-test", "test-address", "counter-test", "reject-stale"):
        expected = "75\n" if stage == "reject-stale" else "0\n"
        require((root / f"{stage}.exit").read_text() == expected, f"failed counter control: {stage}")
    start = int((root / "test-address.out").read_text(), 16)
    require(0 < start < 1 << 64 and start % 4 == 0, "invalid test address")
    addresses = [start + 4 * i for i in range(counts.SLOTS)]
    hits = counts.read_page((root / "counter-test.bin").read_bytes(), addresses)
    counter = probe.strict_json((root / "counter.json").read_text())
    library = probe.digest((root / "site_counter.dylib").read_bytes())
    require(hits == dict.fromkeys(addresses, 9)
            and counter["counts"] == {str(address): count for address, count in hits.items()}
            and counter["counter_sha256"] == library
            and counter["source_sha256"] == probe.digest((evidence.repo / WORKER / "site_counter.c").read_bytes())
            and counter["test_sha256"] == probe.digest((root / "site_counter_test").read_bytes()),
            "counter self-test or source differs")
    return library


def kernel_counts(evidence: Evidence) -> dict:
    """In every campaign case the workers ran exactly the scheduled cipher and hash work."""
    facts = {}
    for mode in evidence.modes:
        data = mode.json("sites.json")
        require(data["schema"] == "parliament-ballot-site-counts-v2"
                and data["worker_sha256"] == mode.image.sha256 and data["mode"] == mode.name,
                f"{mode.name}: counts of another worker")
        require(data["counter_sha256"] == counter_test(evidence), f"{mode.name}: counts of another library")
        listed = [{**row, "address": int(row["address"], 16)} for row in data["sites"]]
        require(listed == [{"address": s.address, "function": s.function, "depth": s.depth, "units": s.units}
                           for s in mode.sites], f"{mode.name}: counted sites differ from the executable")
        rows = {(row["fixture"], row["case"]): row for row in data["cases"]}
        expected = {(row["fixture"], row["case"].name): row for row in mode.campaign}
        require(rows.keys() == expected.keys() and len(rows) == len(data["cases"]), f"{mode.name}: cases are missing")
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
            measured = counts.totals(mode.sites, counts.verify_pages(row, mode.sites, case))
            wanted = counts.required(case, evidence.permutations[expected[key]["seats"]])
            try:
                seen["/".join(key)] = counts.compare(mode.name, measured, wanted)
            except ValueError as error:
                raise ValueError(f"{mode.name}: {'/'.join(key)}: {error}") from error
        facts[mode.name] = seen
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
        facts[role] = {**bounds, **arithmetic}
        if role == "vote":
            require(bounds == counts.maximum(), "counted vote schedule differs")
    largest = [evidence.permutations[n]["complete"] for n in sorted(set(FIXTURES.values()))]
    require(largest == sorted(largest), "hash work is not monotone in the list size")
    facts["vote"]["keccak_f1600"] = largest[-1]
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
    entries = reach & image.taken
    require(len(entries) == 1, f"{len(entries)} functions that lead to a kernel can be called indirectly: "
            + ", ".join(sorted(image.functions[start].name[:60] for start in entries)))
    entry, = entries
    require(not callers.get(entry), "the thread entry has direct callers")
    require(entry not in image.pointers, "the thread entry is stored in static data")
    uses = image.materialized(entry)
    require(len(uses) == 1, "the thread entry is used in more than one place")
    function, address = uses[0]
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
        rows = [row["report"] for row in mode.campaign if row["case"].code not in (3, 73)]
        require(rows, "missing native observations")
        charges = []
        for report in rows:
            values = report["native_malloc_bytes"], report["native_mapping_bytes"]
            allowance = (64 << 20) - report["workspace_reserved_bytes"]
            require(all(type(v) is int and v >= 0 for v in values)
                    and report["native_allowance_bytes"] == allowance and sum(values) <= allowance
                    and report["native_storage_enforced"] is False, "missing or inconsistent native observation")
            charges.append(sum(values))
        facts[mode.name] = {"allowance_bytes": rows[0]["native_allowance_bytes"],
                            "largest_observed_bytes": max(charges), "observations": len(rows)}
    raise Unproven("Darwin callbacks run after acquisition. TLS, unreported storage and pre-admission remain unbounded.",
                   facts)


def heap_containment(evidence: Evidence) -> dict:
    """Replay every buddy transition and bound placement for the typed request grammar."""
    bound = allocations.report(evidence.repo)["maximum"]
    require(bound["prefix_upper_bytes"] <= 32 << 20, "typed buddy placement exceeds the heap")
    facts = {}
    for mode in evidence.modes:
        rows = [row["report"] for row in mode.campaign if row["case"].code not in (2, 3, 73)]
        require(rows and all(row["arena_max_block_end"] <= row["heap_reserved_bytes"] for row in rows),
                "observed arena prefix exceeds the reservation")
        facts[mode.name] = {"reserved_bytes": rows[0]["heap_reserved_bytes"],
                            "typed_prefix_upper_bytes": bound["prefix_upper_bytes"],
                            "largest_prefix_bytes": max(report["arena_max_block_end"] for report in rows),
                            "largest_sum_of_requests_bytes": max(report["arena_total_block_bytes"] for report in rows)}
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
        if graph[head] <= depths.keys():
            depths[head] = image.functions[head].frame + max((depths[c] for c in graph[head]), default=0)
    return {"recursive_components": cycles, "indirect_sites": sum(len(f.indirect) for f in image.functions.values()),
            "native_sites": sum(target in image.stubs for f in image.functions.values() for _, target, _ in f.calls),
            "maximum_acyclic_direct_bytes": max(depths.values(), default=0)}


def stack_containment(evidence: Evidence) -> dict:
    """All call paths, including recursive, native and indirect edges, fit the supplied stack."""
    facts = {}
    for mode in evidence.modes:
        largest = max(mode.image.functions.values(), key=lambda function: function.frame)
        require(largest.frame < GUARD, f"{mode.name}: {largest.name[:60]} needs {largest.frame} bytes in one step")
        rows = [row["report"] for row in mode.campaign if row["case"].code not in (3, 73)]
        require(rows and all(r["guard_bytes"] == 2 * GUARD for r in rows), "wrong guard size")
        observed = max(r["stack_observed_bytes"] for r in rows)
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
        outcomes = Counter(f"exit {row['case'].code} {row['case'].outcome}" for row in mode.campaign)
        stages = {row["case"].stage or row["case"].outcome for row in mode.campaign}
        missing = sorted(evidence.permutations[1000].keys() - stages)
        facts[mode.name] = {"cases": len(mode.campaign), "outcomes": dict(sorted(outcomes.items())),
                            "unwitnessed_campaign_stages": missing}
    if any(f["unwitnessed_campaign_stages"] for f in facts.values()):
        raise Unproven("Campaign controls do not cover all scheduled exits. See unwitnessed stages.", facts)
    return facts


def allocation_sequence(evidence: Evidence) -> dict:
    """The compiled workers made exactly the requests of the typed source model."""
    allocations.report(evidence.repo)  # Refuses unreviewed source.
    facts = {}
    for mode in evidence.modes:
        complete = {}
        for row in mode.campaign:
            stage = row["case"].stage
            if row["journal"] is None or stage not in allocations.STAGES:
                continue
            shape = worker_shapes.Context.read(row["case"].context).shape
            wanted = allocations.requests(*shape, stage)
            found = worker_shapes.difference(row["journal"].read_bytes(), wanted)
            name = f"{row['fixture']}/{row['case'].name}"
            require(found is None, f"{mode.name}: {name}: {found}")
            complete[name] = {"shape": shape, "requests": len(wanted)}
        require({name.partition("/")[0] for name in complete} == set(FIXTURES), f"{mode.name}: a fixture has no journal")
        base = (mode.directory / "campaign/s3-valid/original/context.norito").read_bytes()
        facts[mode.name] = {"whole_inputs": complete,
                            **worker_shapes.check(mode.json("shapes.json"), mode.image.sha256, base,
                                                  (mode.directory / "campaign/s3-valid/original/envelope.norito").read_bytes())}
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
