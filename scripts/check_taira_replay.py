#!/usr/bin/env python3
"""Compare four independently collected Taira iroha3d --check-replay reports.

Python 3.11+, standard library only. Supply trusted local pins and one unmodified
JSON report per validator. No environment inputs, network, signing or writes.
This compares observations. It does not authenticate their issuers, run replay
or authorize a migration, deployment or change to the ledger.
"""

import argparse
import hashlib
import json
import os
from pathlib import Path
import re
import stat

from taira_constants import GENESIS_HASH, NETWORK_ID, PEER_COUNT

# Original ratification in iroha_data_model::sumeragi_finality::taira_history::migration.
FOUNDATION_HEIGHT = 5527
FOUNDATION_BLOCK = "9a8febac85ddc17b5d13dac92ffacec7e40544839b461a551d095aeade7e6229"
# Signed predecessor parameters in TairaOriginV1::config_fingerprint.
ORIGIN_CONFIG = "260baf55b86b1e2a1b65702ce66faa61921a21ee007b2ab242b64f92433b8c41"
MAX_INPUT = 1 << 20
CUT = {
    "last_archived", "archived_block_hash", "tip_height", "tip_hash", "tip_result",
    "selection_id", "active_execution_policy_hash",
}
LOCAL = {"node_id", "node_fingerprint", "node_config_fingerprint"}
HANDSHAKE = {
    "consensus_fingerprint", "config_fingerprint", "wire_schema_hash",
    "nexus_policy_digest", "execution_policy_hash", "nexus_amx_context_hash",
}


def require(condition, message):
    if not condition:
        raise ValueError(message)


def fields(value, keys, label):
    require(isinstance(value, dict) and value.keys() == keys, f"invalid {label} fields")


def integer(value):
    require(type(value) is int and 0 <= value < 2**64, "expected an unsigned 64-bit integer")
    return value


def digest(value, *, marked=False):
    require(isinstance(value, str) and re.fullmatch("[0-9a-f]{64}", value)
            and value != "0" * 64, "expected a nonzero lowercase 32-byte digest")
    if marked:
        require(value[-1] in "13579bdf", "missing native hash marker")


def unique_object(pairs):
    obj = dict(pairs)
    require(len(obj) == len(pairs), "duplicate JSON field")
    return obj


def read_input(path):
    """Hash and parse the same bounded, regular file without following a final symlink."""
    fd = os.open(path, os.O_RDONLY | os.O_NONBLOCK | os.O_NOFOLLOW)
    with os.fdopen(fd, "rb") as stream:
        info = os.fstat(fd)
        require(stat.S_ISREG(info.st_mode) and 0 < info.st_size <= MAX_INPUT,
                "expected a regular file of at most 1 MiB")
        raw = stream.read(MAX_INPUT + 1)
        require(len(raw) == info.st_size, "input changed size")
    value = json.loads(raw.decode("utf-8"), object_pairs_hook=unique_object)
    return value, hashlib.sha256(raw).hexdigest()


def check_pins(pins):
    fields(pins, CUT | {"validators", "source_revision", "build_fingerprint"}, "pins")
    revision = pins["source_revision"]
    require(isinstance(revision, str) and re.fullmatch("[0-9a-f]{40}", revision)
            and revision != "0" * 40, "expected an exact source revision")
    digest(pins["build_fingerprint"], marked=True)
    require(FOUNDATION_HEIGHT < integer(pins["last_archived"]) < integer(pins["tip_height"]) - 1,
            "archive must follow the foundation and leave a snapshot and successor")
    for key in CUT - {"last_archived", "tip_height"}:
        digest(pins[key], marked=key in {"archived_block_hash", "tip_hash"})
    require(len({GENESIS_HASH, FOUNDATION_BLOCK, pins["archived_block_hash"], pins["tip_hash"]}) == 4,
            "repeated block hash")
    seats = pins["validators"]
    require(isinstance(seats, list) and len(seats) == PEER_COUNT, "expected four validator pins")
    for seat in seats:
        fields(seat, LOCAL | {"report_sha256"}, "validator pin")
        node = seat["node_id"]
        # Check only the canonical public spelling. Native verification owns the roster.
        require(isinstance(node, str)
                and re.fullmatch("ea0130[0-9A-F]{96}|ee01a00f[0-9A-F]{3904}", node),
                "expected a native validator peer ID")
        digest(seat["node_fingerprint"], marked=True)
        digest(seat["node_config_fingerprint"], marked=True)
        digest(seat["report_sha256"])
    for key in ("node_id", "node_fingerprint", "report_sha256"):
        require(len({seat[key] for seat in seats}) == PEER_COUNT, f"duplicate {key}")
    return {seat["report_sha256"]: seat for seat in seats}


def check_inventories(report, tip, selection):
    suffix = report["kagemusha_suffix_rows"]
    counts = ("begin_rows", "stage_rows", "final_rows")
    fields(suffix, {"schema", "height", "total_ledger_rows", "rows_digest", *counts},
           "KAGEMUSHA inventory")
    require(suffix["schema"] == "kagemusha.suffix-row-inventory.v1"
            and integer(suffix["height"]) == tip
            and sum(integer(suffix[key]) for key in counts) <= integer(suffix["total_ledger_rows"]),
            "inconsistent KAGEMUSHA inventory")
    digest(suffix["rows_digest"], marked=True)
    # A failed or unavailable SoraFS activation observation does not change native replay.
    inventory = report["sorafs_authority_inventory"]
    if inventory is not None:
        fields(inventory, {"height", "selection_id", "inventory_clear", "failure_reason"},
               "SoraFS observation")
        reason = inventory["failure_reason"]
        require(integer(inventory["height"]) == tip and inventory["selection_id"] == selection
                and (reason is None or isinstance(reason, str))
                and inventory["inventory_clear"] is (reason is None),
                "inconsistent SoraFS observation")


