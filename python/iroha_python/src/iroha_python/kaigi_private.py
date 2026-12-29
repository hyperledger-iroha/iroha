"""Private Kaigi calls: one builder per action, from certified state to instruction.

An application keeps one :class:`KaigiBlindingV1` per participation, reads the
certified :class:`KaigiCallStateV1` and calls :class:`KaigiPrivateCallsV1`. The
builder proves the action, verifies the proof locally and returns the finished
instruction. All derivation, proving and verification happens in the native
extension; this module only encodes the public statement.

When the ledger rejects a proof because the call moved on, the rejection text maps to
a :class:`KaigiStaleStateV1`. Read the state again and build a new instruction.
"""

from __future__ import annotations

import re
import struct
from dataclasses import dataclass
from enum import Enum, IntEnum
from typing import TYPE_CHECKING, Any, ClassVar, Final, Mapping, TypeVar

from iroha_native import load_crypto_extension

from .kaigi import (
    KaigiIdV1,
    KaigiInstructionWireV1,
    KaigiParticipantCommitmentV1,
    KaigiParticipantNullifierV1,
    KaigiRelayManifestV1,
    _account_id,
    _frame,
    _hash_bytes,
    _kaigi_id,
    _pasta_scalar_bytes,
    _schema_hash,
    _struct,
    _u32,
    _u64,
    encode_create_kaigi_instruction_v1,
    encode_end_kaigi_instruction_v1,
    encode_join_kaigi_instruction_v1,
    encode_leave_kaigi_instruction_v1,
    encode_record_kaigi_usage_instruction_v1,
)

if TYPE_CHECKING:
    from .crypto import NetworkId

_Secret = TypeVar("_Secret", bound="_KaigiSecretV1")

KAIGI_STALE_ROSTER_ROOT_ERROR_V1: Final[str] = "roster root differs from authenticated call state"
KAIGI_STALE_USAGE_CONTEXT_ERROR_V1: Final[str] = (
    "Kaigi usage differs from authenticated call, host, root, segment or billed tuple"
)
_SECRET_BYTES: Final[int] = 32
_OUTPUTS_BYTES: Final[int] = 96
_HEX_32_RE: Final[re.Pattern[str]] = re.compile(r"[0-9a-f]{64}")
_STATEMENT_SCHEMA_HASH: Final[bytes] = _schema_hash(
    "iroha_core_zk::kaigi_client_v1::KaigiStatementV1"
)


def _hex_32(value: Any, name: str) -> bytes:
    if not isinstance(value, str) or _HEX_32_RE.fullmatch(value) is None:
        raise ValueError(f"{name} must be 64 lower-case hex digits")
    return bytes.fromhex(value)


class KaigiProofErrorCodeV1(IntEnum):
    """Stable failure class shared by every SDK."""

    INVALID_INPUT = -701
    INVALID_STATEMENT = -702
    BLINDING_MISMATCH = -703
    PROOF_REJECTED = -704
    KEY_MISMATCH = -705
    UNAVAILABLE = -706
    INTERNAL = -707


class KaigiProofErrorV1(RuntimeError):
    """A refused Kaigi operation with its stable code. The text never contains a secret.

    ``named_account_id`` is the account that a participation answer named instead of the
    requested one, and ``None`` for every other refusal.
    """

    def __init__(
        self, code: KaigiProofErrorCodeV1, message: str, named_account_id: str | None = None
    ) -> None:
        super().__init__(message)
        self.code = KaigiProofErrorCodeV1(code)
        self.named_account_id = named_account_id


class KaigiStaleStateV1(Enum):
    """Retry signal: the proof was valid, but the call state it binds has changed."""

    ROSTER_ROOT = KAIGI_STALE_ROSTER_ROOT_ERROR_V1
    USAGE_CONTEXT = KAIGI_STALE_USAGE_CONTEXT_ERROR_V1

    @classmethod
    def from_rejection(cls, rejection: str | BaseException) -> "KaigiStaleStateV1 | None":
        """Return the stale state named by a transaction rejection, or ``None``.

        A submission failure is read with the exceptions that caused it.
        """

        seen: set[int] = set()
        cause: str | BaseException | None = rejection
        while cause is not None and id(cause) not in seen:
            seen.add(id(cause))
            text = str(cause)
            for state in cls:
                if state.value in text:
                    return state
            cause = cause.__cause__ if isinstance(cause, BaseException) else None
        return None


