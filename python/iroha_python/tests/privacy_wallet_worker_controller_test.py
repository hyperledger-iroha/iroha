from __future__ import annotations

import hashlib
import importlib.util
import inspect
import io
import json
import os
import stat
import struct
import sys
from pathlib import Path

import pytest

MODULE_PATH = Path(__file__).parents[1] / "src/iroha_python/privacy_wallet_worker.py"
SPEC = importlib.util.spec_from_file_location("privacy_wallet_worker_source", MODULE_PATH)
assert SPEC is not None and SPEC.loader is not None
worker = importlib.util.module_from_spec(SPEC)
sys.modules[SPEC.name] = worker
SPEC.loader.exec_module(worker)

AUTH_KEY = bytes(range(1, 33))
PROTOCOL = "iroha-jindo-polynomial-commitment-v1"
OPERATION = "jindo_polynomial_evaluation_v1"
SETTLEMENT_PROTOCOL = "atomic-private-settlement-v1"
SETTLEMENT_GENESIS = b"\x10" * 32
SETTLEMENT_PROOF_BINDING = b"\x25" * 32


class CapturePipe:
    def __init__(self) -> None:
        self.buffer = bytearray()
        self.closed = False

    def write(self, value: bytes | bytearray) -> int:
        if self.closed:
            raise ValueError("closed")
        self.buffer.extend(value)
        return len(value)

    def flush(self) -> None:
        if self.closed:
            raise ValueError("closed")

    def close(self) -> None:
        self.closed = True


class FakeProcess:
    def __init__(self, responses: bytes) -> None:
        self.stdin = CapturePipe()
        self.stdout = io.BytesIO(responses)
        self.killed = False
        self.terminated = False
        self.popen_args: tuple[object, ...] = ()
        self.popen_kwargs: dict[str, object] = {}

    def wait(self, timeout: int | None = None) -> int:
        del timeout
        return 0

    def kill(self) -> None:
        self.killed = True

    def terminate(self) -> None:
        self.terminated = True


def binding() -> worker.PrivacyWalletWitnessBindingV1:
    intent = b'{"public":"intent"}'
    return worker.PrivacyWalletWitnessBindingV1(
        network_id=b"\x11" * 32,
        signer_wallet_id="wallet-1",
        protocol_id=PROTOCOL,
        compiled_profile_digest=b"\x22" * 32,
        public_intent_digest=worker.privacy_wallet_public_intent_digest_v1(intent),
        nonce=b"\x33" * 32,
        signed_release_authority_digest=b"\x44" * 32,
    )


def settlement_binding() -> worker.PrivacyWalletWitnessBindingV1:
    return worker.PrivacyWalletWitnessBindingV1(
        network_id=SETTLEMENT_GENESIS,
        signer_wallet_id="settlement-wallet-1",
        protocol_id=SETTLEMENT_PROTOCOL,
        compiled_profile_digest=b"\x22" * 32,
        public_intent_digest=SETTLEMENT_PROOF_BINDING,
        nonce=b"\x33" * 32,
        signed_release_authority_digest=b"\x44" * 32,
    )


def put_text(value: str) -> bytes:
    encoded = value.encode("utf-8")
    return struct.pack(">H", len(encoded)) + encoded


def put_bytes_u16(value: bytes) -> bytes:
    return struct.pack(">H", len(value)) + value


def put_bytes_u32(value: bytes) -> bytes:
    return struct.pack(">I", len(value)) + value


def lease_payload(*, handle: bytes = b"\x51" * 32) -> bytes:
    return b"".join(
        (
            b"\x01",
            handle,
            struct.pack(">Q", 50_000),
            b"\x01",
            put_text("wallet-1"),
            put_text("alice@wonderland"),
            put_text("ed0120" + "a" * 64),
            put_text(PROTOCOL),
            put_text(OPERATION),
        )
    )


def signed_payload(*, network_id: bytes = b"\x11" * 32) -> bytes:
    adaptive = b"adaptive-signed-wire"
    versioned = b"versioned-signed-wire"
    return b"".join(
        (
            b"\x03",
            put_text(PROTOCOL),
            put_text(OPERATION),
            network_id,
            put_text("alice@wonderland"),
            put_text("ed0120" + "a" * 64),
            put_bytes_u32(adaptive),
            put_bytes_u32(versioned),
            put_bytes_u16(b"\x90" * 64),
            put_bytes_u16(b"\x91" * 32),
            b"\xa1" * 32,
            b"\xa2" * 32,
            b"\xa3" * 32,
            b"\xa4" * 32,
            struct.pack(">IIIII", 100, 200, 220, len(adaptive), len(versioned)),
        )
    )


def settlement_lease_payload(*, handle: bytes = b"\xd1" * 32) -> bytes:
    return b"".join(
        (
            b"\x04",
            handle,
            struct.pack(">Q", 50_000),
            put_text("settlement-wallet-1"),
            SETTLEMENT_PROOF_BINDING,
            b"\x62" * 32,
            b"\x63" * 32,
            b"\x64" * 32,
        )
    )


def settlement_proof_payload(
    statement: bytes,
    capsule: bytes,
    *,
    genesis: bytes = SETTLEMENT_GENESIS,
    delta: bytes = b"canonical-private-settlement-delta",
) -> bytes:
    return b"".join(
        (
            b"\x05",
            put_text("settlement-wallet-1"),
            genesis,
            SETTLEMENT_PROOF_BINDING,
            b"\x62" * 32,
            b"\x63" * 32,
            b"\x64" * 32,
            put_bytes_u32(statement),
            put_bytes_u32(b"public-stark-proof"),
            put_bytes_u32(delta),
            put_bytes_u32(capsule),
        )
    )


def response_frame(
    command: worker.PrivacyWalletWorkerCommandV1,
    sequence: int,
    payload: bytes,
) -> bytes:
    return worker._encode_frame(command, sequence, payload, AUTH_KEY)


def executable(tmp_path: Path) -> tuple[Path, str]:
    path = tmp_path / "iroha_privacy_wallet_worker"
    path.write_bytes(b"not executed: Popen is replaced by the test")
    path.chmod(stat.S_IRUSR | stat.S_IWUSR | stat.S_IXUSR)
    return path, hashlib.sha256(path.read_bytes()).hexdigest()


def controller(
    monkeypatch: pytest.MonkeyPatch,
    tmp_path: Path,
    responses: bytes,
) -> tuple[worker.PrivacyWalletWorkerControllerV1, FakeProcess]:
    process = FakeProcess(responses)
    monkeypatch.setattr(worker.secrets, "token_bytes", lambda count: AUTH_KEY)

    def fake_popen(*args: object, **kwargs: object) -> FakeProcess:
        process.popen_args = args
        process.popen_kwargs = kwargs
        return process

    monkeypatch.setattr(worker.subprocess, "Popen", fake_popen)
    path, digest = executable(tmp_path)
    return (
        worker.PrivacyWalletWorkerControllerV1(path, expected_worker_sha256=digest),
        process,
    )


