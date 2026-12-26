#!/usr/bin/env python3
"""Keep one private four-validator ledger until its staking rewards are real.

A retail price needs thirty days of notice, a Honiara month boundary and a
closed earning month, so no fresh ledger can show a funded reward. This tool
founds a loopback ledger once and continues its original stores in short
sessions, months apart:

  init WORKSPACE     build in series, copy and pin every executable
  advance WORKSPACE  do each step the real calendar allows, then stop
  status WORKSPACE   print the last certified step and the next useful time
  verify WORKSPACE   check the complete ledger's evidence with the pinned tool
  repin WORKSPACE    build and pin the current sources for the next sessions

No clock, notice, month or balance is ever simulated. Every session runs the
executables pinned last, and reads what is done from certified blocks. Each
release stays recorded with the height it took over at, because a ledger that
continues on new software also proves that this software replays its history.
Requires Python 3.11+, Unix and local TCP sockets. The ledger is disposable:
its genesis signer, jurors, reporters and customers are all held by this
workspace, and its currencies have no value. Keep the workspace private.
"""

from __future__ import annotations

import argparse
import datetime
import fcntl
import hashlib
import json
import os
from pathlib import Path
import re
import shutil
import subprocess
import sys
import time

if __package__:
    from . import compute_workspace_source_manifest as source
    from . import validator_staking_network as network
else:
    import compute_workspace_source_manifest as source
    import validator_staking_network as network

CheckError = network.native.CheckError
SESSION = "aged_ledger_advances_one_session"
VERIFIER = "validation_fee_rewards_evidence_verify"
BUILDS = (
    ("bin", "iroha3d", "irohad", ()),
    ("bin", "iroha3d_taira", "irohad", ()),
    ("bin", "iroha_test_runtime_provider_broker", "irohad",
     ("--features", "test-network-disposable-broker")),
    ("bin", VERIFIER, "iroha_core", ("--features", "dev-tools")),
    ("test", network.HARNESS, "integration_tests", ()),
)
RELEASE = "release.json"
STATUS = "status.json"


def sha256(path: Path) -> str:
    with open(path, "rb") as stream:
        return hashlib.file_digest(stream, "sha256").hexdigest()


def write_private(path: Path, value: object) -> None:
    """Replace one owner-only JSON file completely."""
    staged = path.with_suffix(".staged")
    staged.unlink(missing_ok=True)
    descriptor = os.open(staged, os.O_WRONLY | os.O_CREAT | os.O_EXCL, 0o600)
    with open(descriptor, "w", encoding="utf-8") as stream:
        json.dump(value, stream, indent=2, sort_keys=True)
        stream.write("\n")
        stream.flush()
        os.fsync(stream.fileno())
    staged.replace(path)


def moment(timestamp_ms: int) -> str:
    return datetime.datetime.fromtimestamp(timestamp_ms / 1_000, datetime.UTC).isoformat(timespec="seconds")


def new_workspace(path: Path) -> Path:
    root = path.parent.resolve(strict=True) / path.name
    root.mkdir(mode=0o700)
    return root


def open_workspace(path: Path) -> Path:
    root = path.resolve(strict=True)
    if root.stat().st_mode & 0o077 or root.stat().st_uid != os.getuid():
        raise CheckError(f"workspace must be private to its owner: {root}")
    if not (root / RELEASE).is_file():
        raise CheckError(f"init did not finish in {root}")
    return root


def releases(root: Path) -> list[dict]:
    return json.loads((root / RELEASE).read_text())["releases"]


def pinned(root: Path) -> dict[str, Path]:
    """Return every executable only while it is exactly what was built last."""
    history = releases(root)
    executables = {}
    for name, digest in history[-1]["executables"].items():
        path = root / "bin" / str(len(history)) / name
        if sha256(path) != digest:
            raise CheckError(f"pinned executable changed: {path}")
        executables[name] = path
    if set(executables) != {name for _, name, _, _ in BUILDS}:
        raise CheckError("the workspace pins another set of executables")
    return executables


