"""Fake-only tests for the successor-gated exact-source custody engine."""

from __future__ import annotations

import hashlib
import json
from dataclasses import replace
from pathlib import Path
import sys
from typing import Any, Mapping, Optional, Sequence, Tuple

import pytest


ROOT = Path(__file__).resolve().parents[2]
SCRIPTS = ROOT / "scripts"
if str(SCRIPTS) not in sys.path:
    sys.path.insert(0, str(SCRIPTS))

import authenticated_exact_source_worker as worker


def _digest(label: str) -> str:
    return hashlib.sha256(label.encode("utf-8")).hexdigest()


def _stable(label: str, size: int = 10) -> worker.StableIdentity:
    return worker.StableIdentity(bytes=size, sha256=_digest(label))


def _transcript(payload: bytes) -> worker.HeldTranscript:
    return worker.HeldTranscript(
        payload=payload,
        bytes=len(payload),
        sha256=hashlib.sha256(payload).hexdigest(),
    )


class FakePlan:
    """One tiny fixed plan that never resolves a real command."""

    name = "fake-formal-plan"
    corridor = "sumeragi-formal"
    plan_sha256 = _digest("fake-plan")

    def validate_identity(self) -> None:
        assert self.name == "fake-formal-plan"
        assert self.corridor == "sumeragi-formal"
        assert self.plan_sha256 == _digest("fake-plan")

    def build_command(
        self,
        source: worker.SourceIdentity,
        inputs: object,
    ) -> worker.CommandSpec:
        assert source.commit == "2" * 40
        assert inputs == {"fixed": "claims"}
        return worker.CommandSpec(
            identifier=self.name,
            argv=("/fake/rootfs/tool", "fixed-mode"),
            cwd="/work/source",
            environment=(("FIXED", "1"),),
            network="none",
            termination="natural-exit-only",
            stdout_limit=1024,
            stderr_limit=1024,
        )

    def validate_command(
        self,
        source: worker.SourceIdentity,
        inputs: object,
        command: worker.CommandSpec,
    ) -> None:
        assert command == self.build_command(source, inputs)

    def validate_result(
        self,
        result: worker.HeldChildResult,
        artifacts: Sequence[worker.ArtifactRecord],
    ) -> Mapping[str, Any]:
        if result.returncode != 0 or result.stdout.payload != b"passed\n":
            raise ValueError("fake formal result differs")
        if [item.relative_path for item in artifacts] != ["evidence.json"]:
            raise ValueError("fake artifact differs")
        return {"marker": "passed", "artifact_sha256": artifacts[0].sha256}

    def validate_output_mapping(self, output: Mapping[str, Any]) -> None:
        if type(output) is not dict or set(output) != {
            "artifact_sha256",
            "marker",
        }:
            raise ValueError("fake output mapping differs")
        if output["marker"] != "passed" or output["artifact_sha256"] != _digest(
            "evidence"
        ):
            raise ValueError("fake output value differs")


PLAN = FakePlan()


class BadIdentityPlan(FakePlan):
    """Plan whose independently recomputed identity fails closed."""

    def validate_identity(self) -> None:
        raise ValueError("fake plan identity differs")


class BadCommandPlan(FakePlan):
    """Plan attempting to smuggle a bool through an integer limit."""

    def build_command(
        self,
        source: worker.SourceIdentity,
        inputs: object,
    ) -> worker.CommandSpec:
        return replace(super().build_command(source, inputs), stdout_limit=True)


class BadOutputPlan(FakePlan):
    """Plan parser returning one unreserved output field."""

    def validate_result(
        self,
        result: worker.HeldChildResult,
        artifacts: Sequence[worker.ArtifactRecord],
    ) -> Mapping[str, Any]:
        output = dict(super().validate_result(result, artifacts))
        output["extra"] = "unreserved"
        return output


