"""Pure custody state machine for a future exact-source worker.

This module deliberately has no process launcher and no public command-line
surface.  Its sole driver is test-only: a production caller must not exist
until an independently provisioned isolation authority can verify a successor
request plus fresh entry and terminal attestations from the disposable realm.
"""

from __future__ import annotations

import hashlib
import json
import re
import unicodedata
from dataclasses import dataclass
from pathlib import PurePosixPath
from types import MappingProxyType
from typing import Any, Callable, Iterable, Mapping, Optional, Protocol, Sequence, Tuple


SCHEMA = "iroha-authenticated-exact-source-execution-v1"
SCHEMA_VERSION = 1
RECEIPT_SCHEMA_VERSION = 1
SUCCESSOR_SCHEMA = "iroha-authenticated-exact-source-request-v2"
SUCCESSOR_SCHEMA_VERSION = 2
PREDECESSOR_SCHEMA_VERSION = 1
KERNEL_BLOCKER = "kernel_write_isolation_unavailable"
AUTHORITATIVE_PROVISION_KIND = "external-kernel-isolation-v2"
ACTIVITY_FLAGS = (
    "artifact_lookup_started",
    "cargo_fuzz_started",
    "cargo_started",
    "formal_started",
    "java_started",
    "network_started",
    "rustc_started",
    "rustup_started",
    "source_snapshot_created",
    "target_created",
    "tools_resolved",
    "transcript_created",
    "workload_started",
)
SUCCESS_BOUNDARIES = (
    "predecessor-validated",
    "q-held",
    "bundle-held",
    "provisioning-verified",
    "request-reserved",
    "realm-entered",
    "control-sealed",
    "source-sealed",
    "bundle-materialized",
    "cache-copied",
    "tools-bound",
    "entry-verified",
    "entry-reserved",
    "formal-gate:pre",
    "formal-gate:post",
    "formal-output-validated",
    "successor-consumed",
    "descendants-quiescent",
    "realm-disposed",
)
SHA256 = re.compile(r"[0-9a-f]{64}\Z")
COMMIT = re.compile(r"[0-9a-f]{40}\Z")
NONCE = re.compile(r"[A-Za-z0-9._:-]{16,256}\Z")
ENVIRONMENT_KEY = re.compile(r"[A-Z][A-Z0-9_]{0,127}\Z")
MAX_TRANSCRIPT_LIMIT = 1024 * 1024 * 1024
MAX_POST_RUN_ARTIFACT_RECORDS = 500_000
MAX_POST_RUN_ARTIFACT_BYTES = 64 * 1024 * 1024 * 1024
MAX_POST_RUN_ARTIFACT_METADATA_BYTES = 64 * 1024 * 1024
MAX_ARTIFACT_PATH_BYTES = 1024
MAX_ARTIFACT_PATH_PARTS = 32
MAX_ARTIFACT_LINK_COUNT = 1_000_000
ARTIFACT_KIND = re.compile(r"[a-z][a-z0-9._-]{0,63}\Z")


def _thaw_json(value: Any) -> Any:
    if isinstance(value, Mapping):
        result = {}
        for key, item in value.items():
            if type(key) is not str or key in result:
                raise ValueError("canonical JSON object keys must be unique strings")
            result[key] = _thaw_json(item)
        return result
    if isinstance(value, (list, tuple)):
        return [_thaw_json(item) for item in value]
    if value is None or type(value) in {bool, int, str}:
        return value
    raise ValueError("canonical JSON contains an unsupported value type")


def _canonical_bytes(document: Mapping[str, Any]) -> bytes:
    return (
        json.dumps(
            _thaw_json(document),
            allow_nan=False,
            ensure_ascii=True,
            separators=(",", ":"),
            sort_keys=True,
        )
        + "\n"
    ).encode("utf-8")


def _document_sha256(document: Mapping[str, Any]) -> str:
    return hashlib.sha256(_canonical_bytes(document)).hexdigest()


def _freeze_json(value: Any) -> Any:
    """Canonical-copy JSON data into recursively immutable containers."""

    payload = json.dumps(
        _thaw_json(value),
        allow_nan=False,
        ensure_ascii=True,
        separators=(",", ":"),
        sort_keys=True,
    )
    copied = json.loads(payload)

    def freeze(item: Any) -> Any:
        if isinstance(item, dict):
            return MappingProxyType({key: freeze(child) for key, child in item.items()})
        if isinstance(item, list):
            return tuple(freeze(child) for child in item)
        if item is None or type(item) in {bool, int, str}:
            return item
        raise ValueError("evidence contains a non-canonical JSON value")

    return freeze(copied)


def _require_sha256(value: str, *, label: str) -> None:
    if not isinstance(value, str) or SHA256.fullmatch(value) is None:
        raise ValueError(f"{label} is not a canonical SHA-256")


@dataclass(frozen=True)
class StableIdentity:
    """The bounded byte identity of one already-held regular input."""

    bytes: int
    sha256: str


@dataclass(frozen=True)
class SourceIdentity:
    """One complete clean source tree at an exact Git commit."""

    commit: str
    manifest_sha256: str
    files: int
    bytes: int


@dataclass(frozen=True)
class SuccessorAuthorization:
    """Closed v2 claims carried by a separately authenticated envelope."""

    schema: str
    schema_version: int
    status: str
    corridor: str
    predecessor_sha256: str
    qualification_sha256: str
    bundle_sha256: str
    control_commit: str
    control_manifest_sha256: str
    source_commit: str
    source_manifest_sha256: str
    plan_sha256: str
    provisioning_sha256: str
    request_nonce: str
    envelope: StableIdentity


@dataclass(frozen=True)
class ExactSourceRequest:
    """Held predecessor/Q/bundle identities and optional successor claims."""

    corridor: str
    predecessor_schema_version: int
    predecessor_status: str
    predecessor_blockers: Tuple[str, ...]
    predecessor_activity: Tuple[Tuple[str, bool], ...]
    predecessor: StableIdentity
    qualification: StableIdentity
    bundle: StableIdentity
    control: SourceIdentity
    source: SourceIdentity
    successor: Optional[SuccessorAuthorization]