def build_fingerprint(version, revision):
    """Match iroha_core::release_identity and iroha_crypto::Hash::new."""
    raw = bytearray(hashlib.blake2b((version + revision).encode("utf-8"), digest_size=32).digest())
    raw[-1] |= 1
    return raw.hex()


def check_report(report, seat, pins):
    fields(report, {"tip_height", "start", "replayed_to", "outcome", "divergence",
                    "missing_height", "kagemusha_suffix_rows", "sorafs_authority_inventory",
                    "taira_replay_compatibility"}, "native replay")
    tip = pins["tip_height"]
    start = report["start"]
    fields(start, {"height", "source"}, "replay start")
    require(report["outcome"] == "matched" and report["divergence"] is None
            and report["missing_height"] is None
            and integer(report["tip_height"]) == integer(report["replayed_to"]) == tip,
            "replay did not match through the pinned tip")
    require(start["source"] == "snapshot" and pins["last_archived"] < integer(start["height"]) < tip,
            "expected a current snapshot and at least one certified successor")
    compat = report["taira_replay_compatibility"]
    fields(compat, HANDSHAKE | CUT | {"status", "node_identity", "diagnostic_build",
           "protocol_version", "host_profiles", "required_host_profiles",
           "foundation_height", "foundation_block_hash"}, "Taira compatibility")
    require(compat["status"] == "matched_replay" and integer(compat["protocol_version"]) == 1
            and integer(compat["foundation_height"]) == FOUNDATION_HEIGHT
            and compat["foundation_block_hash"] == FOUNDATION_BLOCK,
            "unexpected Taira verdict, protocol or foundation")
    integer(compat["last_archived"])
    integer(compat["tip_height"])
    for key in sorted(CUT):
        require(compat[key] == pins[key], f"{key} differs from independent pin")
    node = compat["node_identity"]
    fields(node, LOCAL | {"initial_committee_size", "network_id", "genesis_hash"}, "node identity")
    require(integer(node["initial_committee_size"]) == PEER_COUNT
            and node["network_id"] == NETWORK_ID and node["genesis_hash"] == GENESIS_HASH
            and all(node[key] == seat[key] for key in LOCAL), "wrong Taira network or validator")
    build = compat["diagnostic_build"]
    fields(build, {"source_revision", "build_fingerprint", "version"}, "diagnostic build")
    version = build["version"]
    require(isinstance(version, str) and version and version == version.strip()
            and build["source_revision"] == pins["source_revision"]
            and build["build_fingerprint"] == pins["build_fingerprint"], "wrong diagnostic build")
    require(build_fingerprint(version, pins["source_revision"]) == pins["build_fingerprint"],
            "build fingerprint does not bind version and source")
    require(compat["config_fingerprint"] == ORIGIN_CONFIG, "wrong original Taira configuration")
    for key in HANDSHAKE:
        digest(compat[key])
    for key in ("host_profiles", "required_host_profiles"):
        profiles = compat[key]
        require(isinstance(profiles, list) and len(profiles) <= 8, "invalid host profile list")
        for profile in profiles:
            digest(profile)
        require(profiles == sorted(set(profiles)), "noncanonical host profiles")
    require(set(compat["required_host_profiles"]) <= set(compat["host_profiles"]),
            "release lacks a required host profile")
    check_inventories(report, tip, pins["selection_id"])
    return {key: value for key, value in compat.items() if key != "node_identity"}


def compare(pins, paths):
    """Compare the common decision and policy, allowing different native snapshot heights."""
    expected = check_pins(pins)
    common = None
    suffix = None
    sorafs = None
    heights = []
    for index, path in enumerate(paths, 1):
        try:
            report, checksum = read_input(path)
            seat = expected.pop(checksum, None)
            require(seat is not None, "unrecognized or repeated report digest")
            observed = check_report(report, seat, pins)
            if common is None:
                common = observed
                suffix = report["kagemusha_suffix_rows"]
            require(common == observed, "diagnostic build, handshake or policy differs across validators")
            require(suffix == report["kagemusha_suffix_rows"], "retained suffix inventory differs")
            inventory = report["sorafs_authority_inventory"]
            if inventory is not None:
                require(sorafs is None or sorafs == inventory, "SoraFS observations disagree")
                sorafs = inventory
            heights.append(report["start"]["height"])
        except ValueError as error:
            raise ValueError(f"report {index}: {error}") from error
    require(not expected, "missing validator report")
    return {
        "status": "offline_reports_agree", "validators": len(heights),
        "snapshot_heights": sorted(heights), "tip_height": pins["tip_height"],
        "tip_hash": pins["tip_hash"], "tip_result": pins["tip_result"],
        "source_revision": pins["source_revision"], "selection_id": pins["selection_id"],
        "live_authority": False, "migration_verified": False,
    }


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--pins", required=True, type=Path, help="independently authenticated JSON pins")
    parser.add_argument("reports", nargs=PEER_COUNT, type=Path, help="one native JSON file per seat")
    args = parser.parse_args()
    try:
        pins, _ = read_input(args.pins)
        result = compare(pins, args.reports)
    except (OSError, ValueError, RecursionError) as error:
        parser.exit(1, f"Taira replay comparison refused: {error}\n")
    print(json.dumps(result, sort_keys=True))


if __name__ == "__main__":
    main()
