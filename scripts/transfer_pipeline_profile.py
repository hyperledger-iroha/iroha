#!/usr/bin/env python3
"""Attribute macOS `sample` profiles of `transfer_pipeline_bench` phases to named families.

`transfer_pipeline_bench --sample-dir DIR` writes one `/usr/bin/sample` call-graph report per
sampled phase, named `<workload>-n<N>-r<rep>-h<height>-<phase>.sample.txt`. This script parses
the call graphs, drops idle stacks (threads blocked in the kernel), and attributes each non-idle
leaf sample three ways:

* owner family: the deepest stack frame matching an `OWNER_FAMILIES` pattern (pipeline work
  such as fee charging, transfer execution, quantity capture, event delivery, Kura, ...);
* leaf family: the leaf frame's mechanism (`LEAF_FAMILIES`: allocation, memcpy, hashing,
  signature arithmetic, Norito, B-tree, ...);
* inclusive frames: the share of non-idle stacks that contain a frame (stacks overlap, so these
  shares do not add up and do not predict the saving from removing a frame).

Usage:
  scripts/transfer_pipeline_profile.py [--top N] [--json OUT] [--thread REGEX] DIR_OR_FILES...

`--thread` keeps only matching threads. Under heavy host load `sample` can take seconds to start,
so per-phase reports of short phases hold only idle samples; attaching one `sample` to a longer
run and filtering to the executor thread (`sumeragi-state-exec`) attributes execution instead.

Profiles are aggregated per (workload, phase). See `specs/sumeragi_localnet_throughput.md`,
"In-process pipeline benchmark".
"""

from __future__ import annotations

import argparse
import json
import re
import sys
from collections import Counter, defaultdict
from dataclasses import dataclass, field
from pathlib import Path

# Frames whose presence as the leaf means the thread was blocked, not using CPU.
IDLE_LEAVES = re.compile(
    r"^(__psynch_cvwait|__psynch_mutexwait|__psynch_rw_\w+|__semwait_signal|semaphore_\w*wait\w*"
    r"|mach_msg2?_trap|mach_msg_overwrite|kevent\w*|__workq_kernreturn|__ulock_wait2?|__wait4"
    r"|nanosleep|__select|__pselect|poll|read|__read_nocancel|pread|__recvfrom|__accept|swtch_pri"
    r"|thread_suspend|__sigsuspend\w*|__open|__close_nocancel|fsync|__fcntl|fcntl|write"
    r"|__write_nocancel|pwrite|__pwrite_nocancel|start_wqthread|thread_start|_pthread_start)$"
)

# (family, pattern) in priority order is irrelevant: the deepest matching frame wins.
OWNER_FAMILIES: list[tuple[str, str]] = [
    ("pre_execution_block_validation", r"validate_sumeragi_block|validate_block_metadata|prevalidat"),
    ("block_input_loop", r"validate_and_record_transactions"),
    ("signature_verification", r"verify_signature|verify_signatures|SignatureOf.*verify|signature::.*verify"),
    ("stateless_admission", r"AcceptedTransaction.*(accept|validate)|validate_with_now"),
    ("payload_assembly", r"sumeragi::payload::assemble|payload::assemble_with"),
    ("availability_rs16", r"availability|rs16|Rs16|reed_solomon|PayloadManifest|PayloadChunk"),
    ("fee_charging", r"nexus_fee|charge_fee|fees::|_fee_|FeeCharge|fee_charge|root_fee|charge_nexus"),
    ("quantity_capture_journal", r"quantity_capture|QuantityCapture|fastpq_quantity|quantity_journal|QuantityJournal"),
    ("fastpq_transcripts", r"fastpq|Fastpq|transfer_transcript|TransferTranscript|hash_payment_chunk|hash_payments"),
    ("transfer_isi", r"isi::asset.*[Tt]ransfer|Transfer.*[Ee]xecute|transfer_asset|execute_transfer|asset_quantity_transfer"),
    ("supply_write", r"write_supply|asset_total|total_quantity|supply"),
    ("events", r"events::|EventBox|emit_event|produce_event|PipelineEvent|DataEvent|event_owner"),
    ("execution_outputs_and_results", r"execution_output|ExecutionOutput|TransactionResult|block_result|BlockResult"),
    ("wire_identity_and_block_hash", r"wire_identity|canonical_wire|encode_wire|SignedBlockWire|block_hash|BlockHeader.*hash"),
    ("merkle_and_commitments", r"merkle|Merkle|commitment|Commitment|state_root|StateRoot"),
    ("poseidon", r"poseidon|Poseidon"),
    ("certificate_qc", r"commit_qc|CommitQC|aggregate|Qc::|blst|bls"),
    ("kura_append", r"kura|Kura|BlockStore|block_store"),
    ("state_publication_commit", r"StateBlock.*commit|state::.*commit|publication|publish|apply_without_execution"),
    ("state_executor_worker", r"StateExecutor|state_executor|executor::"),
    ("block_execution", r"execute_block|ValidBlock|validate_and_record|execute_transaction|execute_entrypoint|categorize"),
    ("canonical_history_readback", r"committed_block|canonical_history|executed_receipt"),
    ("benchmark_harness", r"transfer_pipeline_bench"),
]

