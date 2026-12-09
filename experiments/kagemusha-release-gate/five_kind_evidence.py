#!/usr/bin/env python3
"""Map one completed five-kind compiler run onto release_gate.py evidence.

  build   check each source of a finished compiler run on its own and write
          an evidence bundle for release_gate.py
  verify  rebuild a bundle from its recorded arguments and compare every
          recorded field

The adapter records what the run persisted and nothing else.  The compiler
writes the ten-tape bundle of every round, the final bundle, its public
profile and the independently reloaded profile.  The stock runner
(fixtures/compile_five_kind.py) deletes the rounds and the independent
profile when it succeeds, so only a harness that keeps them can supply this
evidence.  The compiler does not persist per-round proof ledgers,
determinism runs, substitution controls, per-proof verifier decisions, an
analytic size bound or owner decisions, so those stay absent and the gate
reports them as missing.  Log lines and harness records are attestations:
their digests are recorded and their contents quoted, but they are not
artifacts this tool can check.

The producing run is tied to a source tree only by the harness's stage
records.  Each names its stage, output, exit status, compiler image and
source tree.  That tree must be the candidate revision's own tree.

Tape identity is the SHA-256 of each exact exported verifier program decoded
from the Norito ProgramBundleV2 (ordered Receive, Send, Bootstrap, Control,
ArchiveSent; experiments/kagemusha-spartan/src/program_bundle.rs).  The blake3
program pins in the public profiles are structural digests computed by
importing a tape; they are carried alongside and cross-checked against the
independent reload's census, never substituted for the byte identity.

Exit status: build 0 when the bundle is written and no recorded check
failed, 1 when one failed; verify 0 when the rebuild matches every recorded
field and no check failed, 1 otherwise; 2 for unusable arguments or inputs.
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
MAX_RECORD = 64 * 1024
MAX_CITED = 64 * 1024 * 1024
MAX_ROUNDS = 12
# archive_fixed_point_compiler.rs CONFIRMATIONS: identical consecutive
# written rounds the compiler needs before it returns.
COMPILER_CONFIRMATIONS = 3
V1_LAYOUT_FLAGS = 0  # crates/norito/src/core.rs at e37eef6e41
BUNDLE_ORDER = ("Receive", "Send", "Bootstrap", "LoadControl", "ArchiveSent")
KEYS = rg.tape_keys(rg.DEFAULT_KINDS, rg.DEFAULT_SIDES)
EXPERIMENT = "experiments/kagemusha-spartan"
COMPILER_SOURCE = EXPERIMENT + "/src/archive_fixed_point_compiler.rs"
RUNNER_SOURCE = EXPERIMENT + "/fixtures/compile_five_kind.py"
REQUIRED_TESTS = ("fn compile_five_kind_wallet_program_bundle_group_four()",
                  "fn rederive_four_variable_fixed_point_public_profile()")
# Full libtest names: the runner's COMPILER prefix and the test path.
COMPILER_PATH = ("native::engine::adversarial_tests::archive_remove_successor_"
                 "tests::pending_state::authenticated::recursion::compiler::")
COMPILE_TEST = "fixed_point::compile_five_kind_wallet_program_bundle_group_four"
REDERIVE_TEST = "fixed_point::rederive_four_variable_fixed_point_public_profile"
# The compiler's four input groups (fixtures/compile_five_kind.py at
# e37eef6e41).  The first three are the sealed software fixture; the last is
# the completed ArchiveSent seed pair.
INPUTS = tuple("KAGEMUSHA_SPARTAN_" + key for key in (
    "DEVICE_ARTIFACTS", "DEVICE_ROOT", "ARCHIVE_RAW_ORIGINALS",
    "ARCHIVE_PREVIOUS"))
RECEIPT_GROUPS = {INPUTS[0]: "software-device", INPUTS[1]: "wallet",
                  INPUTS[2]: "originals"}
# Files the runner requires from the software fixture issuer.
DEVICE_FILES = ("program-bundle.norito", "parameter-manifest.norito",
                "parameter-signature.bin")
SEED_FILES = ("archive-primary.program", "archive-secondary.program")
SEED_STAGE = "compile_completed_archive_programs_group_four"
# export_compiler_originals.py: four capsule/completion pairs named by their
# 64-hex operation digest, and at least two distinct IPM1 peer originals.
ORIGINAL_PAIRS = 4
ORIGINAL_NAME = re.compile(r"^(?:[0-9a-f]{64}\.(?:cap|cr)|w-[0-9a-f]{64}\.ipm1)$")
# One harness stage record per compiler test invocation.  The compiler
# image digest is `imageSha256` or `image.sha256`; `sourceCommit`, when
# present, must name the revision.
STAGE_KEYS = ("stage", "sourceTree", "output", "exitCode", "passed")


def stage_image(doc):
    """The compiler image digest a stage record names, in either layout.

    Every layout present must hold a 64-hex digest, and they must agree;
    anything else returns None, which no check accepts.
    """
    found = []
    if "imageSha256" in doc:
        found.append(doc["imageSha256"])
    if "image" in doc:
        found.append(doc["image"].get("sha256")
                     if isinstance(doc["image"], dict) else None)
    if not found or any(not rg._is_hex(x, 64) for x in found):
        return None
    return found[0] if len(set(found)) == 1 else None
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


def branch_ref(repo, branch):
    """The full ref of a local branch; a tag or commit expression is refused."""
    if not branch:
        raise InputError("--branch names the local branch the revision must "
                         "be on")
    ref = f"refs/heads/{branch}"
    if not git_ok(repo, "show-ref", "--verify", "--quiet", ref):
        raise InputError(f"{branch} is not a local branch of {repo}")
    return ref


def check_revision(repo, revision, branch):
    """The commit must exist, contain the compiler tests and runner, and be
    on the named branch."""
    commit = git(repo, "rev-parse", "--verify", f"{revision}^{{commit}}")
    record = {
        "role": "source revision", "kind": "git", "object": commit,
        "path": str(Path(repo).resolve()),
        "check": "commit contains the five-kind compiler tests and runner "
                 "and is on the named branch",
        "tree": git(repo, "rev-parse", f"{commit}^{{tree}}"),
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
    ref = branch_ref(repo, branch)
    head = git(repo, "rev-parse", "--verify", f"{ref}^{{commit}}")
    contains = git_ok(repo, "merge-base", "--is-ancestor", commit, head)
    record["branch"] = {
        "name": branch, "head": head, "contains_revision": contains,
        "head_has_compiler": git_ok(repo, "cat-file", "-e",
                                    f"{head}:{COMPILER_SOURCE}"),
    }
    if not contains:
        if record["outcome"] == "verified":
            record["outcome"] = "differs"
        record["detail"].append(f"{commit} is not on {branch}")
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


RUNNING = re.compile(r"^running (\d+) tests?$")
RESULT = re.compile(r"^test result: (ok|FAILED)\. (\d+) passed; (\d+) failed;")


def decisions(inv, text, label):
    """Four literal booleans; an intermediate false is legitimate."""
    words = [x.strip() for x in text.split(",")]
    if len(words) != 4 or any(w not in ("true", "false") for w in words):
        inv["conflicts"].append(f"{label} are not four booleans")
    return [w == "true" for w in words]


def _invocation(declared):
    inv = {"tests": [], "result": None, "failure_lines": 0, "rounds": {},
           "census": {}, "final_payment": None, "retail": None,
           "conflicts": [], "events": []}
    if declared != 1:
        inv["conflicts"].append(f"the invocation declares {declared} tests")
    return inv


# Within a round the compiler prints the receiver decisions (from round 2),
# then the fresh Send, then the round's genuine bundle.
PHASES = {"receiver": 0, "send": 1, "bundle": 2}


def _order(inv):
    """Check the compiler's emission order; record each violation."""
    current, phase, closed, retail_seen = 0, -1, False, False
    for kind, n in inv["events"]:
        if kind in PHASES:
            if closed:
                inv["conflicts"].append(f"round {n} {kind} line after the "
                                        "closing Payment")
            n = int(n)
            if n != current:
                if n != current + 1:
                    inv["conflicts"].append(f"round {n} {kind} line after "
                                            f"round {current}")
                current, phase = n, -1
            if PHASES[kind] <= phase:
                inv["conflicts"].append(f"round {n} {kind} line out of order")
            phase = PHASES[kind]
        elif kind == "final":
            closed = True
            if retail_seen:
                inv["conflicts"].append("retail sizes printed before the "
                                        "closing Payment")
        elif kind == "retail":
            retail_seen = True
    for n, r in inv["rounds"].items():
        if n == "1" and "receiver_decisions" in r:
            inv["conflicts"].append("round 1 has receiver decisions")
        elif n != "1" and "receiver_decisions" not in r:
            inv["conflicts"].append(f"round {n} has no receiver decisions")


