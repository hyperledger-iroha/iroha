#!/usr/bin/env python3
"""Run prebuilt governed activation tests and authenticated replay controls serially.

Requires a same-source core_api executable, daemon/CLI/broker directory and wallet
examples directory. Uses fresh private loopback networks. No Cargo invocation,
raw test log, wallet file, client configuration or credential enters the report.
This is local testing. A pass does not establish production qualification.
"""

from __future__ import annotations

import argparse
import binascii
import hashlib
import json
import os
from pathlib import Path
import re
import shutil
import subprocess
import tempfile
import time

ROOT = Path(__file__).resolve().parents[1]
GROUP = "governed_activation::"
ACTIVATION = GROUP + "four_validators_activate_the_anonymous_ballot_candidate_and_replay"
PULSE = GROUP + "anonymous_ballot::four_validators_publish_a_native_pulse_before_anonymous_activation"
CANDIDATE = GROUP + "candidate_genesis_alone_cannot_admit_a_runtime_vote_or_schedule_an_addition"
PREFIX = GROUP + "governed_activation_reaches_parliament_and_schedules_nothing_without_it"
STAGES = (
    "native_genesis", "native_install", "pulse_verified", "signed_genesis", "activation_consent",
    "candidate_scheduled", "candidate_attested", "candidate_activated", "citizens",
    "proposal_stored", "sortition", "registrations_checked", "casting_opened",
    "open_restart", "casts_checked", "closed", "replayed", "closed_restart",
    "replayed_after_restart",
)
PINS = re.compile(
    r"BALLOT_REPLAY_PINS chain=([a-zA-Z0-9._-]{1,128}) "
    r"network=(hash:[0-9A-F]{64}#[0-9A-F]{4}) height=([1-9]\d*) position=(\d+)$"
)
COMPLETION = re.compile(
    r"GOVERNED_ACTIVATION_COMPLETE validators=4 addition=iroha\.governance\.parliament\.anonymous\.v1 "
    r"change_set=([0-9a-f]{64}) height=([1-9]\d*)$"
)
TOOLS = {
    "TEST_NETWORK_BIN_IROHAD": "iroha3d",
    "TEST_NETWORK_BIN_IROHAD_TAIRA": "iroha3d_taira",
    "TEST_NETWORK_BIN_IROHA": "iroha",
    "TEST_NETWORK_BIN_IROHAD_DISPOSABLE_BROKER": "iroha_test_runtime_provider_broker",
}
EXAMPLES = ("parliament_credential_draft", "parliament_ballot_wallet", "parliament_ballot_verify")


def require(condition: object, reason: str) -> None:
    if not condition:
        raise ValueError(reason)


def fingerprint(path: Path) -> str:
    with path.open("rb") as source:
        return hashlib.file_digest(source, "sha256").hexdigest()


def discover(binary: Path, env: dict[str, str], ignored: bool) -> list[str]:
    args = [binary, GROUP, "--list"] + (["--ignored"] if ignored else [])
    result = subprocess.run(args, cwd=ROOT, env=env, capture_output=True, check=True)
    names = re.findall(rb"^(governed_activation::[a-zA-Z0-9_:]+): test$", result.stdout, re.M)
    require(names and len(set(names)) == len(names), "empty or duplicate discovery")
    return sorted(name.decode("ascii") for name in names)


def case_verdict(name: str, exit_code: int, lines: list[str]) -> dict:
    # Never echo arbitrary process output. Only retain protocol stage counters,
    # exact libtest status and public pins obtained independently of the archive.
    stages = re.findall(r"BALLOT_STAGE stage=([a-z_]+)((?: [a-z_]+=(?:\d+|true|false))*)$", "\n".join(lines), re.M)
    parsed = [{"stage": stage, **dict(item.split("=") for item in fields.split())}
              for stage, fields in stages]
    entered = [line for line in lines if line.startswith("test " + name + " ... ")]
    summaries = [line for line in lines if line.startswith("test result: ")]
    passed = (
        exit_code == 0 and len(entered) == 1 and len(summaries) == 1
        and summaries[0].startswith("test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured;")
        and not any(re.search(r"\b(?:skipping|sandboxed)\b|^\s*(?:Compiling|Building) ", line, re.I)
                    for line in lines)
    )
    record = {"name": name, "exit": exit_code, "stages": parsed}
    if name == PREFIX:
        passed &= any("GOVERNED_ACTIVATION_PREFIX validators=4 " in line
                      and " scheduled=false " in line for line in lines)
    if name == PULSE:
        passed &= tuple(row["stage"] for row in parsed) == STAGES[:3]
    if name == CANDIDATE:
        passed &= parsed == [{"stage": "signed_genesis", "testing": "true", "activation": "false"}]
    if name == ACTIVATION:
        pins = [match.groups() for line in lines if (match := PINS.search(line))]
        passed &= len(pins) == 1 and tuple(row["stage"] for row in parsed) == STAGES
        completed = [match.groups() for line in lines if (match := COMPLETION.search(line))]
        passed &= len(completed) == 1
        if passed:
            stages_by_name = {row["stage"]: row for row in parsed}
            scheduled = stages_by_name["candidate_scheduled"].get("height", "")
            activated = stages_by_name["candidate_activated"].get("height", "")
            genesis = stages_by_name["signed_genesis"]
            opening = stages_by_name["casting_opened"]
            passed &= (
                genesis.get("testing") == genesis.get("activation") == "true"
                and stages_by_name["activation_consent"].get("signatures") == "4"
                and stages_by_name["candidate_attested"].get("validators") == "4"
                and scheduled.isdecimal() and activated.isdecimal() and 0 < int(scheduled) < int(activated)
                and completed[0][1] == activated
                and opening.get("stamp_bits") == "28" and opening.get("window_ms") == "1800000"
                and stages_by_name["replayed"].get("committed_duplicates") in ("0", "1")
            )
        if passed:
            record["pins"] = (*pins[0], completed[0][0])
    record["passed"] = passed
    return record