def _request(*, successor: bool = True) -> worker.ExactSourceRequest:
    predecessor = _stable("predecessor", 100)
    qualification = _stable("qualification", 200)
    bundle = _stable("bundle", 300)
    control = worker.SourceIdentity(
        commit="1" * 40,
        manifest_sha256=_digest("control"),
        files=20,
        bytes=2000,
    )
    source = worker.SourceIdentity(
        commit="2" * 40,
        manifest_sha256=_digest("source"),
        files=30,
        bytes=3000,
    )
    authorization = None
    if successor:
        authorization = worker.SuccessorAuthorization(
            schema=worker.SUCCESSOR_SCHEMA,
            schema_version=worker.SUCCESSOR_SCHEMA_VERSION,
            status="authorized",
            corridor=PLAN.corridor,
            predecessor_sha256=predecessor.sha256,
            qualification_sha256=qualification.sha256,
            bundle_sha256=bundle.sha256,
            control_commit=control.commit,
            control_manifest_sha256=control.manifest_sha256,
            source_commit=source.commit,
            source_manifest_sha256=source.manifest_sha256,
            plan_sha256=PLAN.plan_sha256,
            provisioning_sha256=_digest("provision"),
            request_nonce="fresh-request-nonce-0001",
            envelope=_stable("authorization", 400),
        )
    return worker.ExactSourceRequest(
        corridor=PLAN.corridor,
        predecessor_schema_version=worker.PREDECESSOR_SCHEMA_VERSION,
        predecessor_status="blocked",
        predecessor_blockers=(worker.KERNEL_BLOCKER,),
        predecessor_activity=tuple((name, False) for name in worker.ACTIVITY_FLAGS),
        predecessor=predecessor,
        qualification=qualification,
        bundle=bundle,
        control=control,
        source=source,
        successor=authorization,
    )


class FakeAuthority:
    """Controllable stand-in for the absent external trust authority."""

    def __init__(self) -> None:
        self.calls = []
        self.provision_authoritative = True
        self.entry_authoritative = True
        self.exit_authoritative = True
        self.descendants_quiescent = True
        self.private_proc = True
        self.helper_signals_sent = 0
        self.exit_post_run_sha256 = None
        self.reserved_request_nonces = set()
        self.reserved_request_sha256s = set()
        self.request_reservations = {}
        self.bound_request_reservations = set()
        self.reserved_entries = set()
        self.entry_reservations = {}
        self.finalized_entry_reservations = set()
        self.consumed_terminals = set()

    def verify_provisioning(
        self,
        authorization: worker.SuccessorAuthorization,
        request_sha256: str,
    ) -> worker.ProvisionGrant:
        self.calls.append(("provision", request_sha256))
        if authorization.provisioning_sha256 != _digest("provision"):
            raise ValueError("fake provisioning signature differs")
        return worker.ProvisionGrant(
            authoritative=self.provision_authoritative,
            kind=worker.AUTHORITATIVE_PROVISION_KIND,
            authorization_sha256=authorization.envelope.sha256,
            provisioning_sha256=authorization.provisioning_sha256,
            request_nonce=authorization.request_nonce,
            plan_sha256=authorization.plan_sha256,
            helper_sha256=_digest("helper"),
            policy_sha256=_digest("policy"),
            rootfs_sha256=_digest("rootfs"),
        )

    def verify_entry(
        self,
        entry: worker.StableIdentity,
        grant: worker.ProvisionGrant,
        expected: worker.EntryExpectation,
    ) -> worker.RunGrant:
        self.calls.append(("entry", expected.command_sha256))
        return worker.RunGrant(
            authoritative=self.entry_authoritative,
            entry_sha256=entry.sha256,
            request_nonce=expected.request_nonce,
            command_sha256=expected.command_sha256,
        )

    def verify_exit(
        self,
        terminal: worker.StableIdentity,
        run_grant: worker.RunGrant,
        result: worker.HeldChildResult,
        expected: worker.ExitExpectation,
    ) -> worker.ExitGrant:
        self.calls.append(("exit", terminal.sha256))
        return worker.ExitGrant(
            authoritative=self.exit_authoritative,
            entry_sha256=run_grant.entry_sha256,
            terminal_sha256=terminal.sha256,
            request_nonce=expected.request_nonce,
            post_run_sha256=(
                expected.post_run_sha256
                if self.exit_post_run_sha256 is None
                else self.exit_post_run_sha256
            ),
            naturally_exited=result.naturally_exited,
            descendants_quiescent=self.descendants_quiescent,
            private_proc=self.private_proc,
            helper_signals_sent=self.helper_signals_sent,
        )

    def reserve_request_once(
        self,
        grant: worker.ProvisionGrant,
        request_sha256: str,
    ) -> worker.RequestReservationGrant:
        self.calls.append(("reserve_request", request_sha256))
        if (
            grant.request_nonce in self.reserved_request_nonces
            or request_sha256 in self.reserved_request_sha256s
        ):
            raise ValueError("fake replay store rejected a repeated request")
        receipt_sha256 = _digest(
            "request-reservation:" + grant.request_nonce + ":" + request_sha256
        )
        self.reserved_request_nonces.add(grant.request_nonce)
        self.reserved_request_sha256s.add(request_sha256)
        self.request_reservations[receipt_sha256] = (
            grant.request_nonce,
            request_sha256,
            grant.authorization_sha256,
        )
        return worker.RequestReservationGrant(
            authoritative=True,
            request_nonce=grant.request_nonce,
            request_sha256=request_sha256,
            authorization_sha256=grant.authorization_sha256,
            receipt_sha256=receipt_sha256,
        )

    def bind_entry_once(
        self,
        reservation: worker.RequestReservationGrant,
        expected: worker.EntryExpectation,
        entry: worker.StableIdentity,
    ) -> worker.EntryReservationGrant:
        self.calls.append(("bind_entry", entry.sha256))
        if (
            self.request_reservations.get(reservation.receipt_sha256)
            != (
                expected.request_nonce,
                expected.request_sha256,
                reservation.authorization_sha256,
            )
            or reservation.receipt_sha256 in self.bound_request_reservations
            or entry.sha256 in self.reserved_entries
        ):
            raise ValueError("fake replay store rejected a repeated entry")
        receipt_sha256 = _digest(
            "entry-reservation:"
            + reservation.receipt_sha256
            + ":"
            + entry.sha256
        )
        self.bound_request_reservations.add(reservation.receipt_sha256)
        self.reserved_entries.add(entry.sha256)
        self.entry_reservations[receipt_sha256] = (
            expected.request_nonce,
            expected.request_sha256,
            entry.sha256,
            reservation.receipt_sha256,
        )
        return worker.EntryReservationGrant(
            authoritative=True,
            request_nonce=expected.request_nonce,
            request_sha256=expected.request_sha256,
            entry_sha256=entry.sha256,
            request_reservation_sha256=reservation.receipt_sha256,
            receipt_sha256=receipt_sha256,
        )

    def finalize_once(
        self,
        reservation: worker.EntryReservationGrant,
        expected: worker.ExitExpectation,
        terminal: worker.StableIdentity,
    ) -> worker.ConsumptionGrant:
        self.calls.append(("finalize", expected.post_run_sha256))
        if (
            self.entry_reservations.get(reservation.receipt_sha256)
            != (
                expected.request_nonce,
                reservation.request_sha256,
                expected.entry_sha256,
                reservation.request_reservation_sha256,
            )
            or reservation.receipt_sha256
            in self.finalized_entry_reservations
            or terminal.sha256 in self.consumed_terminals
        ):
            raise ValueError("fake replay store rejected a repeated identity")
        self.finalized_entry_reservations.add(reservation.receipt_sha256)
        self.consumed_terminals.add(terminal.sha256)
        return worker.ConsumptionGrant(
            authoritative=True,
            request_nonce=expected.request_nonce,
            entry_sha256=expected.entry_sha256,
            terminal_sha256=terminal.sha256,
            post_run_sha256=expected.post_run_sha256,
            entry_reservation_sha256=reservation.receipt_sha256,
            receipt_sha256=_digest("consumption:" + expected.post_run_sha256),
        )


