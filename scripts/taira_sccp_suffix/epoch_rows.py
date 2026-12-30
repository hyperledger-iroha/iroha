#!/usr/bin/env python3
"""Project H22417 TON rows and verify selected witnesses against one fixed execution root.

Run offline with Python 3.11+, a matching trusted Rust toolchain and debug
dependencies, and the five exact successor originals. See README.md. No
environment overrides, network or signing. Only --request-dir writes files,
strictly private read selectors. Existing requests must be byte-identical.
"""
import argparse
import hashlib
import json
import os
from pathlib import Path
import runpy
import struct
import subprocess
import tempfile

RULES = runpy.run_path(str(Path(__file__).with_name("rules.py")))
CHECK = RULES["CHECK"]
require = RULES["require"]
RAW = "ee38d11fef7ff37ec2ab2950177353b577807c36c7107b3637f31ea22b2f3ec0"
HEADER = "933201629c1cf0b5fc576a3d0f69780e518eff6b3a3563393bcbbaf37b8bd049"
STREAM = "9bbf4b4930a386f0182a29e184f8a30b863bb57608a20360958d004d0ae8f49e"
ROOT = "0525b4c7061c49025aef00167050214bbc945a8f4e5537bbadd2408b7d369ce6"
CLIENT = "334bc562e12470c1f568ce1af8e09652a094c5bd576cc8fa2e217bc99e232064"
SCHEMA = "98ffd4857dce82ba4ee9b6b9e5e4a36c9c56a0910e4a745032b7bb4ac6dd6092"
SELECTORS = "944e281d95b2b85fbad6c6be58ed1eb5716fcf7340985f7514546a13601f62e2"
AUDIT = "0e9a2c0f5a03007ad6476f764f0b00e5446f8e7de1de21b8a4b35a239e23bc6e"
DELTA = "da7cacd35590a0fe795c15dc4c498948fbac81e1aa96897c948cfeb3ca129f3a"
BATCHES = "e7eb8e483ea18f6f15ff695befe571254c121e5d18314d6d7b07e9bf9118c285"
ALL = tuple(range(15))


def digest(value):
    return hashlib.sha256(json.dumps(value, sort_keys=True, separators=(",", ":")).encode()).hexdigest()


def stream(archives, successors):
    require(len(successors) == 5)
    data = CHECK["pack"](archives)
    for index, path in enumerate(successors[:4], 1):
        data = RULES["extend"](data, path, index)
    proof = RULES["pinned"](successors[-1], RAW)
    require(CHECK["header_id"](proof, 22417, bytes.fromhex(RULES["HEADERS"][4])).hex() == HEADER)
    record, = CHECK["entries"](22417, proof)
    data += record
    require(len(data) == 2713913 and hashlib.sha256(data).hexdigest() == STREAM)
    return data


def requests(directory, rows):
    """Generate only known, sorted lookups. Never replace a different file."""
    require(digest(rows) == SELECTORS and len(rows) == 449)
    directory.mkdir(mode=0o700, exist_ok=True)
    require(directory.is_dir() and not directory.is_symlink() and directory.stat().st_mode & 0o077 == 0)
    for i in ALL:
        raw = json.dumps({"rows": rows[32 * i:32 * (i + 1)]}, separators=(",", ":")).encode()
        path = directory / f"selection-{i:02}.json"
        require(not path.is_symlink())
        if path.exists():
            require(path.is_file() and path.stat().st_mode & 0o077 == 0)
            require(path.stat().st_size == len(raw) and path.read_bytes() == raw)
        else:
            with os.fdopen(os.open(path, os.O_CREAT | os.O_EXCL | os.O_WRONLY, 0o600), "wb") as file:
                file.write(raw)


def proof_inputs(directory, groups):
    """Only integer batch ids in increasing order, each at most once."""
    require(directory.is_dir() and not directory.is_symlink())
    require(groups and groups == tuple(sorted(set(groups))) and all(i in ALL for i in groups))
    mode, chunks = ["--coverage"], []
    if groups != ALL:
        mode = ["--subset"]
        chunks.append(struct.pack("<H", sum(1 << i for i in groups)))
    hashes = hashlib.sha256()
    for i in groups:
        path = directory / f"selection-{i:02}.norito"
        require(path.is_file() and not path.is_symlink())
        with path.open("rb") as source:
            raw = source.read(524289)
        require(0 < len(raw) <= 524288)
        chunks.extend((struct.pack("<I", len(raw)), raw))
        hashes.update(hashlib.sha256(raw).digest())
    return mode, b"".join(chunks), hashes.hexdigest()