def _once(inv, holder, key, value, label):
    """Record one fact; a fact printed twice makes the invocation unusable."""
    if key in holder and holder[key] is not None:
        inv["conflicts"].append(f"{label} is printed more than once")
        return
    holder[key] = value


def _round(inv, n):
    """Rounds must first appear in order 1, 2, 3, ..."""
    if n not in inv["rounds"]:
        if int(n) != len(inv["rounds"]) + 1:
            inv["conflicts"].append(f"round {n} appears out of order")
        inv["rounds"][n] = {}
    return inv["rounds"][n]


def parse_log(path):
    """Quote what a compiler or rederive log says; nothing here is checked.

    Facts belong to one test invocation: the lines from libtest's
    "running N test(s)" to its "test result:" line.  Facts outside an
    invocation are counted and ignored, a fact printed twice or a round out
    of order marks the invocation as conflicting, and an invocation that
    never reports its result did not pass.
    """
    data = read_bounded(path, MAX_LOG)
    invocations, outside, current = [], 0, None
    fact_keys = ("round_send", "round_receiver", "round_bundle",
                 "final_payment", "retail", "census")
    for line in data.decode(errors="replace").splitlines():
        if m := RUNNING.search(line):
            if current is not None:
                current["conflicts"].append(
                    "another invocation began before this one reported "
                    "its result")
                invocations.append(current)
            current = _invocation(int(m.group(1)))
            continue
        if current is None:
            if any(LOG_PATTERNS[k].search(line) for k in fact_keys):
                outside += 1
            continue
        inv = current
        if m := LOG_PATTERNS["test"].search(line):
            if m.group(1) not in inv["tests"]:
                inv["tests"].append(m.group(1))
        if LOG_PATTERNS["failed"].search(line):
            inv["failure_lines"] += 1
        if m := RESULT.search(line):
            inv["result"] = {"ok": m.group(1) == "ok",
                             "passed": int(m.group(2)),
                             "failed": int(m.group(3))}
            _order(inv)
            invocations.append(inv)
            current = None
            continue
        if m := LOG_PATTERNS["round_send"].search(line):
            r = _round(inv, m.group(1))
            label = f"round {m.group(1)} Send decisions"
            _once(inv, r, "send_decisions", decisions(inv, m.group(2), label),
                  label)
            r["payment"] = dict(zip(("peer", "envelope", "companion", "pair"),
                                    map(int, m.groups()[2:6])))
            r["payment_blake3"] = m.group(7)
            inv["events"].append(("send", m.group(1)))
        if m := LOG_PATTERNS["round_receiver"].search(line):
            inv["events"].append(("receiver", m.group(1)))
            label = f"round {m.group(1)} receiver decisions"
            _once(inv, _round(inv, m.group(1)), "receiver_decisions",
                  decisions(inv, m.group(2), label), label)
        if m := LOG_PATTERNS["round_bundle"].search(line):
            r = _round(inv, m.group(1))
            _once(inv, r, "bundle_blake3", m.group(3),
                  f"round {m.group(1)} genuine bundle")
            r["bundle_bytes"] = int(m.group(2))
            inv["events"].append(("bundle", m.group(1)))
        if m := LOG_PATTERNS["final_payment"].search(line):
            inv["events"].append(("final", None))
            _once(inv, inv, "final_payment", {
                "payment_bytes": int(m.group(1)), "payment_blake3": m.group(2),
                "status_blake3": m.group(3),
                "receive_pair_bytes": int(m.group(4)),
                "receive_pair_blake3": m.group(5)}, "final A Payment")
        if m := LOG_PATTERNS["retail"].search(line):
            inv["events"].append(("retail", None))
            _once(inv, inv, "retail", dict(zip(
                ("payment_pair", "payment_envelope", "payment_peer",
                 "receive_status_peer", "later_send_status_peer"),
                map(int, m.groups()))), "retail ProgramTransportSizes")
        if m := LOG_PATTERNS["census"].search(line):
            key = f"{BUNDLE_ORDER[int(m.group(2))]}/{m.group(1)}"
            _once(inv, inv["census"], key, m.group(3), f"census of {key}")
    if current is not None:
        current["conflicts"].append("the invocation never reports its result")
        _order(current)
        invocations.append(current)
    for inv in invocations:
        del inv["events"]
    return data, {"invocations": invocations, "facts_outside_invocations":
                  outside}


def succeeded(inv):
    """One named test, a passing result line, no failure line, no conflict."""
    r = inv.get("result") or {}
    return (len(inv["tests"]) == 1 and r.get("ok") is True
            and r.get("passed") == 1 and r.get("failed") == 0
            and not inv["failure_lines"] and not inv["conflicts"])


def find(logs, name):
    """The one invocation of test `name` across `logs`.

    Returns (log, invocation, problem).  Facts are never merged across
    invocations, so a test named by two invocations is ambiguous.
    """
    hits = [(log, inv) for log in logs for inv in log["facts"]["invocations"]
            if COMPILER_PATH + name in inv["tests"]]
    if not hits:
        return None, None, "missing"
    if len(hits) > 1:
        return None, None, "ambiguous"
    return hits[0][0], hits[0][1], None


# ---------------------------------------------------------------- inputs

OWNER_FLAGS = ("issuer_selected", "funding_reserve_selected",
               "budget_and_target_accepted")
LOCATOR = re.compile(r"^\s*(\d+)(?:\s*-\s*(\d+))?")


def located_text(content, locator):
    """The cited lines when the locator starts with N or N-M, else the whole
    text, with whitespace collapsed so a quote may span line breaks."""
    text = content.decode(errors="replace")
    m = LOCATOR.match(str(locator or ""))
    if m:
        lines = text.splitlines()
        first = int(m.group(1))
        last = int(m.group(2) or first)
        text = "\n".join(lines[first - 1:last])
    return " ".join(text.split())


NUMBER = re.compile(r"-?\d[\d,_]*(?:\.\d+)?")


def quoted_numbers(quote):
    """Numbers written in a quote: 12,000, 10_084, 2^{-32} and -38.66 read
    as 12000, 10084, 2, -32 and -38.66."""
    out = []
    for token in NUMBER.findall(quote.replace("\u2212", "-")):
        token = token.rstrip(",_").replace(",", "").replace("_", "")
        try:
            out.append(float(token))
        except ValueError:
            continue
    return out


def judge_citation(rec, content, src, values=()):
    """A cited value is verified only by a quote that states it.

    A recorded `sha256` must equal the cited content.  A `quote` must appear
    in the located lines.  The citation then counts as verified only when
    every numeric value it supports is written in the quote; otherwise it
    shows where the operator read the value, and is an attestation.
    """
    want, quote = src.get("sha256"), src.get("quote")
    numbers = [v for v in values
               if isinstance(v, (int, float)) and not isinstance(v, bool)]
    rec["content_sha256"] = sha256(content)
    rec["values"] = numbers
    if want is not None and want != rec["content_sha256"]:
        rec.update(outcome="differs",
                   detail="content differs from its recorded digest")
    elif quote is not None:
        found = (isinstance(quote, str) and quote.strip()
                 and " ".join(quote.split()) in located_text(
                     content, src.get("locator")))
        rec["quote"] = quote
        stated = found and numbers and all(
            float(v) in quoted_numbers(quote) for v in numbers)
        if not found:
            rec.update(outcome="differs",
                       detail="the quoted text is not at the locator")
        elif stated:
            rec["outcome"] = "verified"
        else:
            rec.update(outcome="attested", detail=(
                "quoted text found, but it does not state "
                + ", ".join(f"{v:g}" for v in numbers) if numbers else
                "quoted text found; no numeric value to compare"))
    else:
        rec.update(outcome="attested",
                   detail="located; no quote, so the stated value is the "
                          "operator's reading")