LEAF_FAMILIES: list[tuple[str, str]] = [
    ("alloc_free", r"malloc|free|realloc|calloc|_xzm_|xzm_|nanov2|szone|tiny_|small_|_malloc|mvm_|__rust_alloc|__rust_dealloc|__rust_realloc|alloc::alloc|mi_|je_"),
    ("memcpy_memset", r"memmove|memcpy|memset|_platform_mem|bzero|memcmp|_platform_bzero"),
    ("ed25519_curve", r"ed25519|curve25519|Ed25519|EdwardsPoint|FieldElement|scalar::|Scalar52|montgomery"),
    ("bls_pairing", r"blst|bls12|BLS|pairing|miller_loop|fp12|fp2_|mul_mont"),
    ("sha_blake_keccak", r"blake2|Blake2|blake3|Blake3|sha2|sha256|Sha256|sha512|keccak|Keccak|compress"),
    ("poseidon", r"poseidon|Poseidon"),
    ("norito_codec", r"norito::|Norito|encode_to|decode_from|NoritoSerialize|NoritoDeserialize"),
    ("btree", r"btree|BTree|LeafNode|InternalNode"),
    ("hashmap", r"hashbrown|HashMap|RawTable|SipHasher|ahash|fxhash"),
    ("arc_refcount_drop", r"Arc<|drop_in_place|drop_slow|::drop"),
    ("mv_storage", r"mv::|storage::|Cell<|Storage<"),
    ("formatting", r"core::fmt|alloc::fmt|Formatter|write_fmt"),
    ("kernel_io", r"^(__|_kernelrpc|mach_)|libsystem_kernel"),
]

LINE = re.compile(r"^(?P<indent>[ +!:|]*)(?P<count>\d+) (?P<text>.*)$")
THREAD = re.compile(r"^Thread_(?P<id>\d+):?(?:\s+(?P<rest>.*))?$")
HASH_SUFFIX = re.compile(r"::h[0-9a-f]{16}\b")
FILENAME = re.compile(
    r"^(?P<workload>[a-z]+)-n(?P<n>\d+)-r(?P<rep>\d+)-h(?P<height>\d+)-(?P<phase>[a-z_]+)\.sample\.txt$"
)


def normalize(frame: str) -> str:
    """Return the function name of a `sample` call-graph frame, demangled and without offsets."""
    name = frame.split("  (in ", 1)[0].strip()
    name = HASH_SUFFIX.sub("", name)
    for mangled, plain in (
        ("$LT$", "<"),
        ("$GT$", ">"),
        ("$u20$", " "),
        ("$u7b$", "{"),
        ("$u7d$", "}"),
        ("$RF$", "&"),
        ("$BP$", "*"),
        ("$C$", ","),
        ("..", "::"),
    ):
        name = name.replace(mangled, plain)
    return name


def module_of(frame: str) -> str:
    """Return the binary image named in a frame (`(in image)`), or an empty string."""
    match = re.search(r"\(in ([^)]+)\)", frame)
    return match.group(1) if match else ""