class FakeRealm:
    """In-memory realm whose methods only record state-machine calls."""

    def __init__(self) -> None:
        self.calls = []
        self.request = None
        self.child_calls = 0
        self.result = worker.HeldChildResult(
            returncode=0,
            stdout=_transcript(b"passed\n"),
            stderr=_transcript(b""),
            naturally_exited=True,
        )
        self.checkpoint_changes = {}
        self.dispose_result = worker.DisposalReceipt(
            identity=_stable("dispose"),
            disposed=True,
            quarantined=False,
        )

    def _checkpoint(
        self,
        label: str,
        *,
        immutable: bool,
        digest: Optional[str] = None,
        bytes_count: int = 100,
        files: int = 1,
    ) -> worker.CustodyCheckpoint:
        values = {
            "label": label,
            "sha256": digest or _digest(label),
            "bytes": bytes_count,
            "records": 2,
            "files": files,
            "immutable": immutable,
        }
        values.update(self.checkpoint_changes.get(label, {}))
        return worker.CustodyCheckpoint(**values)

    def enter(
        self,
        grant: worker.ProvisionGrant,
        request: worker.ExactSourceRequest,
    ) -> worker.CustodyCheckpoint:
        self.calls.append("enter")
        self.request = request
        return self._checkpoint("realm", immutable=True)

    def seal_control(self) -> worker.CustodyCheckpoint:
        self.calls.append("seal_control")
        assert self.request is not None
        return self._checkpoint(
            "control",
            immutable=True,
            digest=self.request.control.manifest_sha256,
            bytes_count=self.request.control.bytes,
            files=self.request.control.files,
        )

    def seal_source(self) -> worker.CustodyCheckpoint:
        self.calls.append("seal_source")
        assert self.request is not None
        return self._checkpoint(
            "source",
            immutable=True,
            digest=self.request.source.manifest_sha256,
            bytes_count=self.request.source.bytes,
            files=self.request.source.files,
        )

    def materialize_bundle(self) -> worker.CustodyCheckpoint:
        self.calls.append("materialize_bundle")
        assert self.request is not None
        return self._checkpoint(
            "materialized-input",
            immutable=True,
            digest=self.request.bundle.sha256,
            bytes_count=self.request.bundle.bytes,
        )

    def copy_cargo_cache(self) -> worker.CustodyCheckpoint:
        self.calls.append("copy_cargo_cache")
        return self._checkpoint("cargo-cache", immutable=False)

    def bind_tools(self) -> worker.CustodyCheckpoint:
        self.calls.append("bind_tools")
        return self._checkpoint("tools", immutable=True)

    def plan_inputs(self) -> object:
        self.calls.append("plan_inputs")
        return {"fixed": "claims"}

    def issue_entry(self, expected: worker.EntryExpectation) -> worker.StableIdentity:
        self.calls.append("issue_entry")
        return _stable("entry")

    def run(
        self,
        grant: worker.RunGrant,
        command: worker.CommandSpec,
    ) -> worker.HeldChildResult:
        self.calls.append("run")
        self.child_calls += 1
        return self.result

    def checkpoint_transcripts(
        self,
        result: worker.HeldChildResult,
    ) -> worker.CustodyCheckpoint:
        self.calls.append("checkpoint_transcripts")
        expected = worker._transcript_checkpoint(result)
        return replace(expected, **self.checkpoint_changes.get("transcripts", {}))

    def checkpoint_target(self) -> worker.CustodyCheckpoint:
        self.calls.append("checkpoint_target")
        _, _, expected = worker._artifact_inventory(self._artifact_records())
        return replace(expected, **self.checkpoint_changes.get("target", {}))

    @staticmethod
    def _artifact_records() -> Sequence[worker.ArtifactRecord]:
        return (
            worker.ArtifactRecord(
                relative_path="evidence.json",
                bytes=12,
                sha256=_digest("evidence"),
                kind="file",
                link_count=1,
                executable=False,
            ),
        )

    def artifacts(self) -> Sequence[worker.ArtifactRecord]:
        self.calls.append("artifacts")
        return self._artifact_records()

    def terminal_attestation(
        self,
        result: worker.HeldChildResult,
    ) -> worker.StableIdentity:
        self.calls.append("terminal_attestation")
        return _stable("terminal")

    def dispose(self, grant: worker.ExitGrant) -> worker.DisposalReceipt:
        self.calls.append("dispose")
        return self.dispose_result

    def quarantine(self, reason: str) -> worker.DisposalReceipt:
        self.calls.append(("quarantine", reason))
        return worker.DisposalReceipt(
            identity=_stable("quarantine"),
            disposed=False,
            quarantined=True,
        )