def _native(name: str, *arguments: Any) -> Any:
    extension = load_crypto_extension()
    call = getattr(extension, name, None)
    if call is None:
        raise RuntimeError(f"iroha_native._crypto is missing {name}; rebuild the extension")
    try:
        return call(*arguments)
    except extension.KaigiProofNativeError as error:
        code, message = error.args
        raise KaigiProofErrorV1(code, message) from None


def _invalid_statement(message: str) -> KaigiProofErrorV1:
    return KaigiProofErrorV1(KaigiProofErrorCodeV1.INVALID_STATEMENT, message)


class _KaigiSecretV1:
    """A 32-byte secret in a buffer that :meth:`close` clears."""

    __slots__ = ("_bytes",)
    _LABEL: ClassVar[str]

    def __init__(self, secret: bytes | bytearray | memoryview) -> None:
        if not isinstance(secret, (bytes, bytearray, memoryview)):
            raise TypeError(f"{self._LABEL} must be bytes-like")
        if memoryview(secret).nbytes != _SECRET_BYTES:
            raise KaigiProofErrorV1(
                KaigiProofErrorCodeV1.INVALID_INPUT,
                f"{self._LABEL} must contain exactly {_SECRET_BYTES} bytes",
            )
        self._bytes: bytearray | None = bytearray(secret)

    def export_copy(self) -> bytearray:
        """Return a copy for private storage. The caller clears it after use."""

        return bytearray(self._borrow())

    def close(self) -> None:
        """Clear the secret. Later use raises."""

        if self._bytes is not None:
            self._bytes[:] = bytes(len(self._bytes))
            self._bytes = None

    def _borrow(self) -> bytearray:
        if self._bytes is None:
            raise ValueError(f"Kaigi {self._LABEL} is closed")
        return self._bytes

    def __enter__(self: _Secret) -> _Secret:
        return self

    def __exit__(self, *_: object) -> None:
        self.close()

    def __repr__(self) -> str:
        return f"{type(self).__name__}([REDACTED])"

    def __reduce__(self) -> Any:
        raise TypeError(f"a Kaigi {self._LABEL} cannot be pickled")


class KaigiBlindingV1(_KaigiSecretV1):
    """The private opening of one participation, held in a buffer that can be cleared.

    The same opening joins and leaves, or creates, bills and ends a call. Keep its
    exported bytes under owner-only custody until the participation is over.
    Builders borrow it; the owner closes it. Native code refuses a value that is not
    a canonical nonzero field element.
    """

    __slots__ = ()
    _LABEL = "blinding"

    @classmethod
    def generate(cls) -> "KaigiBlindingV1":
        """Sample a new opening from the operating system's random source."""

        sampled = _native("generate_kaigi_blinding_v1")
        try:
            return cls(sampled)
        finally:
            sampled[:] = bytes(len(sampled))