@dataclass(frozen=True)
class ProvisionGrant:
    """Opaque result of external provisioning and signature verification."""

    authoritative: bool
    kind: str
    authorization_sha256: str
    provisioning_sha256: str
    request_nonce: str
    plan_sha256: str
    helper_sha256: str
    policy_sha256: str
    rootfs_sha256: str


@dataclass(frozen=True)
class CustodyCheckpoint:
    """A bounded immutable identity reported at one realm boundary."""

    label: str
    sha256: str
    bytes: int
    records: int
    files: int
    immutable: bool


@dataclass(frozen=True)
class EntryExpectation:
    """The exact request, command, and custody state an entry token must bind."""

    request_sha256: str
    plan_sha256: str
    command_sha256: str
    custody_sha256: str
    request_nonce: str


@dataclass(frozen=True)
class RunGrant:
    """Opaque authority to start exactly one fixed workload in one realm."""

    authoritative: bool
    entry_sha256: str
    request_nonce: str
    command_sha256: str


@dataclass(frozen=True)
class ExitGrant:
    """Verified terminal state for the complete descendant domain."""

    authoritative: bool
    entry_sha256: str
    terminal_sha256: str
    request_nonce: str
    post_run_sha256: str
    naturally_exited: bool
    descendants_quiescent: bool
    private_proc: bool
    helper_signals_sent: int


@dataclass(frozen=True)
class ExitExpectation:
    """Exact post-run custody that the terminal attestation must bind."""

    request_nonce: str
    entry_sha256: str
    result_sha256: str
    transcripts_sha256: str
    target_sha256: str
    artifact_inventory_sha256: str
    artifact_files: int
    artifact_bytes: int
    post_run_sha256: str


@dataclass(frozen=True)
class RequestReservationGrant:
    """Atomic pre-realm reservation of one nonce and complete request identity."""

    authoritative: bool
    request_nonce: str
    request_sha256: str
    authorization_sha256: str
    receipt_sha256: str


@dataclass(frozen=True)
class EntryReservationGrant:
    """Atomic pre-run binding of one entry to a held request reservation."""

    authoritative: bool
    request_nonce: str
    request_sha256: str
    entry_sha256: str
    request_reservation_sha256: str
    receipt_sha256: str


@dataclass(frozen=True)
class ConsumptionGrant:
    """Atomic terminal finalization of one held entry reservation."""

    authoritative: bool
    request_nonce: str
    entry_sha256: str
    terminal_sha256: str
    post_run_sha256: str
    entry_reservation_sha256: str
    receipt_sha256: str


@dataclass(frozen=True)
class HeldTranscript:
    """One fully retained bounded transcript and its stable identity."""

    payload: bytes
    bytes: int
    sha256: str


@dataclass(frozen=True)
class HeldChildResult:
    """Natural child result returned without any signal-based completion."""

    returncode: int
    stdout: HeldTranscript
    stderr: HeldTranscript
    naturally_exited: bool


@dataclass(frozen=True)
class ArtifactRecord:
    """One ordinary file in the bounded formal evidence inventory."""

    relative_path: str
    bytes: int
    sha256: str
    kind: str
    link_count: int
    executable: bool


@dataclass(frozen=True)
class CommandSpec:
    """One closed logical command; a realm may not accept caller additions."""

    identifier: str
    argv: Tuple[str, ...]
    cwd: str
    environment: Tuple[Tuple[str, str], ...]
    network: str
    termination: str
    stdout_limit: int
    stderr_limit: int


@dataclass(frozen=True)
class DisposalReceipt:
    """Descriptor-bound realm disposal or explicit quarantine result."""

    identity: StableIdentity
    disposed: bool
    quarantined: bool


@dataclass(frozen=True)
class Receipt:
    """One canonical hash-chained state transition."""

    schema_version: int
    sequence: int
    boundary: str
    previous_sha256: Optional[str]
    state: Mapping[str, Any]
    sha256: str


@dataclass(frozen=True)
class WorkerOutcome:
    """Execution-free test result or post-disposal evidence summary."""

    schema: str
    schema_version: int
    corridor: str
    status: str
    valid: bool
    blocker: Optional[str]
    error: Optional[str]
    receipts: Tuple[Receipt, ...]
    evidence: Mapping[str, Any]


class SuccessorAuthority(Protocol):
    """Verifier backed by an independently provisioned trust root."""

    def verify_provisioning(
        self,
        authorization: SuccessorAuthorization,
        request_sha256: str,
    ) -> ProvisionGrant:
        """Verify the signed successor and static provisioning identity."""

    def verify_entry(
        self,
        entry: StableIdentity,
        grant: ProvisionGrant,
        expected: EntryExpectation,
    ) -> RunGrant:
        """Verify a fresh token measured by the actual realm PID1."""

    def reserve_request_once(
        self,
        grant: ProvisionGrant,
        request_sha256: str,
    ) -> RequestReservationGrant:
        """Atomically reserve the nonce and request before realm construction."""

    def bind_entry_once(
        self,
        reservation: RequestReservationGrant,
        expected: EntryExpectation,
        entry: StableIdentity,
    ) -> EntryReservationGrant:
        """Atomically bind one entry before any workload child."""

    def verify_exit(
        self,
        terminal: StableIdentity,
        run_grant: RunGrant,
        result: HeldChildResult,
        expected: ExitExpectation,
    ) -> ExitGrant:
        """Verify natural exit and the complete descendant-domain closure."""

    def finalize_once(
        self,
        reservation: EntryReservationGrant,
        expected: ExitExpectation,
        terminal: StableIdentity,
    ) -> ConsumptionGrant:
        """Atomically consume a new terminal for the held reservation."""