class Factory:
    """Count realm construction separately from realm entry/state creation."""

    def __init__(self, realm: FakeRealm) -> None:
        self.realm = realm
        self.calls = 0

    def __call__(self, grant: worker.ProvisionGrant) -> FakeRealm:
        self.calls += 1
        return self.realm


def _drive(
    request: worker.ExactSourceRequest,
    *,
    authority: Optional[FakeAuthority] = None,
    realm: Optional[FakeRealm] = None,
    plan: FakePlan = PLAN,
) -> Tuple[worker.WorkerOutcome, FakeAuthority, FakeRealm, Factory]:
    selected_authority = authority or FakeAuthority()
    selected_realm = realm or FakeRealm()
    factory = Factory(selected_realm)
    outcome = worker._drive_for_test(
        request=request,
        plan=plan,
        authority=selected_authority,
        realm_factory=factory,
    )
    return outcome, selected_authority, selected_realm, factory


def test_naked_v1_handoff_is_blocked_before_authority_realm_child_or_state() -> None:
    outcome, authority, realm, factory = _drive(_request(successor=False))

    assert outcome.status == "blocked"
    assert outcome.blocker == "successor-isolation-authorization-unavailable"
    assert outcome.receipts == ()
    assert authority.calls == []
    assert factory.calls == 0
    assert realm.calls == []
    assert realm.child_calls == 0


@pytest.mark.parametrize(
    ("field", "value"),
    (
        ("predecessor_schema_version", 2),
        ("predecessor_status", "authorized"),
        ("predecessor_blockers", ()),
        (
            "predecessor_activity",
            tuple(
                (name, name == "source_snapshot_created")
                for name in worker.ACTIVITY_FLAGS
            ),
        ),
        (
            "predecessor_activity",
            tuple((name, 0) for name in worker.ACTIVITY_FLAGS),
        ),
        ("corridor", "nightly-fuzz"),
    ),
)
def test_malformed_predecessor_creates_nothing(field: str, value: object) -> None:
    outcome, authority, realm, factory = _drive(replace(_request(), **{field: value}))

    assert outcome.status == "invalid"
    assert outcome.error == "predecessor-invalid"
    assert authority.calls == []
    assert factory.calls == 0
    assert realm.calls == []


