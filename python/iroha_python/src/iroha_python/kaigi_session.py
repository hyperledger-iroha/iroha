"""Typed Kaigi calls: media keys, payment for acknowledged service, and pruning.

:class:`KaigiSessionCallsV1` builds the ledger instructions that the
``iroha.kaigi.sessions.v1`` addition brings. A member pays by opening a deposit and
signing vouchers with a :class:`KaigiVoucherKeyV1`; the host claims with the newest
voucher. Hashes and signatures come from the native extension.

This module does not carry media or establish media keys between peers.
"""

from __future__ import annotations

import os
from dataclasses import dataclass
from fractions import Fraction
from typing import TYPE_CHECKING, Final

from .address import AccountAddress, asset_definition_id_to_bytes
from .cancel_asset_lock import _CompactReader
from .kaigi import (
    KaigiIdV1,
    KaigiInstructionWireV1,
    _account_id,
    _frame,
    _hash_bytes,
    _instruction_wire,
    _kaigi_id,
    _option,
    _schema_hash,
    _struct,
    _u32,
    _u64,
)
from .kaigi_private import (
    _invalid_statement,
    _KaigiSecretV1,
    _native,
    _network,
    _SECRET_BYTES,
)
from .numeric_v1 import KotodamaQuantity, NumericV1Codec, _encode_twos_complement

if TYPE_CHECKING:
    from .crypto import NetworkId

KAIGI_CLAIM_WINDOW_MIN_MS_V1: Final[int] = 600_000
"""Shortest claim window, 10 minutes."""
KAIGI_CLAIM_WINDOW_MAX_MS_V1: Final[int] = 86_400_000
"""Longest claim window, 24 hours."""
_VOUCHER_MAX_BYTES: Final[int] = 1024
_SIGNATURE_BYTES: Final[int] = 64
_BODY_SCHEMA_HASH: Final[bytes] = _schema_hash(
    "iroha_data_model::kaigi::session::KaigiUsageVoucherBodyV1"
)
_VOUCHER_SCHEMA_HASH: Final[bytes] = _schema_hash(
    "iroha_data_model::kaigi::session::KaigiUsageVoucherV1"
)


def _byte_array(value: bytes) -> bytes:
    """Encode a Rust byte array outside a derived record: a sequence of one-byte fields.

    As a direct field of a derived record such an array is raw bytes instead.
    """

    return _struct(*(value[index : index + 1] for index in range(len(value))))


def _quantity(value: KotodamaQuantity) -> bytes:
    mantissa = _encode_twos_complement(value.mantissa)
    return _struct(
        _u32(len(mantissa), "quantity mantissa length") + mantissa,
        _u32(value.scale, "quantity scale"),
    )


def _decimal(value: KotodamaQuantity) -> Fraction:
    return Fraction(value.mantissa, 10**value.scale)


@dataclass(frozen=True)
class KaigiCallInstanceV1:
    """One run of a typed call.

    A later call under the same name has another instance, so a deposit or voucher
    for one run is worth nothing in the next. ``instance`` is the hash that the ledger
    gave this run when it was created.
    """

    network_id: "NetworkId"
    call_id: KaigiIdV1
    instance: bytes

    def __post_init__(self) -> None:
        _network(self.network_id)
        _kaigi_id(self.call_id, "KaigiCallInstanceV1.call_id")
        instance = _hash_bytes(self.instance, "KaigiCallInstanceV1.instance")
        object.__setattr__(self, "instance", instance)


@dataclass(frozen=True)
class KaigiMediaKeyIdV1:
    """Identity of a member's media key: the 32-byte hash of the complete public key.

    The media key signs media handshakes off the ledger. Name a fresh key for each
    call; it is not an account key and can use any signature algorithm.
    """

    value: bytes

    def __post_init__(self) -> None:
        object.__setattr__(self, "value", _hash_bytes(self.value, "KaigiMediaKeyIdV1.value"))

    @classmethod
    def of(cls, public_key: str) -> "KaigiMediaKeyIdV1":
        """Identify a public key given as its canonical multihash."""

        return cls(_native("kaigi_media_key_id_v1", public_key))