class FixedPlan(Protocol):
    """Suite-specific pure plan consumed by the common custody engine."""

    name: str
    corridor: str
    plan_sha256: str

    def validate_identity(self) -> None:
        """Recompute and close the suite plan identity."""

    def build_command(self, source: SourceIdentity, inputs: object) -> CommandSpec:
        """Resolve the sole command from already-authenticated claims."""

    def validate_command(
        self,
        source: SourceIdentity,
        inputs: object,
        command: CommandSpec,
    ) -> None:
        """Independently reject any command or environment substitution."""

    def validate_result(
        self,
        result: HeldChildResult,
        artifacts: Sequence[ArtifactRecord],
    ) -> Mapping[str, Any]:
        """Validate the transcript marker and fixed evidence contract."""

    def validate_output_mapping(self, output: Mapping[str, Any]) -> None:
        """Close the exact suite evidence mapping keys and value types."""


class ExecutionRealm(Protocol):
    """Successor-only disposable realm; no implementation is shipped here."""

    def enter(
        self,
        grant: ProvisionGrant,
        request: ExactSourceRequest,
    ) -> CustodyCheckpoint:
        """Create the private realm after provisioning is authoritative."""

    def seal_control(self) -> CustodyCheckpoint:
        """Return the complete immutable control snapshot identity."""

    def seal_source(self) -> CustodyCheckpoint:
        """Return the complete immutable source snapshot identity."""

    def materialize_bundle(self) -> CustodyCheckpoint:
        """Return the reinspected read-only materialized bundle identity."""

    def copy_cargo_cache(self) -> CustodyCheckpoint:
        """Return the initial private Cargo cache copy identity."""

    def bind_tools(self) -> CustodyCheckpoint:
        """Return the immutable formal-tool and rootfs mapping identity."""

    def plan_inputs(self) -> object:
        """Return suite claims measured from the sealed realm inputs."""

    def issue_entry(self, expected: EntryExpectation) -> StableIdentity:
        """Return a fresh sealed entry token before any workload child."""

    def run(self, grant: RunGrant, command: CommandSpec) -> HeldChildResult:
        """Run the one fixed child and wait for its natural exit."""

    def checkpoint_transcripts(
        self, result: HeldChildResult
    ) -> CustodyCheckpoint:
        """Reauthenticate both retained transcripts after child exit."""

    def checkpoint_target(self) -> CustodyCheckpoint:
        """Return the bounded post-child target-tree identity."""

    def artifacts(self) -> Iterable[ArtifactRecord]:
        """Stream the held evidence inventory for bounded collection."""

    def terminal_attestation(self, result: HeldChildResult) -> StableIdentity:
        """Return the PID1/cgroup descendant-closure receipt."""

    def dispose(self, grant: ExitGrant) -> DisposalReceipt:
        """Dispose only after the terminal grant proves quiescence."""

    def quarantine(self, reason: str) -> DisposalReceipt:
        """Retain an uncertain realm without recursively deleting it."""


RealmFactory = Callable[[ProvisionGrant], ExecutionRealm]


def _stable_state(identity: StableIdentity) -> Mapping[str, Any]:
    return {"bytes": identity.bytes, "sha256": identity.sha256}


def _source_state(identity: SourceIdentity) -> Mapping[str, Any]:
    return {
        "bytes": identity.bytes,
        "commit": identity.commit,
        "files": identity.files,
        "manifest_sha256": identity.manifest_sha256,
    }


def _checkpoint_state(checkpoint: CustodyCheckpoint) -> Mapping[str, Any]:
    return {
        "bytes": checkpoint.bytes,
        "files": checkpoint.files,
        "immutable": checkpoint.immutable,
        "label": checkpoint.label,
        "records": checkpoint.records,
        "sha256": checkpoint.sha256,
    }


def _validate_stable(identity: StableIdentity, *, label: str) -> None:
    if type(identity.bytes) is not int or identity.bytes <= 0:
        raise ValueError(f"{label} byte count is invalid")
    _require_sha256(identity.sha256, label=f"{label} SHA-256")


def _validate_source(identity: SourceIdentity, *, label: str) -> None:
    if not isinstance(identity.commit, str) or COMMIT.fullmatch(identity.commit) is None:
        raise ValueError(f"{label} commit is invalid")
    _require_sha256(identity.manifest_sha256, label=f"{label} manifest")
    if (
        type(identity.files) is not int
        or identity.files <= 0
        or type(identity.bytes) is not int
        or identity.bytes <= 0
    ):
        raise ValueError(f"{label} complete source bounds are invalid")


def _validate_checkpoint(
    checkpoint: CustodyCheckpoint,
    *,
    label: str,
    immutable: bool,
) -> None:
    if checkpoint.label != label:
        raise ValueError(f"{label} custody label differs")
    _require_sha256(checkpoint.sha256, label=f"{label} custody")
    if (
        type(checkpoint.bytes) is not int
        or checkpoint.bytes < 0
        or type(checkpoint.records) is not int
        or checkpoint.records <= 0
        or type(checkpoint.files) is not int
        or checkpoint.files < 0
        or checkpoint.immutable is not immutable
    ):
        raise ValueError(f"{label} custody bounds differ")


def _validate_plan_identity(plan: FixedPlan) -> None:
    if (
        not isinstance(plan.name, str)
        or not plan.name
        or not isinstance(plan.corridor, str)
        or not plan.corridor
    ):
        raise ValueError("fixed plan name or corridor is invalid")
    _require_sha256(plan.plan_sha256, label="fixed plan")
    plan.validate_identity()


def _validate_predecessor(request: ExactSourceRequest, plan: FixedPlan) -> None:
    if request.corridor != plan.corridor:
        raise ValueError("request corridor differs from the fixed plan")
    expected_activity = tuple((name, False) for name in ACTIVITY_FLAGS)
    if (
        type(request.predecessor_schema_version) is not int
        or request.predecessor_schema_version != PREDECESSOR_SCHEMA_VERSION
        or request.predecessor_status != "blocked"
        or request.predecessor_blockers != (KERNEL_BLOCKER,)
        or request.predecessor_activity != expected_activity
        or any(
            not isinstance(item, tuple)
            or len(item) != 2
            or type(item[0]) is not str
            or type(item[1]) is not bool
            or item[1] is not False
            for item in request.predecessor_activity
        )
    ):
        raise ValueError("predecessor is not the exact execution-disabled v1 handoff")
    _validate_stable(request.predecessor, label="predecessor handoff")
    _validate_stable(request.qualification, label="external qualification")
    _validate_stable(request.bundle, label="qualified bundle")
    _validate_source(request.control, label="control source")
    _validate_source(request.source, label="workload source")