def written_frames(process: FakeProcess) -> list[tuple[object, int, bytes]]:
    assert bytes(process.stdin.buffer[:32]) == AUTH_KEY
    stream = io.BytesIO(bytes(process.stdin.buffer[32:]))
    frames = []
    while stream.tell() != len(stream.getbuffer()):
        frames.append(worker._read_frame(stream, AUTH_KEY))
    return frames


def test_generic11_worker_registry_is_closed_and_ordered() -> None:
    assert list(worker.PRIVACY_GENERIC11_WORKER_OPERATION_SCHEMAS_V1.items()) == [
        ("zk-ace-pq-authorization-v1", "zk_ace_authorization_action_v1"),
        ("anonymous-pgc-k-out-of-n-v1", "anonymous_pgc_payment_action_v1"),
        ("verange-transparent-range-v1", "verange_range_proof_v1"),
        ("iroha-zk-ams-v1", "zk_ams_admission_and_provisioning_v1"),
        ("vega-existing-credential-zk-v1", "vega_credential_presentation_v1"),
        ("iroha-jindo-polynomial-commitment-v1", "jindo_polynomial_evaluation_v1"),
        (
            "iroha-bootle-lantern-anoncred-v1",
            "bootle_lantern_credential_presentation_v1",
        ),
        ("orchard-halo2-actions-v1", "orchard_note_action_v1"),
        ("monero-fcmp-plus-plus-v1", "fcmp_membership_payment_v1"),
        ("iroha-ivm-private-note-stark-v1", "ivm_private_note_action_v1"),
        ("pq-masp-stark-v1", "pq_masp_note_action_v1"),
    ]


def test_atomic_private_settlement_has_purpose_separated_commands_and_errors() -> None:
    assert [int(command) for command in worker.PrivacyWalletWorkerCommandV1][:9] == list(
        range(1, 10)
    )
    assert [int(command) for command in worker.PrivacyWalletWorkerCommandV1][9:11] == [10, 11]
    assert [int(command) for command in worker.PrivacyWalletWorkerCommandV1][11:] == [12, 13, 14, 15, 16, 17, 19]
    assert worker.PrivacyWalletWorkerCommandV1.OPEN_ROLE_VAULT == 16
    assert worker.PrivacyWalletWorkerCommandV1.ROLE_VAULT_STATUS == 17
    assert worker.PrivacyWalletWorkerCommandV1.BUILD_PUBLIC_SETUP == 19
    assert worker.PrivacyWalletWorkerCommandV1.IMPORT_PRIVATE_SETTLEMENT == 6
    assert worker.PrivacyWalletWorkerCommandV1.INSPECT_PRIVATE_SETTLEMENT == 7
    assert worker.PrivacyWalletWorkerCommandV1.CANCEL_PRIVATE_SETTLEMENT == 8
    assert worker.PrivacyWalletWorkerCommandV1.PROVE_PRIVATE_SETTLEMENT == 9
    assert worker.PrivacyWalletWorkerErrorCodeV1.INVALID_PRIVATE_SETTLEMENT_BUNDLE == 30
    assert worker.PrivacyWalletWorkerErrorCodeV1.NATIVE_PRIVATE_SETTLEMENT_PROOF_FAILED == 31
    assert SETTLEMENT_PROTOCOL not in worker.PRIVACY_GENERIC11_WORKER_OPERATION_SCHEMAS_V1
    assert settlement_binding().network_id == SETTLEMENT_GENESIS


def test_public_intent_digest_matches_the_rust_domain_contract() -> None:
    assert worker.privacy_wallet_public_intent_digest_v1(b'{"public":"intent"}').hex() == (
        "c7a01b2b6b3b31554c83db74bfe48bfda91f284c555cbe490973cfab0a0b6dd8"
    )


@pytest.mark.parametrize(
    "change,exception",
    [
        ({"protocol_id": "sis-with-hints"}, ValueError),
        ({"protocol_id": "jindo-lattice-pcs-zk-v0"}, ValueError),
        ({"protocol_id": "iroha-zk-x509-stark-p256-v1"}, ValueError),
        ({"chain_id": "taira-testnet"}, TypeError),
        ({"genesis_digest": b"\x11" * 32}, TypeError),
        ({"network_id": b"\0" * 32}, ValueError),
        ({"network_id": b"\x10" * 32}, ValueError),
        ({"nonce": b"\0" * 32}, ValueError),
        ({"network_id": bytearray(b"\x11" * 32)}, TypeError),
    ],
)
def test_binding_rejects_retired_fields_aliases_zero_and_mutable_digests(
    change: dict[str, object], exception: type[Exception]
) -> None:
    values = {
        "network_id": b"\x11" * 32,
        "signer_wallet_id": "wallet-1",
        "protocol_id": PROTOCOL,
        "compiled_profile_digest": b"\x22" * 32,
        "public_intent_digest": b"\x23" * 32,
        "nonce": b"\x33" * 32,
        "signed_release_authority_digest": b"\x44" * 32,
    }
    values.update(change)
    with pytest.raises(exception):
        worker.PrivacyWalletWitnessBindingV1(**values)


def test_ping_uses_authenticated_sequence_one_and_zeroizes_on_close(
    monkeypatch: pytest.MonkeyPatch, tmp_path: Path
) -> None:
    client, process = controller(
        monkeypatch,
        tmp_path,
        response_frame(worker.PrivacyWalletWorkerCommandV1.PING, 1, b"\0"),
    )
    client.ping()
    assert written_frames(process) == [(worker.PrivacyWalletWorkerCommandV1.PING, 1, b"")]
    assert process.popen_kwargs["env"] == {}
    assert process.popen_kwargs["cwd"] == os.path.abspath(os.sep)
    assert process.popen_kwargs["close_fds"] is True
    assert process.popen_kwargs["start_new_session"] is True
    client.close()
    assert client.closed
    assert bytes(client._auth_key) == b"\0" * 32


def test_import_transports_only_absolute_path_and_public_binding(
    monkeypatch: pytest.MonkeyPatch, tmp_path: Path
) -> None:
    client, process = controller(
        monkeypatch,
        tmp_path,
        response_frame(worker.PrivacyWalletWorkerCommandV1.IMPORT, 1, lease_payload()),
    )
    credential_path = tmp_path / "owner-only.ipwb"
    witness_sentinel = b"must-never-cross-python-ipc-as-bytes"
    credential_path.write_bytes(witness_sentinel)
    credential_path.chmod(0o600)

    lease = client.import_credential(credential_path, binding(), ttl_millis=30_000)
    assert lease.protocol_id == PROTOCOL
    assert lease.operation_schema == OPERATION
    [(command, sequence, payload)] = written_frames(process)
    assert command == worker.PrivacyWalletWorkerCommandV1.IMPORT
    assert sequence == 1
    assert os.fspath(credential_path).encode() in payload
    assert b"\x11" * 32 in payload
    assert b"taira-testnet" not in payload
    assert witness_sentinel not in payload


