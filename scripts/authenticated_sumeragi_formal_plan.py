"""Immutable Sumeragi-formal plan for the fake exact-source worker slice."""

from __future__ import annotations

import hashlib
import json
import re
import unicodedata
from dataclasses import dataclass
from pathlib import PurePosixPath
from typing import Any, Mapping, Sequence, Tuple

from authenticated_exact_source_worker import (
    ArtifactRecord,
    CommandSpec,
    HeldChildResult,
    SourceIdentity,
)


PLAN_SCHEMA_VERSION = 1
PLAN_NAME = "sumeragi-formal-gate-v1"
CORRIDOR = "sumeragi-formal"
BUNDLE_NAME = "iroha-authenticated-sumeragi-formal-inputs-v1.zip"
ARGV = ("/bin/bash", "ci/check_sumeragi_formal.sh")
CWD = "/work/source"
NETWORK = "none"
TERMINATION = "natural-exit-only"
STDOUT_LIMIT = 64 * 1024 * 1024
STDERR_LIMIT = 64 * 1024 * 1024
MAX_ARTIFACT_RECORDS = 200_000
MAX_ARTIFACT_BYTES = 16 * 1024 * 1024 * 1024
MAX_SINGLE_ARTIFACT_BYTES = 4 * 1024 * 1024 * 1024
TOOLCHAIN = "1.93.1-x86_64-unknown-linux-gnu"
TOOLCHAIN_ROOT = f"/input/rustup-home/toolchains/{TOOLCHAIN}"
TLAPM_COMMIT = "3ab43c7ff31db4ced850619d4746fa4c841a7681"
TLAPM_ROOT = (
    "/input/formal-tools/tlapm/"
    f"{TLAPM_COMMIT}/x86_64-linux-gnu"
)
TLAPM_STDLIB = f"{TLAPM_ROOT}/tlapm/lib/tlapm/stdlib"
TLAPM_FUNCTIONS_SHA256 = (
    "b54ff63b7c76c327525c17c188d5f9f5e53d92f3fd701f5e2ba54f0f54391063"
)
TLAPM_FOLDS_SHA256 = (
    "aa59063fd600bb640b2ae24dc85ef770277ef5bf7955092b76b8b471790086da"
)
FINAL_MARKER = (
    "Sumeragi v2 formal gate passed: source-bound TLAPS, all registered "
    "adversarial scheduler/readiness/indexed-height/item-carrier/reply-writer/"
    "recovery/ownership mutations, bounded TLC, trace replay, and production Verus"
)
SHA256 = re.compile(r"[0-9a-f]{64}\Z")
COMMIT = re.compile(r"[0-9a-f]{40}\Z")

TOOL_MAPPINGS = (
    (
        "apalache-mc",
        "/input/formal-tools/apalache/v0.52.2/bin/apalache-mc",
    ),
    ("cargo", f"{TOOLCHAIN_ROOT}/bin/cargo"),
    (
        "cargo-verus",
        "/input/formal-tools/verus/0.2026.05.31.5dd6d83/"
        "x86-linux/cargo-verus",
    ),
    ("java", "/input/formal-tools/java/temurin-17/bin/java"),
    ("rustc", f"{TOOLCHAIN_ROOT}/bin/rustc"),
    ("rustdoc", f"{TOOLCHAIN_ROOT}/bin/rustdoc"),
    ("tla2tools", "/input/formal-tools/tla2tools/1.7.4/tla2tools.jar"),
    ("tlapm", f"{TLAPM_ROOT}/tlapm/bin/tlapm"),
    (
        "verus",
        "/input/formal-tools/verus/0.2026.05.31.5dd6d83/x86-linux/verus",
    ),
)
REQUIRED_ARTIFACTS = (
    "cross_tool_evidence.json",
    "multilane_apalache_evidence.tsv",
    "proof_evidence.json",
    "tlaps_resource.jsonl",
    "tlaps_resource_summary.json",
    "verus.log",
    "verus_evidence.json",
)
REALM_LAYOUT = (
    ("/input", "materialized-qualified-bundle-read-only"),
    ("/private/tmp", "private-bind-of-/state/tmp-read-write"),
    ("/state/artifacts/formal/sumeragi_v2", "formal-evidence-read-write"),
    ("/state/cargo-home", "private-authenticated-cache-copy-read-write"),
    ("/state/home", "private-home-read-write"),
    ("/state/target", "private-target-read-write"),
    ("/state/tmp", "private-temporary-root-read-write"),
    ("/state/tool-bin", "immutable-fixed-tool-aliases"),
    ("/state/transcripts", "held-bounded-transcripts"),
    ("/work/source", "complete-exact-source-snapshot-read-only"),
)