@dataclass
class Stack:
    """One distinct call path with its self (leaf) sample count."""

    thread: str
    frames: list[str]
    modules: list[str]
    samples: int


def parse_call_graph(text: str) -> list[Stack]:
    """Parse a `sample` report's call graph into leaf stacks with self sample counts."""
    lines = text.splitlines()
    try:
        start = lines.index("Call graph:") + 1
    except ValueError:
        return []
    stacks: list[Stack] = []
    # path entries: (depth, count, frame, module)
    path: list[tuple[int, int, str, str]] = []
    child_sum: list[int] = []
    thread = ""

    def close_to(depth: int) -> None:
        while path and path[-1][0] >= depth:
            node_depth, count, _frame, _module = path.pop()
            children = child_sum.pop()
            if count > children and path:
                stacks.append(
                    Stack(
                        thread=thread,
                        frames=[entry[2] for entry in path[1:]] + [_frame],
                        modules=[entry[3] for entry in path[1:]] + [_module],
                        samples=count - children,
                    )
                )
            elif count > children and not path and not _frame.startswith("Thread_"):
                stacks.append(Stack(thread, [_frame], [_module], count - children))
            if path:
                child_sum[-1] += count

    for raw in lines[start:]:
        if not raw.strip():
            break
        match = LINE.match(raw)
        if not match:
            continue
        depth = len(match.group("indent"))
        count = int(match.group("count"))
        text_part = match.group("text").strip()
        close_to(depth)
        thread_match = THREAD.match(text_part)
        if thread_match and not path:
            rest = thread_match.group("rest") or ""
            thread = rest.split("  ")[0].strip(": ") or f"Thread_{thread_match.group('id')}"
            thread = re.sub(r"^DispatchQueue_\d+:\s*", "", thread)
            path.append((depth, count, text_part, ""))
            child_sum.append(0)
            continue
        path.append((depth, count, normalize(text_part), module_of(text_part)))
        child_sum.append(0)
    close_to(-1)
    return stacks


def is_idle(stack: Stack) -> bool:
    """Whether a stack's leaf is a blocking system call (no CPU used)."""
    return bool(IDLE_LEAVES.match(stack.frames[-1]))


def classify(frame_names: list[str], families: list[tuple[str, re.Pattern[str]]]) -> str | None:
    """Return the family of the deepest frame matching any family pattern."""
    for name in reversed(frame_names):
        for family, pattern in families:
            if pattern.search(name):
                return family
    return None


def leaf_family(stack: Stack, families: list[tuple[str, re.Pattern[str]]]) -> str:
    """Classify a stack's leaf frame (with its image) by mechanism."""
    leaf = stack.frames[-1]
    target = f"{leaf} {stack.modules[-1]}"
    for family, pattern in families:
        if pattern.search(target):
            return family
    return "other"


@dataclass
class PhaseProfile:
    """Aggregated attribution of one (workload, phase)."""

    files: list[str] = field(default_factory=list)
    total: int = 0
    idle: int = 0
    threads: Counter = field(default_factory=Counter)
    owners: Counter = field(default_factory=Counter)
    leaves: Counter = field(default_factory=Counter)
    self_frames: Counter = field(default_factory=Counter)
    inclusive: Counter = field(default_factory=Counter)
    owner_leaf: dict = field(default_factory=lambda: defaultdict(Counter))


def compile_families(families: list[tuple[str, str]]) -> list[tuple[str, re.Pattern[str]]]:
    """Compile family patterns."""
    return [(name, re.compile(pattern)) for name, pattern in families]


def attribute(stacks: list[Stack], profile: PhaseProfile, thread: re.Pattern[str] | None = None) -> None:
    """Add one report's stacks to a phase profile, keeping only threads matching `thread` if given."""
    owners = compile_families(OWNER_FAMILIES)
    leaves = compile_families(LEAF_FAMILIES)
    for stack in stacks:
        if thread is not None and not thread.search(stack.thread):
            continue
        profile.total += stack.samples
        if is_idle(stack):
            profile.idle += stack.samples
            continue
        profile.threads[stack.thread] += stack.samples
        owner = classify(stack.frames, owners) or "unattributed"
        leaf = leaf_family(stack, leaves)
        profile.owners[owner] += stack.samples
        profile.leaves[leaf] += stack.samples
        profile.owner_leaf[owner][leaf] += stack.samples
        profile.self_frames[stack.frames[-1]] += stack.samples
        for name in set(stack.frames):
            profile.inclusive[name] += stack.samples


