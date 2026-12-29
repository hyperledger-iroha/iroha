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
from contextlib import ExitStack
import hashlib
import json
import os
from pathlib import Path
import re
import shutil
import subprocess
import tempfile
import time

from formal.rust_text import mask_rust_comments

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
# Match the public markers emitted by governed_activation and its corridor.
# Only retain recognized fields. Duplicate or unknown keys invalidate a run.
HEIGHT = r"[1-9][0-9]{0,19}"
COUNTERS = {
    "native_genesis": "validators=4 height=1",
    "native_install": "validators=4 height=5",
    "pulse_verified": "validators=4 height=7",
    "signed_genesis": "testing=true activation=(?:true|false)",
    "activation_consent": "signatures=4",
    "candidate_scheduled": f"height={HEIGHT}",
    "candidate_attested": "validators=4",
    "candidate_activated": f"height={HEIGHT}",
    "citizens": "count=24",
    "proposal_stored": "validators=4",
    "sortition": "bodies=7 citizens=24",
    "registrations_checked": "accepted=3 refused=2",
    "casting_opened": "findings=6 stamp_bits=28 window_ms=1800000",
    "open_restart": "validators=4",
    "casts_checked": "accepted=2 submissions=3",
    "closed": "validators=4 accepted=2 quorum=false",
    "replayed": f"blocks={HEIGHT} committed_duplicates=[01]",
    "closed_restart": "validators=4",
    "replayed_after_restart": "",
}
# Match iroha_primitives::chain_id::validate_chain_id, including the 128-byte limit.
CHAIN_LABEL = r"[A-Za-z0-9](?:[A-Za-z0-9._:-]{0,126}[A-Za-z0-9])?"
PINS = re.compile(
    rf"BALLOT_REPLAY_PINS chain=({CHAIN_LABEL}) "
    rf"network=(hash:[0-9A-F]{{64}}#[0-9A-F]{{4}}) height=({HEIGHT}) position=(0|[1-9][0-9]{{0,9}})$"
)
COMPLETION = re.compile(
    r"GOVERNED_ACTIVATION_COMPLETE validators=4 addition=iroha\.governance\.parliament\.anonymous\.v1 "
    rf"change_set=([0-9a-f]{{64}}) height=({HEIGHT})$"
)
PREFIX_RESULT = re.compile(
    r"GOVERNED_ACTIVATION_PREFIX validators=4 drafted=iroha\.governance\.parliament\.anonymous\.v1 "
    r"attempt=[0-9a-f]{64} scheduled=false selection=[0-9a-f]{64} c10_draft=[0-9a-f]{64}$"
)
TALLY = "ANONYMOUS_PARLIAMENT_BALLOT validators=4 accepted=2 aye=1 nay=1 quorum=false closed=true restarted=4"
SUMMARY = re.compile(
    r"test result: ok\. 1 passed; 0 failed; 0 ignored; 0 measured; "
    r"[0-9]+ filtered out; finished in [0-9]+(?:\.[0-9]+)?s"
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


def source_cases(directory: Path) -> tuple[dict[str, bool], dict[str, str]]:
    """Follow the Unix core_api module tree and collect its ordinary and ignored tests.

    The harness uses explicit paths and inline modules. Fail on unsupported module
    declarations or unaccounted test attributes instead of trusting an older binary.
    """
    directory = directory.resolve(strict=True)
    cases: dict[str, bool] = {}
    hashes: dict[str, str] = {}
    items = re.compile(
        r"(?P<attrs>(?:#\s*\[[^\[\]]*\]\s*)*)(?:pub(?:\s*\([^)]*\))?\s+)?"
        r"(?:\bmod\s+(?P<module>\w+)\s*(?P<body>[;{])|"
        r"(?:\basync\s+)?\bfn\s+(?P<function>\w+)\s*\(|(?P<brace>[{}]))"
    )
    test = re.compile(r"#\s*\[\s*(?:tokio\s*::\s*)?test\b")

    def visit(path: Path, prefix: str) -> None:
        path = path.resolve(strict=True)
        relative = path.relative_to(directory).as_posix()
        require(relative not in hashes, f"repeated activation module: {relative}")
        raw = path.read_bytes()
        hashes[relative] = hashlib.sha256(raw).hexdigest()
        source = raw.decode("utf-8")
        code = mask_rust_comments(source)
        scopes = []
        found = 0
        for item in items.finditer(code):
            if item["brace"] == "{":
                scopes.append("")
            elif item["brace"] == "}":
                require(scopes, f"unbalanced scope in {relative}")
                scopes.pop()
            elif module := item["module"]:
                name = prefix + "".join(scopes) + module + "::"
                if item["body"] == "{":
                    scopes.append(module + "::")
                elif name.startswith(GROUP):
                    attrs = source[item.start("attrs"):item.end("attrs")]
                    target = re.findall(r'#\s*\[\s*path\s*=\s*"([^"\n]+)"\s*\]', attrs)
                    require(len(target) == 1, f"expected one explicit path for {name}")
                    visit(path.parent / target[0], name)
            elif test.search(item["attrs"]):
                name = prefix + "".join(scopes) + item["function"]
                if name.startswith(GROUP):
                    require(name not in cases and all(scopes), f"invalid activation test: {name}")
                    cases[name] = bool(re.search(r"#\s*\[\s*ignore\b", item["attrs"]))
                    found += 1
        require(not scopes, f"unbalanced scope in {relative}")
        if prefix:
            require(found == len(test.findall(code)), f"unresolved tests in {relative}")

    visit(directory / "core_api.rs", "")
    return cases, hashes


def discover(binary: Path, env: dict[str, str], ignored: bool) -> list[str]:
    args = [binary, GROUP, "--list"] + (["--ignored"] if ignored else [])
    result = subprocess.run(args, cwd=ROOT, env=env, capture_output=True, check=True)
    names = re.findall(rb"^(governed_activation::[a-zA-Z0-9_:]+): test$", result.stdout, re.M)
    require(names and len(set(names)) == len(names), "empty or duplicate discovery")
    require(len(names) == sum(line.startswith(GROUP.encode()) for line in result.stdout.splitlines()),
            "unrecognized governed test listing")
    return sorted(name.decode("ascii") for name in names)


def check_inventory(expected: dict[str, bool], tests: list[str], ignored: set[str]) -> None:
    current = {name for name, skip in expected.items() if skip}
    require(set(tests) == set(expected) and ignored == current,
            "governed test names or ignored flags differ from the current source")
    require({PULSE, CANDIDATE, ACTIVATION} <= ignored and PREFIX in set(tests) - ignored,
            "governed activation discovery incomplete")


def libtest_passed(name: str, lines: list[str]) -> bool:
    """Require exactly one named success and a complete matching libtest summary."""
    nonempty = [line for line in lines if line.strip()]
    start = f"test {name} ... "
    if (len(nonempty) < 3 or nonempty[0] != "running 1 test"
            or not nonempty[1].startswith(start) or not SUMMARY.fullmatch(nonempty[-1])):
        return False
    # With --nocapture the first diagnostic can share the test name's line.
    # Silent helpers put the terminal status directly after the ellipsis.
    output = nonempty[1:-1]
    output[0] = output[0][len(start):]
    return output[-1] == "ok" and not any(
        re.fullmatch(r"ok|FAILED|ignored(?:, .*)?|test result:.*|test \S+ .*?\.\.\..*|running [0-9]+ tests?", line)
        for line in output[:-1]
    )


def case_verdict(name: str, exit_code: int, lines: list[str]) -> dict:
    # Never echo arbitrary process output. Only retain protocol stage counters,
    # exact libtest status and public pins obtained independently of the archive.
    parsed = []
    stage_lines = {}
    for index, line in enumerate(lines):
        if "BALLOT_STAGE" not in line:
            continue
        marker = line.partition("BALLOT_STAGE ")[2]
        tag, _, fields = marker.partition(" ")
        stage = tag.removeprefix("stage=")
        if (line.count("BALLOT_STAGE") != 1 or tag != "stage=" + stage or stage not in COUNTERS
                or not re.fullmatch(COUNTERS[stage], fields)):
            return {"name": name, "exit": exit_code, "stages": parsed, "passed": False}
        stage_lines[stage] = index
        parsed.append({"stage": stage, **dict(item.split("=") for item in fields.split())})
    passed = (
        exit_code == 0 and libtest_passed(name, lines)
        and not any(re.search(r"\b(?:skipping|sandboxed)\b|^\s*(?:Compiling|Building) ", line, re.I)
                    for line in lines)
    )
    record = {"name": name, "exit": exit_code, "stages": parsed}
    if name == PREFIX:
        passed &= (sum(line.count("GOVERNED_ACTIVATION_PREFIX") for line in lines) == 1
                   and any(PREFIX_RESULT.search(line) for line in lines))
    if name in (PULSE, ACTIVATION):
        passed &= (tuple(row["stage"] for row in parsed[:3]) == STAGES[:3]
                   and 1 < int(parsed[1]["height"]) < int(parsed[2]["height"]))
        if name == PULSE:
            passed &= len(parsed) == 3
    if name == CANDIDATE:
        passed &= parsed == [{"stage": "signed_genesis", "testing": "true", "activation": "false"}]
    if name == ACTIVATION:
        # The corridor pins the seal after closing and before replay. Completion
        # follows the second replay and the shutdown of the retained network.
        pins = [(i, m.groups()) for i, line in enumerate(lines) if (m := PINS.search(line))]
        tally = [i for i, line in enumerate(lines) if line.endswith(TALLY)]
        completed = [(i, m.groups()) for i, line in enumerate(lines) if (m := COMPLETION.search(line))]
        passed &= (len(pins) == sum(line.count("BALLOT_REPLAY_PINS") for line in lines) == 1
                   and len(tally) == sum(line.count("ANONYMOUS_PARLIAMENT_BALLOT") for line in lines) == 1
                   and len(completed) == sum(line.count("GOVERNED_ACTIVATION_COMPLETE") for line in lines) == 1
                   and tuple(row["stage"] for row in parsed) == STAGES
                   and stage_lines["closed"] < pins[0][0] < stage_lines["replayed"]
                   and stage_lines["replayed_after_restart"] < tally[0] < completed[0][0])
        if passed:
            _, seal_pins = pins[0]
            _, (change, effective) = completed[0]
            stages_by_name = {row["stage"]: row for row in parsed}
            scheduled = stages_by_name["candidate_scheduled"].get("height", "")
            activated = stages_by_name["candidate_activated"].get("height", "")
            genesis = stages_by_name["signed_genesis"]
            opening = stages_by_name["casting_opened"]
            passed &= (
                genesis.get("testing") == genesis.get("activation") == "true"
                and stages_by_name["activation_consent"].get("signatures") == "4"
                and stages_by_name["candidate_attested"].get("validators") == "4"
                and int(parsed[2]["height"]) < int(scheduled) < int(activated) < int(seal_pins[2]) < 1 << 64
                and int(seal_pins[3]) < 1 << 32
                and stages_by_name["citizens"]["count"] == stages_by_name["sortition"]["citizens"]
                and effective == activated
                and opening.get("stamp_bits") == "28" and opening.get("window_ms") == "1800000"
                and stages_by_name["replayed"].get("committed_duplicates") in ("0", "1")
            )
            if passed:
                record["pins"] = (*seal_pins, change, scheduled, activated)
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


def wrong_chain(chain: str) -> str:
    """Keep the negative control syntactically valid even at the byte limit."""
    require(re.fullmatch(CHAIN_LABEL, chain), "invalid replay chain")
    return ("b" if chain[0] == "a" else "a") + chain[1:]


def wrong_network(network: str) -> str:
    # Change one bit outside the marked final byte and recompute the Norito literal
    # checksum. Invalid syntax would only test CLI parsing.
    literal = f"hash:{int(network[5], 16) ^ 1:X}{network[6:69]}"
    return f"{literal}#{binascii.crc_hqx(literal.encode('ascii'), 0xFFFF):04X}"


def public_files(folder: Path) -> dict[str, str]:
    """Require the exact public archive layout under a fresh, unlinked directory."""
    require(not folder.is_symlink() and folder.is_dir(), "invalid replay directory")
    entries = {path.name for path in folder.iterdir()}
    require(entries == {"verified.json", "closed.nrt", "sealed-board.nrt", "proofs"},
            "unexpected public archive contents")
    proofs = folder / "proofs"
    require(not proofs.is_symlink() and proofs.is_dir(), "invalid proof directory")
    files = list(proofs.iterdir())
    require(files and {path.name for path in files} == {f"height-{i:05}.nrt" for i in range(1, len(files) + 1)},
            "missing or unexpected certified height")
    files.extend(folder / name for name in entries - {"proofs"})
    require(all(not path.is_symlink() and path.is_file() and path.stat().st_nlink == 1 for path in files),
            "linked or non-regular replay file")
    return {str(path.relative_to(folder)): fingerprint(path) for path in sorted(files)}


def replay(reader: Path, folder: Path, pins: tuple[str, ...], env: dict[str, str], emit,
           observed: dict[str, str]) -> dict[str, str]:
    chain, network, seal, position, change, scheduled, activated, daemon = pins
    files = public_files(folder)
    receipt = (folder / "verified.json").read_bytes()
    def unique(pairs):
        result = dict(pairs)
        require(len(result) == len(pairs), "duplicate replay field")
        return result

    data = json.loads(receipt, object_pairs_hook=unique)
    require(isinstance(data, dict) and data.keys() == {
        "chain", "network_id", "seal", "closure", "result_root", "blocks", "ballots_verified",
        "other_scope_ballots", "accepted", "casts", "rejected_duplicate", "rejected_outside_window",
    }, "unexpected replay receipt fields")
    closed = data["closure"]
    # BallotClosureRecordV1 is a closed schema. Keep private or unrecognized
    # fields out of the retained receipt even if both readers emit them.
    ids = ("proposal_content_id", "governance_attempt_id", "election_attempt_id", "body_instance_id")
    digests = ("proposal_digest", "scope", "profile_id", "policy_hash", "list_digest",
               "registration_mapping_digest", "corpus_root")
    require(isinstance(closed, dict) and closed.keys() == {
        *ids, *digests, "network_id", "body_role", "seats", "opening_anchor", "casting_clock_height",
        "casting_clock_timestamp_ms", "casting_window_ms", "closing_ms", "closure_anchor",
        "accepted_ballots", "aye", "nay", "abstain", "outcome", "narrow",
    }, "unexpected replay closure fields")
    require(all(isinstance(closed[key], str) and re.fullmatch(pattern, closed[key])
                for keys, pattern in ((ids, "[0-9a-f]{64}"), (digests, "[0-9a-f]{128}"))
                for key in keys), "invalid replay closure identity")
    require(closed["body_role"] == "policy-jury" and closed["narrow"] is False
            and closed["outcome"] == {"kind": "no_quorum", "detail": None},
            "unexpected replay jury or outcome")
    anchors = (data["seal"], closed["opening_anchor"], closed["closure_anchor"])
    require(all(isinstance(anchor, dict) and anchor.keys() == {"height", "position", "timestamp_ms"}
                and type(anchor["position"]) is int and 0 <= anchor["position"] < 1 << 32
                for anchor in anchors), "invalid replay anchor")
    require(
        data["chain"] == chain and data["network_id"] == closed["network_id"] == network
        and data["seal"]["height"] == int(seal) and data["seal"]["position"] == int(position),
        "replay disagrees with the independently observed network or seal",
    )
    clock = closed["casting_clock_height"]
    end = closed["closure_anchor"]["height"]
    opening = closed["opening_anchor"]["height"]
    numbers = [clock, *(anchor[key] for anchor in anchors for key in ("height", "timestamp_ms")),
               *(closed[key] for key in ("casting_window_ms", "closing_ms", "casting_clock_timestamp_ms",
                                         "seats", "accepted_ballots", "aye", "nay", "abstain")),
               *(data[key] for key in ("blocks", "accepted", "rejected_duplicate", "ballots_verified",
                                       "rejected_outside_window", "other_scope_ballots"))]
    require(all(type(value) is int and 0 <= value < 1 << 64 for value in numbers),
            "invalid public integer counter")
    require(
        1 < int(seal) < opening and clock == opening + 1 and end > clock
        and data["seal"]["timestamp_ms"] <= closed["opening_anchor"]["timestamp_ms"]
        <= closed["casting_clock_timestamp_ms"]
        and end == len(files) - 3 and str(data["blocks"]) == observed["blocks"]
        and str(data["rejected_duplicate"]) == observed["committed_duplicates"]
        and data["blocks"] == end - opening + 1 and closed["casting_window_ms"] == 1_800_000
        and closed["closing_ms"] == closed["casting_clock_timestamp_ms"] + 1_800_000
        and closed["closure_anchor"]["timestamp_ms"] >= closed["closing_ms"]
        and (closed["seats"], closed["accepted_ballots"], closed["aye"], closed["nay"], closed["abstain"])
        == (3, 2, 1, 1, 0) and data["accepted"] == 2 and data["rejected_duplicate"] in (0, 1)
        and data["ballots_verified"] == 2 + data["rejected_duplicate"]
        and data["rejected_outside_window"] == data["other_scope_ballots"] == 0
        and isinstance(data["result_root"], str) and re.fullmatch("[0-9a-f]{128}", data["result_root"]),
        "inconsistent replay counters",
    )
    casts = data["casts"]
    require(
        type(casts) is list and len(casts) == 2 and all(
            type(cast) is dict and cast.keys() == {
                "height", "input_index", "vote_code", "nullifier", "envelope_digest",
            }
            and type(cast["height"]) is int and type(cast["input_index"]) is int
            and 0 <= cast["input_index"] < 1 << 32
            and type(cast["vote_code"]) is int and cast["vote_code"] == index
            and isinstance(cast["nullifier"], str) and re.fullmatch("[0-9a-f]{256}", cast["nullifier"])
            and isinstance(cast["envelope_digest"], str)
            and re.fullmatch("[0-9a-f]{128}", cast["envelope_digest"])
            for index, cast in enumerate(casts)
        )
        and clock < casts[0]["height"] < casts[1]["height"] < end
        and casts[0]["nullifier"] != casts[1]["nullifier"]
        and casts[0]["envelope_digest"] != casts[1]["envelope_digest"],
        "inconsistent replay casts",
    )
    proofs = folder / "proofs"

    def check(label: str, *, root=proofs, source_chain=chain, origin=network, candidate=change,
              executable=daemon, slot=position, opened=folder / "sealed-board.nrt",
              schedule_height=scheduled, activation_height=activated, reason=None):
        args = [str(reader), "--json", "--offline", source_chain, origin, str(root),
                "--governed", candidate, executable, schedule_height, activation_height, str(opened),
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
    check("wrong-chain", source_chain=wrong_chain(chain), reason=b"proof breaks authenticated instance")
    check("wrong-candidate", candidate=f"{int(change, 16) ^ 1:064x}", reason=b"wrong candidate change set")
    check("wrong-daemon", executable=f"{int(daemon, 16) ^ 1:064x}", reason=b"wrong candidate daemon")
    check("wrong-scheduling-height", schedule_height=str(int(scheduled) + 1),
          reason=b"wrong candidate scheduling height")
    check("wrong-activation-height", activation_height=str(int(activated) - 1),
          reason=b"wrong candidate activation height")
    check("wrong-open-board", opened=folder / "closed.nrt",
          reason=b"archived open board differs from the pre-cast board")
    check("wrong-seal-position", slot=str(int(position) ^ 1), reason=b"ballot receipt disagrees with its board or anchor")
    # Copy bounded, ordinary proof files only. Never rewrite original evidence or
    # substitute a symlink/hard link that would fail file custody first.
    with tempfile.TemporaryDirectory(dir=folder.parent) as scratch:
        root = Path(scratch) / "proofs"
        root.mkdir(mode=0o700)
        for height in range(1, end + 1):
            name = f"height-{height:05}.nrt"
            path = proofs / name
            require(path.is_file() and not path.is_symlink(), "missing or linked original proof")
            shutil.copyfile(path, root / name)
        check("copy", root=root)
        # Isolate each fault in a complete copy. A truncated prefix would also
        # hide the closure and every intervening certified height.
        for label, height in (("genesis", 1), ("schedule", int(scheduled)),
                              ("activation", int(activated)), ("seal", int(seal)),
                              ("opening", opening), ("clock", clock),
                              ("first-cast", casts[0]["height"]), ("second-cast", casts[1]["height"]),
                              ("closure", end)):
            changed = root / f"height-{height:05}.nrt"
            saved = changed.rename(Path(scratch) / changed.name)
            check(f"missing-{height}", root=root, reason=f"block {height} is not available".encode())
            shutil.copyfile(saved, changed)
            with changed.open("r+b") as proof:
                proof.seek(-1, os.SEEK_END)
                last = proof.read(1)
                proof.seek(-1, os.SEEK_END)
                proof.write(bytes([last[0] ^ 1]))
            check(f"altered-{label}", root=root,
                  reason=f"certified height {height}: canonical proof checksum mismatch".encode())
            saved.replace(changed)
    check("original-after-controls")
    require(public_files(folder) == files, "public evidence changed during replay")
    emit({"authenticated_replay": {"blocks": data["blocks"], "accepted": data["accepted"],
          "scheduled": int(scheduled), "activated": int(activated), "seal": data["seal"],
          "opening": closed["opening_anchor"], "casting_clock": clock, "casts": casts,
          "closure": closed["closure_anchor"],
          "result_root": data["result_root"], "duplicate": (
              "committed_rejection" if data["rejected_duplicate"] else "no_committed_duplicate")}})
    return files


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
    env = {key: os.environ[key] for key in ("PATH", "LANG", "HOME", "TMPDIR") if key in os.environ}
    env.update(bins, CARGO_BUILD_JOBS="1", CARGO_NET_OFFLINE="true", IROHA_TEST_SKIP_BUILD="1",
               IROHA_TEST_REQUIRE_NETWORK="1", IROHA_FAIL_ON_SANDBOX_SKIP="1",
               IROHA_TEST_NETWORK_START_ATTEMPTS="1", IROHA_TEST_PEER_START_TIMEOUT_SECS="1200",
               IROHA_TEST_CLIENT_REQUEST_TIMEOUT_MS="120000ms", IROHA_PARLIAMENT_EXAMPLE_DIR=str(examples))
    hashes = {str(path): fingerprint(path) for path in files}
    with (out / "stages.jsonl").open("x", encoding="utf-8") as log, ExitStack() as unverified:
        def emit(row):
            print(json.dumps(row, sort_keys=True), file=log, flush=True)

        emit({"executables": hashes, "environment": {
            key: value for key, value in env.items()
            if key.startswith(("IROHA_", "TEST_NETWORK_", "CARGO_"))
        }})
        directory = ROOT / "integration_tests/tests"
        expected, sources = source_cases(directory)
        tests = discover(binary, env, False)
        ignored = set(discover(binary, env, True))
        check_inventory(expected, tests, ignored)
        emit({"tests": tests, "ignored": sorted(ignored), "source_sha256": sources})
        failed = []
        verified = None
        for name in sorted(tests, key=lambda test: (test == ACTIVATION, test in ignored, test)):
            case_env = env
            if name == ACTIVATION:
                # Only this case writes an archive. If the test or reader fails,
                # retain sanitized diagnostics and discard unverified output.
                archive.mkdir(mode=0o700)
                unverified.callback(shutil.rmtree, archive)
                case_env = {**env, "IROHA_PARLIAMENT_PUBLIC_REPLAY_DIR": str(archive)}
            row = run_case(binary, name, name in ignored, case_env)
            emit(row)
            print(name, "ok" if row["passed"] else "FAILED", flush=True)
            if not row["passed"]:
                failed.append(name)
            elif name == ACTIVATION:
                pins = (*row["pins"], hashes[bins["TEST_NETWORK_BIN_IROHAD"]])
                observed, = (stage for stage in row["stages"] if stage["stage"] == "replayed")
                verified = replay(examples / "parliament_ballot_verify", archive, pins, env, emit, observed)
        require(all(fingerprint(Path(path)) == value for path, value in hashes.items()),
                "candidate executable changed during the run")
        require(source_cases(directory) == (expected, sources), "governed test source changed during the run")
        require(not failed, f"failed governed cases: {failed}")
        require(verified is not None and public_files(archive) == verified, "public evidence changed after replay")
        emit({"passed": len(tests), "public_sha256": verified})
        unverified.pop_all()


if __name__ == "__main__":
    main()
