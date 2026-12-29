"""What Torii answers about one Kaigi call.

``ToriiClient.get_kaigi_call`` returns :class:`KaigiCallViewV1`, which everyone can read, and
``ToriiClient.get_kaigi_call_participation`` returns :class:`KaigiParticipationV1` for the
account that signs the read. Private actions and typed calls take their state from them.
"""

from __future__ import annotations

from dataclasses import dataclass, field
from typing import TYPE_CHECKING, Any, Final, Mapping

from .kaigi import KaigiIdV1, _account_id, _u64
from .kaigi_private import (
    KaigiCallStateV1,
    KaigiProofErrorCodeV1,
    KaigiProofErrorV1,
    _hex_32,
    _invalid_statement,
)
from .kaigi_session import KaigiCallInstanceV1, KaigiTariffV1
from .numeric_v1 import NumericV1Codec

if TYPE_CHECKING:
    from .crypto import NetworkId

_STATUSES: Final[frozenset[str]] = frozenset({"active", "expired", "ended"})
_TARIFF_FIELDS: Final[tuple[str, ...]] = ("asset", "price_per_minute", "claim_window_ms")


def _exact(value: Any, names: tuple[str, ...], context: str) -> list[Any]:
    if not isinstance(value, Mapping) or set(value) != set(names):
        raise ValueError(f"{context} must have exactly the fields {', '.join(names)}")
    return [value[name] for name in names]


def _status(answer: Mapping[str, Any]) -> str:
    if answer["status"] not in _STATUSES:
        raise ValueError("unknown status")
    return answer["status"]


def _instance(
    network_id: "NetworkId", call_id: KaigiIdV1, answer: Mapping[str, Any]
) -> KaigiCallInstanceV1 | None:
    """Return the run of the call, which only a typed call has."""

    if "instance_hex" not in answer:
        return None
    return KaigiCallInstanceV1(
        network_id, call_id, _hex_32(answer["instance_hex"], "instance_hex")
    )


def _typed(instance: KaigiCallInstanceV1 | None) -> KaigiCallInstanceV1:
    if instance is None:
        raise _invalid_statement("the call is not a typed call")
    return instance


@dataclass(frozen=True)
class KaigiCallViewV1:
    """One call as the ledger shows it to everyone.

    ``status`` is ``active``, ``expired`` or ``ended``. ``tariff`` is what a member agrees to
    pay in a typed call, once the host has set it. Show it to the person before
    :meth:`KaigiSessionCallsV1.fund_usage`.
    """

    network_id: "NetworkId"
    call_id: KaigiIdV1
    status: str
    tariff: KaigiTariffV1 | None
    _instance: KaigiCallInstanceV1 | None = field(repr=False)

    @classmethod
    def _accept(
        cls, network_id: "NetworkId", call_id: KaigiIdV1, response: Any
    ) -> "KaigiCallViewV1":
        """Accept only the view of the requested call."""

        if not isinstance(response, Mapping):
            raise _invalid_statement("the call is not a JSON object")
        try:
            if KaigiIdV1.parse(response["call_id"]) != call_id:
                raise ValueError("it is another call")
            tariff = None
            if "tariff" in response:
                tariff = KaigiTariffV1(*_exact(response["tariff"], _TARIFF_FIELDS, "tariff"))
            instance = _instance(network_id, call_id, response)
            return cls(network_id, call_id, _status(response), tariff, instance)
        except KeyError as error:
            raise _invalid_statement(f"the call lacks {error.args[0]}") from error
        except (TypeError, ValueError) as error:
            raise _invalid_statement(f"invalid call: {error}") from error

    def call_instance(self) -> KaigiCallInstanceV1:
        """The run of a typed call that deposits, vouchers and claims name."""

        return _typed(self._instance)


