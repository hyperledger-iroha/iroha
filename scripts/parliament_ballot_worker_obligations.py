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
import struct
import subprocess
from types import SimpleNamespace

if __package__:
    from . import (check_parliament_ballot_canonical_resources as probe,
                   check_parliament_ballot_resource_accounting as model,
                   parliament_ballot_site_counts as counts,
                   parliament_ballot_verifier_schedule as schedule,
                   parliament_ballot_worker_allocations as allocations,
                   parliament_ballot_worker_image as worker_image,
                   parliament_ballot_worker_shapes as worker_shapes)
else:
    import check_parliament_ballot_canonical_resources as probe
    import check_parliament_ballot_resource_accounting as model
    import parliament_ballot_site_counts as counts
    import parliament_ballot_verifier_schedule as schedule
    import parliament_ballot_worker_allocations as allocations
    import parliament_ballot_worker_image as worker_image
    import parliament_ballot_worker_shapes as worker_shapes

ROOT = Path(__file__).resolve().parents[1]
MODES = ("accel", "portable")
FIXTURES = {"s3-valid": 3, "s500-valid": 500, "s1000-valid": 1000, "s1000-late-invalid": 1000}
WORKER = "crates/iroha_parliament_ballot/examples/canonical_resource_probe"
BUILD = ("cargo build --jobs 1 --locked --release -p iroha_parliament_ballot "
         "--example canonical_resource_probe --example canonical_resource_fixtures")
GUARD = 16384  # One native page of an Apple ARM64 system on each side of the stack.
# Imported functions that obtain memory for the process. The native meter sees all of
# them: malloc entry points through malloc_logger, mappings through __syscall_logger.
ACQUIRES = {
    "_malloc", "_realloc", "_posix_memalign", "_mmap", "_opendir", "_pthread_create", "_pthread_mutex_init",
    "_dispatch_semaphore_create", "__tlv_bootstrap", "__tlv_atexit", "__Unwind_RaiseException",
    "__Unwind_Backtrace", "__Unwind_Resume", "_getcwd", "_strerror_r", "_pthread_attr_init",
}
# The remaining imports use memory of the caller or give memory back.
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
    "The macOS allocator and kernel report every request to the two logging hooks that they export.",
    "The accounting covers macOS on Apple silicon. Other targets have no native meter and stay open.",
)
require = worker_image.require


class Mode:
    """The evidence of one build mode. Nothing is cached outside this object."""

    def __init__(self, root: Path, mode: str):
        self.name, self.directory = mode, root / mode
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
        members = {}
        for line in (root / "SHA256SUMS").read_text().splitlines():
            digest, name = line.split("  ", 1)
            members[name] = digest
            require(probe.digest((root / name).read_bytes()) == digest, f"{self.name}: campaign file changed: {name}")
        rows = []
        for name, seats in FIXTURES.items():
            folder = root / name
            manifest = probe.strict_json((folder / "manifest.json").read_text())
            inputs = [(folder / "original" / part).read_bytes() for part in ("envelope.norito", "context.norito")]
            probe.validate_fixture(manifest, *inputs)
            require(manifest["seats"] == seats and name == f"s{seats}-{manifest['variant']}", "fixture is mislabeled")
            for case in probe.cases(*inputs, manifest["variant"], manifest["alternate_network_id"]):
                case_root = folder / case.name
                require(all(f"{name}/{case.name}/{part}" in members for part in ("raw.json", "stdout.txt", "invocation.json")),
                        f"{self.name}: missing case {name}/{case.name}")
                for part, content in (("envelope", case.envelope), ("context", case.context)):
                    require(content is None or (case_root / f"{part}.norito").read_bytes() == content,
                            f"{self.name}: {name}/{case.name} ran on other input")
                raw = probe.strict_json((case_root / "raw.json").read_text())
                result = SimpleNamespace(returncode=raw["raw_exit"], stdout=(case_root / "stdout.txt").read_text(),
                                         stderr=(case_root / "stderr.txt").read_text(), supervisor_evidence=raw)
                report = probe.validate(case, result)
                journal = case_root / "journal.bin"
                if case.code not in (3, 73):
                    probe.validate_journal(report, journal.read_bytes() if journal.is_file() else None)
                rows.append({"fixture": name, "seats": seats, "case": case, "report": report,
                             "journal": journal if journal.is_file() else None})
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
        listed = dict(reversed(line.split("  ", 1)) for line in raw.decode().splitlines())
        changed = [name for name, digest in listed.items()
                   if not (evidence.repo / name).is_file() or probe.digest((evidence.repo / name).read_bytes()) != digest]
        require(not changed, f"{mode.name}: {len(changed)} source files changed since the build, first {changed[:3]}")
        needed = {"Cargo.lock", "Cargo.toml", "rust-toolchain.toml", WORKER + ".rs"}
        for directory in (*model.SOURCE_DIRECTORIES, WORKER, "crates/iroha_parliament_ballot/src",
                          "crates/iroha_data_model/src", "crates/norito/src"):
            needed |= {str(path.relative_to(evidence.repo)) for path in (evidence.repo / directory).rglob("*.rs")}
        require(needed <= listed.keys(), f"{mode.name}: build record omits {sorted(needed - listed.keys())[:3]}")
        for package in ("iroha_parliament_ballot_proof", "iroha_zkp_vole"):
            found = [row["features"] for row in json.loads(features) if row["target"] == package]
            require(found and all(("accel" in row) == (mode.name == "accel") for row in found),
                    f"{mode.name}: {package} was built with other features")
        facts[mode.name] = {"worker_sha256": mode.image.sha256, "source_files": len(listed)}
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


