#!/usr/bin/env python3
"""Map one completed five-kind compiler run onto release_gate.py evidence.

  build   check each source of a finished compiler run on its own and write
          an evidence bundle for release_gate.py
  verify  re-read every source a bundle names and repeat those checks

The adapter records what the run persisted and nothing else.  The compiler
writes the ten-tape bundle of every round, the final bundle, its public
profile and the independently reloaded profile.  It does not persist
per-round proof ledgers, determinism runs, substitution controls, per-proof
verifier decisions, an analytic size bound or owner decisions, so those stay
absent and the gate reports them as missing.  Log lines are attestations:
the log's digest is recorded and its lines are quoted, but they are not
artifacts this tool can check.

Tape identity is the SHA-256 of each exact exported verifier program decoded
from the Norito ProgramBundleV2 (ordered Receive, Send, Bootstrap, Control,
ArchiveSent; experiments/kagemusha-spartan/src/program_bundle.rs).  The blake3
program pins in the public profiles are structural digests computed by
importing a tape; they are carried alongside and cross-checked against the
independent reload's census, never substituted for the byte identity.

Exit status: build 0 when the bundle is written; verify 0 when every recorded
source still matches, 1 otherwise; 2 for unusable arguments or inputs.
"""
from __future__ import annotations

import argparse
import hashlib
import json
import os
import re
import struct
import subprocess
import sys
from pathlib import Path

HERE = Path(__file__).resolve().parent
CHECKOUT = HERE.parents[1]
sys.path.insert(0, str(CHECKOUT / "python/norito_py/src"))
sys.path.insert(0, str(HERE))

import release_gate as rg  # noqa: E402
from norito import (  # noqa: E402
    SchemaDescriptor, StructAdapter, StructField, WireLayout, encode,
    from_bytes_view, tuple_adapter, u16,
)
from norito.codec import TypeAdapter  # noqa: E402

FORMAT = "iroha.kagemusha.spartan.five-kind-release-evidence.v1"
BUNDLE_SCHEMA = SchemaDescriptor.type_name(
    "iroha.research.kagemusha_spartan.native.ProgramBundle.v2")
PROFILE_SCHEMA = "iroha.kagemusha.spartan.public-program-inspection.v2"
# native.rs MAX_PROGRAM_BUNDLE_BYTES and the runner's profile bound.
MAX_BUNDLE = 10 * 1024 * 1024
MAX_PROFILE = 16 * 1024
MAX_LOG = 64 * 1024 * 1024
MAX_INPUTS = 1024 * 1024
MAX_ROUNDS = 12
V1_LAYOUT_FLAGS = 0  # crates/norito/src/core.rs at e37eef6e41
BUNDLE_ORDER = ("Receive", "Send", "Bootstrap", "LoadControl", "ArchiveSent")
KEYS = rg.tape_keys(rg.DEFAULT_KINDS, rg.DEFAULT_SIDES)
EXPERIMENT = "experiments/kagemusha-spartan"
COMPILER_SOURCE = EXPERIMENT + "/src/archive_fixed_point_compiler.rs"
RUNNER_SOURCE = EXPERIMENT + "/fixtures/compile_five_kind.py"
REQUIRED_TESTS = ("fn compile_five_kind_wallet_program_bundle_group_four()",
                  "fn rederive_four_variable_fixed_point_public_profile()")
COMPILE_TEST = "fixed_point::compile_five_kind_wallet_program_bundle_group_four"
REDERIVE_TEST = "fixed_point::rederive_four_variable_fixed_point_public_profile"
# Generated output a build or a run adds to an exported tree: these exact
# directories (as scripts/native_sdk_source_custody.py prunes them), plus
# interpreter caches and Finder metadata anywhere.
OUTPUT_DIRECTORIES = {"target", EXPERIMENT + "/target", EXPERIMENT + "/output",
                      EXPERIMENT + "/device/runtime/target"}
IGNORED_NAMES = {"__pycache__", ".DS_Store"}
# Build configuration Cargo reads from a tree's ancestors.
ANCESTOR_CONFIG = (".cargo/config.toml", ".cargo/config", "rust-toolchain",
                   "rust-toolchain.toml")

# Evidence the five-kind compiler does not persist.  Each entry names the
# gate field, and the reason the run cannot supply it.
NOT_PERSISTED = [
    ("rounds[].proofs", "lineage",
     "compile_wallet_programs keeps each round's proofs in memory; no proof "
     "ledger with parent links is written"),
    ("rounds (third identical tuple)", "fixed point",
     "the compiler stops at the first equality of consecutive ten-tape "
     "tuples; the gate needs three identical consecutive tuples"),
    ("seed tuple", "fixed point",
     "round 1 is compared with the seed tuple, which is not written as a "
     "bundle"),
    ("determinism.runs", "determinism",
     "no second run from the same input tapes with different randomness"),
    ("closing_run.proofs, required_depth", "closing run",
     "final_history proves the closing chain without writing its proof "
     "objects or their parent links"),
    ("closing_run.verifier", "closing run",
     "the closing chain is verified by the compiler's own process; no "
     "separately built verifier loading keys only from a manifest"),
    ("closing_run.verifier.decisions", "closing run",
     "native accumulator decisions are enforced (decide_accumulators, "
     "new_payment, new_receive_status) but not recorded per proof"),
    ("closing_run.alternate_tapes_removed", "closing run",
     "no record that other reachable tape copies were removed or corrupted"),
    ("controls.A, controls.B, controls.C", "substitution controls",
     "tape, parent and captured-object substitution controls are not part "
     "of the compiler run"),
    ("sizes.objects[].analytic_bound", "size fit",
     "no analytic worst-case Payment or receipt size derived from the "
     "geometry"),
]


class ProgramVec(TypeAdapter):
    """Vec<u8>: a fixed u64 count and the raw bytes (norito.md, Vec<u8>)."""

    def encode(self, encoder, value):
        encoder.write_count(len(value))
        encoder.write_bytes(value)

    def decode(self, decoder):
        count = decoder.read_count()
        if count > decoder.remaining():
            raise ValueError("program length exceeds the frame")
        return bytes(decoder.read_bytes(count))

    def fixed_size(self):
        return None

    def is_self_delimiting(self):
        return True


FIVE = tuple_adapter(*(ProgramVec() for _ in BUNDLE_ORDER), framed=True)
PROGRAM_BUNDLE_V2 = StructAdapter([
    StructField("version", u16()),
    StructField("primary", FIVE),
    StructField("secondary", FIVE),
], framed=True)