def test_private_settlement_import_transports_only_path_and_public_binding(
    monkeypatch: pytest.MonkeyPatch, tmp_path: Path
) -> None:
    client, process = controller(
        monkeypatch,
        tmp_path,
        response_frame(
            worker.PrivacyWalletWorkerCommandV1.IMPORT_PRIVATE_SETTLEMENT,
            1,
            settlement_lease_payload(),
        ),
    )
    credential_path = tmp_path / "owner-only.apwb"
    witness_sentinel = b"settlement-spending-secret-must-never-cross-ipc"
    credential_path.write_bytes(witness_sentinel)
    credential_path.chmod(0o600)

    lease = client.import_private_settlement_credential(
        credential_path, settlement_binding(), ttl_millis=30_000
    )
    assert isinstance(lease, worker.PrivateSettlementWalletLeaseV1)
    assert lease.handle.value[0] & 0x80 != 0
    assert lease.proof_binding_digest == SETTLEMENT_PROOF_BINDING
    [(command, sequence, payload)] = written_frames(process)
    assert command == worker.PrivacyWalletWorkerCommandV1.IMPORT_PRIVATE_SETTLEMENT
    assert sequence == 1
    assert os.fspath(credential_path).encode() in payload
    assert SETTLEMENT_PROTOCOL.encode() in payload
    assert witness_sentinel not in payload


def test_inspect_rejects_a_substituted_handle_and_terminates_session(
    monkeypatch: pytest.MonkeyPatch, tmp_path: Path
) -> None:
    client, process = controller(
        monkeypatch,
        tmp_path,
        response_frame(
            worker.PrivacyWalletWorkerCommandV1.INSPECT,
            1,
            lease_payload(handle=b"\x52" * 32),
        ),
    )
    with pytest.raises(worker.PrivacyWalletWorkerErrorV1, match="substituted"):
        client.inspect(worker.PrivacyWalletWitnessHandleV1(b"\x51" * 32), binding())
    assert client.closed
    assert process.killed


def test_remote_error_is_typed_and_consumes_exactly_one_sequence(
    monkeypatch: pytest.MonkeyPatch, tmp_path: Path
) -> None:
    remote_error = b"\xff" + struct.pack(">H", 20) + put_text("witness handle is unknown")
    responses = b"".join(
        (
            response_frame(worker.PrivacyWalletWorkerCommandV1.INSPECT, 1, remote_error),
            response_frame(worker.PrivacyWalletWorkerCommandV1.PING, 2, b"\0"),
        )
    )
    client, process = controller(monkeypatch, tmp_path, responses)
    with pytest.raises(worker.PrivacyWalletWorkerRemoteErrorV1) as raised:
        client.inspect(worker.PrivacyWalletWitnessHandleV1(b"\x51" * 32), binding())
    assert raised.value.code == worker.PrivacyWalletWorkerErrorCodeV1.UNKNOWN_HANDLE
    assert not client.closed
    client.ping()
    assert [frame[1] for frame in written_frames(process)] == [1, 2]


def test_execute_api_has_no_witness_or_bundle_byte_parameter_and_returns_typed_public_wire(
    monkeypatch: pytest.MonkeyPatch, tmp_path: Path
) -> None:
    parameters = inspect.signature(worker.PrivacyWalletWorkerControllerV1.execute).parameters
    assert "witness" not in parameters
    assert "execution_bundle" not in parameters
    assert set(parameters) == {
        "self",
        "handle",
        "binding",
        "canonical_public_intent",
        "canonical_execution_plan",
    }
    client, process = controller(
        monkeypatch,
        tmp_path,
        response_frame(worker.PrivacyWalletWorkerCommandV1.EXECUTE, 1, signed_payload()),
    )
    result = client.execute(
        worker.PrivacyWalletWitnessHandleV1(b"\x51" * 32),
        binding(),
        canonical_public_intent=b'{"public":"intent"}',
        canonical_execution_plan=b'{"public":"plan"}',
    )
    assert isinstance(result, worker.PrivacyWalletSignedActionV1)
    assert result.protocol_id == PROTOCOL
    assert result.network_id == b"\x11" * 32
    assert not hasattr(result, "chain_id")
    assert result.adaptive_signed_transaction == b"adaptive-signed-wire"
    assert result.versioned_signed_transaction == b"versioned-signed-wire"
    [(command, sequence, payload)] = written_frames(process)
    assert (command, sequence) == (worker.PrivacyWalletWorkerCommandV1.EXECUTE, 1)
    assert b'{"public":"intent"}' in payload
    assert b'{"public":"plan"}' in payload


def test_private_settlement_prove_accepts_only_public_norito_and_checks_exact_response(
    monkeypatch: pytest.MonkeyPatch, tmp_path: Path
) -> None:
    parameters = inspect.signature(
        worker.PrivacyWalletWorkerControllerV1.prove_private_settlement
    ).parameters
    assert "witness" not in parameters
    assert "execution_bundle" not in parameters
    assert "owner_bundle" not in parameters
    assert set(parameters) == {
        "self",
        "handle",
        "binding",
        "manifest_norito",
        "statement_norito",
        "audit_capsule_norito",
        "audit_policy_norito",
        "canonical_genesis_hash",
        "current_height",
    }
    manifest = b"manifest\0norito"
    statement = b"statement\0norito"
    capsule = b"capsule\0norito"
    policy = b"policy\0norito"
    client, process = controller(
        monkeypatch,
        tmp_path,
        response_frame(
            worker.PrivacyWalletWorkerCommandV1.PROVE_PRIVATE_SETTLEMENT,
            1,
            settlement_proof_payload(statement, capsule),
        ),
    )
    result = client.prove_private_settlement(
        worker.PrivacyWalletWitnessHandleV1(b"\xd1" * 32),
        settlement_binding(),
        manifest_norito=manifest,
        statement_norito=statement,
        audit_capsule_norito=capsule,
        audit_policy_norito=policy,
        canonical_genesis_hash=SETTLEMENT_GENESIS,
        current_height=41,
    )
    assert isinstance(result, worker.PrivateSettlementPreparedProofV1)
    assert result.statement_norito == statement
    assert result.audit_capsule_norito == capsule
    assert result.proof == b"public-stark-proof"
    assert result.delta_norito == b"canonical-private-settlement-delta"
    assert repr(result) == "PrivateSettlementPreparedProofV1(<restricted>)"
    assert "public-stark-proof" not in repr(result)
    assert "capsule" not in repr(result).lower()
    [(command, sequence, payload)] = written_frames(process)
    assert command == worker.PrivacyWalletWorkerCommandV1.PROVE_PRIVATE_SETTLEMENT
    assert sequence == 1
    for public_object in (manifest, statement, capsule, policy):
        assert public_object in payload
    assert payload.endswith(struct.pack(">Q", 41))