@dataclass(frozen=True)
class KaigiCallStateV1:
    """Certified state of one account in one private call.

    ``subject_id`` is the account's original identity, which stays the same across
    rekeys. The host's sequence is zero and its commitment is the one stored at
    creation. A participant has a commitment only while joined.

    ``authorization_root`` is the digest that the host's end and usage proofs bind: the
    current roster root of a baseline call, or the constant instance hash of a typed
    call. Torii reports either one as ``roster_root_hex``.
    """

    network_id: "NetworkId"
    call_id: KaigiIdV1
    host_id: str
    subject_id: str
    participation_sequence: int
    authorization_root: bytes
    segment_index: int
    active_commitment: bytes | None = None

    def __post_init__(self) -> None:
        _network(self.network_id)
        _kaigi_id(self.call_id, "KaigiCallStateV1.call_id")
        host_id, _ = _account_id(self.host_id, "KaigiCallStateV1.host_id")
        subject_id, _ = _account_id(self.subject_id, "KaigiCallStateV1.subject_id")
        _u64(self.participation_sequence, "KaigiCallStateV1.participation_sequence")
        _u32(self.segment_index, "KaigiCallStateV1.segment_index")
        root = _hash_bytes(self.authorization_root, "KaigiCallStateV1.authorization_root")
        object.__setattr__(self, "host_id", host_id)
        object.__setattr__(self, "subject_id", subject_id)
        object.__setattr__(self, "authorization_root", root)
        if self.active_commitment is not None:
            commitment = _pasta_scalar_bytes(
                self.active_commitment, "KaigiCallStateV1.active_commitment"
            )
            object.__setattr__(self, "active_commitment", commitment)

    @classmethod
    def from_participation(
        cls,
        network_id: "NetworkId",
        participation: Mapping[str, Any],
        *,
        host_id: str | None = None,
    ) -> "KaigiCallStateV1":
        """Read the ``/participation`` response of an active private call.

        The ledger names the host only to its participants, so a first join passes
        the ``host_id`` from the invitation.
        """

        missing = [
            name
            for name in (
                "call_id",
                "privacy_mode",
                "status",
                "original_account_id",
                "roster_root_hex",
                "segments_recorded",
            )
            if name not in participation
        ]
        if missing:
            raise _invalid_statement(f"participation lacks {', '.join(missing)}")
        if participation["privacy_mode"] != "private" or participation["status"] != "active":
            raise _invalid_statement("private proofs need an active private call")
        named = participation.get("host_account_id")
        host = host_id if named is None else named
        if host is None:
            raise _invalid_statement("host_id is required until the account has joined")
        _network(network_id)
        commitment = participation.get("active_commitment_hex")
        try:
            if host_id is not None and (
                _account_id(host, "host_account_id")[1] != _account_id(host_id, "host_id")[1]
            ):
                raise ValueError("host_id differs from the certified host")
            sequence = participation.get("sequence")
            if sequence is None:
                raise TypeError("KaigiCallStateV1.participation_sequence must be an unsigned 64-bit integer")
            return cls(
                network_id=network_id,
                call_id=KaigiIdV1.parse(participation["call_id"]),
                host_id=host,
                subject_id=participation["original_account_id"],
                participation_sequence=sequence,
                authorization_root=_hex_32(participation["roster_root_hex"], "roster_root_hex"),
                segment_index=participation["segments_recorded"],
                active_commitment=(
                    None if commitment is None else _hex_32(commitment, "active_commitment_hex")
                ),
            )
        except (TypeError, ValueError) as error:
            raise _invalid_statement(f"invalid participation: {error}") from error

    @property
    def is_host(self) -> bool:
        """Whether this state belongs to the original host."""

        return _account_id(self.subject_id, "subject_id")[1] == _account_id(self.host_id, "host_id")[1]

    def _stored_commitment(self, missing: str) -> bytes:
        if self.active_commitment is None:
            raise _invalid_statement(missing)
        return self.active_commitment

    def _host_commitment(self) -> bytes:
        if not self.is_host:
            raise _invalid_statement("only the host ends a call or records its usage")
        return self._stored_commitment("host state lacks the commitment stored at creation")


def _network(value: "NetworkId") -> bytes:
    from .crypto import _require_network_id

    return _require_network_id(value).to_bytes()