ENVIRONMENT_TEMPLATE = (
    ("APALACHE_BIN", dict(TOOL_MAPPINGS)["apalache-mc"]),
    ("CARGO", dict(TOOL_MAPPINGS)["cargo"]),
    ("CARGO_HOME", "/state/cargo-home"),
    ("CARGO_NET_OFFLINE", "true"),
    ("CARGO_TARGET_DIR", "/state/target"),
    ("CARGO_TERM_COLOR", "never"),
    ("GIT_ATTR_NOSYSTEM", "1"),
    ("GIT_CEILING_DIRECTORIES", "/work"),
    ("GIT_CONFIG_COUNT", "5"),
    ("GIT_CONFIG_GLOBAL", "/dev/null"),
    ("GIT_CONFIG_KEY_0", "core.fsmonitor"),
    ("GIT_CONFIG_KEY_1", "core.hooksPath"),
    ("GIT_CONFIG_KEY_2", "core.untrackedCache"),
    ("GIT_CONFIG_KEY_3", "core.excludesFile"),
    ("GIT_CONFIG_KEY_4", "core.pager"),
    ("GIT_CONFIG_NOSYSTEM", "1"),
    ("GIT_CONFIG_SYSTEM", "/dev/null"),
    ("GIT_CONFIG_VALUE_0", "false"),
    ("GIT_CONFIG_VALUE_1", "/dev/null"),
    ("GIT_CONFIG_VALUE_2", "false"),
    ("GIT_CONFIG_VALUE_3", "/dev/null"),
    ("GIT_CONFIG_VALUE_4", ""),
    ("GIT_DISCOVERY_ACROSS_FILESYSTEM", "0"),
    ("GIT_NO_LAZY_FETCH", "1"),
    ("GIT_OPTIONAL_LOCKS", "0"),
    ("GIT_PAGER", ""),
    ("GIT_TERMINAL_PROMPT", "0"),
    ("HOME", "/state/home"),
    ("IROHA_GIT_COMMIT_HASH", "${SOURCE_COMMIT}"),
    ("IROHA_RELEASE_ARTIFACT_ROOT", "/state/artifacts"),
    ("IROHA_RELEASE_CANCEL_REQUEST_PATH", "/state/cancel-request.json"),
    ("IROHA_RELEASE_POLICY_PYTHON", "/usr/bin/python3"),
    ("IROHA_RELEASE_SOURCE_MANIFEST_SHA256", "${SOURCE_MANIFEST_SHA256}"),
    ("JAVA_BIN", dict(TOOL_MAPPINGS)["java"]),
    ("JAVA_HOME", "/input/formal-tools/java/temurin-17"),
    ("LANG", "C"),
    ("LC_ALL", "C"),
    ("PATH", "/state/tool-bin:/usr/bin:/bin"),
    ("PYTHONNOUSERSITE", "1"),
    ("RUSTC", dict(TOOL_MAPPINGS)["rustc"]),
    ("RUSTDOC", dict(TOOL_MAPPINGS)["rustdoc"]),
    ("RUSTUP_AUTO_INSTALL", "0"),
    ("RUSTUP_HOME", "/input/rustup-home"),
    ("RUSTUP_TOOLCHAIN", TOOLCHAIN),
    ("SUMERAGI_TLAPS_THREADS", "1"),
    (
        "SUMERAGI_V2_FORMAL_EVIDENCE_DIR",
        "/state/artifacts/formal/sumeragi_v2",
    ),
    ("TEMP", "/state/tmp"),
    ("TLA2TOOLS_JAR", dict(TOOL_MAPPINGS)["tla2tools"]),
    ("TLAPM_BIN", dict(TOOL_MAPPINGS)["tlapm"]),
    ("TLAPM_STDLIB", "${TLAPM_STDLIB}"),
    ("TMP", "/state/tmp"),
    ("TMPDIR", "/state/tmp"),
    ("VERGEN_GIT_SHA", "${SOURCE_COMMIT}"),
)


