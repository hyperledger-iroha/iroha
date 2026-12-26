#!/usr/bin/env python3
"""Record what the local Debug simulator bridge was built from, and recheck it.

Cargo's dependency file names every local file compiled into the archive,
including assets outside the crate directories. ``record`` stores a digest of
each one, together with the wallet selection compiled into the archive. ``verify``
refuses the bridge once any of them differs from the checkout or environment.
Swift sources are not native inputs, so editing them needs no native rebuild.
"""

from __future__ import annotations

import argparse
import hashlib
import json
import os
from pathlib import Path
import re
import subprocess
import sys

ROOT = Path(__file__).resolve().parents[1]
FRAMEWORK = ROOT / "target/norito-simulator/NoritoBridge.xcframework"
REBUILD = "Run scripts/build_norito_simulator.sh."
# Build configuration that Cargo's dependency file omits. An absent file is
# recorded too, so creating one later also requires a rebuild.
CONFIGURATION = (
    "Cargo.toml", "Cargo.lock", "rust-toolchain", "rust-toolchain.toml",
    ".cargo/config", ".cargo/config.toml", "scripts/build_norito_simulator.sh",
    "scripts/norito_simulator_common.sh",
)
WALLET = {
    "wallet_runtime_authority": "MOBILE_SDK_WALLET_RUNTIME_AUTHORITY",
    "wallet_runtime_trust_ed25519_hex": "MOBILE_SDK_WALLET_RUNTIME_TRUST_ED25519_HEX",
}


def sha256(path: Path) -> str | None:
    """Hash one file, or return None when it does not exist."""
    digest = hashlib.sha256()
    try:
        with path.open("rb") as stream:
            for chunk in iter(lambda: stream.read(1024 * 1024), b""):
                digest.update(chunk)
    except FileNotFoundError:
        return None
    return digest.hexdigest()


def git_paths(*arguments: str) -> list[str]:
    """Return the NUL-separated records printed by a read-only Git command."""
    output = subprocess.run(
        ["git", "--no-optional-locks", "-C", str(ROOT), *arguments],
        check=True, stdout=subprocess.PIPE,
    ).stdout
    return [os.fsdecode(value) for value in output.split(b"\0") if value]


def native_inputs(dep_info: Path) -> list[str]:
    """List the checkout files that determine the archive's contents."""
    _, separator, names = dep_info.read_text(encoding="utf-8").partition(": ")
    if not separator:
        raise ValueError(f"unreadable Cargo dependency file: {dep_info}")
    inputs = set(CONFIGURATION)
    for name in re.split(r"(?<!\\)\s+", names.strip()):
        path = Path(os.path.normpath(ROOT / name.replace("\\ ", " ")))
        # Build output is derived from the other inputs.
        if ROOT not in path.parents or ROOT / "target" in path.parents:
            continue
        inputs.add(path.relative_to(ROOT).as_posix())
        for parent in path.parents:
            if (parent / "Cargo.toml").is_file():
                inputs.add((parent / "Cargo.toml").relative_to(ROOT).as_posix())
                break
    if len(inputs) == len(CONFIGURATION):
        raise ValueError(f"Cargo dependency file names no checkout sources: {dep_info}")
    # Cargo does not list patched crates that only registry crates depend on.
    vendored = git_paths("ls-files", "-z", "-co", "--exclude-standard", "--", "vendor")
    # SwiftPM sources in vendor are unrelated to the Rust archive. Keep any
    # file Cargo explicitly named above, regardless of its extension.
    inputs.update(name for name in vendored if not name.endswith(".swift") and (ROOT / name).is_file())
    return sorted(inputs)


def record(framework: Path, dep_info: Path, commit: str, started_ns: int) -> None:
    """Write the artifact manifest for an archive built since started_ns."""
    library = framework / "ios-arm64-simulator"
    header = (library / "Headers/connect_norito_bridge.h").read_text(encoding="utf-8")
    abi = re.search(r"^#define CONNECT_NORITO_BRIDGE_ABI_VERSION (\d+)$", header, re.M)
    if not abi:
        raise ValueError("missing bridge ABI declaration")
    wallet = {field: os.environ.get(variable) for field, variable in WALLET.items()}
    if not all(wallet.values()):
        raise ValueError(f"select {' and '.join(WALLET.values())}")
    inputs = native_inputs(dep_info)
    digests = {name: sha256(ROOT / name) for name in inputs}
    # Without this check, an edit made during the build would be recorded as built.
    for name, digest in digests.items():
        if digest is None and name in CONFIGURATION:
            continue
        if digest is None or (ROOT / name).stat().st_ctime_ns >= started_ns:
            raise ValueError(f"native source changed during the build: {name}. {REBUILD}")
    changed = {
        entry[3:] for entry in git_paths(
            "status", "--porcelain=v1", "-z", "--no-renames", "--untracked-files=all")
    }
    manifest = {
        "artifact_scope": "local-ios-simulator-debug",
        "native_bridge_abi_version": int(abi[1]),
        "source_commit": commit,
        "source_tree_dirty": not changed.isdisjoint(inputs),
        "archive_sha256": sha256(library / "libNoritoBridge.a"),
        **wallet,
        "source_inputs": digests,
    }
    (framework / "NoritoBridge.artifacts.json").write_text(
        json.dumps(manifest, indent=2) + "\n", encoding="utf-8")


def verify(framework: Path) -> None:
    """Refuse a bridge whose native sources or wallet selection have changed."""
    manifest = json.loads(
        (framework / "NoritoBridge.artifacts.json").read_text(encoding="utf-8"))
    inputs = manifest.get("source_inputs")
    if not isinstance(inputs, dict) or not inputs or not all(map(manifest.get, WALLET)):
        raise ValueError(f"the simulator bridge has no source or wallet record. {REBUILD}")
    changed = [name for name, digest in inputs.items() if sha256(ROOT / name) != digest]
    if changed:
        more = f" and {len(changed) - 3} more" if len(changed) > 3 else ""
        raise ValueError("native sources changed since the simulator bridge was built: "
                         f"{', '.join(changed[:3])}{more}. {REBUILD}")
    for field, variable in WALLET.items():
        selected = os.environ.get(variable)
        if selected is None:
            print(f"note: {variable} is unset; the simulator bridge uses {manifest[field]}",
                  file=sys.stderr)
        elif selected != manifest[field]:
            raise ValueError(f"the simulator bridge was built with {variable}={manifest[field]}, "
                             f"not {selected}. {REBUILD}")


def main() -> int:
    """Run one command and report refusals without a traceback."""
    parser = argparse.ArgumentParser(description=__doc__)
    commands = parser.add_subparsers(dest="command", required=True)
    build = commands.add_parser("record", help="describe a newly built framework")
    build.add_argument("--framework", type=Path, required=True)
    build.add_argument("--dep-info", type=Path, required=True)
    build.add_argument("--source-commit", required=True)
    build.add_argument("--started-ns", type=int, required=True)
    commands.add_parser("verify", help="recheck the installed framework")
    args = parser.parse_args()
    try:
        if args.command == "record":
            record(args.framework, args.dep_info, args.source_commit, args.started_ns)
        else:
            verify(FRAMEWORK)
    except (OSError, ValueError, subprocess.CalledProcessError) as error:
        print(f"error: {error}", file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