def collect(paths: list[Path], thread: re.Pattern[str] | None = None) -> dict[tuple[str, str], PhaseProfile]:
    """Parse every sample report under `paths`, grouped by (workload, phase)."""
    files: list[Path] = []
    for path in paths:
        if path.is_dir():
            files.extend(sorted(path.glob("*.sample.txt")))
        else:
            files.append(path)
    profiles: dict[tuple[str, str], PhaseProfile] = defaultdict(PhaseProfile)
    for file in files:
        match = FILENAME.match(file.name)
        key = (match.group("workload"), match.group("phase")) if match else ("unknown", file.stem)
        profile = profiles[key]
        profile.files.append(file.name)
        attribute(parse_call_graph(file.read_text(errors="replace")), profile, thread)
    return profiles


def render(profiles: dict[tuple[str, str], PhaseProfile], top: int) -> str:
    """Human-readable report."""
    out: list[str] = []
    for (workload, phase), profile in sorted(profiles.items()):
        busy = profile.total - profile.idle
        out.append(f"== {workload} / {phase}: {busy} non-idle samples ({profile.idle} idle) from {len(profile.files)} report(s)")
        if busy == 0:
            continue

        def table(title: str, counter: Counter, limit: int) -> None:
            out.append(f"  -- {title}")
            for name, count in counter.most_common(limit):
                out.append(f"  {100.0 * count / busy:6.1f}% {count:7d}  {name[:160]}")

        table("threads (non-idle)", profile.threads, 12)
        table("owner family (deepest matching frame; exclusive)", profile.owners, len(OWNER_FAMILIES) + 1)
        table("leaf mechanism (exclusive)", profile.leaves, len(LEAF_FAMILIES) + 1)
        out.append("  -- top leaf mechanisms per owner family")
        for owner, _count in profile.owners.most_common(8):
            parts = ", ".join(
                f"{name} {100.0 * count / busy:.1f}%" for name, count in profile.owner_leaf[owner].most_common(4)
            )
            out.append(f"  {owner}: {parts}")
        table(f"top {top} self frames", profile.self_frames, top)
        table(f"top {top} inclusive frames (overlapping)", profile.inclusive, top)
        out.append("")
    return "\n".join(out)


def to_json(profiles: dict[tuple[str, str], PhaseProfile], top: int) -> dict:
    """Machine-readable report."""
    result: dict = {}
    for (workload, phase), profile in sorted(profiles.items()):
        result.setdefault(workload, {})[phase] = {
            "files": profile.files,
            "samples": profile.total,
            "idle_samples": profile.idle,
            "threads": dict(profile.threads.most_common()),
            "owner_families": dict(profile.owners.most_common()),
            "leaf_families": dict(profile.leaves.most_common()),
            "owner_leaf": {owner: dict(c.most_common()) for owner, c in profile.owner_leaf.items()},
            "self_frames": profile.self_frames.most_common(top),
            "inclusive_frames": profile.inclusive.most_common(top),
        }
    return result


def main(argv: list[str] | None = None) -> int:
    """Command-line entry point."""
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("paths", nargs="+", type=Path, help="sample reports or directories of them")
    parser.add_argument("--top", type=int, default=40, help="frames listed per table")
    parser.add_argument("--json", type=Path, help="also write the attribution as JSON")
    parser.add_argument(
        "--thread",
        type=re.compile,
        help="only attribute threads whose name matches this regular expression (for example "
        "sumeragi-state-exec in a report that sampled a whole run rather than one phase)",
    )
    args = parser.parse_args(argv)
    profiles = collect(args.paths, args.thread)
    if not profiles:
        print("no sample reports found", file=sys.stderr)
        return 1
    print(render(profiles, args.top))
    if args.json:
        args.json.write_text(json.dumps(to_json(profiles, args.top), indent=1) + "\n")
    return 0


if __name__ == "__main__":
    sys.exit(main())
