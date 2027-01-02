"""Offline sizing and isolation check. Never contacts a host or authorizes a change."""

import argparse
import hashlib
import json
from pathlib import PurePosixPath
import re
import sys


ROOT = "/data/taira-kusd"
UNITS = tuple(f"taira-kusd-validator-{i}.service" for i in range(1, 5))
EDGE = 9445
EDGE_HOME = "/home/taira-kusd-edge"
EDGE_BASE = EDGE_HOME + "/.local/share/iroha/taira"
EDGE_SERVICE = EDGE_BASE + "/edge"
EDGE_CONFIG = EDGE_BASE + "/nginx"
MIB = 1 << 20
GIB = 1 << 30
MAX = (1 << 63) - 1
BLOCK = 4096
MEMORY = 8 * GIB
NETWORKS = {
    "catalog8": "hash:4978D0BD15FC32B834672B27BBD8A03653B1DF060A1EEE7E9374D29AF3886D91#6774",
    "native": "hash:2536F59628AD89451C8B54A43AD37D59C7A002381D38041A682624624FFAEE5B#21F5",
}
INCUMBENTS = {
    **{f"taira-public-catalog8-validator-{i + 1}.service": ("catalog8", 18880 + i)
       for i in range(4)},
    **{f"iroha3d-taira-validator-{i + 1}.service": ("native", 28880 + i)
       for i in range(4)},
}
ROUTES = {"443": "native", **{str(p): "catalog8" for p in range(9441, 9445)}}
# Iroha scripts/taira_disk_capacity.py BINARY_ROLES and derive_capacity.
BINARIES = {
    "iroha3d": "iroha3d_taira", "iroha_cli": "iroha", "sorafs_node": "sorafs-node",
    "kagami": "kagami", "attachment_sanitizer": "attachment_sanitizer",
    "iroha_taira_connect": "iroha-taira-connect",
    "taira_bootle_lantern_broker": "taira_bootle_lantern_broker",
    "sorafs_governance_dag": "sorafs_governance_dag",
    "sorafs_external_software_signer": "sorafs_external_software_signer",
}


def require(condition, reason):
    if not condition:
        raise ValueError(reason)


def fields(obj, keys, label):
    require(type(obj) is dict and set(obj) == set(keys), f"incomplete or unknown {label} fields")


def count(n, label, minimum=1):
    require(type(n) is int and minimum <= n <= MAX, f"invalid {label}")
    return n


def digest(value, label, length=64):
    require(isinstance(value, str) and re.fullmatch("[0-9a-f]{%d}" % length, value)
            and value != "0" * length, f"invalid {label}")


def canonical_sha256(obj):
    encoded = json.dumps(obj, sort_keys=True, separators=(",", ":"), allow_nan=False)
    return hashlib.sha256(encoded.encode("ascii")).hexdigest()


def path(value):
    require(isinstance(value, str) and re.fullmatch(r"/[A-Za-z0-9._/+@-]*", value)
            and not value.startswith("//") and ".." not in value.split("/")
            and str(PurePosixPath(value)) == value, "noncanonical path")
    return value


def footprint(row):
    return count(row["bytes"], "allocation bytes"), count(row["inodes"], "allocation inodes")


def bound(size, files, dirs):
    return size + files * (BLOCK - 1) + dirs * BLOCK, files + dirs