def _canonical_bytes(document: Mapping[str, Any]) -> bytes:
    return (
        json.dumps(
            document,
            allow_nan=False,
            ensure_ascii=True,
            separators=(",", ":"),
            sort_keys=True,
        )
        + "\n"
    ).encode("utf-8")


PLAN_DOCUMENT = {
    "argv": list(ARGV),
    "artifact_limits": {
        "bytes": MAX_ARTIFACT_BYTES,
        "records": MAX_ARTIFACT_RECORDS,
        "single_file_bytes": MAX_SINGLE_ARTIFACT_BYTES,
    },
    "bundle_name": BUNDLE_NAME,
    "corridor": CORRIDOR,
    "custody": {
        "bundle": "materialize_and_inspect_bundle-then-reinspect",
        "cargo_cache": "copy-git-and-registry-then-checkpoint",
        "formal_workspace": "compare-manifest-and-lock-never-install-root-lock",
        "source": "complete-clean-commit-snapshot-with-minimal-git",
    },
    "cwd": CWD,
    "environment": [list(pair) for pair in ENVIRONMENT_TEMPLATE],
    "final_marker": FINAL_MARKER,
    "name": PLAN_NAME,
    "network": NETWORK,
    "required_artifacts": list(REQUIRED_ARTIFACTS),
    "realm_layout": [list(pair) for pair in REALM_LAYOUT],
    "schema_version": PLAN_SCHEMA_VERSION,
    "stderr_limit": STDERR_LIMIT,
    "stdout_limit": STDOUT_LIMIT,
    "termination": TERMINATION,
    "tlapm_stdlib": {
        "Folds.tla": TLAPM_FOLDS_SHA256,
        "Functions.tla": TLAPM_FUNCTIONS_SHA256,
        "root": TLAPM_STDLIB,
    },
    "tools": [list(pair) for pair in TOOL_MAPPINGS],
}
PLAN_SHA256 = hashlib.sha256(_canonical_bytes(PLAN_DOCUMENT)).hexdigest()


@dataclass(frozen=True)
class FormalPlanInputs:
    """Dynamic source and TLAPM claims recovered inside the measured realm."""

    source_commit: str
    source_manifest_sha256: str
    tlapm_stdlib: str
    tlapm_functions_sha256: str
    tlapm_folds_sha256: str
    tool_mappings: Tuple[Tuple[str, str], ...]


def _validate_inputs(source: SourceIdentity, inputs: FormalPlanInputs) -> None:
    if not isinstance(inputs, FormalPlanInputs):
        raise ValueError("formal plan inputs have the wrong type")
    if COMMIT.fullmatch(inputs.source_commit) is None:
        raise ValueError("formal source commit is invalid")
    if SHA256.fullmatch(inputs.source_manifest_sha256) is None:
        raise ValueError("formal source manifest is invalid")
    if (
        inputs.source_commit != source.commit
        or inputs.source_manifest_sha256 != source.manifest_sha256
    ):
        raise ValueError("formal plan source claims differ from the sealed snapshot")
    if inputs.tool_mappings != TOOL_MAPPINGS:
        raise ValueError("formal tool mapping differs from the fixed plan")
    if (
        inputs.tlapm_functions_sha256 != TLAPM_FUNCTIONS_SHA256
        or inputs.tlapm_folds_sha256 != TLAPM_FOLDS_SHA256
    ):
        raise ValueError("TLAPM standard-library module identity differs")
    if (
        inputs.tlapm_stdlib != TLAPM_STDLIB
        or len(inputs.tlapm_stdlib.encode("utf-8")) > 1024
        or any(ord(character) < 0x20 for character in inputs.tlapm_stdlib)
        or str(PurePosixPath(inputs.tlapm_stdlib)) != inputs.tlapm_stdlib
    ):
        raise ValueError("TLAPM standard-library path differs from the exact plan")