@pytest.mark.parametrize(
    "field",
    (
        "predecessor_sha256",
        "qualification_sha256",
        "bundle_sha256",
        "control_commit",
        "control_manifest_sha256",
        "source_commit",
        "source_manifest_sha256",
        "plan_sha256",
        "request_nonce",
    ),
)
def test_changed_successor_binding_creates_nothing(field: str) -> None:
    request = _request()
    assert request.successor is not None
    value = "f" * 64
    if field.endswith("commit"):
        value = "f" * 40
    if field == "request_nonce":
        value = "short"
    changed = replace(request, successor=replace(request.successor, **{field: value}))

    outcome, authority, realm, factory = _drive(changed)

    assert outcome.status == "invalid"
    assert outcome.error == "successor-binding-invalid"
    assert authority.calls == []
    assert factory.calls == 0
    assert realm.calls == []


def test_unrecognized_signed_provisioning_identity_creates_no_realm() -> None:
    request = _request()
    assert request.successor is not None
    changed = replace(
        request,
        successor=replace(request.successor, provisioning_sha256="f" * 64),
    )

    outcome, authority, realm, factory = _drive(changed)

    assert outcome.status == "blocked"
    assert outcome.blocker == "successor-provisioning-not-authoritative"
    assert [call[0] for call in authority.calls] == ["provision"]
    assert factory.calls == 0
    assert realm.calls == []


def test_missing_authority_or_factory_cannot_create_state() -> None:
    request = _request()
    realm = FakeRealm()
    factory = Factory(realm)

    outcome = worker._drive_for_test(
        request=request,
        plan=PLAN,
        authority=None,
        realm_factory=factory,
    )

    assert outcome.status == "blocked"
    assert factory.calls == 0
    assert realm.calls == []


def test_non_authoritative_provisioning_creates_no_realm_or_child() -> None:
    authority = FakeAuthority()
    authority.provision_authoritative = False

    outcome, _, realm, factory = _drive(_request(), authority=authority)

    assert outcome.status == "blocked"
    assert outcome.blocker == "successor-provisioning-not-authoritative"
    assert [call[0] for call in authority.calls] == ["provision"]
    assert factory.calls == 0
    assert realm.calls == []
    assert realm.child_calls == 0


def test_changed_plan_identity_creates_no_realm_or_child() -> None:
    outcome, authority, realm, factory = _drive(
        _request(),
        plan=BadIdentityPlan(),
    )

    assert outcome.error == "plan-identity-invalid"
    assert authority.calls == []
    assert factory.calls == 0
    assert realm.calls == []


def test_authoritative_fake_realm_produces_exact_chain_after_disposal() -> None:
    outcome, authority, realm, factory = _drive(_request())

    assert outcome.status == "passed"
    assert outcome.valid is True
    assert factory.calls == 1
    assert realm.child_calls == 1
    assert [call[0] for call in authority.calls] == [
        "provision",
        "reserve_request",
        "entry",
        "bind_entry",
        "exit",
        "finalize",
    ]
    assert tuple(receipt.boundary for receipt in outcome.receipts) == (
        worker.SUCCESS_BOUNDARIES
    )
    assert realm.calls[-2:] == ["terminal_attestation", "dispose"]
    previous = None
    for sequence, receipt in enumerate(outcome.receipts):
        assert receipt.schema_version == worker.RECEIPT_SCHEMA_VERSION
        assert receipt.sequence == sequence
        assert receipt.previous_sha256 == previous
        document = {
            "boundary": receipt.boundary,
            "previous_sha256": previous,
            "schema_version": worker.RECEIPT_SCHEMA_VERSION,
            "sequence": sequence,
            "state": worker._thaw_json(receipt.state),
        }
        payload = (
            json.dumps(document, sort_keys=True, separators=(",", ":")) + "\n"
        ).encode("utf-8")
        assert receipt.sha256 == hashlib.sha256(payload).hexdigest()
        previous = receipt.sha256
    assert outcome.evidence["command"]["network"] == "none"
    assert outcome.evidence["successor"]["session"] == "fresh-request-nonce-0001"
    assert outcome.evidence["post_run"]["transcripts"]["records"] == 2
    assert outcome.evidence["post_run"]["artifact_files"] == 1
    assert outcome.evidence["post_run"]["artifact_bytes"] == 12
    assert outcome.evidence["successor"]["post_run_sha256"] == (
        outcome.receipts[-3].state["post_run_sha256"]
    )