@dataclass(frozen=True)
class KaigiTariffV1:
    """What the host charges for a call. Each member agrees when a deposit repeats it.

    ``asset_definition_id`` is the canonical Base58 literal and ``price_per_minute`` a
    canonical decimal. ``claim_window_ms`` is the time the host has to claim after a
    member leaves or the call closes.
    """

    asset_definition_id: str
    price_per_minute: str
    claim_window_ms: int

    def __post_init__(self) -> None:
        asset_definition_id_to_bytes(self.asset_definition_id)
        if self._price.mantissa == 0:
            raise _invalid_statement("the price per minute must be positive")
        _u64(self.claim_window_ms, "KaigiTariffV1.claim_window_ms")
        if not (
            KAIGI_CLAIM_WINDOW_MIN_MS_V1 <= self.claim_window_ms <= KAIGI_CLAIM_WINDOW_MAX_MS_V1
        ):
            raise _invalid_statement(
                f"the claim window must be {KAIGI_CLAIM_WINDOW_MIN_MS_V1} to "
                f"{KAIGI_CLAIM_WINDOW_MAX_MS_V1} ms"
            )

    @property
    def _price(self) -> KotodamaQuantity:
        return NumericV1Codec.decode_quantity_json(self.price_per_minute)

    def _payload(self) -> bytes:
        return _struct(
            _byte_array(asset_definition_id_to_bytes(self.asset_definition_id)),
            _quantity(self._price),
            _u64(self.claim_window_ms, "KaigiTariffV1.claim_window_ms"),
        )


@dataclass(frozen=True, eq=False)
class KaigiUsageVoucherBodyV1:
    """What a member acknowledges to the host.

    ``payer`` is the member's original account, ``serial`` the deposit the voucher draws
    on, and ``cumulative_ms`` all service received since that deposit.
    """

    network_id: "NetworkId"
    instance: bytes
    payer: str
    serial: int
    cumulative_ms: int

    def __post_init__(self) -> None:
        if type(self.cumulative_ms) is int and self.cumulative_ms == 0:
            raise _invalid_statement("a voucher must acknowledge some service")
        instance = _hash_bytes(self.instance, "KaigiUsageVoucherBodyV1.instance")
        payer, _ = _account_id(self.payer, "KaigiUsageVoucherBodyV1.payer")
        object.__setattr__(self, "instance", instance)
        object.__setattr__(self, "payer", payer)
        self._payload()

    @classmethod
    def for_call(
        cls, call: KaigiCallInstanceV1, *, payer: str, serial: int, cumulative_ms: int
    ) -> "KaigiUsageVoucherBodyV1":
        """Acknowledge service in one call."""

        return cls(call.network_id, call.instance, payer, serial, cumulative_ms)

    @property
    def frame(self) -> bytes:
        """Canonical Norito frame."""

        return _frame(self._payload(), _BODY_SCHEMA_HASH)

    def signing_digest(self) -> bytes:
        """Return the digest that the voucher key signs."""

        return _native("kaigi_voucher_digest_v1", self.frame)

    def _payload(self) -> bytes:
        return _struct(
            _network(self.network_id),
            self.instance,
            _account_id(self.payer, "KaigiUsageVoucherBodyV1.payer")[1],
            _u64(self.serial, "KaigiUsageVoucherBodyV1.serial"),
            _u64(self.cumulative_ms, "KaigiUsageVoucherBodyV1.cumulative_ms", positive=True),
        )

    def __eq__(self, other: object) -> bool:
        if not isinstance(other, KaigiUsageVoucherBodyV1):
            return NotImplemented
        return self._payload() == other._payload()

    def __hash__(self) -> int:
        return hash(self._payload())


