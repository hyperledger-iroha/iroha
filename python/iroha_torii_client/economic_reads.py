"""Signed reads of SORA Parliament economic records.

Every method sends one account-signed GET and returns the original canonical
Norito frame. It first checks the record type, checksum and layout, and that the
frame names the network, record and account of the request. The frame is an
observation, not a finality proof, and its balances still need a typed decoder.
"""

from __future__ import annotations

from typing import Any, Callable, NamedTuple, Optional, Sequence

from ._account_id import decode_canonical_i105_account_id, encode_account_id_norito
from ._strict_json_response import read_bounded_identity_response
from .norito_frame import decode_norito_frame_payload

__all__ = ["ECONOMIC_READ_MAX_BYTES_V1", "EconomicReadsV1Mixin"]

ECONOMIC_READ_MAX_BYTES_V1 = 32 * 1024
_BASE = "/v1/gov/economics"
_NORITO = "application/x-norito"
_RECORDS = "iroha_data_model::governance::economics::reads"
_COMPACT_LEN_FLAG = 0x02
_HEIGHT_FIELD_BYTES = 9
_LOWER_HEX = frozenset("0123456789abcdef")


class _Record(NamedTuple):
    """A response type and the zero bytes its alignment puts after the header."""

    name: str
    padding: int


_FACILITY = _Record("FacilityReadV1", 8)
_MANDATE = _Record("MandateReadV1", 0)
_ORDER = _Record("OrderReadV1", 0)
_RECEIPT = _Record("ReceiptReadV1", 0)
_PETITION = _Record("PetitionReadV1", 0)
_PARTICIPATION = _Record("ParticipationReadV1", 0)
_OWN_PARTICIPATION = _Record("OwnParticipationReadV1", 0)


def _require_id(value: Any, name: str) -> str:
    if type(value) is not str or len(value) != 64 or not _LOWER_HEX.issuperset(value):
        raise ValueError(f"{name} must be exactly 64 lowercase hexadecimal characters")
    return value


def _id_field(identifier: str) -> bytes:
    """Encode a 32-byte array field, whose elements are framed one by one."""

    return b"\x40" + b"".join(bytes((1, byte)) for byte in bytes.fromhex(identifier))


def _account_field(account_id: str) -> bytes:
    encoded = encode_account_id_norito(decode_canonical_i105_account_id(account_id))
    return bytes((len(encoded),)) + encoded


def _check_economic_frame(
    body: bytes,
    record: _Record,
    *,
    context: str,
    network_id: str,
    identifiers: Sequence[str],
    account_id: Optional[str],
) -> bytes:
    """Return ``body`` when it is this record for exactly the requested identities."""

    payload = decode_norito_frame_payload(
        body,
        context=context,
        expected_type_name=f"{_RECORDS}::{record.name}",
        expected_padding_length=record.padding,
        expected_flags=_COMPACT_LEN_FLAG,
    )
    network = b"\x20" + bytes.fromhex(network_id[5:69])
    if not payload.startswith(network):
        raise ValueError(f"{context} belongs to another network")
    height_end = len(network) + _HEIGHT_FIELD_BYTES
    if payload[len(network) : len(network) + 1] != b"\x08":
        raise ValueError(f"{context} has no block height")
    subject = b"".join(map(_id_field, identifiers))
    if account_id is not None:
        subject += _account_field(account_id)
    if not payload.startswith(subject, height_end):
        raise ValueError(f"{context} describes another record")
    return body


