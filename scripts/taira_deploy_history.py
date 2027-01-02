"""Retain BPNG transactions in the original signed Taira history across a fresh genesis.

The native coordinator moves each stopped state into its private rollback area.
Bind that move to the running ledger, including all data spaces and cross-space
transactions. The archive preserves the bytes under their original network ID.
Only public header hashes, sizes, offsets and digests enter Python.
"""
from __future__ import annotations

import contextlib
import hashlib
from itertools import pairwise
import os
from pathlib import Path
import re
import stat
import subprocess

import taira_retry as native
from taira_constants import SLUGS, canonical_network_id
from taira_retry import require
from taira_update_guest import ENV

# Original public Taira catalog (iroha_data_model/src/nexus/amx_context.rs).
# A data space can have several lanes. Never filter on the original lane number.
BPNG = "8648377547929788715"
STATE = Path("/data/taira-kusd/var/lib/taira")
SERVICE = Path("/data/taira-kusd/srv/taira")
JOURNALS = ("storage/blocks/canonical/blocks.hashes", "storage/kura/blocks/canonical/blocks.hashes")

# Canonical BlockIndex sentinels from iroha_core/src/kura.rs.
EVICTED = (1 << 64) - 1
CHECKPOINT_OMITTED = EVICTED - 1


def _directory(path: Path) -> list[int]:
    info = native.direct(path).lstat()
    require(stat.S_ISDIR(info.st_mode) and info.st_uid == os.geteuid() and not info.st_mode & 0o022,
            f"unsafe Taira archive directory {path}")
    return [info.st_dev, info.st_ino]


@contextlib.contextmanager
def _held(path: Path, *, live: bool = False):
    """Pin a regular file, allowing the running daemon to append to the same file."""
    before = native.direct(path).lstat()
    require(stat.S_ISREG(before.st_mode) and before.st_uid == os.geteuid() and before.st_nlink == 1
            and not before.st_mode & 0o022 and (before.st_size or path.name == "blocks.data"),
            f"unsafe Taira history file {path}")
    fd = os.open(path, os.O_RDONLY | os.O_NOFOLLOW | os.O_NONBLOCK)
    try:
        require(os.path.samestat(before, os.fstat(fd)), "Taira history source changed during open")
        yield fd, before.st_size
        for after in (os.fstat(fd), native.direct(path).lstat()):
            require(native.identity(after) == native.identity(before)
                    or live and native.identity(before)[:6] == native.identity(after)[:6]
                    and after.st_size > before.st_size, f"Taira history source changed at {path}")
            before = after
    finally:
        os.close(fd)