@dataclass(frozen=True)
class KaigiUsageVoucherV1:
    """A member's signed acknowledgement of service received.

    The member sends it to the host off the ledger. ``signature`` is the Ed25519
    signature over the body's signing digest.
    """

    body: KaigiUsageVoucherBodyV1
    signature: bytes

    @classmethod
    def from_frame(cls, frame: bytes) -> "KaigiUsageVoucherV1":
        """Read one canonical voucher frame. This does not check the signature.

        Any other bytes raise :class:`KaigiProofErrorV1`.
        """

        from .crypto import NetworkId

        frame = bytes(frame)
        if len(frame) > _VOUCHER_MAX_BYTES:
            raise _invalid_statement("Kaigi usage voucher frame is too large")
        try:
            fields = _CompactReader(frame[40:], "Kaigi usage voucher")
            body = _CompactReader(fields.field("body"), "Kaigi usage voucher body")
            signature = fields.field("signature")
            if len(signature) != _SIGNATURE_BYTES:
                raise ValueError(f"the signature must contain {_SIGNATURE_BYTES} bytes")
            voucher = cls(
                KaigiUsageVoucherBodyV1(
                    network_id=NetworkId.from_bytes(body.field("network")),
                    instance=body.field("instance"),
                    payer=AccountAddress.from_canonical_bytes(body.field("payer")[8:]).to_i105(),
                    serial=int.from_bytes(body.field("serial"), "little"),
                    cumulative_ms=int.from_bytes(body.field("cumulative_ms"), "little"),
                ),
                bytes(signature),
            )
        except (TypeError, ValueError) as error:
            raise _invalid_statement(f"invalid Kaigi usage voucher frame: {error}") from error
        # One encoding per voucher: a foreign header, trailing and re-framed bytes differ here.
        if voucher.frame != frame:
            raise _invalid_statement("Kaigi usage voucher frame is not canonical")
        return voucher

    @property
    def frame(self) -> bytes:
        """Canonical Norito frame."""

        return _frame(self._payload(), _VOUCHER_SCHEMA_HASH)

    def verify(self, voucher_public_key: bytes) -> None:
        """Check the signature under the public voucher key that the deposit names.

        Raises :class:`KaigiProofErrorV1` unless that key signed exactly this voucher.
        """

        _native("verify_kaigi_voucher_v1", self.frame, bytes(voucher_public_key))

    def _payload(self) -> bytes:
        return _struct(self.body._payload(), self.signature)


class KaigiVoucherKeyV1(_KaigiSecretV1):
    """The Ed25519 key that signs one deposit's vouchers. It is not an account key.

    Use a new key for each deposit, and keep its exported bytes under owner-only
    custody until the deposit is closed.
    """

    __slots__ = ("_public_key",)
    _LABEL = "voucher key"

    def __init__(self, seed: bytes | bytearray | memoryview) -> None:
        super().__init__(seed)
        try:
            self._public_key: bytes = _native("kaigi_voucher_public_key_v1", self._borrow())
        except BaseException:
            self.close()
            raise

    @classmethod
    def generate(cls) -> "KaigiVoucherKeyV1":
        """Create a new key from the operating system's random source."""

        return cls(os.urandom(_SECRET_BYTES))

    @property
    def public_key(self) -> bytes:
        """The public key that the deposit names."""

        return self._public_key

    def sign(self, body: KaigiUsageVoucherBodyV1) -> KaigiUsageVoucherV1:
        """Acknowledge service. The host keeps only the newest voucher."""

        return KaigiUsageVoucherV1.from_frame(
            _native("sign_kaigi_voucher_v1", body.frame, self._borrow())
        )