def test_private_settlement_proof_substitution_terminates_the_session(
    monkeypatch: pytest.MonkeyPatch, tmp_path: Path
) -> None:
    client, process = controller(
        monkeypatch,
        tmp_path,
        response_frame(
            worker.PrivacyWalletWorkerCommandV1.PROVE_PRIVATE_SETTLEMENT,
            1,
            settlement_proof_payload(b"substituted", b"capsule\0norito"),
        ),
    )
    with pytest.raises(worker.PrivacyWalletWorkerErrorV1, match="substituted"):
        client.prove_private_settlement(
            worker.PrivacyWalletWitnessHandleV1(b"\xd1" * 32),
            settlement_binding(),
            manifest_norito=b"manifest\0norito",
            statement_norito=b"statement\0norito",
            audit_capsule_norito=b"capsule\0norito",
            audit_policy_norito=b"policy\0norito",
            canonical_genesis_hash=SETTLEMENT_GENESIS,
            current_height=41,
        )
    assert client.closed
    assert process.killed


def test_private_settlement_empty_delta_terminates_the_session(
    monkeypatch: pytest.MonkeyPatch, tmp_path: Path
) -> None:
    statement = b"statement\0norito"
    capsule = b"capsule\0norito"
    client, process = controller(
        monkeypatch,
        tmp_path,
        response_frame(
            worker.PrivacyWalletWorkerCommandV1.PROVE_PRIVATE_SETTLEMENT,
            1,
            settlement_proof_payload(statement, capsule, delta=b""),
        ),
    )
    with pytest.raises(worker.PrivacyWalletWorkerErrorV1, match="substituted"):
        client.prove_private_settlement(
            worker.PrivacyWalletWitnessHandleV1(b"\xd1" * 32),
            settlement_binding(),
            manifest_norito=b"manifest\0norito",
            statement_norito=statement,
            audit_capsule_norito=capsule,
            audit_policy_norito=b"policy\0norito",
            canonical_genesis_hash=SETTLEMENT_GENESIS,
            current_height=41,
        )
    assert client.closed
    assert process.killed


def test_same_display_label_cannot_substitute_a_different_network_id(
    monkeypatch: pytest.MonkeyPatch, tmp_path: Path
) -> None:
    first_display_label = "same-privacy-network-label"
    second_display_label = "same-privacy-network-label"
    assert first_display_label == second_display_label
    client, process = controller(
        monkeypatch,
        tmp_path,
        response_frame(
            worker.PrivacyWalletWorkerCommandV1.EXECUTE,
            1,
            signed_payload(network_id=b"\x12" * 32),
        ),
    )
    with pytest.raises(worker.PrivacyWalletWorkerErrorV1, match="identity"):
        client.execute(
            worker.PrivacyWalletWitnessHandleV1(b"\x51" * 32),
            binding(),
            canonical_public_intent=b'{"public":"intent"}',
            canonical_execution_plan=b'{"public":"plan"}',
        )
    assert client.closed
    assert process.killed


@pytest.mark.parametrize("mutation", ["tag", "sequence", "command", "suffix", "truncate"])
def test_tampered_noncanonical_or_mismatched_responses_fail_closed(
    monkeypatch: pytest.MonkeyPatch, tmp_path: Path, mutation: str
) -> None:
    frame = bytearray(
        response_frame(worker.PrivacyWalletWorkerCommandV1.PING, 1, b"\0")
    )
    if mutation == "tag":
        frame[-1] ^= 1
    elif mutation == "sequence":
        frame = bytearray(response_frame(worker.PrivacyWalletWorkerCommandV1.PING, 2, b"\0"))
    elif mutation == "command":
        frame = bytearray(response_frame(worker.PrivacyWalletWorkerCommandV1.CANCEL, 1, b"\0"))
    elif mutation == "suffix":
        frame.extend(b"x")
        frame[0:4] = struct.pack(">I", len(frame) - 4)
    else:
        del frame[-1]
    client, process = controller(monkeypatch, tmp_path, bytes(frame))
    with pytest.raises(worker.PrivacyWalletWorkerErrorV1):
        client.ping()
    assert client.closed
    assert process.killed
    assert bytes(client._auth_key) == b"\0" * 32


def test_worker_path_rejects_relative_symlink_writable_and_non_executable_files(
    tmp_path: Path,
) -> None:
    regular = tmp_path / "worker"
    regular.write_bytes(b"worker")
    regular.chmod(0o700)
    digest = hashlib.sha256(regular.read_bytes()).hexdigest()
    with pytest.raises(ValueError, match="absolute"):
        worker._require_worker_executable(Path("worker"), digest)
    with pytest.raises(ValueError, match="non-zero SHA-256"):
        worker._require_worker_executable(regular, "0" * 64)
    with pytest.raises(ValueError, match="admitted SHA-256"):
        worker._require_worker_executable(regular, "f" * 64)
    link = tmp_path / "worker-link"
    link.symlink_to(regular)
    with pytest.raises(ValueError, match="non-symlink"):
        worker._require_worker_executable(link, digest)
    regular.chmod(0o722)
    with pytest.raises(ValueError, match="writable"):
        worker._require_worker_executable(regular, digest)
    regular.chmod(0o600)
    with pytest.raises(ValueError, match="not executable"):
        worker._require_worker_executable(regular, digest)


def test_import_requires_path_not_bytes_and_execute_requires_immutable_public_bytes(
    monkeypatch: pytest.MonkeyPatch, tmp_path: Path
) -> None:
    responses = response_frame(worker.PrivacyWalletWorkerCommandV1.IMPORT, 1, lease_payload())
    client, _ = controller(monkeypatch, tmp_path, responses)
    with pytest.raises((TypeError, ValueError)):
        client.import_credential(b"owner bundle bytes", binding(), ttl_millis=30_000)
    with pytest.raises(TypeError):
        client.execute(
            worker.PrivacyWalletWitnessHandleV1(b"\x51" * 32),
            binding(),
            canonical_public_intent=bytearray(b"{}"),
            canonical_execution_plan=b"{}",
        )


@pytest.mark.parametrize("transport_fails", [False, True])
def test_ironwood_pipe_seed_frame_is_authenticated_and_erased(monkeypatch, tmp_path, transport_fails):
    command = worker.PrivacyWalletWorkerCommandV1.IMPORT_IRONWOOD_DEPOSIT_SEED
    # A remote invalid-payload result is enough: transport erasure precedes result decoding.
    replies = response_frame(command, 1, bytes((255, 0, 1)))
    owner, process = controller(monkeypatch, tmp_path, replies)
    captured = []
    def write(frame):
        captured.append(frame)
        decoded = worker._read_frame(io.BytesIO(frame), AUTH_KEY)
        assert decoded[0] == command
        assert decoded[2] == b"public" + bytes(range(1, 33))
        if transport_fails:
            raise OSError("inert pipe failed")
        return len(frame)
    process.stdin.write = write
    seed = bytearray(range(1, 33))
    with pytest.raises(worker.PrivacyWalletWorkerErrorV1):
        owner._exchange(command, b"public", secret=seed)
    assert len(captured) == 1
    assert isinstance(captured[0], bytearray) and not any(captured[0])
    assert seed == bytearray(range(1, 33)), "caller retains seed ownership"
    worker._zeroize(seed)