def load_inputs(path, repo):
    """Sourced caps, budget and authority entries supplied by the operator.

    Every value carries a `source`: a file {path, sha256?, quote?, locator}
    or a git blob {git: "<commit>:<path>", sha256?, quote?, locator}.  Each
    cited file or blob is read; a digest must match, and a quote must appear
    at the locator.  The adapter never fills a value the inputs do not state.
    """
    if path is None:
        return {}, []
    raw = read_bounded(path, MAX_INPUTS)
    doc = json.loads(raw)
    if not isinstance(doc, dict):
        raise InputError(f"{path} is not an inputs object")
    auth = doc.get("authority") or {}
    if not isinstance(auth, dict):
        raise InputError("authority must be an object")
    for key in OWNER_FLAGS:
        if auth.get(key) is not None and not isinstance(auth[key], bool):
            raise InputError(f"authority.{key} must be true, false or null")
    named = auth.get("manifest_tuple_digest")
    if named is not None and not rg._is_hex(named, 64):
        raise InputError("authority.manifest_tuple_digest must be a 64-hex "
                         "digest or null")
    records = [{"role": "operator inputs", "path": str(Path(path).resolve()),
                "sha256": sha256(raw), "check": "inputs file read",
                "outcome": "verified"}]
    seen = set()
    for src, values in citations(doc):
        key = json.dumps([src, values], sort_keys=True)
        if key in seen:
            continue
        seen.add(key)
        if src.get("git"):
            spec = src["git"]
            rec = {"role": "cited source", "kind": "git",
                   "path": str(Path(repo).resolve()), "spec": spec,
                   "locator": src.get("locator"), "object": None,
                   "check": "cited file at a fixed commit; digest and quote "
                            "checked when given"}
            commit, sep, rel = str(spec).partition(":")
            if not rg._is_hex(commit, 40) or not sep or not rel:
                rec.update(outcome="differs",
                           detail="a citation must name <full commit>:<path>, "
                                  "not a moving ref")
            elif (not git_ok(repo, "cat-file", "-e", commit)
                  or git(repo, "cat-file", "-t", commit) != "commit"):
                rec.update(outcome="missing", detail="no such commit")
            elif not git_ok(repo, "cat-file", "-e", spec):
                rec.update(outcome="missing", detail="no such path")
            elif git(repo, "cat-file", "-t", spec) != "blob":
                rec.update(outcome="malformed",
                           detail="the citation names a directory, not a file")
            else:
                rec["object"] = git(repo, "rev-parse", spec)
                judge_citation(rec, git(repo, "show", spec, binary=True), src,
                               values)
            records.append(rec)
            continue
        p = Path(src["path"]).expanduser()
        rec = {"role": "cited source", "path": str(p),
               "locator": src.get("locator"),
               "check": "cited file read; digest and quote checked when given"}
        if not p.is_file():
            rec.update(outcome="missing", sha256=None)
        else:
            content = read_bounded(p, MAX_CITED)
            rec["sha256"] = sha256(content)
            judge_citation(rec, content, src, values)
        records.append(rec)
    records.extend(uncited(doc, raw))
    return doc, records


def _sources(node):
    """The source of a node and of each entry in its `also` list."""
    if not isinstance(node, dict):
        return
    src = node.get("source")
    if isinstance(src, dict) and (src.get("path") or src.get("git")):
        yield src
    for extra in node.get("also") or []:
        yield from _sources(extra)


def citations(doc):
    """Every cited source with the values it is cited for."""
    given = set()

    def emit(node, values):
        for src in _sources(node):
            given.add(id(src))
            yield src, list(values)

    for typ, entry in ((doc.get("sizes") or {}).get("caps") or {}).items():
        if isinstance(entry, dict):
            yield from emit(entry, [entry.get("bytes")])
    budget = doc.get("budget") or {}
    yield from emit(budget.get("target_source"),
                    [budget.get("target_log2"), budget.get("queries_log2")])
    params = budget.get("params") or {}
    for key, node in (budget.get("params_sources") or {}).items():
        yield from emit(node, [params.get(key)])
    slices = budget.get("slices") or []
    yield from emit(budget.get("slices_source"),
                    [sl.get("slice_log2") for sl in slices])
    for sl in slices:
        yield from emit(sl, [sl.get("value_log2")])
        yield from emit(sl.get("allocation_source"), [sl.get("slice_log2")])

    def rest(node):
        if isinstance(node, dict):
            src = node.get("source")
            if (isinstance(src, dict) and (src.get("path") or src.get("git"))
                    and id(src) not in given):
                given.add(id(src))
                yield src, []
            for v in node.values():
                yield from rest(v)
        elif isinstance(node, list):
            for v in node:
                yield from rest(v)
    yield from rest(doc)


def _has_source(node):
    return isinstance(node, dict) and isinstance(node.get("source"), dict) \
        and bool(node["source"].get("path") or node["source"].get("git"))


def uncited(doc, raw):
    """Every stated cap, owner input, budget parameter, slice allocation and
    quantified budget term needs a source."""
    gaps = []
    for typ, entry in ((doc.get("sizes") or {}).get("caps") or {}).items():
        if not _has_source(entry):
            gaps.append(f"cap {typ}")
    auth = doc.get("authority") or {}
    for key in OWNER_FLAGS + ("manifest_tuple_digest",):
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
    slices = budget.get("slices") or []
    if slices and not _has_source(budget.get("slices_source")) and not all(
            _has_source(sl.get("allocation_source")) for sl in slices):
        gaps.append("budget slice allocation")
    for sl in slices:
        if sl.get("value_log2") is not None and not _has_source(sl):
            gaps.append(f"budget term {sl.get('name')}")
    return [{"role": f"uncited input: {g}", "sha256": sha256(raw),
             "check": "every stated value cites a source", "outcome": "missing"}
            for g in gaps]


# ----------------------------------------------------------------- build

def round_paths(final):
    """The compiler's own naming: output.with_extension("round-N.unqualified.norito")."""
    prefix, suffix = final.with_suffix("").name + ".round-", ".unqualified.norito"
    names = {p.name[len(prefix):-len(suffix)] for p in final.parent.iterdir()
             if p.name.startswith(prefix) and p.name.endswith(suffix)
             } if final.parent.is_dir() else set()
    want = {str(n) for n in range(1, len(names) + 1)}
    if not names or names != want or len(names) > MAX_ROUNDS:
        raise InputError(f"round outputs next to {final} are not exactly "
                         f"rounds 1..N with N at most {MAX_ROUNDS}: "
                         f"{sorted(names)}")
    return [final.with_suffix(f".round-{n}.unqualified.norito")
            for n in range(1, len(names) + 1)]