class InputError(ValueError):
    """Arguments or inputs this adapter cannot use."""


# ---------------------------------------------------------------- files

def read_bounded(path, limit):
    with Path(path).open("rb") as fh:
        data = fh.read(limit + 1)
    if len(data) > limit:
        raise InputError(f"{path} exceeds its {limit}-byte bound")
    return data


def sha256(data):
    return hashlib.sha256(data).hexdigest()


def sha256_file(path):
    h = hashlib.sha256()
    with Path(path).open("rb") as fh:
        for block in iter(lambda: fh.read(1 << 20), b""):
            h.update(block)
    return h.hexdigest()


# BLAKE3 (hash mode, 32-byte output) for comparing artifacts with the
# compiler's logged blake3::hash values.  Pure Python: about 40 s for a 7 MB
# bundle, so each distinct input is hashed once per command.
B3_IV = (0x6A09E667, 0xBB67AE85, 0x3C6EF372, 0xA54FF53A,
         0x510E527F, 0x9B05688C, 0x1F83D9AB, 0x5BE0CD19)
B3_PERMUTATION = (2, 6, 3, 10, 7, 0, 4, 13, 1, 11, 12, 5, 9, 14, 15, 8)
B3_CHUNK_START, B3_CHUNK_END, B3_PARENT, B3_ROOT = 1, 2, 4, 8
B3_COLUMNS = ((0, 4, 8, 12), (1, 5, 9, 13), (2, 6, 10, 14), (3, 7, 11, 15),
              (0, 5, 10, 15), (1, 6, 11, 12), (2, 7, 8, 13), (3, 4, 9, 14))
_M32 = 0xFFFFFFFF


def _b3_schedules():
    rounds = [list(range(16))]
    for _ in range(6):
        rounds.append([rounds[-1][i] for i in B3_PERMUTATION])
    return rounds


B3_SCHEDULES = _b3_schedules()


def _b3_compress(cv, block, counter, length, flags):
    m = struct.unpack("<16I", block)
    v = list(cv) + list(B3_IV[:4]) + [counter & _M32, counter >> 32, length,
                                      flags]
    for s in B3_SCHEDULES:
        for i, (a, b, c, d) in enumerate(B3_COLUMNS):
            x, y = m[s[2 * i]], m[s[2 * i + 1]]
            va, vb, vc, vd = v[a], v[b], v[c], v[d]
            va = (va + vb + x) & _M32
            vd ^= va
            vd = ((vd >> 16) | (vd << 16)) & _M32
            vc = (vc + vd) & _M32
            vb ^= vc
            vb = ((vb >> 12) | (vb << 20)) & _M32
            va = (va + vb + y) & _M32
            vd ^= va
            vd = ((vd >> 8) | (vd << 24)) & _M32
            vc = (vc + vd) & _M32
            vb ^= vc
            vb = ((vb >> 7) | (vb << 25)) & _M32
            v[a], v[b], v[c], v[d] = va, vb, vc, vd
    return [v[i] ^ v[i + 8] for i in range(8)]


def _b3_chunk(data, counter):
    """The last block of one chunk, ready to compress (cv, block, ...)."""
    cv = B3_IV
    blocks = [data[i:i + 64] for i in range(0, len(data), 64)] or [b""]
    for j, block in enumerate(blocks[:-1]):
        cv = _b3_compress(cv, block, counter, 64,
                          B3_CHUNK_START if j == 0 else 0)
    last = blocks[-1]
    flags = (B3_CHUNK_START if len(blocks) == 1 else 0) | B3_CHUNK_END
    return cv, last.ljust(64, b"\0"), counter, len(last), flags


