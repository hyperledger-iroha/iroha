#!/usr/bin/env python3
"""Retain scoped arena qualification diagnostics from the repository root.

Requires Python 3.11+ with pytest, the repository Rust toolchain with rust-docs
and rustfmt, and a separately built arena_trace_replay executable. Output replaces
this directory's current validation reports/logs. On timeout the runner records
the child's PID and leaves it running.
"""
import argparse
import datetime
import hashlib
import json
import os
from pathlib import Path
import subprocess
import sys
import time

ROOT = Path(__file__).resolve().parents[3]
OUT = Path(__file__).resolve().parent


def validation_commands(oracle: Path) -> list[tuple[str, list[str], int | None]]:
    """Discover the repository toolchain's source docs and assemble the checks."""
    sysroot = subprocess.check_output(["rustc", "--print", "sysroot"], cwd=ROOT, text=True).strip()
    rustdoc_root = Path(sysroot) / "share/doc/rust/html/src"
    if not rustdoc_root.is_dir():
        raise FileNotFoundError(
            f"Rust source documentation is missing at {rustdoc_root}. "
            "Run `rustup component add rust-docs` from the repository root."
        )
    return [
        ("source-model", [sys.executable, "scripts/check_parliament_ballot_arena_sufficiency.py",
                          "--rustdoc-root", str(rustdoc_root), "--output", str(OUT / "source-model.json"),
                          "--require-qualified"], 2),
        ("native-oracle", [sys.executable, "scripts/check_parliament_ballot_arena_oracle.py",
                           "--oracle", str(oracle), "--output", str(OUT / "native-oracle.json")], 0),
        ("python-tests", [sys.executable, "-m", "pytest", "-q",
                          "scripts/tests/parliament_ballot_arena_model_test.py",
                          "scripts/tests/parliament_ballot_arena_backend_test.py",
                          "scripts/tests/parliament_ballot_arena_frontend_test.py",
                          "scripts/tests/parliament_ballot_arena_sufficiency_test.py",
                          "scripts/tests/parliament_ballot_arena_oracle_test.py",
                          "scripts/tests/parliament_ballot_stack_audit_test.py"], 0),
        ("rustfmt", ["rustfmt", "--edition", "2024", "--check",
                     "crates/iroha_parliament_ballot_proof/examples/arena_trace_replay.rs"], 0),
        ("codec", ["bash", "scripts/check_no_legacy_codec.sh"], 0),
        ("core-source-contract", [sys.executable, "scripts/formal/check_sora_parliament_source_contract.py"], None),
    ]


def main() -> None:
    """Run the scoped checks and record their commands, outputs and source hashes."""
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--oracle", required=True, type=Path, help="path to a built arena_trace_replay executable")
    oracle = parser.parse_args().oracle.resolve()
    if not oracle.is_file() or not os.access(oracle, os.X_OK):
        parser.error(f"--oracle must name an executable file: {oracle}")
    try:
        commands = validation_commands(oracle)
    except (OSError, subprocess.CalledProcessError) as error:
        parser.exit(1, f"{parser.prog}: {error}\n")
    scope = sorted({p for glob in ("scripts/*parliament_ballot_arena*.py", "scripts/tests/*parliament_ballot_arena*_test.py", "scripts/*parliament_ballot_stack*.py", "scripts/tests/*parliament_ballot_stack*_test.py") for p in ROOT.glob(glob)} | {ROOT / "crates/iroha_parliament_ballot_proof/examples/arena_trace_replay.rs", Path(__file__)})
    hashes = {str(p.relative_to(ROOT)): hashlib.sha256(p.read_bytes()).hexdigest() for p in scope}
    rows = []
    for label, command, expected in commands:
        start = time.monotonic()
        log = OUT / (label + ".txt")
        utc = datetime.datetime.now(datetime.timezone.utc).isoformat()
        with log.open("w") as handle:
            child = subprocess.Popen(command, cwd=ROOT, stdout=handle, stderr=subprocess.STDOUT)
            try:
                code = child.wait(timeout=1200)
            except subprocess.TimeoutExpired:
                code = None
        changed = {str(p.relative_to(ROOT)): hashlib.sha256(p.read_bytes()).hexdigest() for p in scope if hashlib.sha256(p.read_bytes()).hexdigest() != hashes[str(p.relative_to(ROOT))]}
        row = {"label": label, "command": command, "started_utc": utc, "elapsed_seconds": time.monotonic() - start, "exit": code, "expected_exit": expected, "source_changes": changed, "log_sha256": hashlib.sha256(log.read_bytes()).hexdigest()}
        if code is None:
            row["still_running_pid"] = child.pid
        rows.append(row)
        report = {"sources": hashes, "commands": rows, "profile_qualified": False, "complete_workspace_certificate": False}
        (OUT / "validation-receipt.json").write_text(json.dumps(report, indent=2) + "\n")
        print(json.dumps(row), flush=True)
        if code is None or changed or (expected is not None and code != expected):
            raise SystemExit(1)


if __name__ == "__main__":
    main()