def _digest(fd: int, length: int) -> str:
    """Keep the block stream in a bounded native pipe; discard all child diagnostics."""
    require(0 <= length <= os.fstat(fd).st_size, "short Taira ledger prefix")
    os.lseek(fd, 0, os.SEEK_SET)
    reader = ["/usr/bin/head", "-c", str(length)]
    with subprocess.Popen(reader, stdin=fd, stdout=subprocess.PIPE, stderr=subprocess.DEVNULL, env=ENV) as child:
        try:
            result = subprocess.run(["sha256sum"], stdin=child.stdout, stdout=subprocess.PIPE,
                                    stderr=subprocess.DEVNULL, timeout=600 + length // 2**20, env=ENV)
            child.stdout.close()
            require(child.wait(timeout=10) == result.returncode == 0, "Kura prefix projection failed")
        finally:
            if child.poll() is None:
                child.kill()
    require(re.fullmatch(rb"[0-9a-f]{64}  -\n", result.stdout) and os.lseek(fd, 0, os.SEEK_CUR) >= length,
            "short or invalid Taira ledger digest")
    return result.stdout[:64].decode("ascii")


def _header(fd: int, height: int) -> str:
    """Read a public block header hash only, never the signed block journal."""
    os.lseek(fd, (height - 1) * 32, os.SEEK_SET)
    result = subprocess.run(["/usr/bin/od", "-An", "-tx1", "-N", "32", "-v"], stdin=fd,
                            stdout=subprocess.PIPE, stderr=subprocess.DEVNULL, env=ENV, timeout=10)
    value = "".join(result.stdout.decode("ascii").split())
    require(result.returncode == 0 and re.fullmatch("[0-9a-f]{63}[13579bdf]", value),
            "invalid retained Taira header hash")
    return value


def _extents(root: Path, fd: int, height: int, prior: dict | None) -> tuple[int, dict, int]:
    """Read bounded pages of offset/length pairs. Native tools alone hash block bodies."""
    # BlockIndex is a pair of little-endian u64s on the Linux/x86_64 host.
    cursor = omitted = count = size = 0
    sidecars = hashlib.sha256()
    for start in range(0, height, 8192):
        rows = min(height - start, 8192)
        os.lseek(fd, start * 16, os.SEEK_SET)
        result = subprocess.run(["/usr/bin/od", "-An", "-tu8", "-v", "-N", str(rows * 16)],
                                stdin=fd, capture_output=True, timeout=30, env=ENV)
        entries = result.stdout.split()
        require(not result.returncode and len(entries) == rows * 2, "incomplete Kura index")
        for i in range(rows):
            offset, length = int(entries[i * 2]), int(entries[i * 2 + 1])
            current = start + i + 1
            if offset == CHECKPOINT_OMITTED and length == 0:
                omitted += 1
            elif offset == EVICTED:
                name = f"{current:020d}.norito"
                with _held(root / "da_blocks" / name) as (body, actual):
                    require(length == actual, "Kura sidecar length differs")
                    sidecars.update(f"{name} {length} {_digest(body, length)}\n".encode())
                count += 1
                size += length
            else:
                require(offset == cursor and length > 0, "Kura index has a missing block")
                cursor += length
            if prior and current == prior["blocks.hashes"]["size"] // 32:
                require(sidecars.hexdigest() == prior["da_blocks"]["sha256"], "Kura sidecar prefix changed")
    return cursor, dict(count=count, size=size, sha256=sidecars.hexdigest()), omitted


def _ledger(state: Path, journal: str, genesis: str, anchor: dict, prior: dict | None = None) -> dict:
    """Bind every committed byte through the observed tip. Check the stopped suffix separately."""
    live = prior is None
    root = (state / journal).parent
    with contextlib.ExitStack() as stack:
        hashes, size = stack.enter_context(_held(root / "blocks.hashes", live=live))
        index, index_size = stack.enter_context(_held(root / "blocks.index", live=live))
        # Kura writes bodies, then hashes, then indices. A partially written
        # suffix is checked in full once the native coordinator stops the seat.
        height = min(size // 32, index_size // 16)
        require((live or size == height * 32) and type(anchor["height"]) is int
                and 1 <= anchor["height"] <= height
                and _header(hashes, 1) == genesis
                and _header(hashes, anchor["height"]) == anchor["hash"],
                "original Taira genesis or retained prefix differs")
        tip = dict(height=height, hash=_header(hashes, height))
        data, data_size = stack.enter_context(_held(root / "blocks.data", live=live))
        limit, sidecars, omitted = _extents(root, index, height, prior)
        require((index_size == height * 16 and data_size == limit)
                or live and index_size >= height * 16 and data_size >= limit,
                "Taira Kura block extents differ")
        files = {"da_blocks": sidecars}
        for name, fd, length in (("blocks.hashes", hashes, height * 32), ("blocks.index", index, height * 16),
                                 ("blocks.data", data, limit)):
            digest = _digest(fd, length)
            if prior is not None:
                old = prior[name]
                require(old["size"] <= length and old["sha256"] ==
                        (digest if old["size"] == length else _digest(fd, old["size"])),
                        f"retained Taira {name} prefix changed")
            files[name] = dict(size=length, sha256=digest)
        if not live:
            with _held(root / "blocks.count.norito") as (fd, length):
                require(length <= 1024, "invalid Kura commit marker length")
                files["blocks.count.norito"] = dict(size=length, sha256=_digest(fd, length))
        return dict(tip=tip, files=files, checkpoint_omissions=omitted)


def _check_shared_prefix(rows: list[dict], journal: str, *, live: bool) -> None:
    """A lagging seat is valid only if all four seats share its header history."""
    for earlier, row in pairwise(sorted(rows, key=lambda item: item["tip"]["height"])):
        prefix = earlier["files"]["blocks.hashes"]
        hashes = row["files"]["blocks.hashes"]
        if hashes["size"] > prefix["size"]:
            with _held(Path(row["state"]) / journal, live=live) as (fd, _):
                digest = _digest(fd, prefix["size"])
        else:
            digest = hashes["sha256"]
        require(digest == prefix["sha256"], "Taira validator histories disagree")


def capture(output: Path, deployment: dict, decision: dict) -> dict:
    """Persist a private prefix receipt of the predecessor the host has authenticated."""
    network = canonical_network_id(deployment["network_id"])
    genesis = network[5:69].lower()
    journal = deployment.get("kura_hash_journal", JOURNALS[1])
    commit = deployment["config_release"]
    previous_commit = deployment["current"]["commit"]
    require((decision["schema"], decision["decision"]) in (
                ("taira.replay-decision.v1", "incompatible"), ("taira.owner-replacement.v1", "approved"))
            and decision["network_id"] == network and journal in JOURNALS
            and deployment["state_root"] == str(STATE) and deployment["config_root"] == str(SERVICE)
            and re.fullmatch("[0-9a-f]{40}", commit) and re.fullmatch("[0-9a-f]{40}", previous_commit)
            and [item["role"] for item in decision["tips"]] == list(SLUGS),
            "wrong Taira predecessor or replay decision")
    _directory(output)
    rows = []
    for item in decision["tips"]:
        role = item["role"]
        state = STATE / role
        identity = _directory(state)
        source = SERVICE / role / "releases" / commit / "genesis"
        require(native.public_record(source / "genesis.sha256", limit=65) == (genesis + "\n").encode(),
                "installed genesis identity differs")
        with _held(source / "genesis.json") as (fd, length):
            require(length <= 64 * 1024**2, "oversized signed genesis")
            signed = dict(path=str(source / "genesis.json"), sha256=_digest(fd, length), size=length)
        ledger = _ledger(state, journal, genesis, item["kura_tip"])
        require(identity == _directory(state), "Taira state changed during capture")
        rows.append(dict(role=role, state=str(state), identity=identity, signed_genesis=signed, **ledger))
    require(len({row["signed_genesis"]["sha256"] for row in rows}) == 1, "signed genesis files differ")
    _check_shared_prefix(rows, journal, live=True)
    result = dict(schema="taira.bpng-capture.v1", previous_network_id=network, journal=journal,
                  previous_commit=previous_commit, commit=decision["commit"], validators=rows)
    native.write_public(output / "bpng-capture.json", result)
    return result


def verify_archive(output: Path, capture: dict, new_network_id: str) -> dict:
    """Verify the signed nonce, original state moves and all stopped journals, including late appends."""
    require(capture == native.decode(native.public_record(output / "bpng-capture.json", private=True)),
            "Taira capture changed")
    proof = native.completed_attempt({"runtime_root": str(output.parent)}, output, required=True)
    inventory = proof["inventory"]
    nonce = inventory["authorization_nonce"]
    previous = canonical_network_id(capture["previous_network_id"])
    genesis = previous[5:69].lower()
    require(re.fullmatch("[a-z0-9_-]{32}", nonce) and inventory["previous_genesis_hash"] == genesis
            and inventory["next_genesis_hash"] == canonical_network_id(new_network_id)[5:69].lower()
            and previous != new_network_id and inventory["revision"]["commit"] == capture["commit"]
            and capture["journal"] in JOURNALS, "completed Taira network differs from capture")
    rows = []
    for role, original, validator in zip(SLUGS, capture["validators"], inventory["validators"], strict=True):
        guard = STATE / ".public-reset-control-v1" / role
        initial = validator["initial_state"]
        require(validator["slug"] == original["role"] == role and validator["reset_guard"] == str(guard)
                and validator["state_root"] == original["state"] == str(STATE / role)
                and initial["state"] == "admitted_release", "wrong Taira rollback binding")
        artifacts = {entry["role"]: entry for entry in initial["value"]["artifacts"]}
        require(artifacts["iroha3d"]["source_commit"] == capture["previous_commit"],
                "archived Taira daemon revision differs")
        require(all(artifacts["genesis"][key] == value for key, value in original["signed_genesis"].items())
                and artifacts["genesis_hash"]["sha256"] == hashlib.sha256((genesis + "\n").encode()).hexdigest(),
                "signed prior genesis binding differs")
        state = guard / "rollback" / nonce / "state"
        require(_directory(state) == original["identity"], "original Taira state was not retained")
        ledger = _ledger(state, capture["journal"], genesis, original["tip"], original["files"])
        require(_directory(state) == original["identity"], "retained Taira state changed")
        rows.append(dict(role=role, state=str(state), **ledger))
    _check_shared_prefix(rows, capture["journal"], live=False)
    path = output / "bpng-archive.json"
    summary = dict(status="archived", previous_network_id=previous, network_id=new_network_id,
                   previous_commit=capture["previous_commit"], journal=capture["journal"],
                   dataspace_id=BPNG, path=str(path), authorization_nonce=nonce)
    receipt = dict(schema="taira.bpng-archive.v1", **summary, completion_sha256=proof["sha256"], validators=rows)
    if os.path.lexists(path):
        require(native.decode(native.public_record(path, private=True)) == receipt,
                "retained Taira archive receipt differs")
    else:
        native.write_public(path, receipt)
    return dict(**summary, validators=[{key: row[key] for key in ("role", "state", "tip", "checkpoint_omissions")}
                                       for row in rows])