@dataclass(frozen=True)
class KaigiStatementV1:
    """The canonical public statement of one private action."""

    frame: bytes

    @classmethod
    def _of(
        cls, network_id: "NetworkId", call_id: KaigiIdV1, host_id: str, tag: int, *fields: bytes
    ) -> "KaigiStatementV1":
        payload = _struct(
            _network(network_id),
            _kaigi_id(call_id, "call_id"),
            _account_id(host_id, "host_id")[1],
            struct.pack("<I", tag) + _struct(*fields),
        )
        return cls(_frame(payload, _STATEMENT_SCHEMA_HASH))

    @classmethod
    def _member(cls, state: KaigiCallStateV1, tag: int, *fields: bytes) -> "KaigiStatementV1":
        return cls._of(state.network_id, state.call_id, state.host_id, tag, *fields)

    @classmethod
    def host_create(
        cls, network_id: "NetworkId", call_id: KaigiIdV1, host_id: str
    ) -> "KaigiStatementV1":
        """State the creation of a call with an empty roster."""

        return cls._of(network_id, call_id, host_id, 0)

    @classmethod
    def join(cls, state: KaigiCallStateV1) -> "KaigiStatementV1":
        """State a join at the next certified participation sequence."""

        if state.active_commitment is not None:
            raise _invalid_statement("this account already takes part in the call")
        return cls._member(
            state,
            1,
            _account_id(state.subject_id, "subject_id")[1],
            _u64(state.participation_sequence, "participation_sequence"),
        )

    @classmethod
    def leave(cls, state: KaigiCallStateV1) -> "KaigiStatementV1":
        """State a leave of the current participation."""

        return cls._member(
            state,
            2,
            _account_id(state.subject_id, "subject_id")[1],
            _u64(state.participation_sequence, "participation_sequence"),
            state._stored_commitment("this account does not take part in the call"),
        )

    @classmethod
    def host_end(cls, state: KaigiCallStateV1) -> "KaigiStatementV1":
        """State the end of a call by its host."""

        return cls._member(state, 3, state.authorization_root, state._host_commitment())

    @classmethod
    def usage(
        cls, state: KaigiCallStateV1, *, duration_ms: int, billed_gas: int
    ) -> "KaigiStatementV1":
        """State the next usage segment recorded by the host."""

        return cls._member(
            state,
            4,
            state.authorization_root,
            _u32(state.segment_index, "segment_index"),
            _u64(duration_ms, "duration_ms"),
            _u64(billed_gas, "billed_gas"),
            state._host_commitment(),
        )


@dataclass(frozen=True)
class KaigiProofOutputsV1:
    """Public values derived from a statement and its private opening.

    ``nullifier`` is the usage commitment of a usage statement.
    """

    commitment: bytes
    nullifier: bytes
    pre_roster_root: bytes

    @classmethod
    def _from_bytes(cls, outputs: bytes) -> "KaigiProofOutputsV1":
        return cls(outputs[:32], outputs[32:64], outputs[64:_OUTPUTS_BYTES])


@dataclass(frozen=True)
class KaigiProofArtifactsV1:
    """The public outputs of a statement and its canonical proof envelope."""

    outputs: KaigiProofOutputsV1
    proof: bytes

    def to_bytes(self) -> bytes:
        """Return the three outputs followed by the proof envelope."""

        outputs = self.outputs
        return outputs.commitment + outputs.nullifier + outputs.pre_roster_root + self.proof


class KaigiProofsV1:
    """Derivation, proving and verification of private Kaigi statements."""

    @staticmethod
    def verifying_key_hashes() -> tuple[bytes, bytes]:
        """Return the authorization and usage key hashes of this build."""

        return _native("kaigi_verifying_key_hashes_v1")

    @staticmethod
    def derive(statement: KaigiStatementV1, blinding: KaigiBlindingV1) -> KaigiProofOutputsV1:
        """Derive the commitment, nullifier and pre-state digest without proving."""

        return KaigiProofOutputsV1._from_bytes(
            _native("derive_kaigi_outputs_v1", statement.frame, blinding._borrow())
        )

    @staticmethod
    def prove(statement: KaigiStatementV1, blinding: KaigiBlindingV1) -> KaigiProofArtifactsV1:
        """Prove a statement. The proof has passed local verification on return."""

        artifacts = _native("prove_kaigi_artifacts_v1", statement.frame, blinding._borrow())
        return KaigiProofArtifactsV1(
            KaigiProofOutputsV1._from_bytes(artifacts), artifacts[_OUTPUTS_BYTES:]
        )

    @staticmethod
    def verify(
        statement: KaigiStatementV1, artifacts: KaigiProofArtifactsV1, verifying_key_hash: bytes
    ) -> None:
        """Verify artifacts under the key hash that the network's certified ZK policy pins.

        Raises :class:`KaigiProofErrorV1` unless the proof establishes exactly this statement.
        """

        _native(
            "verify_kaigi_artifacts_v1",
            statement.frame,
            artifacts.to_bytes(),
            bytes(verifying_key_hash),
        )