def _resolved_environment(inputs: FormalPlanInputs) -> Tuple[Tuple[str, str], ...]:
    replacements = {
        "${SOURCE_COMMIT}": inputs.source_commit,
        "${SOURCE_MANIFEST_SHA256}": inputs.source_manifest_sha256,
        "${TLAPM_STDLIB}": inputs.tlapm_stdlib,
    }
    environment = tuple(
        (key, replacements.get(value, value)) for key, value in ENVIRONMENT_TEMPLATE
    )
    if tuple(sorted(environment)) != environment:
        raise ValueError("formal environment template is not in canonical key order")
    if len({key for key, _ in environment}) != len(environment):
        raise ValueError("formal environment template contains duplicate keys")
    return environment


def _decode_transcript(payload: bytes, *, label: str) -> str:
    if type(payload) is not bytes:
        raise ValueError(f"formal {label} is not immutable bytes")
    try:
        text = payload.decode("utf-8", errors="strict")
    except UnicodeDecodeError as error:
        raise ValueError(f"formal {label} is not UTF-8") from error
    if "\0" in text or "\r" in text:
        raise ValueError(f"formal {label} is not canonical text")
    return text


def _validate_artifact_path(relative: str) -> None:
    if (
        not relative
        or "\\" in relative
        or any(ord(character) < 0x20 or ord(character) == 0x7F for character in relative)
        or len(relative.encode("utf-8")) > 1024
    ):
        raise ValueError("formal artifact path is invalid")
    if unicodedata.normalize("NFC", relative) != relative:
        raise ValueError("formal artifact path is not NFC")
    path = PurePosixPath(relative)
    if (
        path.is_absolute()
        or str(path) != relative
        or len(path.parts) > 32
        or any(part in {"", ".", ".."} for part in path.parts)
    ):
        raise ValueError("formal artifact path is not canonical and relative")


def _artifact_evidence(artifacts: Sequence[ArtifactRecord]) -> Mapping[str, Any]:
    if not artifacts or len(artifacts) > MAX_ARTIFACT_RECORDS:
        raise ValueError("formal artifact inventory exceeds its record bound")
    records = []
    seen = set()
    total = 0
    for artifact in artifacts:
        _validate_artifact_path(artifact.relative_path)
        if artifact.relative_path in seen:
            raise ValueError("formal artifact inventory contains a duplicate path")
        seen.add(artifact.relative_path)
        if (
            artifact.kind != "file"
            or type(artifact.link_count) is not int
            or artifact.link_count != 1
            or artifact.executable is not False
            or type(artifact.bytes) is not int
            or artifact.bytes <= 0
            or artifact.bytes > MAX_SINGLE_ARTIFACT_BYTES
            or SHA256.fullmatch(artifact.sha256) is None
        ):
            raise ValueError("formal artifact is not a bounded singly linked file")
        total += artifact.bytes
        if total > MAX_ARTIFACT_BYTES:
            raise ValueError("formal artifact inventory exceeds its byte bound")
        records.append(
            {
                "bytes": artifact.bytes,
                "path": artifact.relative_path,
                "sha256": artifact.sha256,
            }
        )
    missing = set(REQUIRED_ARTIFACTS).difference(seen)
    if missing:
        raise ValueError("formal artifact inventory omits required evidence")
    records.sort(key=lambda item: item["path"])
    payload = _canonical_bytes({"records": records})
    return {
        "bytes": total,
        "files": len(records),
        "records": records,
        "sha256": hashlib.sha256(payload).hexdigest(),
    }