def kernel_counts(evidence: Evidence) -> dict:
    """In every campaign case the workers ran exactly the scheduled cipher and hash work."""
    facts = {}
    for mode in evidence.modes:
        data = mode.json("sites.json")
        require(data["worker_sha256"] == mode.image.sha256 and data["mode"] == mode.name,
                f"{mode.name}: counts of another worker")
        require(data["counter_sha256"] == probe.digest((evidence.root / "site_counter.dylib").read_bytes()),
                f"{mode.name}: counts of another library")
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
            measured = counts.totals(mode.sites, {int(address, 16): count for address, count in row["counts"].items()})
            wanted = counts.required(case, evidence.permutations[expected[key]["seats"]])
            try:
                seen["/".join(key)] = counts.compare(mode.name, measured, wanted)
            except ValueError as error:
                raise ValueError(f"{mode.name}: {'/'.join(key)}: {error}") from error
        facts[mode.name] = seen
    return facts


def kernel_maximum(evidence: Evidence) -> dict:
    """The reviewed schedule bounds the cipher, hash and field work of every admitted input."""
    bounds = counts.maximum()
    report = schedule.report(evidence.repo)
    case, = (row for row in report["cases"] if (row["row"], row["role"]) == ("candidate", "vote"))
    prg = case["backend"]["prg"]
    require(bounds["aes256_keys"] <= prg["aes256_keys_upper_bound"]
            and bounds["aes256_blocks"] <= prg["aes256_input_blocks_upper_bound"]
            and bounds["field_word_products"] <= case["backend"]["arithmetic"]["vector_clmul64_calls_upper_bound"],
            "schedule is below the derived maximum")
    largest = [evidence.permutations[seats]["complete"] for seats in sorted(set(FIXTURES.values()))]
    require(largest == sorted(largest), "hash work is not monotone in the list size")
    return {**bounds, "keccak_f1600": largest[-1]}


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
    require(entry not in image.pointers, "the thread entry is stored in static data")
    uses = [(function, address) for function, address in image.materialized(entry)]
    require(len(uses) == 1, "the thread entry is used in more than one place")
    function, address = uses[0]
    first_call = next((image.stubs.get(target) for site, target, kind in sorted(function.calls) if site > address), None)
    require(first_call == "_pthread_create", "the thread entry does not go straight to pthread_create")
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
        for site, target, _ in image.functions[work.pop()].calls:
            if target not in image.stubs:
                visit(target)
    require(not after & kernels, "a landing pad leads to a kernel")
    require(entry not in after, "a landing pad leads to the thread entry")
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
    """Storage that the system obtains for the process is charged, and the allowance is enforced."""
    facts = {}
    for mode in evidence.modes:
        require(HOOKS <= mode.image.imports, f"{mode.name}: the native meter is not linked")
        rows = [row["report"] for row in mode.campaign if row["case"].code not in (3, 73)]
        require(all(report["native_storage_enforced"] is True for report in rows), f"{mode.name}: storage is not metered")
        facts[mode.name] = {"allowance_bytes": rows[0]["native_allowance_bytes"],
                            "largest_charge_bytes": max(report["native_charged_bytes"] for report in rows)}
    return facts


def heap_containment(evidence: Evidence) -> dict:
    """The arena only moves forward, so its prefix is at most the sum of rounded requests."""
    facts = {}
    for mode in evidence.modes:
        rows = [row["report"] for row in mode.campaign if row["case"].code not in (2, 3, 73)]
        facts[mode.name] = {"reserved_bytes": rows[0]["heap_reserved_bytes"],
                            "largest_prefix_bytes": max(report["arena_max_block_end"] for report in rows),
                            "largest_sum_of_requests_bytes": max(report["arena_total_block_bytes"] for report in rows)}
    return facts


def stack_containment(evidence: Evidence) -> dict:
    """No function can step over a guard page, so an overflow ends the worker without a verdict."""
    facts = {}
    for mode in evidence.modes:
        # Parsing already refused variable frames and every other write of SP.
        largest = max(mode.image.functions.values(), key=lambda function: function.frame)
        require(largest.frame < GUARD, f"{mode.name}: {largest.name[:60]} needs {largest.frame} bytes in one step")
        observed = max(row["report"]["stack_observed_bytes"] for row in mode.campaign
                       if row["case"].code not in (3, 73))
        total = sum(function.frame for function in mode.image.functions.values())
        usable = mode.campaign[0]["report"]["stack_usable_bytes"]
        facts[mode.name] = {"largest_frame_bytes": largest.frame, "guard_bytes": GUARD, "usable_bytes": usable,
                            "observed_bytes": observed, "sum_of_all_frames_bytes": total,
                            "simultaneous_activations_of_every_function_that_fit": usable // total}
    return facts


def refusal_outcomes(evidence: Evidence) -> dict:
    """Every malformed, oversized or refused input ended in its specified outcome."""
    facts = {}
    for mode in evidence.modes:
        outcomes = Counter(f"exit {row['case'].code} {row['case'].outcome}" for row in mode.campaign)
        facts[mode.name] = {"cases": len(mode.campaign), "outcomes": dict(sorted(outcomes.items()))}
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
                            **worker_shapes.check(mode.json("shapes.json"), mode.image.sha256, base)}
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
        require(bound["bytes"] <= rows[0]["heap_reserved_bytes"], "the largest ballot does not fit the reservation")
        facts[mode.name] = {"completed": len(rows), "headroom_bytes": rows[0]["heap_reserved_bytes"] - bound["bytes"]}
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
    failures = (OSError, ValueError, KeyError, TypeError, struct.error, subprocess.CalledProcessError)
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