class EconomicReadsV1Mixin:
    """Account-signed economic reads shared by both Torii clients."""

    _account_request: Callable[..., Any]
    _expect_status: Callable[..., None]

    # The Norito error envelope decoder of the client that uses this mixin.
    _economic_error_envelope: Optional[Callable[[Optional[str], bytes], Any]] = None

    def _read_economic_wire_v1(
        self,
        path: str,
        record: _Record,
        identifiers: Sequence[str],
        *,
        canonical_auth: Any,
        own: bool = False,
    ) -> bytes:
        context = "economic read"
        response = self._account_request(
            "GET",
            f"{_BASE}/{path}",
            canonical_auth=canonical_auth,
            headers={
                "Accept": _NORITO,
                "Accept-Encoding": "identity",
                "Cache-Control": "no-store",
            },
            stream=True,
            context=context,
        )
        self._expect_status(
            response,
            (200,),
            context=context,
            decode_error_envelope=type(self)._economic_error_envelope,
        )
        media_type = response.headers.get("Content-Type")
        if media_type != _NORITO:
            response.close()
            raise ValueError(f"{context} Content-Type must be exactly {_NORITO}")
        body = read_bounded_identity_response(
            response, ECONOMIC_READ_MAX_BYTES_V1, context, expected_content_type=_NORITO
        )
        return _check_economic_frame(
            body,
            record,
            context=context,
            network_id=canonical_auth.network_id,
            identifiers=identifiers,
            account_id=canonical_auth.account_id if own else None,
        )

    def get_economic_facility_wire_v1(self, facility_id: str, *, canonical_auth: Any) -> bytes:
        """Read ``FacilityReadV1``: admission, limits, public exposure and what the facility
        holds for the signer. Do not cache it."""

        name = _require_id(facility_id, "facility_id")
        return self._read_economic_wire_v1(
            f"facilities/{name}", _FACILITY, (name,), canonical_auth=canonical_auth, own=True
        )

    def get_economic_mandate_wire_v1(self, mandate_id: str, *, canonical_auth: Any) -> bytes:
        """Read ``MandateReadV1`` for one exact mandate digest."""

        name = _require_id(mandate_id, "mandate_id")
        return self._read_economic_wire_v1(
            f"mandates/{name}", _MANDATE, (name,), canonical_auth=canonical_auth
        )

    def get_economic_order_wire_v1(self, order_id: str, *, canonical_auth: Any) -> bytes:
        """Read ``OrderReadV1``: the servicing status of one order."""

        name = _require_id(order_id, "order_id")
        return self._read_economic_wire_v1(
            f"orders/{name}", _ORDER, (name,), canonical_auth=canonical_auth
        )

    def get_economic_receipt_wire_v1(self, operation_id: str, *, canonical_auth: Any) -> bytes:
        """Read ``ReceiptReadV1``: the public outcome of one operation."""

        name = _require_id(operation_id, "operation_id")
        return self._read_economic_wire_v1(
            f"receipts/{name}", _RECEIPT, (name,), canonical_auth=canonical_auth
        )

    def get_economic_petition_wire_v1(
        self, facility_id: str, case_id: str, *, canonical_auth: Any
    ) -> bytes:
        """Read ``PetitionReadV1``: the public docket of one case."""

        facility = _require_id(facility_id, "facility_id")
        case = _require_id(case_id, "case_id")
        return self._read_economic_wire_v1(
            f"facilities/{facility}/petitions/{case}",
            _PETITION,
            (facility, case),
            canonical_auth=canonical_auth,
        )

    def get_economic_participation_wire_v1(
        self, facility_id: str, *, canonical_auth: Any
    ) -> bytes:
        """Read ``ParticipationReadV1``: aggregate civic participation."""

        name = _require_id(facility_id, "facility_id")
        return self._read_economic_wire_v1(
            f"facilities/{name}/participation",
            _PARTICIPATION,
            (name,),
            canonical_auth=canonical_auth,
        )

    def get_own_economic_participation_wire_v1(
        self, facility_id: str, *, canonical_auth: Any
    ) -> bytes:
        """Read the signer's own ``OwnParticipationReadV1``. Do not cache it."""

        name = _require_id(facility_id, "facility_id")
        return self._read_economic_wire_v1(
            f"facilities/{name}/participation/me",
            _OWN_PARTICIPATION,
            (name,),
            canonical_auth=canonical_auth,
            own=True,
        )