def test_ironwood_pipe_seed_rejects_immutable_or_malformed_seed_before_io(monkeypatch, tmp_path):
    from dataclasses import replace
    owner, process = controller(monkeypatch, tmp_path, b"")
    bound = replace(binding(), protocol_id="ironwood-halo2-actions-v1")
    for seed in (b"x" * 32, bytearray(32), bytearray(31)):
        with pytest.raises(ValueError):
            owner.import_ironwood_deposit_seed(seed, bound, b"{}", ttl_millis=120_000, chain_discriminant=73)
    assert process.stdin.buffer == AUTH_KEY, "only the initial authentication handshake was written"


OPEN = worker.PrivacyWalletWorkerCommandV1.OPEN_ROLE_VAULT
STATUS = worker.PrivacyWalletWorkerCommandV1.ROLE_VAULT_STATUS
SETUP = worker.PrivacyWalletWorkerCommandV1.BUILD_PUBLIC_SETUP
NETWORK = b"\x11" * 32


def vault_request(tmp_path, **changes):
    return {"vault_dir": tmp_path.resolve() / "vault", "network_id": NETWORK, "create": False,
            "chain_discriminant": 369, "wallet_ids": ("bank_a", "psp"),
            "vault_key": bytearray(range(32)), **changes}


def vault_response(kind, sequence, **fields):
    return response_frame(kind, sequence, json.dumps(fields, separators=(",", ":"), sort_keys=True).encode())


def vault_profiles():
    fields = ["parameter_id", "parameter_digest", "verifier_digest", "statement_schema_digest", "engine_manifest_digest"]
    return {"network_id": NETWORK.hex(), "profiles": [
        {"protocol": PROTOCOL, **{key: "a5" * 32 for key in fields}},
    ]}


def vault_status():
    from iroha_python.address import AccountAddress
    from iroha_python.privacy_catalog import PRIVACY_PROTOCOL_IDS_V1

    # Public Ed25519 test vectors from RFC 8032.
    keys = ("d75a980182b10ab7d54bfed3c964073a0ee172f3daa62325af021a68f707511a",
            "3d4017c3e843895a92b70aa74d1b7ebc9c982ccf2ec4968cc0cd55f12af4660c")
    wallets = []
    for role, key in zip(("bank_a", "psp"), keys, strict=True):
        address = AccountAddress.from_account(public_key=bytes.fromhex(key), algorithm="ed25519")
        wallets.append({"wallet_id": role, "role": role, "purpose": "transaction_signing",
                        "account_id": address.to_i105(369)})
    return {"network_id": NETWORK.hex(), "wallets": wallets, "pending_actions": [],
            "protocols": [{"protocol_id": name, "ready": False} for name in PRIVACY_PROTOCOL_IDS_V1]}


@pytest.mark.parametrize("create", [True, False])
def test_role_vault_probe_raw_key_and_fresh_status(monkeypatch, tmp_path, create):
    profiles, status = vault_profiles(), vault_status()
    replies = (vault_response(STATUS, 1, ok=False, error="privacy_vault_locked")
               + vault_response(OPEN, 2, ok=True, result=profiles)
               + vault_response(STATUS, 3, ok=True, result=status)
               + vault_response(STATUS, 4, ok=False, error="privacy_vault_io_or_authentication_failed"))
    owner, process = controller(monkeypatch, tmp_path, replies)
    with pytest.raises(worker.PrivacyWalletRoleVaultLockedV1):
        owner.role_vault_status()
    assert not owner.closed
    request = vault_request(tmp_path, create=create)
    key = bytes(request["vault_key"])
    assert owner.open_role_vault(**request) == profiles
    assert not any(request["vault_key"])
    assert owner.role_vault_status() == status
    with pytest.raises(worker.PrivacyWalletWorkerErrorV1):
        owner.role_vault_status()
    assert owner.closed and process.killed
    public = json.dumps({"vault_dir": str(request["vault_dir"]), "wallet_ids": ["bank_a", "psp"],
                         "create": create, "network_id": NETWORK.hex(), "chain_discriminant": 369},
                        sort_keys=True, ensure_ascii=False, separators=(",", ":")).encode()
    assert written_frames(process) == [(STATUS, 1, b"{}"), (OPEN, 2, public + key),
                                       (STATUS, 3, b"{}"), (STATUS, 4, b"{}")]
    assert not request["vault_dir"].exists()


@pytest.mark.parametrize("changes", [
    {"vault_dir": "relative"}, {"vault_dir": "/vault/../other"}, {"network_id": b"\x10" * 32},
    {"network_id": b"\x11"}, {"chain_discriminant": True}, {"chain_discriminant": 65536}, {"create": 1},
    {"wallet_ids": []}, {"wallet_ids": ["a", "a"]}, {"wallet_ids": ["b", "a"]},
    {"wallet_ids": ["A"]}, {"wallet_ids": ["a/b"]}, {"wallet_ids": ["a" * 65]},
    {"wallet_ids": [f"a{i:02d}" for i in range(65)]}, {"vault_key": bytes(range(32))},
    {"vault_key": bytearray(32)}, {"vault_key": bytearray(range(31))},
])
def test_role_vault_invalid_input_never_sent(monkeypatch, tmp_path, changes):
    owner, process = controller(monkeypatch, tmp_path, b"")
    request = vault_request(tmp_path, **changes)
    with pytest.raises((TypeError, ValueError)):
        owner.open_role_vault(**request)
    assert not owner.closed and not written_frames(process)
    if type(request["vault_key"]) is bytearray:
        assert not any(request["vault_key"])


@pytest.mark.parametrize("response", [
    b'{"ok":false,"error":"sensitive"}', b'{"ok":false,"error":"privacy_vault_locked"}',
    b'{"ok":true,"result":{},"ok":false}', b'{"ok":true,"result":null}', b"malformed",
    b"\xff\x00\x01" + put_text("sensitive"),
])
def test_role_vault_bad_open_reply_aborts_and_erases(monkeypatch, tmp_path, response):
    owner, process = controller(monkeypatch, tmp_path, response_frame(OPEN, 1, response))
    request = vault_request(tmp_path)
    with pytest.raises(worker.PrivacyWalletWorkerErrorV1) as error:
        owner.open_role_vault(**request)
    assert "sensitive" not in str(error.value)
    assert not isinstance(error.value, worker.PrivacyWalletRoleVaultLockedV1)
    assert owner.closed and process.killed and not any(request["vault_key"])


