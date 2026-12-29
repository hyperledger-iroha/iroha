#!/usr/bin/env python3
"""Validate versioned Kotodama diagnostic JSON fixtures and provenance."""

from __future__ import annotations

import argparse
import hashlib
import json
import re
import subprocess
from dataclasses import dataclass
from pathlib import Path
from typing import Any

BASE_REVISION = "1db922ca891cf0f1ec8c8487b0975bc6a875c141"
FIXTURE_ROOT = Path("crates/kotodama_lang/tests/fixtures")
README = FIXTURE_ROOT / "README.md"
COMPILE_SOURCE = Path("crates/kotodama_lang/tests/compile_fail_goldens.rs")
SECRET_SOURCE = Path("crates/kotodama_lang/tests/secret_security_diagnostics.rs")
COMPILER_SOURCE = Path("crates/kotodama_lang/src/compiler.rs")
SEMANTIC_SOURCE = Path("crates/kotodama_lang/src/semantic.rs")


@dataclass(frozen=True)
class SourcePin:
    path: Path
    opening_lines: int
    opening_sha256: str
    closing_lines: int
    closing_sha256: str


@dataclass(frozen=True)
class AssetPin:
    name: str
    consumer: Path
    cases: int
    byte_len: int
    sha256: str
    names_sha256: str
    keys: frozenset[str]


SOURCE_PINS = (
    SourcePin(
        COMPILE_SOURCE,
        1_142,
        "ee8d9cfb6a0f3819a07a6ddb7cf4204fe99bf5463b296e51f59ffee55ecdd525",
        851,
        "878a70ddf441c1e0c5e299d266ec71bf9991f869d2c267f593101f8b82165c19",
    ),
    SourcePin(
        SECRET_SOURCE,
        302,
        "f81b80a52fced048d97c73fdd0b07053f93385b1285fc1a6090aa0e9de3d1e61",
        189,
        "d066afcffd49aa4c3278e5a4a98d6babce513598ae97f7c26adb364b9c94d587",
    ),
)
OPENING_OWNER_PINS = {
    COMPILER_SOURCE: "df6c8144a82b4e8d1cececf7561ca3dd188f162e5b2dd6c0a8ba0d4102c55365",
    SEMANTIC_SOURCE: "cf69c6f8f0e9c96a71cdd1ac310ca01ebbfd113dd55dc745287d674aa460eb16",
}
ASSET_PINS = (
    AssetPin(
        "compile_fail_goldens_v1.json",
        COMPILE_SOURCE,
        59,
        17_958,
        "714bf268b6fdcc4f8db8a3d312a445acaf1e598e6c5865c92a703a2e180faacf",
        "f01349e5d56c7e0e0600d912dd38dd64b7d63295a6e1c5f0c2b6b794dc367f58",
        frozenset({"name", "source", "phase", "code", "message", "line"}),
    ),
    AssetPin(
        "semantic_goldens_v1.json",
        COMPILE_SOURCE,
        222,
        79_091,
        "7df4753228ffbe91fd6cfa072a410a6c0930bf3f9013df03a4f0dd43a6b8b1b7",
        "c60dec3a853899d87138d034cb1a85b13b3d6a6bc38579a1ed7eaeb99830e6f6",
        frozenset({"name", "source", "phase", "code", "message", "line"}),
    ),
    AssetPin(
        "secret_security_diagnostics_v1.json",
        SECRET_SOURCE,
        13,
        4_367,
        "159eaef127b63091ca592c0e30361c643177092283d2b0281fd1133d2a062aa2",
        "8300f85b7ab5419e96f8c239977a39942465a6ee6033a8d1f628694f96bb4ebe",
        frozenset({"name", "source", "code", "primary"}),
    ),
)
ADDITIVE_SEMANTIC_OWNER = "inline_zk_builder_builtins_reject_invalid_arguments"


class GuardError(RuntimeError):
    """Raised when an audited diagnostic fixture changes."""


def sha256(data: bytes) -> str:
    return hashlib.sha256(data).hexdigest()


def require(condition: bool, message: str) -> None:
    if not condition:
        raise GuardError(message)


def git_preimage(repo_root: Path, path: Path) -> bytes:
    process = subprocess.run(
        ["git", "show", f"{BASE_REVISION}:{path.as_posix()}"],
        cwd=repo_root,
        check=False,
        capture_output=True,
    )
    if process.returncode:
        raise GuardError(f"cannot read opening preimage for {path}: {process.stderr.decode()}")
    return process.stdout


def opening_tests(source: str) -> list[str]:
    tests: list[str] = []
    attributes: list[str] = []
    for line in source.splitlines():
        if line.startswith("    #["):
            attributes.append(line.strip())
            continue
        match = re.match(r"^    fn ([A-Za-z0-9_]+)\(", line)
        if match and "#[test]" in attributes:
            tests.append(match.group(1))
        attributes = []
    return tests


def ordered_name_hash(names: list[str]) -> str:
    return sha256(("\n".join(names) + "\n").encode())