def file_identity(path):
    try:
        st = os.stat(path, follow_symlinks=False)
    except OSError:
        return None
    return st.st_dev, st.st_ino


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
    """The compiler returns once its last three written rounds are equal.

    After the first equality of consecutive written tuples it proves one
    confirming round and fails if that round changes the tuple, so a
    finished run holds exactly one stretch of equal rounds: its last three.
    """
    role = "compiler stop rule"
    k = COMPILER_CONFIRMATIONS
    check = ("the last three rounds are equal and no earlier consecutive "
             "rounds are equal")
    if any(d is None for d in datas):
        return {"role": role, "sha256": None, "check": check,
                "outcome": "malformed", "detail": "a round file is unreadable"}
    joined = sha256(b"".join(bytes.fromhex(sha256(d)) for d in datas))
    rec = {"role": role, "path": str(Path(paths[-1]).absolute()),
           "sha256": joined, "check": check, "rounds": len(datas)}
    if len(datas) < k:
        rec.update(outcome="differs", detail=f"{len(datas)} rounds; the "
                   f"compiler returns only after {k} identical rounds")
        return rec
    # The closing stretch is rounds N-k+1..N.  Round n equal to round n-1
    # for n in 2..N-k+1 precedes it or extends it backwards.
    early = [n for n in range(2, len(datas) - k + 2)
             if datas[n - 1] == datas[n - 2]]
    closing = all(d == datas[-1] for d in datas[-k:])
    ids = [file_identity(p) for p in paths]
    linked = None in ids or len(set(ids)) != len(ids)
    ok = closing and not early and not linked
    rec["outcome"] = "verified" if ok else "differs"
    if not ok:
        rec["detail"] = (
            "two rounds are one file" if linked else
            f"rounds {early} already equal their predecessor" if early
            else "only the last two rounds are equal; there is no "
            "confirming round" if datas[-1] == datas[-2]
            else "the last round changes the tuple after an equality"
            if datas[-2] == datas[-3]
            else "the last rounds differ")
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
             and any(same_file(bundle_path, p) for p in paths))
    same = round_bytes[-1] == data and bool(data) and not alias
    sources.append(source(
        "final bundle equals the last compile round", bundle_path, data,
        f"byte comparison with round {len(round_bytes)}; not any round's file",
        "verified" if same else "differs",
        **({"detail": "the final bundle aliases a round file"}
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
        alias = profile_path.is_file() and os.path.samefile(independent,
                                                            profile_path)
        sources.append(source(
            "independently reloaded profile", independent, ind_raw,
            "a separate file, byte-identical to the public profile",
            "verified" if pins is not None and ind_raw == profile_raw
            and not alias else "differs",
            **({"detail": "the independent profile is the public profile's "
                          "own file"} if alias else {})))

    logs = []
    for log in args.compiler_log or []:
        raw, facts = parse_log(log)
        logs.append({"path": str(Path(log).resolve()), "sha256": sha256(raw),
                     "facts": facts})
        sources.append(source("compiler log", log, raw,
                              "file digest; content quoted, not checked",
                              "attested"))
    sources.extend(log_checks(logs, round_bytes, pins, ind_raw, independent))

    clog, _, _ = find(logs, COMPILE_TEST)
    rlog, _, _ = find(logs, REDERIVE_TEST)
    try:
        profile_doc = json.loads(profile_raw) if profile_raw else None
    except ValueError:
        profile_doc = None
    run = run_records(
        repo, sources[0], args.run_record or [], final, independent,
        {COMPILE_TEST: clog and clog["path"],
         REDERIVE_TEST: rlog and rlog["path"]}, args.run_result,
        {"round_paths": paths, "round_bytes": round_bytes,
         "bundle_path": bundle_path, "bundle_sha": bundle_sha,
         "bundle_bytes": len(data), "independent_sha": sha256(ind_raw)
         if ind_raw else None, "profile": profile_doc})
    sources.append(run)
    run_tree = run.get("source_tree")

    receipts = []
    for receipt in args.originals_receipt or []:
        rec, info = originals_receipt(receipt)
        wrong = receipt_identity(info["identity"], run_tree, commit)
        if wrong:
            rec["problems"] = wrong + rec["problems"]
            rec["outcome"] = "differs"
        sources.append(rec)
        receipts.append(info)
    if not receipts:
        sources.append(not_run("authenticated originals receipt",
                               "no sealed receipt of the compiler's inputs "
                               "was supplied"))
    if args.input_record:
        sources.append(input_record(args.input_record, receipts, run_tree,
                                    bundle_sha, commit))
    else:
        sources.append(not_run("compiler input record",
                               "no record of the four input groups the run "
                               "used was supplied"))

    _, producing, _ = find(logs, COMPILE_TEST)
    passes = [reproduction(repo, spec, args.branch, data, pins, round_bytes,
                           producing, logs)
              for spec in args.reproduction or []]
    for i, rec in enumerate(passes):
        for other in passes[:i]:
            if ((rec["compile_log_sha256"] is not None
                 and rec["compile_log_sha256"] == other["compile_log_sha256"])
                    or any(same_file(x["path"], y["path"])
                           for x in rec["logs"] for y in other["logs"])
                    or set(rec["fresh_payments"])
                    & set(other["fresh_payments"])):
                rec["detail"].append(
                    "shares its log or proofs with the reproduction from "
                    f"{other['path']}")
                rec["outcome"] = "differs"
    sources.extend(passes)
    if not passes:
        sources.append(not_run("independent reproduction",
                               "no separate pass printed this bundle and its "
                               "pins"))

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
            # verify compares these too: evidence built by another version
            # of the tools reports a mismatch instead of a silent pass.
            "source_sha256": {name: sha256_file(HERE / name) for name in (
                "five_kind_evidence.py", "release_gate.py")},
            "arguments": recorded_arguments(args),
            "not_persisted": [
                {"field": f, "gate": g, "reason": r}
                for f, g, r in NOT_PERSISTED],
            "logs": logs,
        },
    }
    closing_log, closing, _ = find(logs, COMPILE_TEST)
    if (rounds and final_hashes and closing and succeeded(closing)
            and closing["final_payment"]):
        # final_history writes the bundle only after re-proving under the
        # fixed tapes and asserting the re-export equals the last round, so
        # the passing test and this bundle are the closing run's evidence.
        evidence["closing_run"] = {
            "installed_tapes": rounds[-1]["tapes"],
            "recompiled_tapes": final_hashes,
            "candidate_bundle_sha256": bundle_sha,
            "attested_from": closing_log["path"],
        }
    else:
        closing = None
    sizes = sizes_section(inputs.get("sizes") or {}, closing, bundle_sha)
    if sizes:
        evidence["sizes"] = sizes
    for key in ("budget", "authority"):
        if key in inputs:
            evidence[key] = inputs[key]
    if "provenance" in inputs:
        evidence["adapter"]["provenance"] = inputs["provenance"]
    return evidence


def log_checks(logs, round_bytes, pins, ind_raw, independent):
    """What the producing run's logs say, compared with its files.

    Each fact comes from the one invocation of its test: rounds and bundles
    from the compile invocation, the census from the rederive invocation.
    """
    if not logs:
        return [not_run(role, "no compiler logs were supplied") for role in (
            "compiler and rederive tests passed", "compiler round count",
            "logged round bundles",
            "rederive census against the independent profile")]
    clog, compile_inv, cwhy = find(logs, COMPILE_TEST)
    rlog, rederive_inv, rwhy = find(logs, REDERIVE_TEST)
    anchor = clog or logs[0]
    both = (compile_inv and rederive_inv and succeeded(compile_inv)
            and succeeded(rederive_inv))
    problems = [f"{name} invocation is {why}" for name, why in (
        ("the compile", cwhy), ("the rederive", rwhy)) if why]
    for name, inv in (("compile", compile_inv), ("rederive", rederive_inv)):
        if inv and not succeeded(inv):
            problems.append(f"the {name} invocation did not pass cleanly"
                            + (f" ({'; '.join(inv['conflicts'])})"
                               if inv["conflicts"] else ""))
    out = [{
        "role": "compiler and rederive tests passed", "path": anchor["path"],
        "sha256": anchor["sha256"],
        "check": "each test has exactly one invocation, which names only it, "
                 "reports one pass and no failure, and prints no conflicting "
                 "facts",
        "logs": [x["path"] for x in (clog, rlog) if x],
        "outcome": ("attested" if both else
                    "differs" if "ambiguous" in (cwhy, rwhy)
                    or (compile_inv and compile_inv["conflicts"])
                    or (rederive_inv and rederive_inv["conflicts"])
                    else "missing"),
        **({"detail": problems} if problems else {})}]
    rounds = compile_inv["rounds"] if compile_inv else {}
    logged = sorted(int(n) for n, r in rounds.items() if "send_decisions" in r)
    written = list(range(1, len(round_bytes) + 1))
    out.append({
        "role": "compiler round count", "path": anchor["path"],
        "sha256": anchor["sha256"],
        "check": "the compile invocation proves exactly the rounds written "
                 "and prints facts for no other round",
        "logged_rounds": logged,
        "outcome": ("attested" if logged == written
                    and sorted(map(int, rounds)) == written
                    else "missing" if compile_inv is None else "differs")})
    # The compiler prints a genuine bundle for every round it proves, the
    # confirming rounds included, so each of rounds 1..N must be logged and
    # match its file.
    per_round = []
    for k in range(1, len(round_bytes) + 1):
        r = rounds.get(str(k), {})
        got = round_bytes[k - 1]
        if "bundle_blake3" not in r:
            per_round.append("absent")
            continue
        match = (got is not None and len(got) == r["bundle_bytes"]
                 and blake3_cached(got) == r["bundle_blake3"])
        per_round.append("ok" if match else "differs")
    out.append({
        "role": "logged round bundles", "path": anchor["path"],
        "sha256": anchor["sha256"],
        "check": "the compile invocation prints a genuine bundle for every "
                 "round, and each equals its file by BLAKE3 and size",
        "rounds": per_round,
        "outcome": ("missing" if compile_inv is None or "absent" in per_round
                    else "differs" if "differs" in per_round else "attested")})
    census = rederive_inv["census"] if rederive_inv else {}
    out.append({
        "role": "rederive census against the independent profile",
        "path": str(independent), "sha256": sha256(ind_raw),
        "check": "ten census digests in the rederive invocation equal the "
                 "pins",
        "outcome": ("verified" if pins and census == pins else
                    "missing" if not census else "differs")})
    return out


def run_records(repo, revision, paths, final, independent, logs,
                result_path, outputs):
    """The harness's records of the compile and rederive invocations.

    Each stage record must have a valid source tree and compiler image, name
    its output, have passed, and sit beside the log of its invocation
    (`<stage record>.log`).  Both must share one image and tree, which must be
    the candidate revision's own tree.  The run result must name that tree
    and the digests of every round file, the final bundle and the
    independent profile, so the outputs belong to this run.  The tree id is
    the harness's statement, so a match is an attestation; a different tree
    contradicts the candidate.  When the repository holds that tree, the
    differing paths are listed.
    """
    role = "producing run"
    check = ("stage records with the invocations' logs, both passed, one "
             "image and source tree equal to the revision's tree, and a run "
             "result naming every output's digest")
    if not paths:
        return not_run(role, "no stage records of the producing run were "
                             "supplied")
    raws, stages, problems = [], {}, []
    for path in paths:
        bad = regular_file(role, path)
        if bad:
            return dict(bad, check=check)
        raw = read_bounded(path, MAX_RECORD)
        doc = json.loads(raw)
        if not isinstance(doc, dict) or any(k not in doc for k in STAGE_KEYS):
            raise InputError(f"{path} is not a stage record with "
                             f"{', '.join(STAGE_KEYS)}")
        raws.append({"path": str(Path(path).resolve()), "sha256": sha256(raw)})
        doc = dict(doc, _path=Path(path))
        if doc["stage"] not in (COMPILE_TEST, REDERIVE_TEST):
            problems.append(f"{path}: unexpected stage {doc['stage']!r}")
        elif doc["stage"] in stages:
            problems.append(f"two records of stage {doc['stage']}")
        else:
            stages[doc["stage"]] = doc
    log_of = {COMPILE_TEST: logs.get(COMPILE_TEST),
              REDERIVE_TEST: logs.get(REDERIVE_TEST)}
    for stage, want in ((COMPILE_TEST, final), (REDERIVE_TEST, independent)):
        doc = stages.get(stage)
        if doc is None:
            problems.append(f"no record of stage {stage}")
            continue
        if not rg._is_hex(doc["sourceTree"], 40):
            problems.append(f"{stage}: the source tree is not a 40-hex git "
                            "tree id")
        if not rg._is_hex(stage_image(doc), 64):
            problems.append(f"{stage}: the compiler image is not a 64-hex "
                            "digest")
        if "sourceCommit" in doc and doc["sourceCommit"] != revision["object"]:
            problems.append(f"{stage}: built from commit "
                            f"{doc['sourceCommit']}, not the revision")
        if not isinstance(doc["output"], str) or \
                Path(doc["output"]).absolute() != Path(want).absolute():
            problems.append(f"{stage} wrote {doc['output']}, not {want}")
        if doc["exitCode"] != 0 or type(doc["exitCode"]) is not int \
                or doc["passed"] is not True:
            problems.append(f"{stage} did not pass")
        env = doc.get("env")
        if stage == REDERIVE_TEST and isinstance(env, dict) and (
                Path(str(env.get("KAGEMUSHA_SPARTAN_ARCHIVE_FINAL")))
                != Path(outputs["bundle_path"]).absolute()
                or Path(str(env.get("KAGEMUSHA_SPARTAN_ARCHIVE_PREVIOUS")))
                != Path(outputs["round_paths"][-1]).absolute()):
            problems.append(f"{stage} read another bundle than this run's "
                            "last round and final bundle")
        sibling = doc["_path"].with_suffix(".log").resolve()
        if log_of[stage] is None or Path(log_of[stage]) != sibling:
            problems.append(f"{stage}: its invocation is not in {sibling}")
    trees = {d["sourceTree"] for d in stages.values()}
    images = {stage_image(d) for d in stages.values()}
    tree = next(iter(trees)) if len(trees) == 1 else None
    if len(trees) > 1 or len(images) > 1:
        problems.append("the stages name different source trees or images")
    if not rg._is_hex(tree, 40):
        tree = None
    changed = None
    if tree is not None and tree != revision["tree"]:
        if git_ok(repo, "cat-file", "-e", f"{tree}^{{tree}}"):
            changed = git(repo, "diff", "--name-only", revision["object"],
                          tree).splitlines()
            problems.append(f"built from tree {tree}, not the revision's "
                            f"tree {revision['tree']}: {len(changed)} "
                            "path(s) differ")
        else:
            problems.append(f"built from tree {tree}, which this repository "
                            "does not hold; the revision's tree is "
                            f"{revision['tree']}")
    result = None
    if result_path is None:
        gap = "no run result binds the outputs' digests to the run"
    else:
        gap = None
        raw = read_bounded(result_path, MAX_RECORD)
        result = {"path": str(Path(result_path).resolve()),
                  "sha256": sha256(raw)}
        raws.append(result)
        problems.extend(run_result_problems(json.loads(raw), tree,
                                            revision["object"], outputs))
    joined = sha256(b"".join(bytes.fromhex(r["sha256"]) for r in raws))
    outcome = "differs" if problems else "not_run" if gap else "attested"
    detail = problems + ([gap] if gap else [])
    return {"role": role, "path": raws[0]["path"],
            "sha256": None if outcome == "not_run" else joined,
            "check": check, "records": raws, "run_result": result,
            "source_tree": tree, "revision_tree": revision["tree"],
            "image_sha256": next(iter(images)) if len(images) == 1 else None,
            "differing_paths": (changed or [])[:200], "outcome": outcome,
            **({"detail": detail} if detail else {})}


def _names_file(named, path):
    """A record names a file by its base name or by its exact path."""
    if not isinstance(named, str):
        return False
    if named == Path(path).name:
        return True
    return Path(named).is_absolute() and Path(named) == Path(path).absolute()


def run_result_problems(doc, tree, commit, outputs):
    """Compare the harness's run result with the files and the stage tree."""
    if not isinstance(doc, dict):
        return ["the run result is not an object"]
    out = []
    if doc.get("tree") != tree:
        out.append(f"the run result names tree {doc.get('tree')}, not the "
                   "stages' tree")
    if "commit" in doc and doc["commit"] != commit:
        out.append(f"the run result names commit {doc['commit']}, not the "
                   "revision")
    rounds = doc.get("rounds")
    want = list(zip(outputs["round_paths"], outputs["round_bytes"]))
    if (not isinstance(rounds, list) or len(rounds) != len(want) or any(
            not isinstance(r, dict) or not _names_file(r.get("file"), p)
            or r.get("sha256") != (sha256(d) if d else None)
            for r, (p, d) in zip(rounds, want))):
        out.append("the run result's rounds are not these round files")
    final = doc.get("final")
    if (not isinstance(final, str)
            or Path(final).absolute() != Path(outputs["bundle_path"]).absolute()
            or doc.get("sha256") != outputs["bundle_sha"]
            or doc.get("size") != outputs["bundle_bytes"]):
        out.append("the run result names another final bundle")
    if doc.get("independentProfileSha256") != outputs["independent_sha"]:
        out.append("the run result names another independent profile")
    profile = doc.get("profile")
    if profile is not None and profile != outputs["profile"]:
        out.append("the run result's profile differs from the public profile")
    return out


def recorded_arguments(args):
    def absolute(p):
        return None if p is None else str(Path(p).absolute())

    def spec(s):
        rev, _, logs = s.partition("=")
        return rev + "=" + ",".join(absolute(x) for x in logs.split(",") if x)
    return {
        "repo": absolute(args.repo), "revision": args.revision,
        "branch": args.branch, "build_tree": absolute(args.build_tree),
        "final": absolute(args.final),
        "independent_profile": absolute(args.independent_profile),
        "compiler_log": [absolute(x) for x in args.compiler_log or []],
        "run_record": [absolute(x) for x in args.run_record or []],
        "run_result": absolute(args.run_result),
        "reproduction": [spec(x) for x in args.reproduction or []],
        "originals_receipt": [absolute(x) for x in args.originals_receipt or []],
        "input_record": absolute(args.input_record),
        "inputs": absolute(args.inputs),
    }


def originals_receipt(path):
    """Re-hash every file a sealed fixture receipt lists, beside the receipt.

    The receipt maps {directory: {relative path: {bytes, sha256}}}.  It must
    list the three software-fixture groups the runner needs: software-device
    (with the issuer's three files), wallet and originals.  Digests only: the
    software-device manifest's test-scheme signature is not checked here.
    """
    raw = read_bounded(path, 64 * 1024 * 1024)
    doc = json.loads(raw)
    if not isinstance(doc, dict) or not isinstance(doc.get("files", {}), dict):
        raise InputError(f"{path} is not a sealed fixture receipt")
    base = Path(path).resolve().parent
    listing = doc.get("files") or {}
    # Each group lives beside the receipt, or where `directories` names it.
    placed = doc.get("directories") or {}
    if not isinstance(placed, dict) or not all(
            isinstance(v, str) and Path(v).is_absolute()
            for v in placed.values()):
        raise InputError(f"{path}: directories must map groups to absolute "
                         "paths")
    named = {top: Path(placed[top]) if top in placed else base / top
             for top in listing}
    roots = {top: p.resolve() for top, p in named.items()}
    listed, bad = 0, []
    for top in listing:
        if named[top].is_symlink():
            bad.append(f"{top}: the group directory is a symlink")
        if top in (".", "..") or "/" in top or "\\" in top or not top:
            bad.append(f"{top}: not a plain group name")
        elif top not in placed and not roots[top].is_relative_to(base):
            bad.append(f"{top}: escapes the receipt directory")
    for top, files in listing.items():
        if not isinstance(files, dict):
            raise InputError(f"{path}: {top} is not a file listing")
        root = roots[top]
        if root.is_dir():
            # Every file in the group must be listed: an unlisted input would
            # escape hashing.
            for entry in sorted(root.rglob("*")):
                rel = entry.relative_to(root).as_posix()
                if entry.is_symlink():
                    bad.append(f"{top}/{rel}: a symlink")
                elif entry.is_file() and rel not in files:
                    bad.append(f"{top}/{rel}: present but not listed")
        for rel, want in files.items():
            listed += 1
            f = roots[top] / rel
            try:
                inside = f.resolve().is_relative_to(roots[top])
            except OSError:
                inside = False
            if Path(top).is_absolute() or Path(rel).is_absolute() or not inside:
                bad.append(f"{top}/{rel}: escapes the receipt directory")
            elif not f.is_file() or f.is_symlink():
                bad.append(f"{top}/{rel}: missing")
            elif (not isinstance(want, dict)
                  or f.stat().st_size != want.get("bytes")
                  or sha256_file(f) != want.get("sha256")):
                bad.append(f"{top}/{rel}: differs")
    for key, top in RECEIPT_GROUPS.items():
        if not listing.get(top):
            bad.append(f"{top}: not listed ({key})")
    for name in DEVICE_FILES:
        if name not in (listing.get("software-device") or {}):
            bad.append(f"software-device/{name}: not listed")
    bad.extend(originals_inventory(listing.get("originals") or {}))
    device = listing.get("software-device") or {}
    rec = {"role": "authenticated originals receipt",
           "path": str(Path(path).resolve()), "sha256": sha256(raw),
           "check": "the receipt lists the three software-fixture groups and "
                    "every listed file re-hashes inside its directory "
                    "(digests only; no signature checked)",
           "files": listed, "problems": bad[:50],
           "software_device": {k: v.get("sha256") for k, v in device.items()
                               if isinstance(v, dict)},
           "outcome": ("verified" if listed and not bad else
                       "missing" if not listed else "differs")}
    rec["directories"] = {top: str(r) for top, r in roots.items()}
    identity = {key: doc[key] for key in ("sourceCommit", "sourceTree")
                if key in doc}
    rec.update(identity)
    return rec, {"path": rec["path"], "sha256": rec["sha256"], "base": base,
                 "roots": roots, "files": listing, "identity": identity}


def receipt_identity(ident, run_tree, commit):
    """A receipt's sourceTree and sourceCommit, when given, are the run's."""
    out = []
    if "sourceTree" in ident and (not rg._is_hex(ident["sourceTree"], 40)
                                  or (run_tree is not None
                                      and ident["sourceTree"] != run_tree)):
        out.append(f"the receipt names tree {ident['sourceTree']}, not the "
                   "producing run's")
    if "sourceCommit" in ident and ident["sourceCommit"] != commit:
        out.append(f"the receipt names commit {ident['sourceCommit']}, not "
                   "the revision")
    return out


def originals_inventory(files):
    """What export_compiler_originals.py writes, and nothing else."""
    out = [f"originals/{n}: not an exported original" for n in sorted(files)
           if not ORIGINAL_NAME.match(n)]
    caps = {n[:-4] for n in files if n.endswith(".cap")}
    done = {n[:-3] for n in files if n.endswith(".cr")}
    if len(caps) != ORIGINAL_PAIRS or caps != done:
        out.append(f"originals: {len(caps)} capsules and {len(done)} "
                   f"completions, not {ORIGINAL_PAIRS} matching pairs")
    ipm1 = {(v or {}).get("sha256") for n, v in files.items()
            if n.endswith(".ipm1") and isinstance(v, dict)}
    if len(ipm1 - {None}) < 2:
        out.append("originals: fewer than two distinct IPM1 originals")
    return out


def input_record(path, receipts, run_tree, bundle_sha, commit):
    """The harness's record of the four input groups the compiler used.

    It must name exactly the runner's four groups.  The three fixture groups
    must be subtrees of a supplied originals receipt, which re-hashes them;
    the ArchiveSent seed pair is re-hashed here.  The record must name the
    candidate bundle, the producing run's source tree and the receipt's
    digest.  That these were the run's inputs is the harness's statement.
    """
    role = "compiler input record"
    raw = read_bounded(path, MAX_INPUTS)
    doc = json.loads(raw)
    if (not isinstance(doc, dict) or not isinstance(doc.get("inputs"), dict)
            or not isinstance(doc.get("verifiedInputDirectories"), dict)):
        raise InputError(f"{path} is not an input record with inputs and "
                         "verifiedInputDirectories")
    inputs, dirs, problems = doc["inputs"], doc["verifiedInputDirectories"], []
    if set(inputs) != set(INPUTS) or set(dirs) != set(INPUTS):
        problems.append("the record does not name exactly the runner's four "
                        "input groups")
    # The one receipt the record names supplies all three fixture groups.
    named = [r for r in receipts
             if r["sha256"] == doc.get("originalInputManifestSha256")]
    if len(named) != 1:
        problems.append("originalInputManifestSha256 is not exactly one "
                        "supplied receipt's digest")
    by_path = {r["path"]: r for r in named}
    for key in INPUTS:
        entry, directory = dirs.get(key), inputs.get(key)
        if (not isinstance(entry, dict) or not isinstance(directory, str)
                or entry.get("directory") != directory):
            problems.append(f"{key}: no consistent directory")
            continue
        d = Path(directory).resolve()
        if key == INPUTS[3]:
            files = entry.get("files")
            if not isinstance(files, dict) or set(files) != set(SEED_FILES):
                problems.append(f"{key}: the record does not list exactly "
                                f"{', '.join(SEED_FILES)}")
                continue
            present = (sorted(c.name for c in d.iterdir()) if d.is_dir()
                       else None)
            if present != sorted(SEED_FILES):
                problems.append(f"{key}: the directory holds {present}")
            for name, want in files.items():
                f = d / name
                if (not f.is_file() or f.is_symlink()
                        or not isinstance(want, dict)
                        or f.stat().st_size != want.get("bytes")
                        or sha256_file(f) != want.get("sha256")):
                    problems.append(f"{key}/{name}: differs from the record")
            stage = entry.get("source") or {}
            if (stage.get("stage") != SEED_STAGE
                    or not isinstance(stage.get("output"), str)
                    or Path(stage["output"]).resolve() != d):
                problems.append(f"{key}: the seeds are not the output of a "
                                f"{SEED_STAGE} stage")
            if run_tree is not None and stage.get("sourceTree") != run_tree:
                problems.append(f"{key}: the seeds were compiled from tree "
                                f"{stage.get('sourceTree')}, not the "
                                "producing run's")
            if stage.get("exitCode") != 0 or stage.get("passed") is not True:
                problems.append(f"{key}: the seed stage did not pass")
            continue
        manifest = entry.get("completeFileManifest")
        receipt = (by_path.get(str(Path(manifest).resolve()))
                   if isinstance(manifest, str) else None)
        sub = entry.get("originalSubtree")
        if receipt is None:
            problems.append(f"{key}: its file manifest is not the receipt "
                            "the record names")
        elif sub != RECEIPT_GROUPS[key] or sub not in receipt["files"]:
            problems.append(f"{key}: subtree {sub!r} is not the receipt's "
                            f"{RECEIPT_GROUPS[key]}")
        elif d != receipt["roots"].get(sub):
            problems.append(f"{key}: {directory} is not the receipt's {sub}")
        elif entry.get("files") != len(receipt["files"][sub]):
            problems.append(f"{key}: {entry.get('files')} files recorded, "
                            f"{len(receipt['files'][sub])} in the receipt")
    for receipt in named:
        problems.extend(receipt_identity(receipt["identity"], run_tree, commit))
    for field, want, what in (
            ("registeredProgramSha256", bundle_sha, "the candidate bundle"),
            ("originalCompilerLane", run_tree, "the producing run's tree")):
        got = doc.get(field)
        if got is None:
            problems.append(f"{field} is not recorded")
        elif want is not None and got != want:
            problems.append(f"{field} {got} is not {what}")
    return {"role": role, "path": str(Path(path).resolve()),
            "sha256": sha256(raw),
            "check": "names the four input groups; the fixture groups are a "
                     "supplied receipt's subtrees, the seed pair re-hashes, "
                     "and the record names this bundle, the run's tree and "
                     "the receipt",
            "outcome": "differs" if problems else "attested",
            **({"detail": problems} if problems else {})}


def fresh_proofs(inv, n):
    """Payment BLAKE3s proved under fresh entropy: rounds 2..n and the
    closing chain, and whether every one is printed and distinct.  Round 1
    starts from the retained originals and prints the same Payment in every
    pass that used them."""
    if inv is None:
        return set(), False
    hashes = [(inv["rounds"].get(str(k)) or {}).get("payment_blake3")
              for k in range(2, n + 1)]
    hashes.append((inv.get("final_payment") or {}).get("payment_blake3"))
    present = [h for h in hashes if h is not None]
    return set(present), (len(present) == len(hashes)
                          and len(set(present)) == len(present))


def pass_records(log, commit, tree, bundle_sha, facts):
    """The harness records that bind one log of a pass to its revision.

    The stage record `<log>.json` must run a test the log holds, name the
    revision as `sourceCommit` and its tree as `sourceTree`, and have passed.
    A `result.json` in the log's directory must name the revision as its
    `source`, exit 0 and, when it names a program, the candidate bundle.  It
    covers an invocation only when it also names the log's own digest
    (`logSha256`) and the invocation's test in `stages`, so a transcript
    joined from two runs is not covered.  Every record present is checked,
    and one that is not a regular file fails, so a passing stage record
    cannot hide a failed result.
    """
    log = log.resolve()
    log_sha = sha256_file(log)
    out = []
    for kind, path in (("stage", log.with_suffix(".json")),
                       ("result", log.parent / "result.json")):
        if not os.path.lexists(path):
            continue
        if not path.is_file() or path.is_symlink():
            out.append({"path": str(path), "sha256": None, "kind": kind,
                        "doc": {}, "covers": set(),
                        "problem": f"{path.name} is not a regular file"})
            continue
        raw = read_bounded(path, MAX_RECORD)
        doc = json.loads(raw)
        rec = {"path": str(path), "sha256": sha256(raw), "kind": kind,
               "doc": doc if isinstance(doc, dict) else {}, "problem": None}
        stages = rec["doc"].get("stages")
        rec["covers"] = (
            {rec["doc"].get("stage")} if kind == "stage" else
            set(stages) if rec["doc"].get("logSha256") == log_sha
            and isinstance(stages, list)
            and all(isinstance(x, str) for x in stages) else set())
        out.append(rec)
        if not isinstance(doc, dict):
            rec["problem"] = f"{path.name} is not a record"
        elif kind == "stage":
            ran = {t for inv in facts["invocations"] for t in inv["tests"]}
            if doc.get("stage") not in (COMPILE_TEST, REDERIVE_TEST) or \
                    COMPILER_PATH + doc["stage"] not in ran:
                rec["problem"] = (f"{path.name} names stage "
                                  f"{doc.get('stage')!r}, which {log.name} "
                                  "does not run")
            elif doc.get("sourceCommit") != commit:
                rec["problem"] = (f"{path.name} names revision "
                                  f"{doc.get('sourceCommit')}, not {commit}")
            elif doc.get("sourceTree") != tree:
                rec["problem"] = f"{path.name} names another source tree"
            elif (doc.get("exitCode") != 0
                  or type(doc.get("exitCode")) is not int
                  or doc.get("passed") is not True):
                rec["problem"] = f"{path.name} does not show a pass"
        elif doc.get("source") != commit:
            rec["problem"] = (f"its result record names revision "
                              f"{doc.get('source')}, not {commit}")
        elif doc.get("exit") != 0 or type(doc.get("exit")) is not int:
            rec["problem"] = "its result record does not show exit 0"
        elif doc.get("program") not in (None, bundle_sha):
            rec["problem"] = "its result record names another program bundle"
    return out


def same_file(a, b):
    try:
        return os.path.samefile(a, b)
    except OSError:
        return False


def reproduction(repo, spec, branch, bundle, pins, round_bytes, producing,
                 own_logs=()):
    """Another pass at a named revision whose transcript matches the run.

    `spec` is REVISION=LOG or REVISION=COMPILE_LOG,REDERIVE_LOG.  The pass's
    own outputs are not compared; its logs are the attestation, and each is
    bound to the revision by a harness record (see pass_record).  The logs
    must hold one passing compile invocation that proves the same rounds,
    prints every retained round by BLAKE3 and size, ends at the candidate
    bundle and prints its own distinct fresh Payment for every later round
    and the closing chain; and one passing rederive invocation whose census
    equals the candidate pins.  A pass sharing any fresh Payment or log with
    the producing run is that run.
    """
    revision, sep, joined = spec.partition("=")
    paths = [Path(x) for x in joined.split(",") if x]
    if not sep or not paths:
        raise InputError("--reproduction takes REVISION=LOG[,LOG]")
    rev = check_revision(repo, revision, branch)
    entry = []
    for log in paths:
        raw, facts = parse_log(log)
        entry.append({"path": str(log.resolve()), "sha256": sha256(raw),
                      "facts": facts})
    digests = [e["sha256"] for e in entry]
    clog, comp, cwhy = find(entry, COMPILE_TEST)
    rlog, red, rwhy = find(entry, REDERIVE_TEST)
    n = len(round_bytes)
    gaps, contradictions = [], []
    for name, inv, why in (("compile", comp, cwhy), ("rederive", red, rwhy)):
        if why == "missing":
            gaps.append(f"the logs have no {name} invocation")
        elif why:
            contradictions.append(f"the logs have more than one {name} "
                                  "invocation")
        elif not succeeded(inv):
            contradictions.append(f"its {name} invocation did not pass "
                                  "cleanly")
    rounds = comp["rounds"] if comp else {}
    matching = sorted(
        k for k in range(1, n + 1)
        if round_bytes[k - 1] is not None
        and (rounds.get(str(k)) or {}).get("bundle_bytes")
        == len(round_bytes[k - 1])
        and (rounds.get(str(k)) or {}).get("bundle_blake3")
        == blake3_cached(round_bytes[k - 1]))
    if comp:
        sent = sorted(int(k) for k, r in rounds.items() if "send_decisions" in r)
        if sent != list(range(1, n + 1)):
            contradictions.append(f"it proved rounds {sent}, not 1-{n}")
        named = sorted(int(k) for k in rounds)
        if named != list(range(1, n + 1)):
            contradictions.append(f"it printed facts for rounds {named}, not "
                                  f"1-{n}")
        if matching != list(range(1, n + 1)):
            contradictions.append("its logged round bundles are not the "
                                  "retained rounds")
        last = rounds.get(str(n)) or {}
        if (last.get("bundle_bytes"), last.get("bundle_blake3")) != (
                len(bundle), blake3_cached(bundle)):
            contradictions.append("its last round is not the candidate "
                                  "bundle")
    if red and (not pins or red["census"] != pins):
        contradictions.append("census digests differ from the candidate pins")
    own, own_complete = fresh_proofs(comp, n)
    base, base_complete = fresh_proofs(producing, n)
    if comp and not own_complete:
        gaps.append("the log lacks its own distinct Payment for every later "
                    "round and the closing chain")
    if not base_complete:
        gaps.append("the producing log lacks the distinct Payments needed to "
                    "compare independence")
    # Only the compile log carries fresh entropy; a deterministic rederive
    # log may equal another pass's byte for byte.
    if (own & base or (clog and clog["sha256"] in {o["sha256"]
                                                   for o in own_logs})
            or any(same_file(e["path"], o["path"])
                   for e in entry for o in own_logs)):
        contradictions.append("this is the producing run, not a separate "
                              "pass")
    if rev["outcome"] != "verified":
        contradictions.extend(rev["detail"])
    per_log = [pass_records(log, rev["object"], rev["tree"], sha256(bundle),
                            e["facts"]) for log, e in zip(paths, entry)]
    records = [r for rs in per_log for r in rs]
    contradictions.extend(r["problem"] for r in records if r["problem"])

    def binding(log, test):
        """A sound record in the log's directory that covers `test`."""
        if log is None:
            return None
        rs = per_log[next(i for i, e in enumerate(entry) if e is log)]
        return next((r for r in rs if r["problem"] is None
                     and test in r["covers"]), None)
    cbind = binding(clog, COMPILE_TEST)
    rbind = binding(rlog, REDERIVE_TEST)
    for name, inv, bound in (("compile", comp, cbind), ("rederive", red, rbind)):
        if inv is not None and bound is None:
            gaps.append(f"no record binds its {name} invocation to the "
                        "revision")
    if comp and red and cbind and rbind and not (
            cbind is rbind and cbind["kind"] == "result"):
        # One record of the whole log is one run.  Otherwise the two must be
        # shown to be one run: one image, and a rederive that read this
        # compile's last round and final bundle.
        if cbind["kind"] != "stage" or rbind["kind"] != "stage":
            gaps.append("nothing shows the compile and rederive logs come "
                        "from one run")
        else:
            image = stage_image(cbind["doc"])
            if not rg._is_hex(image, 64) or image != stage_image(rbind["doc"]):
                contradictions.append("the compile and rederive name "
                                      "different compiler images")
            env = rbind["doc"].get("env")
            out = cbind["doc"].get("output")
            if not isinstance(env, dict) or not isinstance(out, str):
                gaps.append("the rederive record does not show which bundle "
                            "it read")
            elif (Path(str(env.get("KAGEMUSHA_SPARTAN_ARCHIVE_FINAL")))
                  != Path(out) / "program-bundle.norito"
                  or Path(str(env.get("KAGEMUSHA_SPARTAN_ARCHIVE_PREVIOUS")))
                  != Path(out).with_suffix(f".round-{n}.unqualified.norito")):
                contradictions.append("the rederive read another run's "
                                      "bundle")
    first = (rounds.get("1") or {}).get("payment_blake3")
    same_originals = bool(first) and producing is not None and first == (
        producing["rounds"].get("1") or {}).get("payment_blake3")
    detail = contradictions + gaps
    return {"role": "independent reproduction",
            "path": entry[0]["path"],
            "sha256": (digests[0] if len(digests) == 1 else sha256(
                b"".join(bytes.fromhex(d) for d in digests))),
            "logs": [{"path": e["path"], "sha256": e["sha256"]}
                     for e in entry],
            "revision": rev["object"], "branch": rev.get("branch"),
            "pass_records": [{k: r[k] for k in ("path", "sha256", "kind")}
                             for r in records],
            "check": "a passing compile and rederive at a revision on the "
                     "branch, proving the same rounds, printing every "
                     "retained round and the candidate pins, with its own "
                     "fresh Payments",
            "final_payment": comp["final_payment"] if comp else None,
            "retail": comp["retail"] if comp else None,
            "rounds_matching_retained": matching,
            "compile_log_sha256": clog["sha256"] if clog else None,
            "fresh_payments": sorted(own),
            "round1_payment_equals_producing_run": same_originals,
            "outcome": ("differs" if contradictions else
                        "missing" if gaps else "attested"),
            "detail": detail}


def sizes_section(policy, closing, bundle_sha):
    """Sizes quoted from the passing compile invocation, against stated caps."""
    objects = []
    final = closing["final_payment"] if closing else None
    retail = closing["retail"] if closing else None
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
        if caps[typ] is not None and type(caps[typ]) is not int:
            raise InputError(f"cap {typ} must be a whole number of bytes")
    return {"caps": caps, "cap_sources": policy.get("caps") or {},
            "element_bytes": 32, "objects": objects}


# ---------------------------------------------------------------- verify

def _branch_pairs(node):
    """(source record, branch record) for every record naming a branch."""
    if isinstance(node, dict):
        branch = node.get("branch")
        if isinstance(branch, dict) and "contains_revision" in branch:
            yield node, branch
        for v in node.values():
            yield from _branch_pairs(v)
    elif isinstance(node, list):
        for v in node:
            yield from _branch_pairs(v)


def historical_branches(repo, recorded, fresh):
    """Recompute each rebuilt branch record at its recorded head.

    The branch moves with every commit, so a rebuild sees today's tip.  The
    recorded head must exist, must still be on its branch, and every claim
    (ancestry of the revision, compiler presence) is recomputed at that
    head and then compared like any other field.
    """
    problems = []
    old = list(_branch_pairs(recorded))
    for i, (owner, branch) in enumerate(_branch_pairs(fresh)):
        head = old[i][1].get("head") if i < len(old) else None
        name = branch.get("name")
        revision = owner.get("object") or owner.get("revision")
        if not rg._is_hex(head, 40) or not git_ok(
                repo, "cat-file", "-e", f"{head}^{{commit}}"):
            problems.append(f"branch record {i}: no recorded head commit")
            continue
        if not git_ok(repo, "merge-base", "--is-ancestor", head,
                      f"refs/heads/{name}"):
            problems.append(f"branch {name}: recorded head {head[:10]} is no "
                            "longer on it")
        branch["head"] = head
        branch["contains_revision"] = git_ok(
            repo, "merge-base", "--is-ancestor", revision, head)
        branch["head_has_compiler"] = git_ok(
            repo, "cat-file", "-e", f"{head}:{COMPILER_SOURCE}")
    return problems


def differences(a, b, where="", limit=40):
    """Field differences; JSON types count, so 1 is not true and 2 is not 2.0."""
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
    elif type(a) is not type(b) or a != b:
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


ARGUMENTS = {"repo", "revision", "branch", "build_tree", "final",
             "independent_profile", "compiler_log", "run_record", "run_result",
             "reproduction", "originals_receipt", "input_record", "inputs"}


def verify(path):
    """Rebuild from the recorded arguments and compare every recorded field.

    This repeats every check (decodes, comparisons, BLAKE3, tree, records,
    receipts, citations) instead of trusting the recorded outcomes.  Each
    recorded branch head must still be on its branch, so the branch only
    moved forward since the bundle was built; branch claims are compared
    as they stood at that head.
    """
    ev = json.loads(read_bounded(path, 64 * 1024 * 1024))
    if not isinstance(ev, dict) or ev.get("format") != FORMAT:
        raise InputError("not a five-kind evidence bundle")
    recorded = (ev.get("adapter") or {}).get("arguments")
    if not isinstance(recorded, dict):
        raise InputError("the bundle does not record its build arguments")
    if set(recorded) != ARGUMENTS:
        raise InputError("the recorded build arguments are incomplete")
    fresh = json.loads(json.dumps(build(argparse.Namespace(**recorded))))
    problems = historical_branches(Path(recorded["repo"]), ev, fresh)
    return problems + differences(ev, fresh)


# ------------------------------------------------------------------ main

def main(argv=None):
    ap = argparse.ArgumentParser(description=__doc__.split("\n")[0])
    sub = ap.add_subparsers(dest="command", required=True)
    b = sub.add_parser("build", help="write an evidence bundle")
    b.add_argument("--repo", required=True, help="Iroha git checkout")
    b.add_argument("--revision", required=True,
                   help="commit the compiler was built from")
    b.add_argument("--branch", required=True,
                   help="local branch the revision must be on")
    b.add_argument("--build-tree", default=None,
                   help="exported tree the compiler ran from (its repo root)")
    b.add_argument("--final", required=True,
                   help="the compiler's KAGEMUSHA_SPARTAN_TEST_OUTPUT directory")
    b.add_argument("--independent-profile", required=True,
                   help="rederive_four_variable_fixed_point_public_profile output")
    b.add_argument("--compiler-log", action="append",
                   help="compile and rederive test logs (repeatable)")
    b.add_argument("--run-record", action="append",
                   help="harness stage record of the compile or rederive "
                        "invocation (repeatable)")
    b.add_argument("--run-result", default=None,
                   help="harness result record naming the run's tree and "
                        "output digests")
    b.add_argument("--reproduction", action="append",
                   metavar="REV=LOG[,LOG]",
                   help="another pass at REV whose logs printed this bundle "
                        "(repeatable)")
    b.add_argument("--originals-receipt", action="append",
                   help="sealed fixture receipt of the compiler's inputs "
                        "(repeatable)")
    b.add_argument("--input-record", default=None,
                   help="harness record of the four input groups the run used")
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
        problems = verify(args.evidence)
        for p in problems:
            print(f"MISMATCH  {p}")
        if problems:
            print(f"{len(problems)} mismatch(es)")
            return 1
        ev = json.loads(read_bounded(args.evidence, 64 * 1024 * 1024))
        failed = failures(ev)
        for f in failed:
            print(f"FAILED    {f}")
        print("rebuilt and every recorded field matches")
        return 1 if failed else 0
    except (InputError, OSError, json.JSONDecodeError, ValueError, TypeError,
            KeyError, AttributeError) as error:
        print(f"error: {type(error).__name__}: {error}", file=sys.stderr)
        return 2


if __name__ == "__main__":
    sys.exit(main())