@pytest.mark.parametrize("mutate", [
    lambda result: result.update(network_id="ff" * 32),
    lambda result: result["profiles"].append(result["profiles"][0]),
    lambda result: result["profiles"][0].update(parameter_id="bad"),
    lambda result: result["profiles"][0].update(protocol="foreign"),
    lambda result: result.update(extra="sensitive"),
])
def test_role_vault_rejects_substituted_profile(monkeypatch, tmp_path, mutate):
    result = vault_profiles()
    mutate(result)
    owner, _ = controller(monkeypatch, tmp_path, vault_response(OPEN, 1, ok=True, result=result))
    with pytest.raises(worker.PrivacyWalletWorkerErrorV1):
        owner.open_role_vault(**vault_request(tmp_path))
    assert owner.closed


@pytest.mark.parametrize("mutate", [
    lambda status: status.update(network_id="ff" * 32),
    lambda status: status["wallets"].reverse(),
    lambda status: status["wallets"][0].update(account_id=status["wallets"][1]["account_id"]),
    lambda status: status["wallets"][0].update(account_id="not an account"),
    lambda status: status["protocols"][0].update(ready=True),
    lambda status: status["protocols"].pop(),
    lambda status: status.update(pending_actions=[{}]),
])
def test_role_vault_status_must_match_opened_inventory(monkeypatch, tmp_path, mutate):
    status = vault_status()
    mutate(status)
    owner, _ = controller(monkeypatch, tmp_path,
                          vault_response(OPEN, 1, ok=True, result=vault_profiles()) +
                          vault_response(STATUS, 2, ok=True, result=status))
    owner.open_role_vault(**vault_request(tmp_path))
    with pytest.raises(worker.PrivacyWalletWorkerErrorV1):
        owner.role_vault_status()
    assert owner.closed


ORCHARD_PARAMS = {"pool_id_hex": "bd" * 32, "asset": "selected-asset", "reserve_account": "selected-reserve"}
ORCHARD_WIRE = b"\xab\xcd\x00\xef"


@pytest.fixture
def orchard_builder(monkeypatch):
    """Stand in for the separate native builder, never the authenticated worker exchange."""
    from unittest.mock import Mock

    import iroha_python

    instruction = Mock()
    instruction.to_norito_bytes.return_value = ORCHARD_WIRE
    builder = Mock(return_value=instruction)
    monkeypatch.setattr(iroha_python.Instruction, "bootstrap_privacy_orchard_pool", builder, raising=False)
    return builder


def test_orchard_setup_binds_open_vault_and_returns_only_local_instruction(monkeypatch, tmp_path, orchard_builder):
    status = vault_status()
    result = {"network_id_hex": NETWORK.hex(), "instruction_hex": ORCHARD_WIRE.hex()}
    owner, process = controller(monkeypatch, tmp_path,
                                vault_response(OPEN, 1, ok=True, result=vault_profiles()) +
                                vault_response(SETUP, 2, ok=True, result=result) +
                                vault_response(STATUS, 3, ok=True, result=status))
    with owner:
        owner.open_role_vault(**vault_request(tmp_path))
        instruction = owner.build_orchard_pool(network_id=NETWORK, **ORCHARD_PARAMS)
        assert instruction is orchard_builder.return_value
        orchard_builder.assert_called_once_with(**ORCHARD_PARAMS, chain_discriminant=369)
        instruction.to_norito_bytes.assert_called_once_with()
        assert owner.role_vault_status() == status
        assert all(row["ready"] is False for row in status["protocols"])
    public = json.dumps({
        "network_id_hex": NETWORK.hex(), "protocol": "orchard-halo2-actions-v1",
        "public_params": ORCHARD_PARAMS, "setup_step": "bootstrap_pool",
    }, separators=(",", ":"), sort_keys=True).encode()
    assert written_frames(process)[1:] == [(SETUP, 2, public), (STATUS, 3, b"{}")]


def test_orchard_setup_requires_open_matching_vault_before_build_or_exchange(monkeypatch, tmp_path, orchard_builder):
    owner, process = controller(monkeypatch, tmp_path, vault_response(OPEN, 1, ok=True, result=vault_profiles()))
    with owner:
        with pytest.raises(worker.PrivacyWalletRoleVaultLockedV1):
            owner.build_orchard_pool(network_id=NETWORK, **ORCHARD_PARAMS)
        assert not written_frames(process)
        owner.open_role_vault(**vault_request(tmp_path))
        for network in (b"\x13" * 32, NETWORK[:-1], bytearray(NETWORK)):
            with pytest.raises((TypeError, ValueError)):
                owner.build_orchard_pool(network_id=network, **ORCHARD_PARAMS)
        with pytest.raises(TypeError):
            owner.build_orchard_pool(network_id=NETWORK, **{**ORCHARD_PARAMS, "reserve_account": None})
        orchard_builder.assert_not_called()
        orchard_builder.side_effect = ValueError("invalid Orchard pool, asset or reserve account")
        with pytest.raises(ValueError):
            owner.build_orchard_pool(network_id=NETWORK, **{**ORCHARD_PARAMS, "pool_id_hex": "bad"})
        assert len(written_frames(process)) == 1
    with pytest.raises(worker.PrivacyWalletWorkerErrorV1):
        owner.build_orchard_pool(network_id=NETWORK, **ORCHARD_PARAMS)
    assert orchard_builder.call_count == 1


@pytest.mark.parametrize("mutate", [
    lambda result: result.update(network_id_hex="13" * 32),
    lambda result: result.update(instruction_hex=ORCHARD_WIRE.hex().upper()),
    lambda result: result.update(instruction_hex=ORCHARD_WIRE.hex() + "00"),
    lambda result: result.update(instruction_hex="00" * len(ORCHARD_WIRE)),
    lambda result: result.update(instruction_hex=list(ORCHARD_WIRE)),
    lambda result: result.pop("instruction_hex"),
    lambda result: result.pop("network_id_hex"),
    lambda result: result.update(extra="sensitive"),
])
def test_orchard_setup_rejects_any_response_substitution(monkeypatch, tmp_path, orchard_builder, mutate):
    result = {"network_id_hex": NETWORK.hex(), "instruction_hex": ORCHARD_WIRE.hex()}
    mutate(result)
    owner, process = controller(monkeypatch, tmp_path,
                                vault_response(OPEN, 1, ok=True, result=vault_profiles()) +
                                vault_response(SETUP, 2, ok=True, result=result))
    owner.open_role_vault(**vault_request(tmp_path, chain_discriminant=753))
    with pytest.raises(worker.PrivacyWalletWorkerErrorV1) as error:
        owner.build_orchard_pool(network_id=NETWORK, **ORCHARD_PARAMS)
    orchard_builder.assert_called_once_with(**ORCHARD_PARAMS, chain_discriminant=753)
    assert "sensitive" not in str(error.value)
    assert owner.closed and process.killed