def deployment(plan):
    """Check the allocation projection against the reviewed native full_inrou receipt."""
    commit = plan["commit"]
    digest(commit, "commit", 40)
    digest(plan["build_receipt_sha256"], "measured build receipt")
    sizes = plan["binary_bytes"]
    fields(sizes, BINARIES.values(), "release binary")
    for size in sizes.values():
        count(size, "measured binary length")
    d = plan["derivation"]
    fields(d, ("schema", "commit", "qualification_scope", "formula", "artifacts", "stage",
               "per_store", "per_replica_runtime", "artifact_role_sizes", "artifact_logical_bytes",
               "stage_logical_bytes", "chunk_count_upper_bound", "chunk_min_bytes",
               "native_sf1_manifest_bindings", "store_metadata_and_temporary_bytes",
               "runtime_guest_bytes", "runtime_all_lease_maxima_bytes", "runtime_ephemeral_bytes",
               "runtime_bundle_unpacked_bytes", "config_per_role_bytes_bound", "required_bytes",
               "required_inodes", "requires_completed_transfer_before_admission",
               "existing_inputs_credited", "secret_contents_read", "free_space_observed",
               "reservation_created"), "native disk derivation")
    require(d["schema"] == "taira.disk-derivation.v1" and d["commit"] == commit
            and d["qualification_scope"] == "full_inrou"
            and d["formula"] == "3A + 2S + 4P + 4R + 2 GiB guest headroom"
            and d["requires_completed_transfer_before_admission"] is True
            and d["existing_inputs_credited"] is False and d["secret_contents_read"] is False
            and d["free_space_observed"] is False and d["reservation_created"] is False,
            "expected same-commit native full_inrou derivation")
    expected = {(f"taira-validator-{i}", role) for i in range(1, 5)
                for role in (*BINARIES, "config", "genesis", "genesis_hash", "validator_unit")}
    expected.update({("taira-edge", "iroha_cli"), ("taira-edge", "edge_config")})
    total = edge = 0
    for row in d["artifact_role_sizes"]:
        fields(row, ("slug", "role", "bytes"), "native role")
        key = row["slug"], row["role"]
        require(key in expected, "unknown or repeated artifact role")
        expected.remove(key)
        size = count(row["bytes"], "role length")
        if key[1] in BINARIES:
            require(size == sizes[BINARIES[key[1]]], "measured build size differs from role")
        if key[1] == "config":
            require(size == MIB, "native config bound changed")
        total += size
        if key[0] == "taira-edge":
            edge += size
    require(not expected and count(d["artifact_logical_bytes"], "artifact bytes") == total,
            "incomplete native build projection")
    for key in ("artifacts", "stage", "per_store", "per_replica_runtime"):
        fields(d[key], ("bytes", "inodes"), key)
    a, e = bound(total, 54, 64), bound(edge, 2, 8)
    metadata = 2 * (3 * (64 + 16) + 64) * MIB
    require(count(d["config_per_role_bytes_bound"], "config") == MIB
            and count(d["store_metadata_and_temporary_bytes"], "metadata") == metadata
            and count(d["chunk_min_bytes"], "chunk minimum") == 65536,
            "native capacity constants changed")
    s = bound(count(d["stage_logical_bytes"], "stage size"), 11, 22)
    p = bound(d["stage_logical_bytes"] + metadata + MIB,
              count(d["chunk_count_upper_bound"], "chunk count") + 32, 64)
    r = footprint(d["per_replica_runtime"])
    # Exact runtime size remains bound by the independently reviewed native derivation.
    guest_bytes = count(d["runtime_guest_bytes"], "guest bytes")
    minimum = (guest_bytes + count(d["runtime_all_lease_maxima_bytes"], "lease")
               + count(d["runtime_ephemeral_bytes"], "ephemeral", 0)
               + 2 * count(d["runtime_bundle_unpacked_bytes"], "bundle", 0) + MIB)
    require(guest_bytes < d["stage_logical_bytes"] and r[0] >= bound(minimum, 75, 64)[0]
            and r[1] >= 139, "incomplete runtime estimate")
    require(a == footprint(d["artifacts"]) and s == footprint(d["stage"])
            and p == footprint(d["per_store"]), "native copy bounds disagree")
    bindings = d["native_sf1_manifest_bindings"]
    fields(bindings, ("bundle", "guest", "discovery"), "native SF1 binding")
    for value in bindings.values():
        digest(value, "SF1 manifest binding")
    allocations = {
        "coordinator artifact snapshot": a,
        "coordinator Inrou stage snapshot": s,
        "host-scoped Inrou stage upload": s,
        "guest filesystem headroom": (2 * GIB, 16384),
        **{f"preseed store {i}": p for i in range(1, 5)},
        **{f"runtime replica {i}": r for i in range(1, 5)},
    }
    for label in ("artifact uploads", "installed artifacts"):
        allocations["per-role " + label] = (a[0] - e[0], a[1] - e[1])
        allocations["edge " + label] = e
    for index, field in enumerate(("required_bytes", "required_inodes")):
        require(count(d[field], field) == sum(pair[index] for pair in allocations.values()),
                "native peak total differs")
    guest = plan["guest_plan"]
    fields(guest, ("schema", "allocations"), "guest plan")
    require(guest["schema"] == "taira.disk-capacity.plan.v1", "unknown guest plan")
    stores = []
    for row in guest["allocations"]:
        fields(row, ("label", "path", "bytes", "inodes"), "guest allocation")
        name = row["label"]
        require(allocations.pop(name, None) == footprint(row), "missing or conflicting native copy")
        target = path(row["path"])
        if name in ("edge artifact uploads", "edge installed artifacts"):
            require(target == EDGE_SERVICE, "edge copies must use the dedicated owner service root")
        else:
            require(target == ROOT or target.startswith(ROOT + "/"), "native copy outside isolated root")
        if name.startswith(("preseed store ", "runtime replica ")):
            require(target != ROOT and all(not (other + "/").startswith(target + "/")
                    and not (target + "/").startswith(other + "/") for other in stores),
                    "overlapping store or replica")
            stores.append(target)
    require(not allocations, "missing native copy")
    return guest["allocations"]