class SumeragiFormalPlan:
    """One fixed formal gate with no caller-selected arguments or environment."""

    name = PLAN_NAME
    corridor = CORRIDOR
    plan_sha256 = PLAN_SHA256

    def validate_identity(self) -> None:
        """Close the plan document and its public identity constants."""

        if (
            type(self) is not SumeragiFormalPlan
            or self.name != PLAN_NAME
            or self.corridor != CORRIDOR
            or self.plan_sha256 != PLAN_SHA256
            or hashlib.sha256(_canonical_bytes(PLAN_DOCUMENT)).hexdigest()
            != PLAN_SHA256
        ):
            raise ValueError("formal plan identity differs")

    def build_command(self, source: SourceIdentity, inputs: object) -> CommandSpec:
        """Resolve only source-bound placeholders in the immutable template."""

        if not isinstance(inputs, FormalPlanInputs):
            raise ValueError("formal plan input type differs")
        _validate_inputs(source, inputs)
        return CommandSpec(
            identifier=PLAN_NAME,
            argv=ARGV,
            cwd=CWD,
            environment=_resolved_environment(inputs),
            network=NETWORK,
            termination=TERMINATION,
            stdout_limit=STDOUT_LIMIT,
            stderr_limit=STDERR_LIMIT,
        )

    def validate_command(
        self,
        source: SourceIdentity,
        inputs: object,
        command: CommandSpec,
    ) -> None:
        """Independently close every command field against the fixed plan."""

        if not isinstance(inputs, FormalPlanInputs):
            raise ValueError("formal plan input type differs")
        expected = self.build_command(source, inputs)
        if type(command) is not CommandSpec or command != expected:
            raise ValueError("formal command differs from the immutable plan")

    def validate_result(
        self,
        result: HeldChildResult,
        artifacts: Sequence[ArtifactRecord],
    ) -> Mapping[str, Any]:
        """Require natural success, the final marker, and held formal evidence."""

        if (
            type(result.returncode) is not int
            or result.returncode != 0
            or result.naturally_exited is not True
        ):
            raise ValueError("formal child did not exit naturally with status zero")
        stdout = _decode_transcript(result.stdout.payload, label="stdout")
        stderr = _decode_transcript(result.stderr.payload, label="stderr")
        if stderr.count(FINAL_MARKER) != 0 or stdout.count(FINAL_MARKER) != 1:
            raise ValueError("formal success marker count differs")
        lines = [line for line in stdout.split("\n") if line]
        if not lines or lines[-1] != FINAL_MARKER:
            raise ValueError("formal success marker is not the final non-empty line")
        evidence = _artifact_evidence(artifacts)
        output = {
            "artifact_tree": evidence,
            "marker": FINAL_MARKER,
            "required_artifacts": list(REQUIRED_ARTIFACTS),
        }
        self.validate_output_mapping(output)
        return output

    def validate_output_mapping(self, output: Mapping[str, Any]) -> None:
        """Require the exact parser-produced evidence keys and value types."""

        if type(output) is not dict or set(output) != {
            "artifact_tree",
            "marker",
            "required_artifacts",
        }:
            raise ValueError("formal output mapping keys differ")
        if (
            type(output["marker"]) is not str
            or output["marker"] != FINAL_MARKER
            or type(output["required_artifacts"]) is not list
            or output["required_artifacts"] != list(REQUIRED_ARTIFACTS)
        ):
            raise ValueError("formal output marker or required inventory differs")
        tree = output["artifact_tree"]
        if type(tree) is not dict or set(tree) != {
            "bytes",
            "files",
            "records",
            "sha256",
        }:
            raise ValueError("formal artifact tree mapping differs")
        if (
            type(tree["bytes"]) is not int
            or tree["bytes"] <= 0
            or type(tree["files"]) is not int
            or tree["files"] <= 0
            or type(tree["records"]) is not list
            or tree["files"] != len(tree["records"])
            or type(tree["sha256"]) is not str
            or SHA256.fullmatch(tree["sha256"]) is None
        ):
            raise ValueError("formal artifact tree value types differ")
        total = 0
        previous = ""
        for record in tree["records"]:
            if type(record) is not dict or set(record) != {
                "bytes",
                "path",
                "sha256",
            }:
                raise ValueError("formal artifact evidence record differs")
            if (
                type(record["bytes"]) is not int
                or record["bytes"] <= 0
                or type(record["path"]) is not str
                or not record["path"]
                or record["path"] <= previous
                or type(record["sha256"]) is not str
                or SHA256.fullmatch(record["sha256"]) is None
            ):
                raise ValueError("formal artifact evidence value types differ")
            total += record["bytes"]
            previous = record["path"]
        if total != tree["bytes"]:
            raise ValueError("formal artifact evidence byte total differs")
        expected_sha256 = hashlib.sha256(
            _canonical_bytes({"records": tree["records"]})
        ).hexdigest()
        if tree["sha256"] != expected_sha256:
            raise ValueError("formal artifact evidence digest differs")


FORMAL_PLAN = SumeragiFormalPlan()

# TODO: Keep this plan unreachable from a public runner until the reviewed
# successor provisioning, fresh realm-entry, and terminal-receipt verifier exists.
