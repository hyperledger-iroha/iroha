"""Build the public Taira release from an operator-approved signing key and tools.

The caller owns approval and persistence of the three public pins. Discovery
only reports them. The maintained release producer verifies them again and
retains its own resumable build records. No deployment credentials enter Cargo.
"""

from __future__ import annotations

from dataclasses import dataclass
import os
from pathlib import Path
import re
import shutil
import stat
import subprocess
import sys

import taira_release as release


def signed_head(root: Path) -> tuple[str, str]:
    """Return the Git-verified commit and fingerprint for independent approval."""
    release.require(release.git(root, "branch", "--show-current") == b"optimizations",
                    "Taira requires the optimizations checkout")
    commit = release.git(root, "rev-parse", "--verify", "HEAD^{commit}").decode("ascii")
    release.require(re.fullmatch("[0-9a-f]{40}", commit) is not None, "invalid Taira source commit")
    try:
        release.git(root, "verify-commit", commit)
    except release.PrepareError as error:
        raise release.PrepareError(
            f"Cannot verify the Taira release signature on {commit[:12]}. "
            "Use a signed optimizations commit and check the trusted signer with git verify-commit HEAD"
        ) from error
    signer = release.git(root, "show", "--no-patch", "--format=%GF", commit).decode("ascii")
    release.require(re.fullmatch(r"[0-9A-F]{40}|[0-9A-F]{64}|SHA256:[A-Za-z0-9+/]{43}", signer) is not None,
                    "Git did not report the full Taira signing fingerprint")
    return commit, signer


def inspect_build_tools() -> dict[str, tuple[Path, str]]:
    """Resolve both build tools without running them and report their SHA256 digests."""
    tools = {}
    for name in ("zig", "cargo-zigbuild"):
        selected = shutil.which(name)
        release.require(selected is not None, f"install {name} on PATH before deploying Taira")
        path = Path(selected).resolve(strict=True)
        info = release.stable_hash_path(path)
        release.require(info.mode & stat.S_IXUSR, f"{name} must be executable")
        tools[name] = (path, info.sha256)
    return tools


@dataclass(frozen=True)
class Release:
    """A complete immutable Linux capture shared by update and fresh genesis."""

    commit: str
    result: Path
    binaries: dict[str, Path]
    digests: dict[str, str]


def build_release(root: Path, output: Path, *, signer: str, zig_sha256: str,
                  cargo_zigbuild_sha256: str, commit: str | None = None) -> Release:
    """Prepare or resume one signed build and admit its actual completed attempt."""
    head, fingerprint = signed_head(root)
    release.require(commit is None or commit == head, "Taira source changed after selection")
    release.require(fingerprint == signer, "Taira commit signer differs from the approved key")
    tools = inspect_build_tools()
    command = [sys.executable, "-B", "-E", "-s", str(root / "scripts/taira_release.py"),
               "prepare", "--repo-root", str(root), "--expected-commit", head,
               "--expected-signer", signer, "--output-dir", str(output), "--target", release.TARGET]
    for name, approved in (("zig", zig_sha256), ("cargo-zigbuild", cargo_zigbuild_sha256)):
        path, digest = tools[name]
        release.require(digest == approved, f"{name} differs from its approved SHA256")
        command.extend((f"--{name}", str(path), f"--{name}-sha256", approved))

    # prepare authenticates every loaded checkout module. Keep its process
    # separate from the deployment controller and its runtime inputs.
    subprocess.run(command, cwd=root, stdin=subprocess.DEVNULL, check=True,
                   env=release.child_environment(dict(os.environ), root / "target"))
    release.require(signed_head(root) == (head, signer), "Taira source changed during preparation")
    result_path = output / "result.json"
    result = release.read_record(result_path)
    request = release.read_record(output / "request.json")
    release.require(request.get("schema") == release.SESSION_SCHEMA
                    and request.get("repo_root") == str(root) and request.get("commit") == head
                    and request.get("signer_fingerprint") == signer
                    and request.get("target") == release.TARGET and request.get("profile") == "release"
                    and request.get("target_dir") == str(root / "target")
                    and request.get("tools") == [release.verify_tool(*tool) for tool in tools.values()]
                    and request.get("source_unchanged") is True and request.get("toolchain_unchanged") is True,
                    "Taira preparation differs from the approved release")
    cargo = request.get("command")
    release.require(isinstance(cargo, list) and cargo and isinstance(request.get("source_root"), str)
                    and cargo == release.build_command(Path(request["source_root"]), root / "target",
                                                       cargo[0], release.TARGET),
                    "build receipt lacks the complete Taira binary and feature selection")
    base = {key: value for key, value in request.items() if key not in {"schema", "repo_root", "target_dir"}}
    release.verify_capture(result, base, output)
    artifacts = result["artifacts"]
    return Release(head, result_path, {row["name"]: Path(row["path"]) for row in artifacts},
                   {row["name"]: row["sha256"] for row in artifacts})