def preservation(baseline, sample):
    """Compare identities and historical anchors without freezing live heights."""
    fields(baseline, ("routes", "validators"), "preservation baseline")
    fields(baseline["routes"], ROUTES, "incumbent public routes")
    for port, group in ROUTES.items():
        row = baseline["routes"][port]
        fields(row, ("network_id", "route_sha256"), "route")
        require(row["network_id"] == NETWORKS[group], "wrong incumbent route")
        digest(row["route_sha256"], "incumbent route configuration")
    validators = baseline["validators"]
    fields(validators, INCUMBENTS, "incumbent validators")
    fields(sample["heights"], INCUMBENTS, "live heights")
    seen_ids, stores, anchors = set(), set(), {}
    for name, (group, port) in INCUMBENTS.items():
        row = validators[name]
        fields(row, ("network_id", "port", "invocation_id", "unit_sha256", "release_sha256",
                     "storage_device", "storage_inode", "anchor_height", "anchor_hash",
                     "active", "store_held"), "incumbent validator")
        require(row["active"] is True and row["store_held"] is True
                and row["network_id"] == NETWORKS[group] and count(row["port"], "Torii port") == port,
                "wrong incumbent network, inactive service or unheld store")
        digest(row["invocation_id"], "invocation ID", 32)
        for field in ("unit_sha256", "release_sha256", "anchor_hash"):
            digest(row[field], field)
        seen_ids.add(row["invocation_id"])
        stores.add((count(row["storage_device"], "device", 0), count(row["storage_inode"], "inode")))
        require(count(sample["heights"][name], "live height") >= count(row["anchor_height"], "anchor"),
                "incumbent ledger regressed")
        anchor = row["anchor_height"], row["anchor_hash"]
        require(anchors.setdefault(group, anchor) == anchor, "incumbent cohort history differs")
        if anchor[0] == 1:
            require(anchor[1] == NETWORKS[group][5:69].lower(), "wrong genesis hash")
    require(len(seen_ids) == len(stores) == 8, "shared incumbent process or storage")
    require(canonical_sha256(sample["incumbents"]) == canonical_sha256(baseline),
            "incumbent route, unit, store or historical block changed")


def isolation(plan, sample):
    require(plan["root"] == ROOT and count(plan["edge"], "edge port") == EDGE,
            "unexpected target root or edge")
    fields(plan["validators"], UNITS, "candidate validators")
    fields(sample["units"], UNITS, "unit probes")
    for i, name in enumerate(UNITS):
        row = plan["validators"][name]
        fields(row, ("torii", "p2p", "cpu_quota_percent", "memory_max_bytes"), "candidate")
        require(count(row["torii"], "Torii") == 25880 + i and count(row["p2p"], "P2P") == 25337 + i
                and count(row["cpu_quota_percent"], "CPU quota") == 100
                and count(row["memory_max_bytes"], "memory limit") == MEMORY,
                "unexpected candidate port or original unit limit")
        require(sample["units"][name] == "absent-and-unloaded", "systemd unit conflict")
    fields(sample["ports"], [str(n) for n in (*range(25880, 25884), *range(25337, 25341), EDGE)],
           "listener probes")
    require(all(status == "free" for status in sample["ports"].values()), "listener or edge conflict")
    require(sample["root"] == ROOT and sample["root_status"] == "absent"
            and sample["edge_status"] == "unclaimed", "candidate root or edge route occupied")
    parent = sample["parent"]
    fields(parent, ("realpath", "device", "writable", "alias_free"), "candidate parent")
    require(parent["realpath"] == "/data" and parent["alias_free"] is True
            and parent["writable"] is True and parent["device"] == sample["targets"][ROOT],
            "unverified parent path or filesystem")
    require(sample["arch"] == "x86_64" and sample["os"] == "linux"
            and count(sample["kvm_api"], "KVM API") == 12, "incompatible full_inrou host")
    preservation(plan["baseline"], sample)