SETUP_WIRE = b"\x12\xab\x00\xcd"
ISSUER_PARAMS = {
    # Public P-256 generator, compressed SEC1.
    "issuer_public_key_hex": "036b17d1f2e12c4247f8bce6e563a440f277037d812deb33a0f4a13945d898c296",
    "issuer_id_hex": "ab" * 32,
}
NOTE_PARAMS = {"pool_id_hex": "bd" * 32, "asset": "selected-asset",
               "initial_note_commitments_hex": ["12" * 32, "34" * 32]}


def setup_request(**changes):
    return {"network_id": NETWORK, "protocol": "vega-existing-credential-zk-v1",
            "setup_step": "register_issuer", "public_params": dict(ISSUER_PARAMS), **changes}


@pytest.fixture
def setup_builder(monkeypatch):
    """Leave controller framing and authentication intact, replacing only the native constructor."""
    from unittest.mock import Mock

    import iroha_python

    builder = Mock()
    builder.return_value.to_norito_bytes.return_value = SETUP_WIRE
    monkeypatch.setattr(iroha_python.Instruction, "privacy_public_setup_v1", builder, raising=False)
    return builder


@pytest.mark.parametrize(("protocol", "step", "params"), [
    ("vega-existing-credential-zk-v1", "register_issuer", ISSUER_PARAMS),
    ("iroha-zk-ams-v1", "bootstrap_registry", {
        **ISSUER_PARAMS, "registry_id_hex": "cd" * 32, "policy_id_hex": "ef" * 32,
        "policy_digest_hex": "1a" * 32, "initial_registry_root_hex": "2b" * 32,
    }),
    ("zk-ace-pq-authorization-v1", "register_policy", {
        "asset": "selected-asset", "policy_id_hex": "ab" * 32, "policy_digest_hex": "cd" * 32,
        "identity_commitment_hex": "12" * 48,
        "source_allowlist": ["soraQｺK1ｽevヰhﾄヰKｱCﾀpFﾊsｾW3mヱSPJﾚqｦﾖｾB2ﾉｿWeﾔﾊhpﾒfQqﾓｷScｺｽｶdﾜﾖｽﾇﾂYQFBX1"],
    }),
    ("iroha-bootle-lantern-anoncred-v1", "register_issuer_policy", {
        "issuer_id_hex": "ab" * 32, "policy_id_hex": "cd" * 32, "issuer_parameter_id_hex": "ef" * 32,
        "first_column_blocks": [[row * 67 + col + 1 for col in range(64)] for row in range(8)],
        "required_disclosure_bitmap": 18, "allowed_values": [[], ["01" * 8, "02" * 8], [], [], [], [], [], []],
    }),
    ("iroha-zk-x509-stark-p256-v1", "register_trust_anchor", {
        "trust_anchor_id_hex": "ab" * 32, "trust_store_digest_hex": "cd" * 32, "ca_membership_root_hex": "ef" * 32,
    }),
    ("iroha-zk-x509-stark-p256-v1", "register_policy", {
        "trust_anchor_id_hex": "ab" * 32, "policy_id_hex": "1a" * 32, "policy_digest_hex": "2b" * 32,
        "required_key_usage": {"digital_signature": True, "content_commitment": False,
                               "key_encipherment": False, "key_agreement": True},
        "required_extended_key_usages": ["client_authentication", "wallet_identity"],
        "required_disclosed_attribute_indices": [0, 2, 3],
    }),
    ("iroha-zk-x509-stark-p256-v1", "register_crl", {
        "trust_anchor_id_hex": "ab" * 32, "certificate_policy_id_hex": "1a" * 32,
        "crl_number": 2**64 - 1, "crl_der_digest_hex": "3c" * 32, "issuer_spki_digest_hex": "4d" * 32,
        "this_update_unix_seconds": 1_700_000_000, "next_update_unix_seconds": 1_700_000_600,
    }),
    ("monero-fcmp-plus-plus-v1", "bootstrap_pool", {
        "pool_id_hex": "bd" * 32, "asset": "selected-asset",
        "initial_outputs": [{"output_key_hex": "12" * 32, "linking_tag_generator_hex": "34" * 32,
                             "amount_commitment_hex": "56" * 32}],
    }),
    ("iroha-ivm-private-note-stark-v1", "bootstrap_pool", {
        **NOTE_PARAMS, "reserve_account": "selected-reserve", "program_id_hex": "ac" * 32,
    }),
    ("pq-masp-stark-v1", "bootstrap_pool", NOTE_PARAMS),
    ("orchard-halo2-actions-v1", "bootstrap_pool", ORCHARD_PARAMS),
])
def test_public_setup_binds_one_snapshot_to_sdk_and_command_19(
    monkeypatch, tmp_path, setup_builder, protocol, step, params,
):
    result = {"network_id_hex": NETWORK.hex(), "instruction_hex": SETUP_WIRE.hex()}
    owner, process = controller(monkeypatch, tmp_path,
                                vault_response(OPEN, 1, ok=True, result=vault_profiles()) +
                                vault_response(SETUP, 2, ok=True, result=result))
    selected = json.loads(json.dumps(params))

    def build(**kwargs):
        assert len(written_frames(process)) == 1
        # A change to caller-owned data during native validation cannot enter the worker frame.
        if "initial_outputs" in selected:
            selected["initial_outputs"][0]["output_key_hex"] = "99" * 32
        elif "initial_note_commitments_hex" in selected:
            selected["initial_note_commitments_hex"].reverse()
        elif "first_column_blocks" in selected:
            selected["first_column_blocks"][0][0] = 0
        elif "required_key_usage" in selected:
            selected["required_key_usage"]["digital_signature"] = False
        elif "source_allowlist" in selected:
            selected["source_allowlist"].clear()
        else:
            selected.clear()
        return setup_builder.return_value

    setup_builder.side_effect = build
    with owner:
        owner.open_role_vault(**vault_request(tmp_path, chain_discriminant=753))
        instruction = owner.build_public_setup(
            network_id=NETWORK, protocol=protocol, setup_step=step, public_params=selected,
        )
        assert instruction is setup_builder.return_value
        instruction.to_norito_bytes.assert_called_once_with()
    setup_builder.assert_called_once_with(
        protocol=protocol, setup_step=step, chain_discriminant=753,
        public_params_json=json.dumps(params, separators=(",", ":"), sort_keys=True, ensure_ascii=False),
    )
    public = json.dumps({"network_id_hex": NETWORK.hex(), "protocol": protocol,
                         "setup_step": step, "public_params": params},
                        separators=(",", ":"), sort_keys=True, ensure_ascii=False).encode()
    assert written_frames(process)[1:] == [(19, 2, public)]