def _validate_successor(
    request: ExactSourceRequest,
    plan: FixedPlan,
) -> SuccessorAuthorization:
    authorization = request.successor
    if authorization is None:
        raise LookupError("successor-isolation-authorization-unavailable")
    if (
        authorization.schema != SUCCESSOR_SCHEMA
        or type(authorization.schema_version) is not int
        or authorization.schema_version != SUCCESSOR_SCHEMA_VERSION
        or authorization.status != "authorized"
        or authorization.corridor != request.corridor
    ):
        raise ValueError("successor authorization header differs")
    expected = (
        (authorization.predecessor_sha256, request.predecessor.sha256),
        (authorization.qualification_sha256, request.qualification.sha256),
        (authorization.bundle_sha256, request.bundle.sha256),
        (authorization.control_commit, request.control.commit),
        (authorization.control_manifest_sha256, request.control.manifest_sha256),
        (authorization.source_commit, request.source.commit),
        (authorization.source_manifest_sha256, request.source.manifest_sha256),
        (authorization.plan_sha256, plan.plan_sha256),
    )
    if any(observed != claimed for observed, claimed in expected):
        raise ValueError("successor authorization binding differs")
    _require_sha256(authorization.provisioning_sha256, label="provisioning identity")
    if NONCE.fullmatch(authorization.request_nonce) is None:
        raise ValueError("successor request nonce is invalid")
    _validate_stable(authorization.envelope, label="successor envelope")
    return authorization


def _request_sha256(request: ExactSourceRequest) -> str:
    authorization = request.successor
    assert authorization is not None
    return _document_sha256(
        {
            "bundle": _stable_state(request.bundle),
            "control": _source_state(request.control),
            "corridor": request.corridor,
            "predecessor": _stable_state(request.predecessor),
            "qualification": _stable_state(request.qualification),
            "source": _source_state(request.source),
            "successor": {
                "envelope": _stable_state(authorization.envelope),
                "plan_sha256": authorization.plan_sha256,
                "provisioning_sha256": authorization.provisioning_sha256,
                "request_nonce": authorization.request_nonce,
                "schema": authorization.schema,
                "schema_version": authorization.schema_version,
            },
        }
    )


def _validate_provision(
    grant: ProvisionGrant,
    authorization: SuccessorAuthorization,
) -> None:
    if (
        grant.authoritative is not True
        or grant.kind != AUTHORITATIVE_PROVISION_KIND
        or grant.authorization_sha256 != authorization.envelope.sha256
        or grant.provisioning_sha256 != authorization.provisioning_sha256
        or grant.request_nonce != authorization.request_nonce
        or grant.plan_sha256 != authorization.plan_sha256
    ):
        raise ValueError("successor provisioning grant is not authoritative")
    for label, digest in (
        ("helper", grant.helper_sha256),
        ("policy", grant.policy_sha256),
        ("rootfs", grant.rootfs_sha256),
    ):
        _require_sha256(digest, label=f"{label} identity")


def _command_state(command: CommandSpec) -> Mapping[str, Any]:
    return {
        "argv": list(command.argv),
        "cwd": command.cwd,
        "environment": [[key, value] for key, value in command.environment],
        "identifier": command.identifier,
        "network": command.network,
        "stderr_limit": command.stderr_limit,
        "stdout_limit": command.stdout_limit,
        "termination": command.termination,
    }


def _canonical_absolute(value: str) -> bool:
    if (
        not value.startswith("/")
        or value == "/"
        or "//" in value
        or len(value.encode("utf-8")) > 4096
        or any(ord(character) < 0x20 or ord(character) == 0x7F for character in value)
    ):
        return False
    return all(part not in {"", ".", ".."} for part in value.split("/")[1:])


def _validate_command_spec(command: CommandSpec) -> None:
    if not isinstance(command, CommandSpec):
        raise ValueError("fixed plan returned the wrong command type")
    if (
        not isinstance(command.identifier, str)
        or not command.identifier
        or len(command.identifier.encode("utf-8")) > 256
        or any(
            ord(character) < 0x20 or ord(character) == 0x7F
            for character in command.identifier
        )
        or type(command.argv) is not tuple
        or not command.argv
        or any(
            type(argument) is not str
            or not argument
            or "\0" in argument
            or "\r" in argument
            or "\n" in argument
            for argument in command.argv
        )
        or not _canonical_absolute(command.argv[0])
        or type(command.cwd) is not str
        or not _canonical_absolute(command.cwd)
        or command.network != "none"
        or command.termination != "natural-exit-only"
        or type(command.stdout_limit) is not int
        or not 0 < command.stdout_limit <= MAX_TRANSCRIPT_LIMIT
        or type(command.stderr_limit) is not int
        or not 0 < command.stderr_limit <= MAX_TRANSCRIPT_LIMIT
    ):
        raise ValueError("fixed command structure is invalid")
    environment = command.environment
    if type(environment) is not tuple or tuple(sorted(environment)) != environment:
        raise ValueError("fixed command environment is not a sorted tuple")
    keys = set()
    for item in environment:
        if (
            type(item) is not tuple
            or len(item) != 2
            or type(item[0]) is not str
            or ENVIRONMENT_KEY.fullmatch(item[0]) is None
            or item[0] in keys
            or type(item[1]) is not str
            or "\0" in item[1]
            or "\r" in item[1]
            or "\n" in item[1]
        ):
            raise ValueError("fixed command environment entry is invalid")
        keys.add(item[0])


def _append_receipt(
    receipts: list[Receipt],
    boundary: str,
    state: Mapping[str, Any],
) -> None:
    previous = receipts[-1].sha256 if receipts else None
    frozen_state = _freeze_json(state)
    document = {
        "boundary": boundary,
        "previous_sha256": previous,
        "schema_version": RECEIPT_SCHEMA_VERSION,
        "sequence": len(receipts),
        "state": frozen_state,
    }
    receipts.append(
        Receipt(
            schema_version=RECEIPT_SCHEMA_VERSION,
            sequence=len(receipts),
            boundary=boundary,
            previous_sha256=previous,
            state=frozen_state,
            sha256=_document_sha256(document),
        )
    )


