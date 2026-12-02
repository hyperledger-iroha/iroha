#!/usr/bin/env python3
"""Prepare one checkout-local Apple bridge build and invoke the authenticated builder.

Requires Python 3.12, full Xcode, the pinned Rust toolchain with Apple targets,
an offline-ready Cargo cache, and the application's independently selected
MOBILE_SDK_WALLET_RUNTIME_AUTHORITY and MOBILE_SDK_WALLET_RUNTIME_TRUST_ED25519_HEX.
Generated directories are created only in the ignored local integration lane.
Existing directories and the release builder's validation policy are preserved.
"""

from __future__ import annotations

import argparse
import os
from pathlib import Path
import pwd
import stat
import subprocess
import sys
import tomllib

from norito_bridge_local_integration import LANE, directory


def prepare_lane(root: Path) -> dict[str, str]:
    """Prepare each fixed cache directory without following aliases."""
    lane = root / LANE
    roles = {
        "cargo": "cargo",
        "build": "build",
        "artifacts": "artifact",
        "projections": "projection",
    }
    for path in (root / "target", lane, *(lane / name for name in roles)):
        try:
            path.mkdir(mode=0o700)
        except FileExistsError:
            pass
        metadata = path.lstat()
        if (not stat.S_ISDIR(metadata.st_mode) or path.resolve(strict=True) != path
                or metadata.st_uid != os.geteuid()):
            raise ValueError(f"local build directory must be owned and canonical: {path}")
        if path != root / "target" and stat.S_IMODE(metadata.st_mode) != 0o700:
            raise ValueError(f"local build directory must have mode 0700: {path}")

    for name, role in roles.items():
        directory(root, lane / name, role)
    return {
        "CARGO_TARGET_DIR": str(lane / "cargo"),
        "NORITO_BRIDGE_BUILD_DIR": str(lane / "build"),
        "NORITO_BRIDGE_OUT_DIR": str(lane / "artifacts"),
    }


def build_invocation(root: Path, environment: dict[str, str], allow_dirty: bool):
    """Select the pinned compiler and construct the existing local build command."""
    for name in ("MOBILE_SDK_WALLET_RUNTIME_AUTHORITY", "MOBILE_SDK_WALLET_RUNTIME_TRUST_ED25519_HEX"):
        if not environment.get(name):
            raise ValueError(f"{name} is required; use the application's selected public trust configuration")
    if (environment.get("MOBILE_SDK_REQUIRE_EXTERNAL_APPLE_ARTIFACT") == "1"
            or "IROHA_PRIVACY_RELEASE_CARGO_LOCKFILE_PATH" in environment
            or "RUSTC_BOOTSTRAP" in environment):
        raise ValueError("local bridge setup requires release-only selectors and RUSTC_BOOTSTRAP to be unset")

    toolchain = tomllib.loads((root / "rust-toolchain.toml").read_text())["toolchain"]["channel"]
    home = Path(pwd.getpwuid(os.getuid()).pw_dir).resolve(strict=True)
    rustup = Path(environment.get("MOBILE_SDK_RUSTUP_BINARY", str(home / ".cargo/bin/rustup")))
    if (not rustup.is_absolute() or rustup.resolve(strict=True) != rustup
            or not rustup.is_file() or not os.access(rustup, os.X_OK)):
        raise ValueError("rustup must be an absolute canonical executable")

    lane_environment = prepare_lane(root)
    # Match the authenticated builder's fixed rustup lookup environment.
    rustup_environment = {
        "HOME": str(home),
        "PATH": f"{rustup.parent}:/usr/bin:/bin",
        "RUSTUP_HOME": str(home / ".rustup"),
        "CARGO_HOME": environment.get("MOBILE_SDK_CARGO_HOME", str(home / ".cargo")),
        "TMPDIR": lane_environment["NORITO_BRIDGE_BUILD_DIR"],
        "LANG": "C.UTF-8",
        "LC_ALL": "C.UTF-8",
    }
    selected = {}
    for tool, variable in (("rustc", "RUSTC"), ("rustdoc", "RUSTDOC")):
        selected[variable] = str(Path(subprocess.check_output(
            [str(rustup), "which", "--toolchain", toolchain, tool],
            cwd=root, env=rustup_environment, text=True,
        ).strip()).resolve(strict=True))

    env = dict(environment, **lane_environment, **selected)
    env.update(MOBILE_SDK_RUSTUP_BINARY=str(rustup), CARGO_BUILD_JOBS="1",
               CARGO_INCREMENTAL="0", CARGO_NET_OFFLINE="true")
    command = [
        "/bin/bash", str(root / "scripts/build_norito_xcframework.sh"),
        "--lockfile-path", str(root / "Cargo.lock"), "--local-integration",
    ]
    if allow_dirty:
        command.append("--allow-dirty-source")
    return command, env


def main(argv=None) -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--allow-dirty-source", action="store_true",
                        help="explicitly admit dirty source in the existing local-only builder")
    args = parser.parse_args(argv)
    root = Path(__file__).resolve().parents[1]
    try:
        command, environment = build_invocation(root, dict(os.environ), args.allow_dirty_source)
        return subprocess.run(command, cwd=root, env=environment, check=False).returncode
    except (OSError, ValueError, subprocess.CalledProcessError) as error:
        print(f"Local Apple bridge setup failed: {error}", file=sys.stderr)
        return 1


if __name__ == "__main__":
    raise SystemExit(main())