@pytest.mark.parametrize(
    ("label", "change"),
    (
        ("realm", {"immutable": False}),
        ("control", {"records": 0}),
        ("source", {"sha256": "0" * 64}),
        ("materialized-input", {"label": "wrong"}),
        ("materialized-input", {"sha256": "0" * 64}),
        ("materialized-input", {"bytes": 301}),
        ("cargo-cache", {"immutable": True}),
        ("tools", {"files": -1}),
    ),
)
def test_preparation_custody_tamper_starts_no_workload(
    label: str,
    change: Mapping[str, object],
) -> None:
    realm = FakeRealm()
    realm.checkpoint_changes[label] = dict(change)

    outcome, _, realm, _ = _drive(_request(), realm=realm)

    assert outcome.status == "invalid"
    assert outcome.error == "realm-preparation-invalid"
    assert realm.child_calls == 0
    assert realm.calls[-1] == ("quarantine", "realm-preparation-invalid")


def test_non_authoritative_entry_starts_no_workload() -> None:
    authority = FakeAuthority()
    authority.entry_authoritative = False

    outcome, _, realm, _ = _drive(_request(), authority=authority)

    assert outcome.status == "invalid"
    assert outcome.error == "realm-preparation-invalid"
    assert realm.child_calls == 0
    assert realm.calls[-1] == ("quarantine", "realm-preparation-invalid")


def test_non_strict_command_spec_is_rejected_before_workload() -> None:
    outcome, _, realm, _ = _drive(_request(), plan=BadCommandPlan())

    assert outcome.error == "realm-preparation-invalid"
    assert realm.child_calls == 0
    assert realm.calls[-1] == ("quarantine", "realm-preparation-invalid")


@pytest.mark.parametrize(
    ("label", "change"),
    (
        ("transcripts", {"sha256": "0" * 64}),
        ("transcripts", {"bytes": 999}),
        ("target", {"sha256": "0" * 64}),
        ("target", {"files": 2}),
        ("target", {"bytes": 13}),
    ),
)
def test_post_run_checkpoint_must_equal_exact_transcripts_and_artifact_inventory(
    label: str,
    change: Mapping[str, object],
) -> None:
    realm = FakeRealm()
    realm.checkpoint_changes[label] = dict(change)

    outcome, _, realm, _ = _drive(_request(), realm=realm)

    assert outcome.error == "post-run-custody-invalid"
    assert "terminal_attestation" not in realm.calls
    assert realm.calls[-1] == ("quarantine", "post-run-custody-invalid")


def test_artifact_inventory_stops_streaming_at_the_record_bound(
    monkeypatch: pytest.MonkeyPatch,
) -> None:
    yielded = []
    template = FakeRealm._artifact_records()[0]

    def records():
        for index in range(5):
            yielded.append(index)
            yield replace(template, relative_path=f"evidence-{index}.json")

    monkeypatch.setattr(worker, "MAX_POST_RUN_ARTIFACT_RECORDS", 2)

    with pytest.raises(ValueError, match="record bound"):
        worker._artifact_inventory(records())

    assert yielded == [0, 1, 2]


@pytest.mark.parametrize(
    "change",
    (
        {"relative_path": "a" * 5000},
        {"relative_path": "line\nbreak"},
        {"relative_path": "../escape"},
        {"relative_path": "/absolute"},
        {"relative_path": "double//slash"},
        {"relative_path": "e\u0301.json"},
        {"kind": "X"},
        {"kind": "x" * 65},
        {"kind": "fi\nle"},
        {"link_count": 0},
        {"link_count": worker.MAX_ARTIFACT_LINK_COUNT + 1},
    ),
)
def test_artifact_inventory_rejects_unbounded_or_noncanonical_metadata(
    change: Mapping[str, object],
) -> None:
    artifact = replace(FakeRealm._artifact_records()[0], **change)

    with pytest.raises(ValueError, match="artifact inventory"):
        worker._artifact_inventory(iter((artifact,)))


def test_artifact_inventory_enforces_a_total_metadata_bound(
    monkeypatch: pytest.MonkeyPatch,
) -> None:
    monkeypatch.setattr(worker, "MAX_POST_RUN_ARTIFACT_METADATA_BYTES", 8)

    with pytest.raises(ValueError, match="metadata bound"):
        worker._artifact_inventory(iter(FakeRealm._artifact_records()))