def _custody_sha256(checkpoints: Sequence[CustodyCheckpoint]) -> str:
    return _document_sha256(
        {"checkpoints": [_checkpoint_state(checkpoint) for checkpoint in checkpoints]}
    )


def _transcript_checkpoint(result: HeldChildResult) -> CustodyCheckpoint:
    state = {
        "stderr": _stable_state(
            StableIdentity(result.stderr.bytes, result.stderr.sha256)
        ),
        "stdout": _stable_state(
            StableIdentity(result.stdout.bytes, result.stdout.sha256)
        ),
    }
    return CustodyCheckpoint(
        label="transcripts",
        sha256=_document_sha256(state),
        bytes=result.stdout.bytes + result.stderr.bytes,
        records=2,
        files=2,
        immutable=True,
    )


def _validate_artifact_path(relative_path: str) -> int:
    if type(relative_path) is not str:
        raise ValueError("artifact inventory path type differs")
    encoded = relative_path.encode("utf-8")
    if (
        not relative_path
        or len(encoded) > MAX_ARTIFACT_PATH_BYTES
        or "\\" in relative_path
        or unicodedata.normalize("NFC", relative_path) != relative_path
        or any(unicodedata.category(character).startswith("C") for character in relative_path)
    ):
        raise ValueError("artifact inventory path bound differs")
    path = PurePosixPath(relative_path)
    if (
        path.is_absolute()
        or str(path) != relative_path
        or len(path.parts) > MAX_ARTIFACT_PATH_PARTS
        or any(part in {"", ".", ".."} for part in path.parts)
    ):
        raise ValueError("artifact inventory path is not canonical and relative")
    return len(encoded)


def _artifact_inventory(
    source: Iterable[ArtifactRecord],
) -> Tuple[Tuple[ArtifactRecord, ...], Mapping[str, Any], CustodyCheckpoint]:
    artifacts = []
    records = []
    seen = set()
    total = 0
    metadata_bytes = 0
    for index, artifact in enumerate(source):
        if index >= MAX_POST_RUN_ARTIFACT_RECORDS:
            raise ValueError("artifact inventory record bound differs")
        if (
            type(artifact) is not ArtifactRecord
            or type(artifact.bytes) is not int
            or artifact.bytes < 0
            or type(artifact.sha256) is not str
            or SHA256.fullmatch(artifact.sha256) is None
            or type(artifact.kind) is not str
            or ARTIFACT_KIND.fullmatch(artifact.kind) is None
            or type(artifact.link_count) is not int
            or artifact.link_count <= 0
            or artifact.link_count > MAX_ARTIFACT_LINK_COUNT
            or type(artifact.executable) is not bool
        ):
            raise ValueError("artifact inventory record type differs")
        path_bytes = _validate_artifact_path(artifact.relative_path)
        if artifact.relative_path in seen:
            raise ValueError("artifact inventory path is duplicated")
        seen.add(artifact.relative_path)
        metadata_bytes += path_bytes + len(artifact.kind.encode("ascii"))
        if metadata_bytes > MAX_POST_RUN_ARTIFACT_METADATA_BYTES:
            raise ValueError("artifact inventory metadata bound differs")
        total += artifact.bytes
        if total > MAX_POST_RUN_ARTIFACT_BYTES:
            raise ValueError("artifact inventory byte bound differs")
        artifacts.append(artifact)
        records.append(
            {
                "bytes": artifact.bytes,
                "executable": artifact.executable,
                "kind": artifact.kind,
                "link_count": artifact.link_count,
                "path": artifact.relative_path,
                "sha256": artifact.sha256,
            }
        )
    if not artifacts:
        raise ValueError("artifact inventory record bound differs")
    records.sort(key=lambda item: item["path"])
    state = {
        "bytes": total,
        "files": len(records),
        "metadata_bytes": metadata_bytes,
        "records": records,
    }
    digest = _document_sha256(state)
    checkpoint = CustodyCheckpoint(
        label="target",
        sha256=digest,
        bytes=total,
        records=len(records),
        files=len(records),
        immutable=True,
    )
    return tuple(artifacts), state, checkpoint


def _child_result_sha256(result: HeldChildResult) -> str:
    return _document_sha256(
        {
            "naturally_exited": result.naturally_exited,
            "returncode": result.returncode,
            "stderr": _stable_state(
                StableIdentity(result.stderr.bytes, result.stderr.sha256)
            ),
            "stdout": _stable_state(
                StableIdentity(result.stdout.bytes, result.stdout.sha256)
            ),
        }
    )


def _exit_expectation(
    authorization: SuccessorAuthorization,
    run_grant: RunGrant,
    result: HeldChildResult,
    transcripts: CustodyCheckpoint,
    target: CustodyCheckpoint,
    artifact_state: Mapping[str, Any],
) -> ExitExpectation:
    state = {
        "artifact_bytes": artifact_state["bytes"],
        "artifact_files": artifact_state["files"],
        "artifact_inventory_sha256": target.sha256,
        "entry_sha256": run_grant.entry_sha256,
        "request_nonce": authorization.request_nonce,
        "result_sha256": _child_result_sha256(result),
        "target_sha256": target.sha256,
        "transcripts_sha256": transcripts.sha256,
    }
    return ExitExpectation(
        request_nonce=authorization.request_nonce,
        entry_sha256=run_grant.entry_sha256,
        result_sha256=state["result_sha256"],
        transcripts_sha256=transcripts.sha256,
        target_sha256=target.sha256,
        artifact_inventory_sha256=target.sha256,
        artifact_files=artifact_state["files"],
        artifact_bytes=artifact_state["bytes"],
        post_run_sha256=_document_sha256(state),
    )