def pin(root: Path, checkout: Path, target: Path, history: list[dict], from_height: int) -> None:
    """Build one executable at a time from sources that do not change meanwhile."""
    env = os.environ | {"CARGO_BUILD_JOBS": "1"}
    manifest = source.workspace_source_manifest(checkout)
    commit = subprocess.run(["git", "rev-parse", "HEAD"], cwd=checkout, stdout=subprocess.PIPE,
                            text=True, check=True).stdout.strip()
    # A failed build leaves a directory that no release names; the next one replaces it.
    directory = root / "bin" / str(len(history) + 1)
    if directory.exists():
        shutil.rmtree(directory)
    directory.mkdir(mode=0o700, parents=True)
    digests = {}
    for kind, name, package, features in BUILDS:
        built = Path(network.build(checkout, target, kind, name, *features, commit_env=env, package=package))
        copied = directory / name
        shutil.copyfile(built, copied)
        copied.chmod(0o500)
        digests[name] = sha256(copied)
        if sha256(built) != digests[name]:
            raise CheckError(f"executable changed while it was copied: {built}")
        if source.workspace_source_manifest(checkout) != manifest:
            raise CheckError(f"sources changed while {name} was built")
        print(f"[staking-ledger] {name} sha256 {digests[name]}", flush=True)
    write_private(root / RELEASE, {"releases": [*history, {
        "commit": commit, "source_manifest": manifest, "executables": digests,
        "integration_tests": str(checkout / "integration_tests"), "from_height": from_height,
    }]})
    print(f"[staking-ledger] source manifest {manifest}", flush=True)


def read_status(root: Path) -> dict | None:
    path = root / STATUS
    if not path.exists():
        return None
    status = json.loads(path.read_text())
    if status.get("version") != 1:
        raise CheckError("unsupported ledger status")
    return status


def describe(status: dict | None) -> str:
    if status is None:
        return "not founded; run advance"
    text = (f"network {status['network_id']} height {status['height']} step {status['step']} "
            f"collected {status['collected_minor']} converted {status['converted_minor']}")
    if status["resume_at_ms"] is not None:
        text += f"; next step at {moment(status['resume_at_ms'])}"
    return text


def require_one_session(result: subprocess.CompletedProcess[str]) -> None:
    """A skipped, renamed or filtered session must never look like progress."""
    verdicts = re.findall(r"^test result: .*$", result.stdout, re.MULTILINE)
    if (result.returncode != 0
            or f"test {SESSION} ... ok" not in result.stdout.splitlines()
            or len(verdicts) != 1
            or not verdicts[0].startswith("test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; ")):
        raise CheckError(f"the ledger session did not pass (exit {result.returncode})")


def advance(root: Path, now_ms: int) -> dict:
    """Run one session of the pinned harness against the original stores."""
    executables = pinned(root)
    before = read_status(root)
    if before is not None and before["resume_at_ms"] is not None and now_ms < before["resume_at_ms"]:
        print(f"[staking-ledger] waiting: {describe(before)}", flush=True)
        return before
    if before is not None and before["evidence"] is not None:
        print(f"[staking-ledger] complete: {describe(before)}", flush=True)
        return before
    fixtures = Path(releases(root)[-1]["integration_tests"])
    env = {key: value for key, value in os.environ.items()
           if not key.startswith(("IROHA_", "TEST_NETWORK_", "KURA_", "RUST_"))}
    # Without a test directory, each broker's short-lived sockets stay below the home directory.
    env |= {
        "IROHA_STAKING_LEDGER_DIR": str(root),
        "TEST_NETWORK_BIN_IROHAD": str(executables["iroha3d"]),
        "TEST_NETWORK_BIN_IROHAD_TAIRA": str(executables["iroha3d_taira"]),
        "TEST_NETWORK_BIN_IROHAD_DISPOSABLE_BROKER": str(executables["iroha_test_runtime_provider_broker"]),
        "IROHA_TEST_TARGET_DIR": str(executables["iroha3d"].parent),
        "IROHA_TEST_NETWORK_PERMIT_DIR": str(root / "permits"),
        "IROHA_TEST_SKIP_BUILD": "1",
        "IROHA_TEST_REQUIRE_NETWORK": "1",
        "IROHA_FAIL_ON_SANDBOX_SKIP": "1",
        "IROHA_TEST_SERIALIZE_NETWORKS": "1",
        "RUST_TEST_THREADS": "1",
        "RUST_LOG": "off",
    }
    result = subprocess.run([str(executables[network.HARNESS]), SESSION, "--exact", "--ignored", "--color", "never"],
                            cwd=fixtures, env=env, stdin=subprocess.DEVNULL, text=True, capture_output=True,
                            check=False, umask=0o077)
    log = root / "logs" / f"session-{now_ms}.log"
    log.write_text(result.stdout + result.stderr)
    try:
        require_one_session(result)
    except CheckError as error:
        raise CheckError(f"{error}; see {log}") from None
    pinned(root)
    after = read_status(root)
    if after is None or (before is not None and (after["network_id"] != before["network_id"]
                                                 or after["height"] < before["height"])):
        raise CheckError("the session left no status, or the status of another ledger")
    print(f"[staking-ledger] {describe(after)}", flush=True)
    return after