def receipt(native, groups=(), hashes=None):
    require(native["height"] == 22417 and native["computed_client_sha256"] == CLIENT)
    require(native["distinct_epochs"] == 448 and native["accepted_advances"] == 280)
    require(native["accepted_hops"] == 447 and native["accepted_hop_signatures"] == 4542)
    require(native["accepted_hops_stale_v1"] == 447 and native["v1_stale_advance_inputs"] == 282)
    require(native["inbound_verified"] is True and native["rejected_stale_guard_duplicates"] == 2)
    audit = native["audit"]
    require(digest(audit) == AUDIT)
    delta = dict(native["coverage"])
    rows = delta.pop("rows")
    require(digest(rows) == SELECTORS)
    proofs = delta["proofs"]
    require(digest({**delta, "proofs": None}) == DELTA)
    if groups:
        require(groups == tuple(sorted(set(groups))) and all(i in ALL for i in groups))
        if groups == ALL:
            require(hashes == BATCHES)
        clients = int(14 in groups)
        sets = (len(groups) - clients) * 32
        require(proofs == {
            "block": HEADER, "root": ROOT, "schema": SCHEMA,
            "batch_count": len(groups), "group_mask": sum(1 << i for i in groups),
            "complete": groups == ALL, "set_count": sets, "client_count": clients,
            "negative_controls": (clients + sets) * 2, "batch_digests_sha256": hashes,
        })
    else:
        require(proofs is None and hashes is None)
    return {
        "height": 22417, "block": HEADER, "original_sha256": RAW,
        "input_stream_sha256": STREAM, "prior_client_sha256": RULES["CLIENTS"][4],
        "client_sha256": CLIENT, "sets": 448, "projected_delta": delta,
        "set_inventory_sha256": audit["set_inventory_sha256"],
        "snapshot_entry_inventory_sha256": audit["snapshot_entry_inventory_sha256"],
        "selector_sha256": SELECTORS, "audit_sha256": AUDIT,
        "missing_groups": [i for i in ALL if i not in groups],
        "all_projected_rows_verified": groups == ALL,
        "additional_unrequested_rows_excluded": False,
        "accepted_advances": 280, "accepted_hops": 447, "accepted_hop_signatures": 4542,
        "new_hops": 2, "new_hop_signatures": 20,
        "latest_v1_deadline_ms": native["latest_v1_deadline_ms"],
        "latest_stake_unlock_ms": native["latest_stake_unlock_ms"],
        "v1_stale_advance_inputs": 282, "v1_chain_admitted": False,
        "v2_validator_rules_verified": False, "taira_certificates_reverified": False,
        "live_authority": False,
    }


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--archive", required=True, action="append", type=Path,
                        help="Original archive directory through 22412. Repeat for split archives.")
    parser.add_argument("--successor", required=True, action="append", type=Path,
                        help="Original proof. Repeat for heights 22413 through 22417 in order.")
    parser.add_argument("--rustc", required=True, type=Path, help="Matching trusted rustc executable")
    parser.add_argument("--debug", required=True, type=Path, help="Trusted prebuilt debug graph")
    parser.add_argument("--sccp-build", help="Artifact suffix when multiple builds are present")
    parser.add_argument("--request-dir", type=Path, help="Emit all fifteen read-only selector files")
    parser.add_argument("--proof-dir", type=Path, help="Verify all selection-NN.norito response files")
    parser.add_argument("--subset", type=int, nargs="+", choices=ALL,
                        help="Verify a strict subset of groups. A partial report is always incomplete.")
    args = parser.parse_args()
    if args.subset and (not args.proof_dir or tuple(args.subset) == ALL):
        parser.error("--subset requires a proof directory and a proper subset")
    os.umask(0o077)
    try:
        data = stream(args.archive, args.successor)
        groups, mode, hashes = (), [], None
        if args.proof_dir:
            groups = tuple(args.subset) if args.subset else ALL
            mode, wire, hashes = proof_inputs(args.proof_dir, groups)
            data += wire
        with tempfile.TemporaryDirectory(prefix="ton-epochs-") as work:
            program = RULES["build"](Path(work), args.rustc.absolute(), args.debug.absolute(), args.sccp_build)
            result = subprocess.run([str(program), *mode], input=data, cwd=work, timeout=600,
                                    capture_output=True, check=True)
        native = json.loads(result.stdout)
        output = receipt(native, groups, hashes)
        if args.request_dir:
            requests(args.request_dir, native["coverage"]["rows"])
        print(json.dumps(output, indent=2, sort_keys=True))
    except (KeyError, ValueError, OSError, subprocess.SubprocessError):
        parser.exit(1, "TON archive, selectors, responses or diagnostic build refused\n")


if __name__ == "__main__":
    main()