def _validate_transcript(
    transcript: HeldTranscript,
    *,
    label: str,
    limit: int,
) -> None:
    if (
        type(transcript.payload) is not bytes
        or
        type(transcript.bytes) is not int
        or transcript.bytes < 0
        or transcript.bytes > limit
        or transcript.bytes != len(transcript.payload)
    ):
        raise ValueError(f"{label} transcript bounds differ")
    _require_sha256(transcript.sha256, label=f"{label} transcript")
    if hashlib.sha256(transcript.payload).hexdigest() != transcript.sha256:
        raise ValueError(f"{label} transcript digest differs")


def _validate_run_grant(
    grant: RunGrant,
    expected: EntryExpectation,
    entry: StableIdentity,
) -> None:
    if (
        grant.authoritative is not True
        or grant.entry_sha256 != entry.sha256
        or grant.request_nonce != expected.request_nonce
        or grant.command_sha256 != expected.command_sha256
    ):
        raise ValueError("runtime entry grant is not authoritative")


def _validate_request_reservation(
    reservation: RequestReservationGrant,
    provision: ProvisionGrant,
    request_sha256: str,
) -> None:
    if (
        type(reservation) is not RequestReservationGrant
        or reservation.authoritative is not True
        or reservation.request_nonce != provision.request_nonce
        or reservation.request_sha256 != request_sha256
        or reservation.authorization_sha256 != provision.authorization_sha256
    ):
        raise ValueError("successor request was not atomically reserved")
    _require_sha256(
        reservation.receipt_sha256,
        label="successor request reservation receipt",
    )


def _validate_entry_reservation(
    grant: EntryReservationGrant,
    request_reservation: RequestReservationGrant,
    expected: EntryExpectation,
    entry: StableIdentity,
) -> None:
    if (
        type(grant) is not EntryReservationGrant
        or grant.authoritative is not True
        or grant.request_nonce != expected.request_nonce
        or grant.request_sha256 != expected.request_sha256
        or grant.entry_sha256 != entry.sha256
        or grant.request_reservation_sha256
        != request_reservation.receipt_sha256
    ):
        raise ValueError("successor entry was not atomically bound")
    _require_sha256(grant.receipt_sha256, label="successor entry reservation receipt")


def _validate_exit_grant(
    grant: ExitGrant,
    terminal: StableIdentity,
    run_grant: RunGrant,
    expected: ExitExpectation,
) -> None:
    if (
        grant.authoritative is not True
        or grant.entry_sha256 != run_grant.entry_sha256
        or grant.terminal_sha256 != terminal.sha256
        or grant.request_nonce != expected.request_nonce
        or grant.post_run_sha256 != expected.post_run_sha256
        or grant.naturally_exited is not True
        or grant.descendants_quiescent is not True
        or grant.private_proc is not True
        or type(grant.helper_signals_sent) is not int
        or grant.helper_signals_sent != 0
    ):
        raise ValueError("terminal descendant state is not authoritative and quiescent")


def _validate_consumption(
    grant: ConsumptionGrant,
    reservation: EntryReservationGrant,
    expected: ExitExpectation,
    terminal: StableIdentity,
) -> None:
    if (
        type(grant) is not ConsumptionGrant
        or grant.authoritative is not True
        or grant.request_nonce != expected.request_nonce
        or grant.entry_sha256 != expected.entry_sha256
        or grant.terminal_sha256 != terminal.sha256
        or grant.post_run_sha256 != expected.post_run_sha256
        or grant.entry_reservation_sha256 != reservation.receipt_sha256
    ):
        raise ValueError("successor terminal was not atomically consumed")
    _require_sha256(grant.receipt_sha256, label="successor consumption receipt")


def _blocked(corridor: str, reason: str) -> WorkerOutcome:
    return WorkerOutcome(
        schema=SCHEMA,
        schema_version=SCHEMA_VERSION,
        corridor=corridor,
        status="blocked",
        valid=False,
        blocker=reason,
        error=None,
        receipts=(),
        evidence=_freeze_json({}),
    )


def _invalid(corridor: str, reason: str, receipts: Sequence[Receipt]) -> WorkerOutcome:
    return WorkerOutcome(
        schema=SCHEMA,
        schema_version=SCHEMA_VERSION,
        corridor=corridor,
        status="invalid",
        valid=False,
        blocker=None,
        error=reason,
        receipts=tuple(receipts),
        evidence=_freeze_json({}),
    )