@pytest.mark.parametrize(
    "result",
    (
        worker.HeldChildResult(
            0,
            worker.HeldTranscript(b"passed\n", 99, _digest("bad-length")),
            _transcript(b""),
            True,
        ),
        worker.HeldChildResult(
            0,
            worker.HeldTranscript(b"passed\n", 7, "0" * 64),
            _transcript(b""),
            True,
        ),
        worker.HeldChildResult(
            0,
            worker.HeldTranscript(
                bytearray(b"passed\n"),
                7,
                hashlib.sha256(b"passed\n").hexdigest(),
            ),
            _transcript(b""),
            True,
        ),
    ),
)
def test_non_bytes_or_changed_transcript_is_quarantined_before_terminal_trust(
    result: worker.HeldChildResult,
) -> None:
    realm = FakeRealm()
    realm.result = result

    outcome, authority, realm, _ = _drive(_request(), realm=realm)

    assert outcome.status == "invalid"
    assert outcome.error == "post-run-custody-invalid"
    assert [call[0] for call in authority.calls] == [
        "provision",
        "reserve_request",
        "entry",
        "bind_entry",
    ]
    assert "terminal_attestation" not in realm.calls
    assert realm.calls[-1] == ("quarantine", "post-run-custody-invalid")


def test_invalid_formal_output_is_not_published_before_terminal_disposal() -> None:
    realm = FakeRealm()
    realm.result = replace(realm.result, returncode=1)

    outcome, _, realm, _ = _drive(_request(), realm=realm)

    assert outcome.status == "invalid"
    assert outcome.error == "formal-output-invalid"
    assert "formal-output-validated" not in {
        receipt.boundary for receipt in outcome.receipts
    }
    assert realm.calls[-2:] == ["terminal_attestation", "dispose"]


def test_output_mapping_with_unreserved_key_is_invalid_after_safe_disposal() -> None:
    outcome, _, realm, _ = _drive(_request(), plan=BadOutputPlan())

    assert outcome.error == "formal-output-invalid"
    assert "formal-output-validated" not in {
        receipt.boundary for receipt in outcome.receipts
    }
    assert realm.calls[-2:] == ["terminal_attestation", "dispose"]


@pytest.mark.parametrize(
    ("attribute", "value"),
    (
        ("exit_authoritative", False),
        ("descendants_quiescent", False),
        ("private_proc", False),
        ("helper_signals_sent", 1),
    ),
)
def test_uncertain_terminal_state_is_quarantined_not_disposed(
    attribute: str,
    value: object,
) -> None:
    authority = FakeAuthority()
    setattr(authority, attribute, value)

    outcome, _, realm, _ = _drive(_request(), authority=authority)

    assert outcome.status == "invalid"
    assert outcome.error == "terminal-state-uncertain"
    assert "dispose" not in realm.calls
    assert realm.calls[-1] == ("quarantine", "terminal-state-uncertain")


def test_exit_grant_must_bind_the_exact_post_run_custody_digest() -> None:
    authority = FakeAuthority()
    authority.exit_post_run_sha256 = "0" * 64

    outcome, _, realm, _ = _drive(_request(), authority=authority)

    assert outcome.error == "terminal-state-uncertain"
    assert "dispose" not in realm.calls
    assert realm.calls[-1] == ("quarantine", "terminal-state-uncertain")


def _exit_claim(
    *,
    nonce: str = "fresh-request-nonce-0001",
    entry: str = "1" * 64,
) -> worker.ExitExpectation:
    return worker.ExitExpectation(
        request_nonce=nonce,
        entry_sha256=entry,
        result_sha256="2" * 64,
        transcripts_sha256="3" * 64,
        target_sha256="4" * 64,
        artifact_inventory_sha256="4" * 64,
        artifact_files=7,
        artifact_bytes=70,
        post_run_sha256="5" * 64,
    )


def _provision_claim(
    nonce: str,
    authorization: str,
) -> worker.ProvisionGrant:
    return worker.ProvisionGrant(
        authoritative=True,
        kind=worker.AUTHORITATIVE_PROVISION_KIND,
        authorization_sha256=_digest(authorization),
        provisioning_sha256=_digest("provision"),
        request_nonce=nonce,
        plan_sha256=_digest("fake-plan"),
        helper_sha256=_digest("helper"),
        policy_sha256=_digest("policy"),
        rootfs_sha256=_digest("rootfs"),
    )


def _entry_claim(
    nonce: str,
    request_sha256: str,
) -> worker.EntryExpectation:
    return worker.EntryExpectation(
        request_sha256=request_sha256,
        plan_sha256="8" * 64,
        command_sha256="9" * 64,
        custody_sha256="a" * 64,
        request_nonce=nonce,
    )


