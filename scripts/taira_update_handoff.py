"""Run a single offline Taira migration phase with a pinned taira-verify-history executable.

Use absolute local paths to the original receipts and independently selected proof
directories. This command never accepts keys, contacts seats, signs, or switches
services. The regular updater remains limited to compatible installations.
"""
import argparse
import hashlib
import os
from pathlib import Path
import re
import subprocess
import tempfile

import taira_retry as retry


def digest(value):
    if not re.fullmatch("[0-9a-f]{64}", value) or value == "0" * 64:
        raise argparse.ArgumentTypeError("use a nonzero lowercase 32-byte hex digest")
    return value


def parser():
    p = argparse.ArgumentParser(prog="taira_update.py handoff", description=__doc__, allow_abbrev=False)
    actions = p.add_subparsers(dest="phase", required=True)
    for name, purpose in [
        ("stage", "before the choices are signed: verify the original history and write a source inventory"),
        ("consensus", "before the choices are signed: reconstruct the source NPoS schedule and obligations"),
        ("prepare", "after the run: reproduce the unsigned local statement on one validator"),
        ("assemble", "after the run: authenticate four committee signatures and emit a certificate"),
        ("verify", "after the run: verify the certificate against the local state and two decisions"),
    ]:
        sub = actions.add_parser(name, help=purpose, description=purpose, allow_abbrev=False)
        sub.add_argument("--verifier", type=Path, required=True)
        sub.add_argument("--verifier-sha256", type=digest, required=True,
                         help="independently pinned SHA-256 of taira-verify-history from the release package. "
                              "prepare, assemble and verify refuse a build without native-successor")
        sub.add_argument("--archive", required=True, type=Path)
        sub.add_argument("--height", required=True, type=int, help="last archived height A")
        sub.add_argument("--block", required=True, type=digest)
        sub.add_argument("--result", required=True, type=digest)
        sub.add_argument("--receipts", type=Path, required=True)
        if name not in ("stage", "consensus"):
            sub.add_argument("--current", type=Path, required=True,
                             help="separate original A+1 and A+2 proof directory")
            sub.add_argument("--first", type=digest, nargs=2, metavar=("BLOCK", "RESULT"), required=True)
            sub.add_argument("--second", type=digest, nargs=2, metavar=("BLOCK", "RESULT"), required=True)
            sub.add_argument("--evidence", type=Path, required=True,
                             help="taira-migration-evidence.norito from commission-facts")
            sub.add_argument("--evidence-sha256", type=digest, required=True)
            sub.add_argument("--target-history", type=Path, required=True,
                             help="absolute LOCAL/target-history.norito. Its folder must also hold the signed "
                                  "choices, the facts of the run, both States at A and the State at A+1")
        if name == "assemble":
            sub.add_argument("--signatures", type=Path, nargs=4, required=True,
                             help="original 96-byte signatures in A's finalizing committee order")
        if name == "verify":
            sub.add_argument("--certificate", type=Path, required=True)
        else:
            sub.add_argument("--output", required=True, type=Path, help="fresh file outside the proof inputs")
    return p


def arguments(a):
    if not 2 <= a.height <= 2**64 - 3:
        raise ValueError("invalid Taira height")
    archive = retry.direct(a.archive)
    cmd = ["--migration", archive, str(a.height), a.block, a.result, retry.direct(a.receipts)]
    staging = a.phase in ("stage", "consensus")
    if staging:
        cmd.append("stage-history" if a.phase == "stage" else "stage-consensus")
    else:
        current = retry.direct(a.current)
        cmd.extend([a.phase + "-handoff", current, *a.first, *a.second,
                    retry.direct(a.evidence), a.evidence_sha256, retry.direct(a.target_history)])
    if a.phase == "assemble":
        if len(set(a.signatures)) != 4:
            raise ValueError("expected four separate signature paths")
        cmd.extend(retry.direct(x) for x in a.signatures)
    if a.phase == "verify":
        return [*cmd, retry.direct(a.certificate)]
    output = retry.direct(a.output)
    if os.path.lexists(output) or not output.parent.is_dir():
        raise ValueError("a new output file with an existing parent is required")
    if output.is_relative_to(archive) or (not staging and output.is_relative_to(current)):
        raise ValueError("write outside both proof directories")
    return [*cmd, output]


def run(a):
    command = arguments(a)
    # Run the exact authenticated image even if a parallel Cargo build replaces its path.
    binary = retry.public_record(a.verifier, a.verifier_sha256, limit=512 << 20)
    with tempfile.TemporaryDirectory(prefix="taira-handoff-") as folder:
        pinned = Path(folder) / "taira-verify-history"
        with pinned.open("xb") as out:
            out.write(binary)
        pinned.chmod(0o500)
        if hashlib.sha256(pinned.read_bytes()).hexdigest() != a.verifier_sha256:
            raise ValueError("native verifier readback differs")
        return subprocess.run([pinned, *command], stdin=subprocess.DEVNULL,
                              env={"PATH": "/usr/bin:/bin", "LANG": "C"}, check=False).returncode


def main(argv):
    options = parser().parse_args(argv)
    os.umask(0o077)
    try:
        code = run(options)
    except (OSError, ValueError, retry.RetryError) as exc:
        raise SystemExit(f"Taira offline handoff stopped | {exc}") from None
    if code:
        raise SystemExit(code)