def verify(root: Path) -> None:
    """Require every staking conclusion from the exported evidence, in a separate process."""
    executables = pinned(root)
    status = read_status(root)
    if status is None or status["step"] != "complete" or status["evidence"] is None:
        raise CheckError(f"no complete ledger to verify: {describe(status)}")
    evidence = root / status["evidence"]
    windows = json.loads((evidence / "windows/manifest.json").read_text())
    anchor = evidence / "trusted/trust-anchor.nrt"
    if windows["supplied_anchor_sha256"] != sha256(anchor):
        raise CheckError("the windows were not produced for this trust anchor")
    command = [str(executables[VERIFIER]), "--trust-anchor", str(anchor),
               "--trust-anchor-sha256", sha256(anchor), "--network-id", status["network_id"]]
    for window in [windows["file"], *windows["continuation"]]:
        command += ["--proof", str(evidence / "windows" / window["name"]), "--proof-sha256", window["sha256"]]
    for name in ("pool", "wrapper"):
        artifact = root / f"{name}.to"
        command += [f"--{name}-artifact", str(artifact), f"--{name}-sha256", sha256(artifact)]
    command += ["--require-staking-fees", "--require-staking-claims",
                "--require-staking-replay", "--require-staking-funding"]
    result = subprocess.run(command, stdin=subprocess.DEVNULL, text=True, capture_output=True, check=False)
    (evidence / "verifier.stdout").write_text(result.stdout)
    (evidence / "verifier.stderr").write_text(result.stderr)
    if result.returncode != 0:
        raise CheckError(f"evidence verification failed (exit {result.returncode}): {result.stderr.strip()}")
    print(f"[staking-ledger] verified fees, funding, claims and replay refusal in {evidence}", flush=True)


def main() -> int:
    checkout = Path(__file__).resolve().parents[1]
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("command", choices=("init", "advance", "status", "verify", "repin"))
    parser.add_argument("workspace", type=Path)
    parser.add_argument("--target-dir", type=Path, help="Cargo output directory for init and repin",
                        default=Path(os.environ.get("CARGO_TARGET_DIR", checkout / "target")))
    args = parser.parse_args()
    try:
        if args.command == "init":
            root = new_workspace(args.workspace)
            (root / "logs").mkdir(mode=0o700)
            pin(root, checkout, args.target_dir.resolve(), [], 1)
            return 0
        root = open_workspace(args.workspace)
        if args.command == "status":
            print(describe(read_status(root)))
            return 0
        with open(root / "lock", "w") as lock:
            try:
                fcntl.flock(lock, fcntl.LOCK_EX | fcntl.LOCK_NB)
            except BlockingIOError:
                raise CheckError(f"another process is using {root}") from None
            if args.command == "advance":
                advance(root, time.time_ns() // 1_000_000)
            elif args.command == "repin":
                status = read_status(root)
                height = 1 if status is None else status["height"] + 1
                pin(root, checkout, args.target_dir.resolve(), releases(root), height)
            else:
                verify(root)
    except (CheckError, OSError, KeyError, ValueError, subprocess.CalledProcessError) as error:
        print(f"staking ledger {args.command} failed: {error}", file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