def run_case(binary: Path, name: str, ignored: bool, env: dict[str, str]) -> dict:
    args = [str(binary), name, "--exact", "--test-threads=1", "--nocapture"]
    if ignored:
        args.append("--ignored")
    # Short socket paths on macOS. The entire network and private wallet tree
    # stay outside the checkout and disappear before the next test starts.
    with tempfile.TemporaryDirectory(prefix=".p.", dir=Path.home()) as runtime:
        started = time.monotonic_ns()
        result = subprocess.run(
            args, env={**env, "TEST_NETWORK_TMP_DIR": runtime}, cwd=ROOT,
            stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True, errors="replace",
        )
        verdict = case_verdict(name, result.returncode, result.stdout.splitlines())
        return {**verdict, "command": args, "elapsed_ns": time.monotonic_ns() - started}


def wrong_network(network: str) -> str:
    # Change one bit outside the marked final byte and recompute the Norito literal
    # checksum. Invalid syntax would only test CLI parsing.
    literal = f"hash:{int(network[5], 16) ^ 1:X}{network[6:69]}"
    return f"{literal}#{binascii.crc_hqx(literal.encode('ascii'), 0xFFFF):04X}"


def replay(reader: Path, folder: Path, pins: tuple[str, ...], env: dict[str, str], emit) -> None:
    chain, network, seal, position, change, daemon = pins
    receipt = (folder / "verified.json").read_bytes()
    data = json.loads(receipt)
    require(
        data["chain"] == chain and data["network_id"] == network
        and data["seal"]["height"] == int(seal) and data["seal"]["position"] == int(position),
        "replay disagrees with the independently observed network or seal",
    )
    closed = data["closure"]
    clock = closed["casting_clock_height"]
    end = closed["closure_anchor"]["height"]
    opening = closed["opening_anchor"]["height"]
    require(
        1 < int(seal) < opening and clock == opening + 1 and end > clock
        and data["blocks"] == end - opening + 1 and closed["casting_window_ms"] == 1_800_000
        and closed["closing_ms"] == closed["casting_clock_timestamp_ms"] + 1_800_000
        and closed["closure_anchor"]["timestamp_ms"] >= closed["closing_ms"]
        and (closed["seats"], closed["accepted_ballots"], closed["aye"], closed["nay"], closed["abstain"])
        == (3, 2, 1, 1, 0) and data["accepted"] == 2 and data["rejected_duplicate"] in (0, 1)
        and data["ballots_verified"] == 2 + data["rejected_duplicate"]
        and data["rejected_outside_window"] == data["other_scope_ballots"] == 0
        and re.fullmatch("[0-9a-f]{128}", data["result_root"]), "inconsistent replay counters",
    )
    proofs = folder / "proofs"

    def check(label: str, *, root=proofs, source_chain=chain, origin=network, candidate=change,
              executable=daemon, slot=position, reason=None):
        args = [str(reader), "--json", "--offline", source_chain, origin, str(root),
                "--governed", candidate, executable,
                str(folder / "closed.nrt"), seal, slot]
        result = subprocess.run(args, cwd=ROOT, env=env, capture_output=True)
        if reason is None:
            ok = result.returncode == 0 and result.stdout == receipt
        else:
            ok = result.returncode == 1 and not result.stdout and reason in result.stderr
        emit({"control": label, "command": args, "exit": result.returncode, "passed": ok})
        require(ok, f"{label} did not produce the expected replay verdict")

    check("offline")
    check("wrong-network", origin=wrong_network(network), reason=b"genesis differs from the configured network")
    check("wrong-chain", source_chain=chain + "-other", reason=b"proof breaks authenticated instance")
    check("wrong-candidate", candidate=f"{int(change, 16) ^ 1:064x}", reason=b"wrong candidate change set")
    check("wrong-daemon", executable=f"{int(daemon, 16) ^ 1:064x}", reason=b"wrong candidate daemon")
    check("wrong-seal-position", slot=str(int(position) ^ 1), reason=b"ballot receipt disagrees with its board or anchor")
    # Copy bounded, ordinary proof files only. Never rewrite original evidence or
    # substitute a symlink/hard link that would fail file custody first.
    with tempfile.TemporaryDirectory(dir=folder.parent) as scratch:
        root = Path(scratch)
        for height in range(1, end + 1):
            name = f"height-{height:05}.nrt"
            path = proofs / name
            require(path.is_file() and not path.is_symlink(), "missing or linked original proof")
            if height in {int(seal), opening, clock, end}:
                check(f"missing-{height}", root=root, reason=f"block {height} is not available".encode())
            shutil.copyfile(path, root / name)
        check("copy", root=root)
        changed = root / f"height-{int(seal):05}.nrt"
        with changed.open("r+b") as proof:
            proof.seek(-1, os.SEEK_END)
            last = proof.read(1)
            proof.seek(-1, os.SEEK_END)
            proof.write(bytes([last[0] ^ 1]))
        check("altered-seal", root=root, reason=f"reading certified height {seal}:".encode())
    check("original-after-controls")


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__)
    for flag in ("core-api", "bin-dir", "examples", "out"):
        parser.add_argument("--" + flag, type=Path, required=True)
    args = parser.parse_args()
    require(not any(key.startswith("IROHA_RELEASE_") for key in os.environ),
            "disposable development networks cannot run in a release environment")
    os.umask(0o077)
    binary = args.core_api.resolve(strict=True)
    examples = args.examples.resolve(strict=True)
    bins = {key: str((args.bin_dir / name).resolve(strict=True)) for key, name in TOOLS.items()}
    files = [binary, *map(Path, bins.values()), *(examples / name for name in EXAMPLES)]
    require(all(p.is_file() and os.access(p, os.X_OK) for p in files), "expected prebuilt executables")
    out = args.out.resolve()
    require(not out.is_relative_to(ROOT), "evidence must be outside the checkout")
    out.mkdir(mode=0o700)
    archive = out / "public-replay"
    archive.mkdir(mode=0o700)
    env = {key: os.environ[key] for key in ("PATH", "LANG", "HOME", "TMPDIR") if key in os.environ}
    env.update(bins, CARGO_BUILD_JOBS="1", CARGO_NET_OFFLINE="true", IROHA_TEST_SKIP_BUILD="1",
               IROHA_TEST_REQUIRE_NETWORK="1", IROHA_FAIL_ON_SANDBOX_SKIP="1",
               IROHA_TEST_NETWORK_START_ATTEMPTS="1", IROHA_TEST_PEER_START_TIMEOUT_SECS="1200",
               IROHA_TEST_CLIENT_REQUEST_TIMEOUT_MS="120000ms", IROHA_PARLIAMENT_EXAMPLE_DIR=str(examples),
               IROHA_PARLIAMENT_PUBLIC_REPLAY_DIR=str(archive))
    hashes = {str(path): fingerprint(path) for path in files}
    with (out / "stages.jsonl").open("x", encoding="utf-8") as log:
        def emit(row):
            print(json.dumps(row, sort_keys=True), file=log, flush=True)

        emit({"executables": hashes, "environment": {
            key: value for key, value in env.items()
            if key.startswith(("IROHA_", "TEST_NETWORK_", "CARGO_"))
        }})
        tests = discover(binary, env, False)
        ignored = set(discover(binary, env, True))
        emit({"tests": tests, "ignored": sorted(ignored)})
        require({PULSE, CANDIDATE, ACTIVATION} <= ignored <= set(tests) and PREFIX in tests,
                "governed activation discovery incomplete")
        failed = []
        for name in sorted(tests, key=lambda test: (test == ACTIVATION, test in ignored, test)):
            row = run_case(binary, name, name in ignored, env)
            emit(row)
            print(name, "ok" if row["passed"] else "FAILED", flush=True)
            if not row["passed"]:
                failed.append(name)
            elif name == ACTIVATION:
                pins = (*row["pins"], hashes[bins["TEST_NETWORK_BIN_IROHAD"]])
                replay(examples / "parliament_ballot_verify", archive, pins, env, emit)
        require(all(fingerprint(Path(path)) == value for path, value in hashes.items()),
                "candidate executable changed during the run")
        require(not failed, f"failed governed cases: {failed}")
        emit({"passed": len(tests), "public_sha256": {
            str(path.relative_to(archive)): fingerprint(path)
            for path in sorted(archive.rglob("*")) if path.is_file()
        }})


if __name__ == "__main__":
    main()