def validate_asset(repo_root: Path, pin: AssetPin, sources: dict[Path, str]) -> list[str]:
    path = repo_root / FIXTURE_ROOT / pin.name
    data = path.read_bytes()
    require(len(data) == pin.byte_len, f"{pin.name}: byte length changed")
    require(sha256(data) == pin.sha256, f"{pin.name}: SHA-256 changed")
    try:
        payload: Any = json.loads(data)
    except (UnicodeDecodeError, json.JSONDecodeError) as error:
        raise GuardError(f"{pin.name}: invalid JSON: {error}") from error
    require(set(payload) == {"format_version", "cases"}, f"{pin.name}: root schema changed")
    require(payload["format_version"] == 1, f"{pin.name}: format version changed")
    cases = payload["cases"]
    require(isinstance(cases, list) and len(cases) == pin.cases, f"{pin.name}: case count changed")
    require(all(isinstance(case, dict) and set(case) == pin.keys for case in cases), f"{pin.name}: case schema changed")
    names = [case["name"] for case in cases]
    require(all(isinstance(name, str) and name for name in names), f"{pin.name}: invalid case name")
    require(len(names) == len(set(names)), f"{pin.name}: duplicate case name")
    require(ordered_name_hash(names) == pin.names_sha256, f"{pin.name}: case order changed")
    consumer = re.compile(
        r'include_bytes!\(\s*"fixtures/' + re.escape(pin.name) + r'"\s*\)'
    )
    require(
        len(consumer.findall(sources[pin.consumer])) == 1,
        f"{pin.name}: needs exactly one consumer",
    )
    return names


def check(
    repo_root: Path, *, opening_sources: dict[Path, bytes] | None = None
) -> dict[str, int]:
    repo_root = repo_root.resolve()
    openings = opening_sources or {
        pin.path: git_preimage(repo_root, pin.path) for pin in SOURCE_PINS
    } | {
        path: git_preimage(repo_root, path) for path in OPENING_OWNER_PINS
    }
    sources: dict[Path, str] = {}
    for pin in SOURCE_PINS:
        opening = openings[pin.path]
        require(len(opening.decode().splitlines()) == pin.opening_lines, f"{pin.path}: opening line count changed")
        require(sha256(opening) == pin.opening_sha256, f"{pin.path}: opening preimage changed")
        closing = (repo_root / pin.path).read_bytes()
        require(len(closing.decode().splitlines()) == pin.closing_lines, f"{pin.path}: closing line count changed")
        require(sha256(closing) == pin.closing_sha256, f"{pin.path}: closing source changed")
        sources[pin.path] = closing.decode()
    opening_tests_by_source: dict[Path, list[str]] = {}
    for path, expected_hash in OPENING_OWNER_PINS.items():
        opening = openings[path]
        require(sha256(opening) == expected_hash, f"{path}: owner preimage changed")
        opening_tests_by_source[path] = opening_tests(opening.decode())

    names = {
        pin.name: validate_asset(repo_root, pin, sources) for pin in ASSET_PINS
    }
    compile_opening = openings[COMPILE_SOURCE].decode()
    secret_opening = openings[SECRET_SOURCE].decode()
    require(
        re.findall(r'\bname:\s*"([^"]+)"', compile_opening)
        == names["compile_fail_goldens_v1.json"],
        "compile-fail opening table mapping changed",
    )
    require(
        re.findall(r'\bname:\s*"([^"]+)"', secret_opening)
        == names["secret_security_diagnostics_v1.json"],
        "secret-security opening table mapping changed",
    )

    semantic_owners = [
        name.split("/", 1)[0] for name in names["semantic_goldens_v1.json"]
    ]
    unique_owners = list(dict.fromkeys(semantic_owners))
    opening_owner_names = set().union(*map(set, opening_tests_by_source.values()))
    require(
        set(unique_owners) - opening_owner_names == {ADDITIVE_SEMANTIC_OWNER},
        "semantic golden owner mapping changed",
    )
    for source_names in opening_tests_by_source.values():
        position = {name: index for index, name in enumerate(source_names)}
        observed = [owner for owner in unique_owners if owner in position]
        require(
            all(position[left] < position[right] for left, right in zip(observed, observed[1:])),
            "semantic golden opening-owner order changed",
        )
    require(
        semantic_owners.count(ADDITIVE_SEMANTIC_OWNER) == 3,
        "additive inline-ZK semantic case inventory changed",
    )

    expected_files = {pin.name for pin in ASSET_PINS} | {README.name}
    observed_files = {path.name for path in (repo_root / FIXTURE_ROOT).iterdir() if path.is_file()}
    require(observed_files == expected_files, "diagnostic fixture package membership changed")
    readme = (repo_root / README).read_text()
    for pin in [BASE_REVISION, *[item.opening_sha256 for item in SOURCE_PINS], *[item.closing_sha256 for item in SOURCE_PINS], *OPENING_OWNER_PINS.values(), *[item.sha256 for item in ASSET_PINS], *[item.names_sha256 for item in ASSET_PINS]]:
        require(pin in readme, f"README provenance pin missing: {pin}")
    return {
        "compile_fail_cases": len(names["compile_fail_goldens_v1.json"]),
        "semantic_cases": len(names["semantic_goldens_v1.json"]),
        "secret_cases": len(names["secret_security_diagnostics_v1.json"]),
        "asset_bytes": sum(pin.byte_len for pin in ASSET_PINS),
    }


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--repo-root", type=Path, default=Path(__file__).resolve().parents[1])
    args = parser.parse_args()
    report = check(args.repo_root)
    print("Kotodama diagnostic assets OK:", " ".join(f"{key}={value}" for key, value in report.items()))
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