class KaigiPrivateCallsV1:
    """One builder per private action. Each returns a finished, locally verified instruction."""

    @staticmethod
    def create(
        network_id: "NetworkId",
        call_id: KaigiIdV1,
        host_id: str,
        blinding: KaigiBlindingV1,
        *,
        title: str | None = None,
        description: str | None = None,
        max_participants: int | None = None,
        gas_rate_per_minute: int = 0,
        metadata: Mapping[str, Any] | None = None,
        scheduled_start_ms: int | None = None,
        room_policy: str = "Authenticated",
        relay_manifest: KaigiRelayManifestV1 | None = None,
    ) -> KaigiInstructionWireV1:
        """Create a private call hosted by ``host_id``."""

        artifacts = KaigiProofsV1.prove(
            KaigiStatementV1.host_create(network_id, call_id, host_id), blinding
        )
        return encode_create_kaigi_instruction_v1(
            call_id=call_id,
            host=host_id,
            title=title,
            description=description,
            max_participants=max_participants,
            gas_rate_per_minute=gas_rate_per_minute,
            metadata=metadata,
            scheduled_start_ms=scheduled_start_ms,
            privacy_mode="ZkRosterV1",
            room_policy=room_policy,
            relay_manifest=relay_manifest,
            **_authorization(artifacts),
        )

    @staticmethod
    def join(
        state: KaigiCallStateV1, blinding: KaigiBlindingV1, *, participant: str | None = None
    ) -> KaigiInstructionWireV1:
        """Join the call. ``participant`` is the signing account, by default the subject."""

        return encode_join_kaigi_instruction_v1(
            call_id=state.call_id,
            participant=participant or state.subject_id,
            **_authorization(KaigiProofsV1.prove(KaigiStatementV1.join(state), blinding)),
        )

    @staticmethod
    def leave(
        state: KaigiCallStateV1, blinding: KaigiBlindingV1, *, participant: str | None = None
    ) -> KaigiInstructionWireV1:
        """Leave the call with the opening that joined it.

        ``participant`` is the signing account, by default the subject. After a rekey
        it is the successor account.
        """

        return encode_leave_kaigi_instruction_v1(
            call_id=state.call_id,
            participant=participant or state.subject_id,
            **_authorization(KaigiProofsV1.prove(KaigiStatementV1.leave(state), blinding)),
        )

    @staticmethod
    def end(
        state: KaigiCallStateV1, blinding: KaigiBlindingV1, *, ended_at_ms: int | None = None
    ) -> KaigiInstructionWireV1:
        """End the call as its host, with the opening that created it."""

        return encode_end_kaigi_instruction_v1(
            call_id=state.call_id,
            ended_at_ms=ended_at_ms,
            **_authorization(KaigiProofsV1.prove(KaigiStatementV1.host_end(state), blinding)),
        )

    @staticmethod
    def record_usage(
        state: KaigiCallStateV1, blinding: KaigiBlindingV1, *, duration_ms: int, billed_gas: int
    ) -> KaigiInstructionWireV1:
        """Record the next usage segment as the host, with the opening that created the call."""

        artifacts = KaigiProofsV1.prove(
            KaigiStatementV1.usage(state, duration_ms=duration_ms, billed_gas=billed_gas), blinding
        )
        return encode_record_kaigi_usage_instruction_v1(
            call_id=state.call_id,
            duration_ms=duration_ms,
            billed_gas=billed_gas,
            usage_commitment=artifacts.outputs.nullifier,
            proof=artifacts.proof,
        )


def _authorization(artifacts: KaigiProofArtifactsV1) -> dict[str, Any]:
    outputs = artifacts.outputs
    return {
        "commitment": KaigiParticipantCommitmentV1(outputs.commitment),
        "nullifier": KaigiParticipantNullifierV1(outputs.nullifier),
        "roster_root": outputs.pre_roster_root,
        "proof": artifacts.proof,
    }


__all__ = [
    "KAIGI_STALE_ROSTER_ROOT_ERROR_V1",
    "KAIGI_STALE_USAGE_CONTEXT_ERROR_V1",
    "KaigiBlindingV1",
    "KaigiCallStateV1",
    "KaigiPrivateCallsV1",
    "KaigiProofArtifactsV1",
    "KaigiProofErrorCodeV1",
    "KaigiProofErrorV1",
    "KaigiProofOutputsV1",
    "KaigiProofsV1",
    "KaigiStaleStateV1",
    "KaigiStatementV1",
]