def _drive_for_test(
    *,
    request: ExactSourceRequest,
    plan: FixedPlan,
    authority: Optional[SuccessorAuthority],
    realm_factory: Optional[RealmFactory],
) -> WorkerOutcome:
    """Exercise the successor-only state machine with fake collaborators.

    This is intentionally not a production entry point.  It performs no file,
    process, signal, namespace, or transport operation itself.
    """

    try:
        _validate_plan_identity(plan)
    except Exception:
        return _invalid(request.corridor, "plan-identity-invalid", ())
    try:
        _validate_predecessor(request, plan)
    except (TypeError, ValueError):
        return _invalid(request.corridor, "predecessor-invalid", ())
    try:
        authorization = _validate_successor(request, plan)
    except LookupError as error:
        return _blocked(request.corridor, str(error))
    except (TypeError, ValueError):
        return _invalid(request.corridor, "successor-binding-invalid", ())
    if authority is None or realm_factory is None:
        return _blocked(request.corridor, "successor-isolation-authority-unavailable")

    request_sha256 = _request_sha256(request)
    try:
        provision = authority.verify_provisioning(authorization, request_sha256)
        _validate_provision(provision, authorization)
    except Exception:
        return _blocked(request.corridor, "successor-provisioning-not-authoritative")
    try:
        request_reservation = authority.reserve_request_once(
            provision,
            request_sha256,
        )
        _validate_request_reservation(
            request_reservation,
            provision,
            request_sha256,
        )
    except Exception:
        return _invalid(request.corridor, "successor-replay-detected", ())

    receipts: list[Receipt] = []
    _append_receipt(
        receipts,
        "predecessor-validated",
        {"handoff": _stable_state(request.predecessor)},
    )
    _append_receipt(
        receipts,
        "q-held",
        {"qualification": _stable_state(request.qualification)},
    )
    _append_receipt(
        receipts,
        "bundle-held",
        {"bundle": _stable_state(request.bundle)},
    )
    _append_receipt(
        receipts,
        "provisioning-verified",
        {
            "authorization_sha256": provision.authorization_sha256,
            "helper_sha256": provision.helper_sha256,
            "policy_sha256": provision.policy_sha256,
            "rootfs_sha256": provision.rootfs_sha256,
        },
    )
    _append_receipt(
        receipts,
        "request-reserved",
        {
            "authorization_sha256": request_reservation.authorization_sha256,
            "receipt_sha256": request_reservation.receipt_sha256,
            "request_nonce": request_reservation.request_nonce,
            "request_sha256": request_reservation.request_sha256,
        },
    )

    try:
        realm = realm_factory(provision)
    except Exception:
        return _invalid(request.corridor, "realm-construction-failed", receipts)

    try:
        entered = realm.enter(provision, request)
        _validate_checkpoint(entered, label="realm", immutable=True)
        _append_receipt(receipts, "realm-entered", _checkpoint_state(entered))

        control = realm.seal_control()
        _validate_checkpoint(control, label="control", immutable=True)
        if (
            control.sha256 != request.control.manifest_sha256
            or control.files != request.control.files
            or control.bytes != request.control.bytes
        ):
            raise ValueError("complete control snapshot differs from the handoff")
        _append_receipt(receipts, "control-sealed", _checkpoint_state(control))

        source = realm.seal_source()
        _validate_checkpoint(source, label="source", immutable=True)
        if (
            source.sha256 != request.source.manifest_sha256
            or source.files != request.source.files
            or source.bytes != request.source.bytes
        ):
            raise ValueError("complete source snapshot differs from the handoff")
        _append_receipt(receipts, "source-sealed", _checkpoint_state(source))

        materialized = realm.materialize_bundle()
        _validate_checkpoint(materialized, label="materialized-input", immutable=True)
        if (
            materialized.sha256 != request.bundle.sha256
            or materialized.bytes != request.bundle.bytes
        ):
            raise ValueError("materialized bundle differs from the held bundle")
        _append_receipt(
            receipts, "bundle-materialized", _checkpoint_state(materialized)
        )

        cache = realm.copy_cargo_cache()
        _validate_checkpoint(cache, label="cargo-cache", immutable=False)
        _append_receipt(receipts, "cache-copied", _checkpoint_state(cache))

        tools = realm.bind_tools()
        _validate_checkpoint(tools, label="tools", immutable=True)
        _append_receipt(receipts, "tools-bound", _checkpoint_state(tools))

        plan_inputs = realm.plan_inputs()
        command = plan.build_command(request.source, plan_inputs)
        _validate_command_spec(command)
        plan.validate_command(request.source, plan_inputs, command)
        if command.identifier != plan.name:
            raise ValueError("fixed command identifier differs from the plan")
        command_sha256 = _document_sha256(_command_state(command))
        expected_entry = EntryExpectation(
            request_sha256=request_sha256,
            plan_sha256=plan.plan_sha256,
            command_sha256=command_sha256,
            custody_sha256=_custody_sha256(
                (entered, control, source, materialized, cache, tools)
            ),
            request_nonce=authorization.request_nonce,
        )
        entry = realm.issue_entry(expected_entry)
        _validate_stable(entry, label="runtime entry token")
        run_grant = authority.verify_entry(entry, provision, expected_entry)
        _validate_run_grant(run_grant, expected_entry, entry)
        _append_receipt(
            receipts,
            "entry-verified",
            {
                "command_sha256": command_sha256,
                "custody_sha256": expected_entry.custody_sha256,
                "entry_sha256": entry.sha256,
                "request_sha256": request_sha256,
            },
        )
    except Exception:
        try:
            realm.quarantine("realm-preparation-invalid")
        except Exception:
            pass
        return _invalid(request.corridor, "realm-preparation-invalid", receipts)

    try:
        entry_reservation = authority.bind_entry_once(
            request_reservation,
            expected_entry,
            entry,
        )
        _validate_entry_reservation(
            entry_reservation,
            request_reservation,
            expected_entry,
            entry,
        )
        _append_receipt(
            receipts,
            "entry-reserved",
            {
                "entry_sha256": entry.sha256,
                "receipt_sha256": entry_reservation.receipt_sha256,
                "request_reservation_sha256": (
                    entry_reservation.request_reservation_sha256
                ),
                "request_nonce": expected_entry.request_nonce,
            },
        )
        _append_receipt(
            receipts,
            "formal-gate:pre",
            {
                "argv": list(command.argv),
                "environment_sha256": _document_sha256(
                    {"environment": [list(pair) for pair in command.environment]}
                ),
                "network": command.network,
            },
        )
    except Exception:
        try:
            realm.quarantine("successor-replay-detected")
        except Exception:
            pass
        return _invalid(request.corridor, "successor-replay-detected", receipts)

    try:
        result = realm.run(run_grant, command)
    except Exception:
        try:
            realm.quarantine("workload-result-unavailable")
        except Exception:
            pass
        return _invalid(request.corridor, "workload-result-unavailable", receipts)

    try:
        if (
            not isinstance(result, HeldChildResult)
            or type(result.returncode) is not int
            or type(result.naturally_exited) is not bool
        ):
            raise ValueError("child result type differs")
        _validate_transcript(result.stdout, label="stdout", limit=command.stdout_limit)
        _validate_transcript(result.stderr, label="stderr", limit=command.stderr_limit)
        expected_transcripts = _transcript_checkpoint(result)
        transcripts = realm.checkpoint_transcripts(result)
        _validate_checkpoint(transcripts, label="transcripts", immutable=True)
        artifacts, artifact_state, expected_target = _artifact_inventory(
            realm.artifacts()
        )
        target = realm.checkpoint_target()
        _validate_checkpoint(target, label="target", immutable=True)
        workload_error = (
            transcripts != expected_transcripts or target != expected_target
        )
        if workload_error:
            raise ValueError("post-run custody differs from exact child outputs")
        _append_receipt(
            receipts,
            "formal-gate:post",
            {
                "returncode": result.returncode,
                "stderr": _stable_state(
                    StableIdentity(result.stderr.bytes, result.stderr.sha256)
                ),
                "stdout": _stable_state(
                    StableIdentity(result.stdout.bytes, result.stdout.sha256)
                ),
                "target": _checkpoint_state(target),
                "transcripts": _checkpoint_state(transcripts),
            },
        )
    except Exception:
        try:
            realm.quarantine("post-run-custody-invalid")
        except Exception:
            pass
        return _invalid(request.corridor, "post-run-custody-invalid", receipts)

    output: Optional[Mapping[str, Any]] = None
    output_error = False
    try:
        output = plan.validate_result(result, artifacts)
        if not isinstance(output, Mapping):
            raise ValueError("formal output is not a mapping")
        plan.validate_output_mapping(output)
        _append_receipt(receipts, "formal-output-validated", output)
    except Exception:
        output_error = True

    try:
        expected_exit = _exit_expectation(
            authorization,
            run_grant,
            result,
            transcripts,
            target,
            artifact_state,
        )
        terminal = realm.terminal_attestation(result)
        _validate_stable(terminal, label="terminal receipt")
        exit_grant = authority.verify_exit(
            terminal,
            run_grant,
            result,
            expected_exit,
        )
        _validate_exit_grant(exit_grant, terminal, run_grant, expected_exit)
    except Exception:
        try:
            realm.quarantine("terminal-state-uncertain")
        except Exception:
            pass
        return _invalid(request.corridor, "terminal-state-uncertain", receipts)

    try:
        consumption = authority.finalize_once(
            entry_reservation,
            expected_exit,
            terminal,
        )
        _validate_consumption(
            consumption,
            entry_reservation,
            expected_exit,
            terminal,
        )
        _append_receipt(
            receipts,
            "successor-consumed",
            {
                "post_run_sha256": expected_exit.post_run_sha256,
                "receipt_sha256": consumption.receipt_sha256,
                "entry_reservation_sha256": entry_reservation.receipt_sha256,
            },
        )
        _append_receipt(
            receipts,
            "descendants-quiescent",
            {
                "descendants_quiescent": True,
                "helper_signals_sent": 0,
                "private_proc": True,
                "post_run_sha256": expected_exit.post_run_sha256,
                "terminal_sha256": terminal.sha256,
            },
        )
    except Exception:
        try:
            realm.quarantine("successor-replay-detected")
        except Exception:
            pass
        return _invalid(request.corridor, "successor-replay-detected", receipts)

    try:
        disposal = realm.dispose(exit_grant)
        _validate_stable(disposal.identity, label="disposal receipt")
        if disposal.disposed is not True or disposal.quarantined is not False:
            raise ValueError("realm was not disposed")
        _append_receipt(
            receipts,
            "realm-disposed",
            {
                "disposed": True,
                "quarantined": False,
                "receipt": _stable_state(disposal.identity),
            },
        )
    except Exception:
        try:
            realm.quarantine("realm-disposal-invalid")
        except Exception:
            pass
        return _invalid(request.corridor, "realm-disposal-invalid", receipts)

    if output_error or output is None:
        return _invalid(request.corridor, "formal-output-invalid", receipts)
    if tuple(receipt.boundary for receipt in receipts) != SUCCESS_BOUNDARIES:
        return _invalid(request.corridor, "receipt-order-invalid", receipts)

    evidence = {
        "bundle": _stable_state(request.bundle),
        "child": {
            "returncode": result.returncode,
            "stderr": _stable_state(StableIdentity(result.stderr.bytes, result.stderr.sha256)),
            "stdout": _stable_state(StableIdentity(result.stdout.bytes, result.stdout.sha256)),
        },
        "command": {
            "argv": list(command.argv),
            "cwd": command.cwd,
            "environment_key_names": [key for key, _ in command.environment],
            "environment_sha256": _document_sha256(
                {"environment": [list(pair) for pair in command.environment]}
            ),
            "network": command.network,
        },
        "control": _source_state(request.control),
        "formal": output,
        "plan": {"name": plan.name, "sha256": plan.plan_sha256},
        "post_run": {
            "artifact_bytes": expected_exit.artifact_bytes,
            "artifact_files": expected_exit.artifact_files,
            "artifact_inventory_sha256": expected_exit.artifact_inventory_sha256,
            "result_sha256": expected_exit.result_sha256,
            "target": _checkpoint_state(target),
            "transcripts": _checkpoint_state(transcripts),
        },
        "predecessor_handoff": _stable_state(request.predecessor),
        "qualification": _stable_state(request.qualification),
        "receipt_chain": {
            "count": len(receipts),
            "final_sha256": receipts[-1].sha256,
        },
        "quiescence": {
            "descendants_quiescent": True,
            "helper_signals_sent": 0,
            "private_proc": True,
        },
        "disposal": {
            "disposed": True,
            "quarantined": False,
            "receipt": _stable_state(disposal.identity),
        },
        "source": _source_state(request.source),
        "successor": {
            "entry_sha256": run_grant.entry_sha256,
            "policy_sha256": provision.policy_sha256,
            "post_run_sha256": expected_exit.post_run_sha256,
            "provisioning_sha256": provision.provisioning_sha256,
            "rootfs_sha256": provision.rootfs_sha256,
            "session": authorization.request_nonce,
            "terminal_sha256": terminal.sha256,
            "consumption_sha256": consumption.receipt_sha256,
            "entry_reservation_sha256": entry_reservation.receipt_sha256,
            "request_reservation_sha256": request_reservation.receipt_sha256,
        },
    }
    return WorkerOutcome(
        schema=SCHEMA,
        schema_version=SCHEMA_VERSION,
        corridor=request.corridor,
        status="passed",
        valid=True,
        blocker=None,
        error=None,
        receipts=tuple(receipts),
        evidence=_freeze_json(evidence),
    )


# TODO: Add no production caller until an independently installed isolation
# authority can issue and verify the successor provisioning and runtime receipts.