class KaigiSessionCallsV1:
    """One builder per action that only typed calls have.

    Creating, joining, leaving and ending a call keep their own instructions.
    """

    @staticmethod
    def set_media_key(call_id: KaigiIdV1, media_key: KaigiMediaKeyIdV1) -> KaigiInstructionWireV1:
        """Vouch for the signer's media key in one call. Every change starts a new roster epoch."""

        return _instruction("media_key.set", call_id, _option(media_key.value, bytes))

    @staticmethod
    def withdraw_media_key(call_id: KaigiIdV1) -> KaigiInstructionWireV1:
        """Withdraw the signer's media key, which ends the signer's part in media."""

        return _instruction("media_key.set", call_id, _option(None, bytes))

    @staticmethod
    def set_tariff(call_id: KaigiIdV1, tariff: KaigiTariffV1) -> KaigiInstructionWireV1:
        """Set the price of the call. Only the host can, and only once."""

        return _instruction("tariff.set", call_id, tariff._payload())

    @staticmethod
    def fund_usage(
        call: KaigiCallInstanceV1,
        tariff: KaigiTariffV1,
        voucher_key: KaigiVoucherKeyV1,
        amount: str,
    ) -> KaigiInstructionWireV1:
        """Open a deposit of ``amount`` that pays for service in one call.

        The host can take at most this amount, only at ``tariff``, and only for service
        that ``voucher_key`` acknowledges. The ledger refuses a deposit whose instance or
        tariff differs from the stored one, and one that does not cover a minute.
        """

        quantity = NumericV1Codec.decode_quantity_json(amount)
        if _decimal(quantity) < _decimal(tariff._price):
            raise _invalid_statement("a first deposit must cover at least one minute")
        return _fund(call, tariff, voucher_key, quantity)

    @staticmethod
    def top_up_usage(
        call: KaigiCallInstanceV1,
        tariff: KaigiTariffV1,
        voucher_key: KaigiVoucherKeyV1,
        amount: str,
    ) -> KaigiInstructionWireV1:
        """Add any positive ``amount`` to the open deposit that names the same ``voucher_key``."""

        quantity = NumericV1Codec.decode_quantity_json(amount)
        if quantity.mantissa == 0:
            raise _invalid_statement("the amount must be positive")
        return _fund(call, tariff, voucher_key, quantity)

    @staticmethod
    def claim_usage(
        call: KaigiCallInstanceV1, voucher: KaigiUsageVoucherV1, voucher_public_key: bytes
    ) -> KaigiInstructionWireV1:
        """Claim payment with a member's newest voucher.

        The voucher must belong to this call and verify under the public voucher key of
        the member's certified deposit.
        """

        body = voucher.body
        if _network(body.network_id) != _network(call.network_id) or body.instance != call.instance:
            raise _invalid_statement("the voucher belongs to another network or call instance")
        voucher.verify(voucher_public_key)
        return _instruction("usage.claim", call.call_id, voucher._payload())

    @staticmethod
    def refund_usage(call_id: KaigiIdV1, payer: str) -> KaigiInstructionWireV1:
        """Return the rest of a deposit to ``payer``, the member's original account.

        This closes the deposit. The host can at any time; anyone can once the claim
        window has passed.
        """

        return _instruction("usage.refund", call_id, _account_id(payer, "payer")[1])

    @staticmethod
    def prune(call_id: KaigiIdV1) -> KaigiInstructionWireV1:
        """Remove a bounded part of a closed call.

        The ledger refuses this until seven days after the call closed. Repeat until the
        call is gone.
        """

        return _instruction("prune", call_id)


def _instruction(action: str, call_id: KaigiIdV1, *fields: bytes) -> KaigiInstructionWireV1:
    return _instruction_wire(
        f"iroha.kaigi.{action}.v1", _struct(_kaigi_id(call_id, "call_id"), *fields)
    )


def _fund(
    call: KaigiCallInstanceV1,
    tariff: KaigiTariffV1,
    voucher_key: KaigiVoucherKeyV1,
    quantity: KotodamaQuantity,
) -> KaigiInstructionWireV1:
    return _instruction(
        "usage.fund",
        call.call_id,
        call.instance,
        tariff._payload(),
        voucher_key.public_key,
        _quantity(quantity),
    )


__all__ = [
    "KAIGI_CLAIM_WINDOW_MAX_MS_V1",
    "KAIGI_CLAIM_WINDOW_MIN_MS_V1",
    "KaigiCallInstanceV1",
    "KaigiMediaKeyIdV1",
    "KaigiSessionCallsV1",
    "KaigiTariffV1",
    "KaigiUsageVoucherBodyV1",
    "KaigiUsageVoucherV1",
    "KaigiVoucherKeyV1",
]