def blake3_hex(data):
    chunks = max(1, (len(data) + 1023) // 1024)
    stack = []
    for c in range(chunks - 1):
        cv = _b3_compress(*_b3_chunk(data[c * 1024:(c + 1) * 1024], c))
        total = c + 1
        while total & 1 == 0:
            cv = _b3_compress(B3_IV, struct.pack("<16I", *stack.pop(), *cv),
                              0, 64, B3_PARENT)
            total >>= 1
        stack.append(cv)
    out = _b3_chunk(data[(chunks - 1) * 1024:], chunks - 1)
    while stack:
        right = _b3_compress(*out)
        out = (B3_IV, struct.pack("<16I", *stack.pop(), *right), 0, 64,
               B3_PARENT)
    cv, block, counter, length, flags = out
    return struct.pack("<8I", *_b3_compress(cv, block, counter, length,
                                            flags | B3_ROOT)).hex()


_B3_CACHE = {}


def blake3_cached(data):
    key = sha256(data)
    if key not in _B3_CACHE:
        _B3_CACHE[key] = blake3_hex(data)
    return _B3_CACHE[key]


def decode_bundle(data):
    """Strictly decode one ProgramBundleV2 and return its ten exact tapes.

    The header's schema, layout, checksum and flags are checked (the compiler
    encodes under norito::core::V1_LAYOUT_FLAGS, which is 0, and its decoder
    accepts nothing else), the payload must be consumed exactly, and
    re-encoding must give the same bytes, so no other encoding could have
    produced these tapes.
    """
    if len(data) > MAX_BUNDLE:
        raise ValueError("bundle exceeds MAX_PROGRAM_BUNDLE_BYTES")
    view = from_bytes_view(data, schema=BUNDLE_SCHEMA, layout=WireLayout.CURRENT)
    if view.flags != V1_LAYOUT_FLAGS:
        raise ValueError(f"header flags {view.flags:#04x}; the compiler writes "
                         f"{V1_LAYOUT_FLAGS:#04x}")
    value = view.decode(PROGRAM_BUNDLE_V2)
    if value["version"] != 2:
        raise ValueError(f"unexpected bundle version {value['version']}")
    programs = list(value["primary"]) + list(value["secondary"])
    if any(not p for p in programs) or sum(map(len, programs)) > MAX_BUNDLE:
        raise ValueError("empty program or bundle over its byte ceiling")
    if encode(value, BUNDLE_SCHEMA, PROGRAM_BUNDLE_V2,
              flags=V1_LAYOUT_FLAGS) != data:
        raise ValueError("bundle is not the canonical encoding of its tapes")
    tapes = {}
    for side, five in (("primary", value["primary"]),
                       ("secondary", value["secondary"])):
        for kind, program in zip(BUNDLE_ORDER, five, strict=True):
            tapes[f"{kind}/{side}"] = program
    return tapes


def tape_summary(tapes):
    return ({k: sha256(tapes[k]) for k in KEYS},
            {k: len(tapes[k]) for k in KEYS})


def read_profile(path):
    """Return the ten blake3 pins of a public-program inspection profile."""
    raw = read_bounded(path, MAX_PROFILE)
    doc = json.loads(raw)
    if not isinstance(doc, dict) or doc.get("schema") != PROFILE_SCHEMA:
        raise ValueError("unexpected public inspection schema")
    pins = {}
    for side in rg.DEFAULT_SIDES:
        five = doc.get(side)
        if (not isinstance(five, list) or len(five) != len(BUNDLE_ORDER)
                or len(set(five)) != len(five)
                or not all(rg._is_hex(p, 64) and p != "0" * 64 for p in five)):
            raise ValueError(f"incomplete {side} program pins")
        for kind, pin in zip(BUNDLE_ORDER, five, strict=True):
            pins[f"{kind}/{side}"] = pin
    return raw, pins


# ------------------------------------------------------------------ git

def git(repo, *args, binary=False):
    proc = subprocess.run(["git", "-C", str(repo), *args],
                          capture_output=True, check=False)
    if proc.returncode != 0:
        raise InputError(f"git {' '.join(args)}: "
                         + proc.stderr.decode(errors="replace").strip())
    return proc.stdout if binary else proc.stdout.decode().strip()


def git_ok(repo, *args):
    return subprocess.run(["git", "-C", str(repo), *args],
                          capture_output=True, check=False).returncode == 0


def check_revision(repo, revision, branch):
    """The commit must exist and contain the compiler tests and runner."""
    commit = git(repo, "rev-parse", "--verify", f"{revision}^{{commit}}")
    record = {
        "role": "source revision", "kind": "git", "object": commit,
        "path": str(Path(repo).resolve()),
        "check": "commit contains the five-kind compiler tests and runner",
        "experiment_tree": None, "outcome": "verified", "detail": [],
    }
    if git_ok(repo, "cat-file", "-e", f"{commit}:{EXPERIMENT}"):
        record["experiment_tree"] = git(repo, "rev-parse",
                                        f"{commit}:{EXPERIMENT}")
    for path, needles in ((COMPILER_SOURCE, REQUIRED_TESTS),
                          (RUNNER_SOURCE, ())):
        if not git_ok(repo, "cat-file", "-e", f"{commit}:{path}"):
            record["outcome"] = "missing"
            record["detail"].append(f"{path} is absent at {commit}")
            continue
        text = git(repo, "show", f"{commit}:{path}")
        for needle in needles:
            if needle not in text:
                record["outcome"] = "missing"
                record["detail"].append(f"{needle} is absent from {path}")
    if branch:
        head = git(repo, "rev-parse", "--verify", f"{branch}^{{commit}}")
        record["branch"] = {
            "name": branch, "head": head,
            "contains_revision": git_ok(repo, "merge-base", "--is-ancestor",
                                        commit, head),
            "head_has_compiler": git_ok(repo, "cat-file", "-e",
                                        f"{head}:{COMPILER_SOURCE}"),
        }
    return record


def blob_id(data):
    return hashlib.sha1(b"blob %d\0" % len(data) + data).hexdigest()


def compare_tree(repo, commit, tree):
    """Compare every tracked file of `commit` with the exported build tree.

    Content, file type (a symlink is never a regular file) and the executable
    bit must agree.  Exports may leave out the top-level `docs/` directory;
    any other absent tracked file and any untracked addition outside build
    outputs is a difference, since it could change what the compiler builds.
    """
    tree = Path(tree)
    if not tree.is_dir() or tree.is_symlink():
        raise InputError(f"build tree {tree} is not a directory")
    tree = tree.resolve()
    listing = git(repo, "ls-tree", "-r", "-z", "--full-tree", commit,
                  binary=True)
    differing, missing, omitted_docs, compared = [], [], 0, 0
    manifest = hashlib.sha256()
    tracked_dirs, tracked = {""}, set()
    for entry in filter(None, listing.split(b"\0")):
        meta, path = entry.split(b"\t", 1)
        mode, kind, obj = meta.decode().split()
        path = path.decode()
        tracked.add(path)
        parts = path.split("/")
        tracked_dirs.update("/".join(parts[:i]) for i in range(1, len(parts)))
        if kind != "blob":
            continue
        local = tree / path
        if not os.path.lexists(local):
            if parts[0] == "docs":
                omitted_docs += 1
            else:
                missing.append(path)
            continue
        if mode == "120000":
            if not local.is_symlink():
                differing.append(path)
                continue
            actual = blob_id(os.readlink(local).encode())
        elif local.is_symlink() or not local.is_file():
            differing.append(path)
            continue
        else:
            actual = blob_id(local.read_bytes())
            if (mode == "100755") != os.access(local, os.X_OK):
                differing.append(path)
                continue
        compared += 1
        manifest.update(f"{path}\0{mode}\0{actual}\n".encode())
        if actual != obj:
            differing.append(path)
    extra = []
    for d in sorted(tracked_dirs):
        base = tree / d if d else tree
        if not base.is_dir() or base.is_symlink():
            continue
        for child in sorted(base.iterdir()):
            rel = f"{d}/{child.name}" if d else child.name
            if child.name in IGNORED_NAMES or (
                    rel in OUTPUT_DIRECTORIES and child.is_dir()
                    and not child.is_symlink()):
                continue
            if child.is_dir() and not child.is_symlink():
                if rel not in tracked_dirs:
                    extra.append(rel + "/")
            elif rel not in tracked:
                extra.append(rel)
    ancestors = []
    for parent in tree.parents:
        for name in ANCESTOR_CONFIG:
            f = parent / name
            if f.is_file():
                ancestors.append({"path": str(f), "sha256": sha256_file(f)})
    return {
        "path": str(tree), "compared": True, "compared_files": compared,
        "manifest_sha256": manifest.hexdigest(),
        "differing_paths": differing, "missing_paths": missing,
        "extra_paths": extra, "omitted_docs_files": omitted_docs,
        # Reported, not judged: Cargo also reads these from outside the tree.
        "ancestor_build_config": ancestors,
    }


# ----------------------------------------------------------------- logs

HASH = r'Hash\("([0-9a-f]{64})"\)'
SIZES = (r"Sizes \{ peer: (\d+), envelope: (\d+), companion: (\d+), "
         r"pair: (\d+) \}")
LOG_PATTERNS = {
    "round_send": re.compile(
        r"^round (\d+) fresh Send decisions \[([a-z, ]+)\] actual Payment "
        + SIZES + " " + HASH),
    "round_receiver": re.compile(
        r"^round (\d+) receiver accumulator decisions \[([a-z, ]+)\]"),
    "round_bundle": re.compile(
        r"^five-kind round (\d+) genuine bundle (\d+) B " + HASH),
    "final_payment": re.compile(
        r"final A Payment (\d+) B " + HASH + r", B status " + HASH
        + r", B exact pair (\d+) B " + HASH),
    "retail": re.compile(
        r"fixed-point program geometry .*retail ProgramTransportSizes \{ "
        r"payment_pair: (\d+), payment_envelope: (\d+), payment_peer: (\d+), "
        r"receive_status_peer: (\d+), later_send_status_peer: (\d+) \}"),
    "census": re.compile(
        r"five-kind census: side=(primary|secondary) kind=([0-4]) "
        r"digest=([0-9a-f]{64})"),
    "passed": re.compile(r"^test result: ok\. 1 passed; 0 failed;"),
    "failed": re.compile(r"^test result: FAILED|^failures:|panicked at"),
    "test": re.compile(r"^test (\S+) \.\.\. "),
}


def passed(logs, name):
    """A test passed when a log names it and reports its pass, not a failure."""
    def named(log, key):
        return any(t.endswith(name) for t in log["facts"][key])
    return (any(named(log, "passed_tests") for log in logs)
            and not any(named(log, "failed_tests") for log in logs))


def bools(text):
    return [x.strip() == "true" for x in text.split(",")]


def parse_log(path):
    """Quote what a compiler or rederive log says; nothing here is checked."""
    data = read_bounded(path, MAX_LOG)
    facts = {"tests": [], "passed": 0, "passed_tests": [], "failed_tests": [],
             "rounds": {}, "census": {}, "final_payment": None, "retail": None}
    current = None
    for line in data.decode(errors="replace").splitlines():
        if m := LOG_PATTERNS["test"].search(line):
            current = m.group(1)
            facts["tests"].append(current)
        if LOG_PATTERNS["failed"].search(line) and current:
            facts["failed_tests"].append(current)
        if LOG_PATTERNS["passed"].search(line):
            facts["passed"] += 1
            if current and current not in facts["failed_tests"]:
                facts["passed_tests"].append(current)
            current = None
        if m := LOG_PATTERNS["round_send"].search(line):
            r = facts["rounds"].setdefault(m.group(1), {})
            r["send_decisions"] = bools(m.group(2))
            r["payment"] = dict(zip(("peer", "envelope", "companion", "pair"),
                                    map(int, m.groups()[2:6])))
            r["payment_blake3"] = m.group(7)
        if m := LOG_PATTERNS["round_receiver"].search(line):
            facts["rounds"].setdefault(m.group(1), {})[
                "receiver_decisions"] = bools(m.group(2))
        if m := LOG_PATTERNS["round_bundle"].search(line):
            r = facts["rounds"].setdefault(m.group(1), {})
            r["bundle_bytes"], r["bundle_blake3"] = int(m.group(2)), m.group(3)
        if m := LOG_PATTERNS["final_payment"].search(line):
            facts["final_payment"] = {
                "payment_bytes": int(m.group(1)), "payment_blake3": m.group(2),
                "status_blake3": m.group(3),
                "receive_pair_bytes": int(m.group(4)),
                "receive_pair_blake3": m.group(5)}
        if m := LOG_PATTERNS["retail"].search(line):
            facts["retail"] = dict(zip(
                ("payment_pair", "payment_envelope", "payment_peer",
                 "receive_status_peer", "later_send_status_peer"),
                map(int, m.groups())))
        if m := LOG_PATTERNS["census"].search(line):
            facts["census"][f"{BUNDLE_ORDER[int(m.group(2))]}/{m.group(1)}"] = \
                m.group(3)
    return data, facts


# ---------------------------------------------------------------- inputs

def load_inputs(path, repo):
    """Sourced caps, budget and authority entries supplied by the operator.

    Every value carries a `source`: a file {path, sha256?, locator} or a git
    blob {git: "<commit>:<path>", locator}.  The adapter checks that each
    cited file or blob exists and, when a digest is given, that it still
    matches; it never fills a value the inputs do not state.
    """
    if path is None:
        return {}, []
    raw = read_bounded(path, MAX_INPUTS)
    doc = json.loads(raw)
    if not isinstance(doc, dict):
        raise InputError(f"{path} is not an inputs object")
    records = [{"role": "operator inputs", "path": str(Path(path).resolve()),
                "sha256": sha256(raw), "check": "inputs file read",
                "outcome": "verified"}]
    seen = set()

    def cited(node):
        if isinstance(node, dict):
            src = node.get("source")
            if isinstance(src, dict) and (src.get("path") or src.get("git")):
                yield src
            for v in node.values():
                yield from cited(v)
        elif isinstance(node, list):
            for v in node:
                yield from cited(v)

    for src in cited(doc):
        key = (src.get("path"), src.get("git"), src.get("sha256"))
        if key in seen:
            continue
        seen.add(key)
        if src.get("git"):
            spec = src["git"]
            rec = {"role": "cited source", "kind": "git",
                   "path": str(Path(repo).resolve()), "spec": spec,
                   "locator": src.get("locator"),
                   "check": "cited blob exists at the named commit"}
            commit, _, _ = spec.partition(":")
            if not rg._is_hex(commit, 40):
                rec.update(object=None, outcome="differs",
                           detail="a citation must name a full commit, not a "
                                  "moving ref")
            elif ":" in spec and git_ok(repo, "cat-file", "-e", spec):
                rec["object"] = git(repo, "rev-parse", spec)
                rec["outcome"] = "verified"
            else:
                rec.update(object=None, outcome="missing")
            records.append(rec)
            continue
        p = Path(src["path"]).expanduser()
        want = src.get("sha256")
        rec = {"role": "cited source", "path": str(p),
               "locator": src.get("locator"),
               "check": ("cited file exists and matches its recorded digest"
                         if want else "cited file exists; no digest recorded")}
        if not p.is_file():
            rec.update(outcome="missing", sha256=None)
        else:
            rec["sha256"] = sha256_file(p)
            rec["outcome"] = ("attested" if want is None else
                              "verified" if want == rec["sha256"] else "differs")
        records.append(rec)
    records.extend(uncited(doc, raw))
    return doc, records


def _has_source(node):
    return isinstance(node, dict) and isinstance(node.get("source"), dict) \
        and bool(node["source"].get("path") or node["source"].get("git"))


def uncited(doc, raw):
    """Every stated cap, owner input and quantified budget term needs a source."""
    gaps = []
    for typ, entry in ((doc.get("sizes") or {}).get("caps") or {}).items():
        if not _has_source(entry):
            gaps.append(f"cap {typ}")
    auth = doc.get("authority") or {}
    for key in ("issuer_selected", "funding_reserve_selected",
                "budget_and_target_accepted", "manifest_tuple_digest"):
        stated = auth.get(key) not in (None, False)
        if stated and not _has_source((auth.get("evidence") or {}).get(key)):
            gaps.append(f"owner input {key}")
    budget = doc.get("budget") or {}
    sources = budget.get("params_sources") or {}
    for key, value in (budget.get("params") or {}).items():
        if value is not None and not _has_source(sources.get(key)):
            gaps.append(f"budget parameter {key}")
    if (budget.get("target_log2") is not None
            and not _has_source(budget.get("target_source"))):
        gaps.append("budget target and query budget")
    for sl in budget.get("slices") or []:
        if sl.get("value_log2") is not None and not _has_source(sl):
            gaps.append(f"budget term {sl.get('name')}")
    return [{"role": f"uncited input: {g}", "sha256": sha256(raw),
             "check": "every stated value cites a source", "outcome": "missing"}
            for g in gaps]


# ----------------------------------------------------------------- build

def round_paths(final):
    """The compiler's own naming: output.with_extension("round-N.unqualified.norito")."""
    found = [n for n in range(1, MAX_ROUNDS + 1)
             if final.with_suffix(f".round-{n}.unqualified.norito").is_file()]
    if not found or found != list(range(1, found[-1] + 1)):
        raise InputError("missing consecutive compiler round outputs next to "
                         f"{final}")
    return [final.with_suffix(f".round-{n}.unqualified.norito") for n in found]


def source(role, path, data, check, outcome, **extra):
    return {"role": role, "path": str(Path(path).resolve()),
            "sha256": sha256(data), "bytes": len(data), "check": check,
            "outcome": outcome, **extra}


FAILED = ("differs", "malformed", "missing")


def regular_file(role, path):
    """None when `path` is a regular file; otherwise the failure record."""
    p = Path(path)
    if p.is_file() and not p.is_symlink():
        return None
    return {"role": role, "path": str(p.absolute()), "sha256": None,
            "check": "a regular file, not a symlink",
            "outcome": "malformed" if os.path.lexists(p) else "missing"}


def checked_bundle(role, path):
    bad = regular_file(role, path)
    if bad:
        return None, None, bad
    data = read_bounded(path, MAX_BUNDLE)
    try:
        tapes = decode_bundle(data)
    except Exception as error:  # a malformed source is evidence, not a crash
        return data, None, source(role, path, data,
                                  "strict canonical ProgramBundleV2 decode",
                                  "malformed", detail=str(error))
    return data, tapes, source(role, path, data,
                               "strict canonical ProgramBundleV2 decode",
                               "verified")


def not_run(role, check):
    return {"role": role, "sha256": None, "check": check, "outcome": "not_run"}


def stop_rule(paths, datas):
    """The compiler returns at the first equality of consecutive tuples."""
    role = "compiler stop rule"
    check = ("the last round equals the one before it and no earlier "
             "consecutive rounds are equal")
    if any(d is None for d in datas):
        return {"role": role, "sha256": None, "check": check,
                "outcome": "malformed", "detail": "a round file is unreadable"}
    joined = sha256(b"".join(bytes.fromhex(sha256(d)) for d in datas))
    rec = {"role": role, "path": str(Path(paths[-1]).absolute()),
           "sha256": joined, "check": check, "rounds": len(datas)}
    if len(datas) == 1:
        rec.update(outcome="not_run", detail="round 1 is compared with the "
                   "seed tuple, which the compiler does not write")
        return rec
    early = [n for n in range(2, len(datas)) if datas[n - 1] == datas[n - 2]]
    ok = datas[-1] == datas[-2] and not early
    rec["outcome"] = "verified" if ok else "differs"
    if not ok:
        rec["detail"] = (f"rounds {early} already equal their predecessor"
                         if early else "the last two rounds differ")
    return rec


def build(args):
    final = Path(args.final).absolute()
    repo = Path(args.repo).resolve()
    sources = [check_revision(repo, args.revision, args.branch)]
    commit = sources[0]["object"]

    paths = round_paths(final)
    rounds, round_bytes = [], []
    for n, path in enumerate(paths, start=1):
        data, tapes, rec = checked_bundle(f"compile round {n}", path)
        sources.append(rec)
        round_bytes.append(data)
        if tapes is not None:
            hashes, sizes = tape_summary(tapes)
            rounds.append({"round": n, "tapes": hashes, "tape_bytes": sizes,
                           "bundle_sha256": rec["sha256"]})
    sources.append(stop_rule(paths, round_bytes))

    bundle_path = final / "program-bundle.norito"
    data, tapes, rec = checked_bundle("final program bundle", bundle_path)
    sources.append(rec)
    bundle_sha = rec["sha256"]
    final_hashes = tape_summary(tapes)[0] if tapes is not None else None
    data = data or b""
    alias = (rec["outcome"] == "verified"
             and os.path.samefile(bundle_path, paths[-1]))
    same = round_bytes[-1] == data and bool(data) and not alias
    sources.append(source(
        "final bundle equals the last compile round", bundle_path, data,
        f"byte comparison with round {len(round_bytes)}; not the same file",
        "verified" if same else "differs",
        **({"detail": "the final bundle aliases the round file"}
           if alias else {})))

    profile_path = final / "public-program-profile.json"
    profile_raw, pins = b"", None
    bad = regular_file("public program profile", profile_path)
    if bad:
        sources.append(bad)
    else:
        try:
            profile_raw, pins = read_profile(profile_path)
            sources.append(source("public program profile", profile_path,
                                  profile_raw, "schema and ten distinct pins",
                                  "verified"))
        except (ValueError, OSError) as error:
            sources.append({"role": "public program profile",
                            "path": str(profile_path), "sha256": None,
                            "check": "schema and ten distinct pins",
                            "outcome": "malformed", "detail": str(error)})
    independent = Path(args.independent_profile).absolute()
    ind_raw = b""
    bad = regular_file("independently reloaded profile", independent)
    if bad:
        sources.append(bad)
    else:
        ind_raw = read_bounded(independent, MAX_PROFILE)
        sources.append(source(
            "independently reloaded profile", independent, ind_raw,
            "byte-identical to the public profile",
            "verified" if pins is not None and ind_raw == profile_raw
            else "differs"))

    logs = []
    for log in args.compiler_log or []:
        raw, facts = parse_log(log)
        logs.append({"path": str(Path(log).resolve()), "sha256": sha256(raw),
                     "facts": facts})
        sources.append(source("compiler log", log, raw,
                              "file digest; content quoted, not checked",
                              "attested"))
    sources.extend(log_checks(logs, round_bytes, pins, ind_raw, independent))

    receipts = args.originals_receipt or []
    for receipt in receipts:
        sources.append(originals_receipt(receipt))
    if not receipts:
        sources.append(not_run("authenticated originals receipt",
                               "no sealed receipt of the compiler's inputs "
                               "was supplied"))
    for spec in args.reproduction or []:
        sources.append(reproduction(repo, spec, args.branch, data, pins,
                                    round_bytes, logs))

    inputs, cited = load_inputs(args.inputs, repo)
    sources.extend(cited)

    tree = (compare_tree(repo, commit, args.build_tree)
            if args.build_tree else {"compared": False})

    tuple_digest = (rg.tuple_digest(final_hashes, KEYS)
                    if final_hashes else None)
    evidence = {
        "format": FORMAT,
        "_note": ("Built by five_kind_evidence.py from one completed "
                  "five-kind compiler run. Tape hashes are SHA-256 of the "
                  "exact exported programs. Fields the run does not persist "
                  "are absent and listed under adapter.not_persisted."),
        "synthetic": False,
        "cap": MAX_ROUNDS,
        "seed_proofs": [],
        "rounds": rounds,
        "candidate": {
            "source_revision": commit,
            "program_bundle_sha256": bundle_sha,
            "program_bundle_bytes": len(data),
            "tuple_digest": tuple_digest,
            "tapes": final_hashes,
            "pins": pins,
            "build_tree": tree,
            "sources": sources,
        },
        "adapter": {
            "arguments": recorded_arguments(args),
            "not_persisted": [
                {"field": f, "gate": g, "reason": r}
                for f, g, r in NOT_PERSISTED],
            "logs": logs,
        },
    }
    closing_log = log_for(logs, COMPILE_TEST)
    if closing_log and not closing_log["facts"]["final_payment"]:
        closing_log = None
    if rounds and final_hashes and closing_log and passed(logs, COMPILE_TEST):
        # final_history writes the bundle only after re-proving under the
        # fixed tapes and asserting the re-export equals the last round, so
        # the passing test and this bundle are the closing run's evidence.
        evidence["closing_run"] = {
            "installed_tapes": rounds[-1]["tapes"],
            "recompiled_tapes": final_hashes,
            "candidate_bundle_sha256": bundle_sha,
            "attested_from": closing_log["path"],
        }
    sizes = sizes_section(inputs.get("sizes") or {},
                          [closing_log] if closing_log else [], bundle_sha)
    if sizes:
        evidence["sizes"] = sizes
    for key in ("budget", "authority"):
        if key in inputs:
            evidence[key] = inputs[key]
    if "provenance" in inputs:
        evidence["adapter"]["provenance"] = inputs["provenance"]
    return evidence


def log_checks(logs, round_bytes, pins, ind_raw, independent):
    """What the producing run's logs say, compared with its files."""
    if not logs:
        return [not_run(role, "no compiler logs were supplied") for role in (
            "compiler and rederive tests passed", "compiler round count",
            "logged round bundles",
            "rederive census against the independent profile")]
    first = logs[0]
    out = [{
        "role": "compiler and rederive tests passed", "path": first["path"],
        "sha256": first["sha256"],
        "check": "each test is named and reports its own pass, and none fails",
        "outcome": ("attested" if passed(logs, COMPILE_TEST)
                    and passed(logs, REDERIVE_TEST) else "missing")}]
    compile_log = log_for(logs, COMPILE_TEST)
    logged = sorted(int(n) for n, r in
                    (compile_log or {"facts": {"rounds": {}}})["facts"]
                    ["rounds"].items() if "send_decisions" in r)
    out.append({
        "role": "compiler round count",
        "path": (compile_log or first)["path"],
        "sha256": (compile_log or first)["sha256"],
        "check": "the compile log proves exactly the rounds written",
        "logged_rounds": logged,
        "outcome": ("attested" if logged == list(range(1, len(round_bytes) + 1))
                    else "missing" if compile_log is None else "differs")})
    # A genuine bundle is printed for every round before the equality and
    # never for the last, so rounds 1..N-1 must each be logged and match.
    logged_bundles = (compile_log or {"facts": {"rounds": {}}})["facts"]["rounds"]
    per_round = []
    for k in range(1, len(round_bytes) + 1):
        r = logged_bundles.get(str(k), {})
        got = round_bytes[k - 1]
        if "bundle_blake3" not in r:
            per_round.append("ok" if k == len(round_bytes) else "absent")
            continue
        match = (k < len(round_bytes) and got is not None
                 and len(got) == r["bundle_bytes"]
                 and blake3_cached(got) == r["bundle_blake3"])
        per_round.append("ok" if match else "differs")
    out.append({
        "role": "logged round bundles", "path": (compile_log or first)["path"],
        "sha256": (compile_log or first)["sha256"],
        "check": "the compile log prints a genuine bundle for every round "
                 "before the last, and each equals its file by BLAKE3 and size",
        "rounds": per_round,
        "outcome": ("missing" if compile_log is None or "absent" in per_round
                    else "differs" if "differs" in per_round else "attested")})
    rederive_log = log_for(logs, REDERIVE_TEST)
    census = rederive_log["facts"]["census"] if rederive_log else {}
    out.append({
        "role": "rederive census against the independent profile",
        "path": str(independent), "sha256": sha256(ind_raw),
        "check": "ten census digests in the rederive log equal the pins",
        "outcome": ("verified" if pins and census == pins else
                    "missing" if not census else "differs")})
    return out


def log_for(logs, name):
    """The log that names test `name`; facts are never merged across logs."""
    return next((log for log in logs if any(
        t.endswith(name) for t in log["facts"]["tests"])), None)


def recorded_arguments(args):
    def absolute(p):
        return None if p is None else str(Path(p).absolute())

    def spec(s):
        rev, _, log = s.partition("=")
        return f"{rev}={absolute(log)}"
    return {
        "repo": absolute(args.repo), "revision": args.revision,
        "branch": args.branch, "build_tree": absolute(args.build_tree),
        "final": absolute(args.final),
        "independent_profile": absolute(args.independent_profile),
        "compiler_log": [absolute(x) for x in args.compiler_log or []],
        "reproduction": [spec(x) for x in args.reproduction or []],
        "originals_receipt": [absolute(x) for x in args.originals_receipt or []],
        "inputs": absolute(args.inputs),
    }


def originals_receipt(path):
    """Re-hash every file a sealed fixture receipt lists, beside the receipt.

    The receipt maps {directory: {relative path: {bytes, sha256}}}; these are
    the software-device artifacts, wallet and exported originals the compiler
    consumed.  Digests only: the software-device manifest's test-scheme
    signature is not checked here.
    """
    raw = read_bounded(path, 64 * 1024 * 1024)
    doc = json.loads(raw)
    if not isinstance(doc, dict) or not isinstance(doc.get("files", {}), dict):
        raise InputError(f"{path} is not a sealed fixture receipt")
    base = Path(path).resolve().parent
    listed, bad = 0, []
    for top, files in (doc.get("files") or {}).items():
        for rel, want in files.items():
            listed += 1
            f = base / top / rel
            try:
                inside = f.resolve().is_relative_to(base)
            except OSError:
                inside = False
            if Path(top).is_absolute() or Path(rel).is_absolute() or not inside:
                bad.append(f"{top}/{rel}: escapes the receipt directory")
            elif not f.is_file() or f.is_symlink():
                bad.append(f"{top}/{rel}: missing")
            elif (f.stat().st_size != want.get("bytes")
                  or sha256_file(f) != want.get("sha256")):
                bad.append(f"{top}/{rel}: differs")
    device = (doc.get("files") or {}).get("software-device") or {}
    return {"role": "authenticated originals receipt",
            "path": str(Path(path).resolve()), "sha256": sha256(raw),
            "check": "every listed file re-hashed inside the receipt's "
                     "directory (digests only; no signature checked; the "
                     "runner records no input digests, so binding these "
                     "originals to the run is not checked)",
            "files": listed, "problems": bad[:50],
            "software_device": {k: v.get("sha256") for k, v in device.items()},
            "outcome": ("verified" if listed and not bad else
                        "missing" if not listed else "differs")}


def reproduction(repo, spec, branch, bundle, pins, round_bytes=(), own=()):
    """Another pass at a named revision that printed the same final tuple.

    Its outputs are gone; its log is the attestation.  The comparison of the
    logged BLAKE3 and census pins with the candidate's own bytes is computed
    here.  The producing run's own log, or a log with its final Payment, is
    not a separate pass.
    """
    revision, sep, log = spec.partition("=")
    if not sep:
        raise InputError("--reproduction takes REVISION=LOG")
    rev = check_revision(repo, revision, branch)
    raw, facts = parse_log(log)
    bundles = {(r.get("bundle_bytes"), r.get("bundle_blake3"))
               for r in facts["rounds"].values()}
    detail = []
    if (len(bundle), blake3_cached(bundle)) not in bundles:
        detail.append("no logged genuine bundle equals the candidate bundle")
    if not pins or facts["census"] != pins:
        detail.append("census digests differ from the candidate pins")
    entry = [{"facts": facts}]
    shown = passed(entry, COMPILE_TEST) and passed(entry, REDERIVE_TEST)
    if not shown:
        detail.append("the log does not show both tests passing")
    if rev["outcome"] != "verified":
        detail.extend(rev["detail"])
    def proofs(f):
        """Payment BLAKE3s proved under fresh entropy: rounds after the first
        and the closing chain.  Round 1 starts from the retained originals and
        prints the same Payment in every pass that used them."""
        out = {r.get("payment_blake3") for n, r in f["rounds"].items()
               if n != "1"}
        if f["final_payment"]:
            out.add(f["final_payment"]["payment_blake3"])
        return out - {None}
    if not facts["final_payment"]:
        detail.append("the log has no final Payment of its own")
    shared = proofs(facts) & set().union(*(proofs(o["facts"]) for o in own))
    first = (facts["rounds"].get("1") or {}).get("payment_blake3")
    same_originals = bool(first) and any(
        (o["facts"]["rounds"].get("1") or {}).get("payment_blake3") == first
        for o in own)
    if sha256(raw) in {o["sha256"] for o in own} or shared:
        detail.append("this is the producing run, not a separate pass")
    matching = sorted(
        int(n) for n, r in facts["rounds"].items()
        if "bundle_blake3" in r and 0 < int(n) <= len(round_bytes)
        and round_bytes[int(n) - 1] is not None
        and len(round_bytes[int(n) - 1]) == r["bundle_bytes"]
        and blake3_cached(round_bytes[int(n) - 1]) == r["bundle_blake3"])
    outcome = ("attested" if not detail else
               "missing" if not shown or rev["outcome"] != "verified"
               or not facts["final_payment"] else "differs")
    return {"role": f"reproduction at {rev['object'][:10]}",
            "path": str(Path(log).resolve()), "sha256": sha256(raw),
            "revision": rev["object"], "branch": rev.get("branch"),
            "check": "revision contains the compiler; its log shows both "
                     "tests passing, the candidate bundle's BLAKE3 and size "
                     "and the candidate pins, with its own final Payment",
            "final_payment": facts["final_payment"], "retail": facts["retail"],
            "rounds_matching_retained": matching,
            "round1_payment_equals_producing_run": same_originals,
            "outcome": outcome, "detail": detail}


def sizes_section(policy, logs, bundle_sha):
    """Sizes quoted from the compile test's own log, against stated caps."""
    objects = []
    final = next((l["facts"]["final_payment"] for l in logs
                  if l["facts"]["final_payment"]), None)
    retail = next((l["facts"]["retail"] for l in logs
                   if l["facts"]["retail"]), None)
    if final:
        objects.append({"label": "closing-chain Send Payment (complete IPM1)",
                        "type": "payment_peer",
                        "bytes": final["payment_bytes"],
                        "measured_on": "closing_run", "analytic_bound": None,
                        "candidate_bundle_sha256": bundle_sha,
                        "attested_from": "compiler log, final A Payment"})
    if retail:
        for typ, label in (
                ("payment_envelope", "final-tuple Payment envelope"),
                ("payment_peer", "final-tuple complete Payment"),
                ("receive_status_peer", "max-depth Receive CreditStatus"),
                ("later_send_status_peer",
                 "max-depth later-Send CreditStatus")):
            objects.append({"label": label, "type": typ,
                            "bytes": retail[typ],
                            "measured_on": "final_tuple_layout",
                            "analytic_bound": None,
                            "candidate_bundle_sha256": bundle_sha,
                            "attested_from": "compiler log, retail "
                                             "ProgramTransportSizes"})
    if not objects and not policy:
        return None
    caps = {}
    for typ, entry in (policy.get("caps") or {}).items():
        caps[typ] = entry.get("bytes") if isinstance(entry, dict) else entry
    return {"caps": caps, "cap_sources": policy.get("caps") or {},
            "element_bytes": 32, "objects": objects}


# ---------------------------------------------------------------- verify

def _without_branch_head(node):
    """The branch head moves with every commit; ancestry and presence stay."""
    if isinstance(node, dict):
        return {k: _without_branch_head(v) for k, v in node.items()
                if not (k == "head" and "contains_revision" in node)}
    if isinstance(node, list):
        return [_without_branch_head(v) for v in node]
    return node


def differences(a, b, where="", limit=40):
    out = []
    if isinstance(a, dict) and isinstance(b, dict):
        for k in sorted(set(a) | set(b)):
            if k not in a or k not in b:
                out.append(f"{where}/{k}: only in "
                           + ("the recorded bundle" if k in a else "a rebuild"))
            else:
                out += differences(a[k], b[k], f"{where}/{k}", limit)
            if len(out) >= limit:
                break
    elif isinstance(a, list) and isinstance(b, list) and len(a) == len(b):
        for i, (x, y) in enumerate(zip(a, b)):
            out += differences(x, y, f"{where}[{i}]", limit)
            if len(out) >= limit:
                break
    elif a != b:
        out.append(f"{where}: recorded {json.dumps(a)[:80]}, now "
                   f"{json.dumps(b)[:80]}")
    return out[:limit]


def failures(ev):
    out = [f"{s.get('role')}: {s.get('outcome')}"
           for s in ev["candidate"]["sources"] if s.get("outcome") in FAILED]
    tree = ev["candidate"].get("build_tree") or {}
    if tree.get("compared") and any(tree.get(k) for k in (
            "differing_paths", "missing_paths", "extra_paths")):
        out.append("build tree: differs from the revision")
    return out


def verify(path):
    """Rebuild from the recorded arguments and compare every recorded field.

    This repeats every check (decodes, comparisons, BLAKE3, tree, receipts,
    citations) instead of trusting the recorded outcomes.
    """
    ev = json.loads(read_bounded(path, 64 * 1024 * 1024))
    if not isinstance(ev, dict) or ev.get("format") != FORMAT:
        raise InputError("not a five-kind evidence bundle")
    recorded = (ev.get("adapter") or {}).get("arguments")
    if not isinstance(recorded, dict):
        raise InputError("the bundle does not record its build arguments")
    names = {"repo", "revision", "branch", "build_tree", "final",
             "independent_profile", "compiler_log", "reproduction",
             "originals_receipt", "inputs"}
    if set(recorded) != names:
        raise InputError("the recorded build arguments are incomplete")
    fresh = json.loads(json.dumps(build(argparse.Namespace(**recorded))))
    return differences(_without_branch_head(ev), _without_branch_head(fresh))


# ------------------------------------------------------------------ main

def main(argv=None):
    ap = argparse.ArgumentParser(description=__doc__.split("\n")[0])
    sub = ap.add_subparsers(dest="command", required=True)
    b = sub.add_parser("build", help="write an evidence bundle")
    b.add_argument("--repo", required=True, help="Iroha git checkout")
    b.add_argument("--revision", required=True,
                   help="commit the compiler was built from")
    b.add_argument("--branch", default=None,
                   help="branch to report ancestry and compiler presence for")
    b.add_argument("--build-tree", default=None,
                   help="exported tree the compiler ran from (its repo root)")
    b.add_argument("--final", required=True,
                   help="the compiler's KAGEMUSHA_SPARTAN_TEST_OUTPUT directory")
    b.add_argument("--independent-profile", required=True,
                   help="rederive_four_variable_fixed_point_public_profile output")
    b.add_argument("--compiler-log", action="append",
                   help="compile and rederive test logs (repeatable)")
    b.add_argument("--reproduction", action="append", metavar="REV=LOG",
                   help="another pass at REV whose log printed this bundle "
                        "(repeatable)")
    b.add_argument("--originals-receipt", action="append",
                   help="sealed fixture receipt of the compiler's inputs "
                        "(repeatable)")
    b.add_argument("--inputs", default=None,
                   help="sourced caps, budget and authority JSON")
    b.add_argument("--output", required=True, help="new evidence JSON path")
    v = sub.add_parser("verify", help="rebuild a bundle and compare it")
    v.add_argument("evidence")
    args = ap.parse_args(argv)
    try:
        if args.command == "build":
            out = Path(args.output)
            if os.path.lexists(out):
                raise InputError(f"{out} already exists")
            evidence = build(args)
            with out.open("x", encoding="utf-8") as fh:
                json.dump(evidence, fh, indent=2)
                fh.write("\n")
            failed = failures(evidence)
            print(f"wrote {out}; tuple {evidence['candidate']['tuple_digest']}; "
                  f"{len(evidence['candidate']['sources'])} sources, "
                  f"{len(failed)} failed" +
                  (f": {'; '.join(failed)}" if failed else ""))
            return 1 if failed else 0
        ev = json.loads(read_bounded(args.evidence, 64 * 1024 * 1024))
        problems = verify(args.evidence)
        for p in problems:
            print(f"MISMATCH  {p}")
        failed = failures(ev) if isinstance(ev.get("candidate"), dict) else []
        for f in failed:
            print(f"FAILED    {f}")
        print("rebuilt and every recorded field matches" if not problems
              else f"{len(problems)} mismatch(es)")
        return 1 if problems or failed else 0
    except (InputError, OSError, json.JSONDecodeError, ValueError, TypeError,
            KeyError, AttributeError) as error:
        print(f"error: {type(error).__name__}: {error}", file=sys.stderr)
        return 2


if __name__ == "__main__":
    sys.exit(main())