@dataclass(frozen=True)
class KaigiDepositV1:
    """A member's open deposit in a typed call. Vouchers for it name its ``serial``.

    ``funded`` and ``paid`` are canonical decimals: what the member paid in and what the host
    was paid out. ``claimed_ms`` is the service that the host was paid for, ``metered_ms`` the
    time in the call before the current presence. ``present_since_ms`` is set while the member
    is in the call and ``departed_at_ms`` once it has left.
    """

    serial: int
    voucher_public_key: bytes
    funded: str
    paid: str
    claimed_ms: int
    metered_ms: int
    present_since_ms: int | None
    departed_at_ms: int | None

    @classmethod
    def _read(cls, value: Any) -> "KaigiDepositV1":
        serial, key, funded, paid, claimed, metered, since, departed = _exact(
            value,
            (
                "serial",
                "voucher_key",
                "funded",
                "paid",
                "claimed_ms",
                "metered_ms",
                "present_since_ms",
                "departed_at_ms",
            ),
            "deposit",
        )
        for number in (serial, claimed, metered):
            _u64(number, "deposit")
        for time in (since, departed):
            if time is not None:
                _u64(time, "deposit")
        for amount in (funded, paid):
            NumericV1Codec.decode_quantity_json(amount)
        return cls(
            serial, _hex_32(key, "voucher_key"), funded, paid, claimed, metered, since, departed
        )


@dataclass(frozen=True)
class KaigiParticipationV1:
    """One account's standing in one call, read from one committed state.

    ``original_account_id`` stays the same across rekeys. ``is_active`` means that the
    account is the host or joined and the call is live. ``admission_granted`` means that
    the room policy lets the account try to join now. ``status`` is ``active``,
    ``expired`` or ``ended``. ``deposit`` is the account's own open deposit in a typed call.
    When :class:`~iroha_python.KaigiStaleStateV1` recognizes a rejection, read the
    participation again and build a new instruction.
    """

    network_id: "NetworkId"
    call_id: KaigiIdV1
    original_account_id: str
    status: str
    is_host: bool
    is_active: bool
    admission_granted: bool
    deposit: KaigiDepositV1 | None
    _instance: KaigiCallInstanceV1 | None = field(repr=False)
    _response: Mapping[str, Any] = field(repr=False)

    @classmethod
    def _accept(
        cls, network_id: "NetworkId", call_id: KaigiIdV1, original_account_id: str, response: Any
    ) -> "KaigiParticipationV1":
        """Accept only the standing of the requested account in the requested call."""

        _, expected = _account_id(original_account_id, "original_account_id")
        if not isinstance(response, Mapping):
            raise _invalid_statement("participation is not a JSON object")
        try:
            if KaigiIdV1.parse(response["call_id"]) != call_id:
                raise ValueError("it belongs to another call")
            named = response["original_account_id"]
            if _account_id(named, "original_account_id")[1] != expected:
                raise KaigiProofErrorV1(
                    KaigiProofErrorCodeV1.INVALID_STATEMENT,
                    f"the call knows this member as {named}; "
                    "pass it as the original account if it is a former ID of yours",
                    named,
                )
            status = _status(response)
            flags = (response["is_host"], response["active"], response["admission_granted"])
            if any(type(flag) is not bool for flag in flags):
                raise TypeError("is_host, active and admission_granted must be booleans")
            deposit = KaigiDepositV1._read(response["deposit"]) if "deposit" in response else None
            instance = _instance(network_id, call_id, response)
        except KeyError as error:
            raise _invalid_statement(f"participation lacks {error.args[0]}") from error
        except (TypeError, ValueError) as error:
            raise _invalid_statement(f"invalid participation: {error}") from error
        return cls(
            network_id, call_id, named, status, *flags, deposit, instance, dict(response)
        )

    def call_state(self, *, host_id: str | None = None) -> KaigiCallStateV1:
        """State that join, leave, end and usage of an active private call bind.

        The ledger names the host only to its participants, so a first join passes the
        ``host_id`` from the invitation.
        """

        return KaigiCallStateV1.from_participation(
            self.network_id, self._response, host_id=host_id
        )

    def call_instance(self) -> KaigiCallInstanceV1:
        """The run of a typed call that deposits, vouchers and claims name."""

        return _typed(self._instance)


__all__ = ["KaigiCallViewV1", "KaigiDepositV1", "KaigiParticipationV1"]