@pytest.mark.parametrize("repeated", ("nonce", "request"))
def test_atomic_fake_request_reservation_rejects_each_repeated_identity(
    repeated: str,
) -> None:
    authority = FakeAuthority()
    first_nonce = "fresh-request-nonce-0001"
    first_request = "7" * 64
    authority.reserve_request_once(
        _provision_claim(first_nonce, "authorization-one"),
        first_request,
    )
    second_nonce = (
        first_nonce if repeated == "nonce" else "fresh-request-nonce-0002"
    )
    second_request = (
        first_request if repeated == "request" else "6" * 64
    )

    with pytest.raises(ValueError, match="repeated request"):
        authority.reserve_request_once(
            _provision_claim(second_nonce, "authorization-two"),
            second_request,
        )


def test_atomic_fake_entry_binding_rejects_a_repeated_entry() -> None:
    authority = FakeAuthority()
    first_nonce = "fresh-request-nonce-0001"
    first_request = "7" * 64
    first_reservation = authority.reserve_request_once(
        _provision_claim(first_nonce, "authorization-one"),
        first_request,
    )
    entry = _stable("entry-one")
    authority.bind_entry_once(
        first_reservation,
        _entry_claim(first_nonce, first_request),
        entry,
    )
    second_nonce = "fresh-request-nonce-0002"
    second_request = "6" * 64
    second_reservation = authority.reserve_request_once(
        _provision_claim(second_nonce, "authorization-two"),
        second_request,
    )

    with pytest.raises(ValueError, match="repeated entry"):
        authority.bind_entry_once(
            second_reservation,
            _entry_claim(second_nonce, second_request),
            entry,
        )


def test_atomic_fake_terminal_finalization_rejects_repeated_terminal() -> None:
    authority = FakeAuthority()
    first_nonce = "fresh-request-nonce-0001"
    first_request = "7" * 64
    first_entry = _stable("entry-one")
    first_request_reservation = authority.reserve_request_once(
        _provision_claim(first_nonce, "authorization-one"),
        first_request,
    )
    first_entry_reservation = authority.bind_entry_once(
        first_request_reservation,
        _entry_claim(first_nonce, first_request),
        first_entry,
    )
    first_exit = _exit_claim(entry=first_entry.sha256)
    terminal = _stable("terminal-one")
    authority.finalize_once(first_entry_reservation, first_exit, terminal)
    second_nonce = "fresh-request-nonce-0002"
    second_request = "6" * 64
    second_entry = _stable("entry-two")
    second_request_reservation = authority.reserve_request_once(
        _provision_claim(second_nonce, "authorization-two"),
        second_request,
    )
    second_entry_reservation = authority.bind_entry_once(
        second_request_reservation,
        _entry_claim(second_nonce, second_request),
        second_entry,
    )
    second_exit = _exit_claim(
        nonce="fresh-request-nonce-0002",
        entry=second_entry.sha256,
    )

    with pytest.raises(ValueError, match="repeated identity"):
        authority.finalize_once(second_entry_reservation, second_exit, terminal)


def test_replayed_successor_creates_no_second_realm_or_child() -> None:
    authority = FakeAuthority()
    first, _, _, _ = _drive(_request(), authority=authority)
    second_realm = FakeRealm()

    second, _, second_realm, second_factory = _drive(
        _request(),
        authority=authority,
        realm=second_realm,
    )

    assert first.status == "passed"
    assert second.error == "successor-replay-detected"
    assert second.receipts == ()
    assert second_factory.calls == 0
    assert second_realm.child_calls == 0
    assert second_realm.calls == []


def test_failed_disposal_cannot_publish_pass() -> None:
    realm = FakeRealm()
    realm.dispose_result = worker.DisposalReceipt(
        identity=_stable("failed-disposal"),
        disposed=False,
        quarantined=True,
    )

    outcome, _, _, _ = _drive(_request(), realm=realm)

    assert outcome.status == "invalid"
    assert outcome.error == "realm-disposal-invalid"
    assert outcome.valid is False
    assert outcome.evidence == {}
    assert realm.calls[-1] == ("quarantine", "realm-disposal-invalid")


def test_receipt_state_and_nested_outcome_evidence_are_deeply_immutable() -> None:
    outcome, _, _, _ = _drive(_request())

    with pytest.raises(TypeError):
        outcome.evidence["new"] = "value"
    with pytest.raises(TypeError):
        outcome.evidence["command"]["network"] = "host"
    with pytest.raises(TypeError):
        outcome.receipts[0].state["handoff"] = {}
    assert type(outcome.evidence["command"]["argv"]) is tuple
    assert outcome.evidence["command"]["network"] == "none"


def test_canonical_json_rejects_integer_key_aliases_and_float_values() -> None:
    with pytest.raises(ValueError, match="unique strings"):
        worker._canonical_bytes({1: "typed-alias", "1": "string-key"})
    with pytest.raises(ValueError, match="unsupported value type"):
        worker._freeze_json({"value": 1.0})