def test_public_setup_checks_vault_network_and_json_before_sdk_or_exchange(monkeypatch, tmp_path, setup_builder):
    owner, process = controller(monkeypatch, tmp_path, vault_response(OPEN, 1, ok=True, result=vault_profiles()))
    with owner:
        with pytest.raises(worker.PrivacyWalletRoleVaultLockedV1):
            owner.build_public_setup(**setup_request())
        assert not written_frames(process)
        owner.open_role_vault(**vault_request(tmp_path))
        for changes in [
            {"network_id": b"\x13" * 32}, {"network_id": NETWORK[:-1]}, {"network_id": bytearray(NETWORK)},
            {"protocol": None}, {"setup_step": False}, {"public_params": []},
            {"public_params": {"issuer_id_hex": b"bytes"}}, {"public_params": {"value": float("nan")}},
            {"public_params": {"value": "é" * 8192}},
        ]:
            with pytest.raises((TypeError, ValueError)):
                owner.build_public_setup(**setup_request(**changes))
        assert not owner.closed and len(written_frames(process)) == 1
    with pytest.raises(worker.PrivacyWalletWorkerErrorV1):
        owner.build_public_setup(**setup_request())
    setup_builder.assert_not_called()


def test_public_setup_sdk_refusal_or_invalid_local_wire_never_sent(monkeypatch, tmp_path, setup_builder):
    owner, process = controller(monkeypatch, tmp_path, vault_response(OPEN, 1, ok=True, result=vault_profiles()))
    with owner:
        owner.open_role_vault(**vault_request(tmp_path))
        setup_builder.side_effect = ValueError("invalid privacy public setup selection")
        with pytest.raises(ValueError):
            owner.build_public_setup(**setup_request(public_params={**ISSUER_PARAMS, "epoch": 2}))
        setup_builder.assert_called_once()
        setup_builder.side_effect = None
        for wire in (b"", bytearray(SETUP_WIRE), SETUP_WIRE.hex()):
            setup_builder.return_value.to_norito_bytes.return_value = wire
            with pytest.raises(worker.PrivacyWalletWorkerErrorV1):
                owner.build_public_setup(**setup_request())
        assert not owner.closed and len(written_frames(process)) == 1


@pytest.mark.parametrize("response", [
    b"malformed", b'{"ok":false,"error":"sensitive"}', b'{"ok":true,"result":null}',
    b'{"ok":false,"ok":true,"result":{"instruction_hex":"12ab00cd","network_id_hex":"' + NETWORK.hex().encode() + b'"}}',
    *[json.dumps({"ok": True, "result": result}).encode() for result in [
        {"network_id_hex": "13" * 32, "instruction_hex": SETUP_WIRE.hex()},
        {"network_id_hex": NETWORK.hex(), "instruction_hex": ORCHARD_WIRE.hex()},
        {"network_id_hex": NETWORK.hex(), "instruction_hex": SETUP_WIRE.hex().upper()},
        {"network_id_hex": NETWORK.hex(), "instruction_hex": SETUP_WIRE.hex() + "00"},
        {"network_id_hex": NETWORK.hex(), "instruction_hex": list(SETUP_WIRE)},
        {"network_id_hex": NETWORK.hex(), "instruction_hex": SETUP_WIRE.hex(), "extra": "sensitive"},
        {"instruction_hex": SETUP_WIRE.hex()},
        {"network_id_hex": NETWORK.hex()},
    ]],
])
def test_public_setup_aborts_on_malformed_or_substituted_reply(monkeypatch, tmp_path, setup_builder, response):
    owner, process = controller(monkeypatch, tmp_path,
                                vault_response(OPEN, 1, ok=True, result=vault_profiles()) +
                                response_frame(SETUP, 2, response))
    owner.open_role_vault(**vault_request(tmp_path))
    with pytest.raises(worker.PrivacyWalletWorkerErrorV1) as error:
        owner.build_public_setup(**setup_request())
    setup_builder.assert_called_once_with(
        protocol="vega-existing-credential-zk-v1", setup_step="register_issuer", chain_discriminant=369,
        public_params_json=json.dumps(ISSUER_PARAMS, separators=(",", ":"), sort_keys=True),
    )
    assert "sensitive" not in str(error.value)
    assert owner.closed and process.killed


def test_role_vault_erases_key_and_frame_on_pipe_failure(monkeypatch, tmp_path):
    owner, process = controller(monkeypatch, tmp_path, b"")
    sent = []

    def write(frame):
        sent.append(frame)
        raise BrokenPipeError

    process.stdin.write = write
    request = vault_request(tmp_path)
    with pytest.raises(worker.PrivacyWalletWorkerErrorV1):
        owner.open_role_vault(**request)
    assert not any(request["vault_key"]) and len(sent) == 1
    assert type(sent[0]) is bytearray and not any(sent[0])


def test_short_writes_complete_launch_and_both_frame_types(monkeypatch, tmp_path):
    tails = []
    write = CapturePipe.write

    def fragment(pipe, data):
        if isinstance(data, memoryview):
            tails.append(data)
        return write(pipe, memoryview(data)[:7])

    monkeypatch.setattr(CapturePipe, "write", fragment)
    replies = (vault_response(STATUS, 1, ok=False, error="privacy_vault_locked")
               + vault_response(OPEN, 2, ok=True, result=vault_profiles()))
    owner, process = controller(monkeypatch, tmp_path, replies)
    with pytest.raises(worker.PrivacyWalletRoleVaultLockedV1):
        owner.role_vault_status()
    assert owner.open_role_vault(**vault_request(tmp_path)) == vault_profiles()
    probe, opened = written_frames(process)
    assert probe == (STATUS, 1, b"{}")
    assert opened[:2] == (OPEN, 2) and opened[2][-32:] == bytes(range(32))
    owner.close()
    mutable = [tail for tail in tails if not tail.readonly]
    assert len(mutable) > 4 and all(not any(tail) for tail in mutable)


def test_stalled_launch_write_aborts_and_erases_authentication(monkeypatch, tmp_path):
    process = FakeProcess(b"")
    writes = []

    def stall(data):
        writes.append(data)
        return 8 if len(writes) == 1 else 0

    process.stdin.write = stall
    monkeypatch.setattr(worker.subprocess, "Popen", lambda *args, **kwargs: process)
    path, digest = executable(tmp_path)
    with pytest.raises(worker.PrivacyWalletWorkerErrorV1, match="authentication"):
        worker.PrivacyWalletWorkerControllerV1(path, expected_worker_sha256=digest)
    assert process.killed and len(writes) == 2 and all(not any(data) for data in writes)


@pytest.mark.parametrize("count", [0, None, True, -1, 2**32])
def test_incomplete_frame_never_waits_for_reply(monkeypatch, tmp_path, count):
    owner, process = controller(monkeypatch, tmp_path, vault_response(OPEN, 1, ok=True, result=vault_profiles()))
    writes = []

    def stall(data):
        writes.append(data)
        return 7 if len(writes) == 1 else count

    process.stdin.write = stall
    request = vault_request(tmp_path)
    with pytest.raises(worker.PrivacyWalletWorkerErrorV1):
        owner.open_role_vault(**request)
    assert owner.closed and process.killed and process.stdout.tell() == 0
    assert len(writes) == 2 and all(not any(data) for data in writes)
    assert not any(request["vault_key"])