def budget(plan, sample):
    allocations = deployment(plan)
    extras = plan["extra"]
    fields(extras, ("release_import", "deploy_logs", "validator_logs", "ledger", "units", "edge"),
           "additional peak budgets")
    for label, row in extras.items():
        fields(row, ("path", "bytes", "inodes", "measured_bytes"), "additional budget")
        size, inodes = footprint(row)
        measured = count(row["measured_bytes"], label + " measurement")
        require(size >= measured, "peak below measured " + label)
        if label == "release_import":
            require(measured >= sum(plan["binary_bytes"].values()), "incomplete release import")
        if label in ("units", "validator_logs", "ledger"):
            require(inodes >= 4, "budget missing validators")
        target = path(row["path"])
        if label == "units":
            require(target == "/etc/systemd/system", "unexpected unit directory")
        elif label == "edge":
            require(target == EDGE_CONFIG, "unexpected edge directory")
        elif label in ("deploy_logs", "validator_logs"):
            require(target == ROOT or target.startswith(ROOT + "/")
                    or target in ("/var/log/journal", "/run/log/journal"),
                    "unaccounted log filesystem")
        else:
            require(target == ROOT or target.startswith(ROOT + "/"), "unisolated extra allocation")
    rows = [*allocations, *extras.values()]
    fs = sample["filesystems"]
    targets = sample["targets"]
    fields(targets, {ROOT, EDGE_HOME, *(row["path"] for row in rows)}, "allocation paths")
    require(targets[EDGE_HOME] == targets[EDGE_SERVICE] == targets[EDGE_CONFIG],
            "unreviewed mount below the independent edge account")
    fields(fs, set(targets.values()), "filesystems")
    required = {}
    for dev, info in fs.items():
        require(re.fullmatch(r"(0|[1-9][0-9]*):(0|[1-9][0-9]*)", dev), "invalid device ID")
        fields(info, ("fragment_bytes", "available_bytes", "available_inodes",
                      "protected_bytes", "protected_inodes"), "filesystem")
        require(count(info["fragment_bytes"], "fragment") == BLOCK, "unsupported allocation unit")
        required[dev] = dict(bytes=0, inodes=0)
    for row in rows:
        target = row["path"]
        dev = targets[target]
        if target.startswith(ROOT + "/"):
            require(dev == targets[ROOT], "unexpected mount inside absent root")
        for key in ("bytes", "inodes"):
            required[dev][key] = count(required[dev][key] + row[key], "peak " + key)
    errors = []
    for dev, sums in required.items():
        require(sums["bytes"] > 0, "unaccounted filesystem")
        for key, need in sums.items():
            have = count(fs[dev]["available_" + key], "available " + key, 0)
            protected = count(fs[dev]["protected_" + key], "protected " + key, 0)
            if have - protected < need:
                errors.append(f"{dev} needs {need} {key}, has {have - protected} after protection")
    for key, need in (("cpu_millicores", 4000), ("memory_bytes", 4 * MEMORY)):
        row = sample[key]
        fields(row, ("total", "available", "protected"), key)
        total = count(row["total"], key)
        have = count(row["available"], key, 0)
        protected = count(row["protected"], "existing " + key)
        require(have <= total, "impossible availability")
        usable = min(have, total - protected)
        if usable < need:
            errors.append(f"needs {need} {key}, has {usable} after protection")
    return required, errors


def evaluate(observation, *, plan_sha256, since, through):
    """The caller supplies an independently reviewed plan digest and observation window."""
    fields(observation, ("schema", "plan", "sample"), "observation")
    require(observation["schema"] == "tonswap.taira-dual.capacity.v1", "unknown observation")
    plan, sample = observation["plan"], observation["sample"]
    digest(plan_sha256, "plan pin")
    require(canonical_sha256(plan) == plan_sha256, "reviewed plan digest mismatch")
    fields(plan, ("host_id", "commit", "build_receipt_sha256", "binary_bytes", "root", "edge",
                  "validators", "baseline", "derivation", "guest_plan", "extra"), "plan")
    fields(sample, ("host_id", "start", "end", "arch", "os", "kvm_api", "parent", "root", "root_status",
                    "edge_status", "ports", "units", "incumbents", "heights", "cpu_millicores",
                    "memory_bytes", "targets", "filesystems"), "sample")
    digest(plan["host_id"], "host pin")
    require(plan["host_id"] == sample["host_id"], "wrong physical host")
    require(count(since, "window start") <= count(sample["start"], "sample start")
            <= count(sample["end"], "sample end") <= count(through, "window end"),
            "stale, reversed or future observation")
    isolation(plan, sample)
    required, errors = budget(plan, sample)
    return dict(capacity_and_isolation_ok=not errors, deployment_authorized=False, errors=errors,
                required_by_device=required, plan_sha256=plan_sha256, commit=plan["commit"],
                observed_until=sample["end"])


def unique(pairs):
    obj = {}
    for key, value in pairs:
        require(key not in obj, "duplicate JSON key")
        obj[key] = value
    return obj


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--plan-sha256", required=True)
    parser.add_argument("--since", type=int, required=True)
    parser.add_argument("--through", type=int, required=True)
    args = parser.parse_args()
    try:
        obj = json.load(sys.stdin, object_pairs_hook=unique)
        report = evaluate(obj, **vars(args))
    except (ValueError, KeyError, TypeError, RecursionError, OverflowError) as exc:
        reason = str(exc) if type(exc) is ValueError else "malformed or incomplete observation"
        report = dict(capacity_and_isolation_ok=False, deployment_authorized=False, errors=[reason])
    print(json.dumps(report, sort_keys=True))
    return 0 if report["capacity_and_isolation_ok"] else 2


if __name__ == "__main__":
    sys.exit(main())
