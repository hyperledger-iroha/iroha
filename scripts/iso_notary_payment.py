"""Validate V3 ISO journal payment context for the offline notary tools.

Python 3.11+. Populated native payments require the matching Torii executable
iroha-verify-iso-native-payment on PATH. It reads only the payment JSON on stdin.
"""

from __future__ import annotations

import json
import re
import subprocess
from collections.abc import Callable
from dataclasses import dataclass
from typing import Any

PAYMENT_KEYS = {"reported_return", "native_payment"}

_RETURN_STATES = {
    "pending_original": "Pending",
    "external_report": "Accepted",
    "original_rejected": "Rejected",
    "original_not_submitted": "Rejected",
    "invalid_terms": "Rejected",
}
_RETURN_KEYS = {
    "disposition",
    "original_message_id",
    "original_payload_hash",
    "original_transaction_hash",
    "amount",
    "currency",
    "reason_code",
}
# Same accepted identifier catalog as ivm::iso20022::validate_identifier(Currency).
_CURRENCIES = frozenset(
    """
AED AFN ALL AMD ANG AOA ARS AUD AWG AZN BAM BBD BDT BGN BHD BIF BMD BND BOB BOV BRL BSD BTN
BWP BYN BZD CAD CDF CHE CHF CHW CLF CLP CNY COP COU CRC CUC CUP CVE CZK DJF DKK DOP DZD EGP
ERN ETB EUR FJD FKP GBP GEL GHS GIP GMD GNF GTQ GYD HKD HNL HRK HTG HUF IDR ILS INR IQD IRR
ISK JMD JOD JPY KES KGS KHR KMF KPW KRW KWD KYD KZT LAK LBP LKR LRD LSL LYD MAD MDL MGA MKD
MMK MNT MOP MRU MUR MVR MWK MXN MXV MYR MZN NAD NGN NIO NOK NPR NZD OMR PAB PEN PGK PHP PKR
PLN PYG QAR RON RSD RUB RWF SAR SBD SCR SDG SEK SGD SHP SLL SOS SRD SSP STN SVC SYP SZL THB
TJS TMT TND TOP TRY TTD TWD TZS UAH UGX USD USN UYI UYU UYW UZS VED VES VND VUV WST XAF XAG
XAU XBA XBB XBC XBD XCD XDR XOF XPD XPF XPT XSU XTS XUA XXX YER ZAR ZMW ZWL
""".split()  # noqa: SIM905
)


def _verify_transaction_hash(value: Any, label: str) -> None:
    if type(value) is not str or not re.fullmatch("[0-9a-f]{63}[13579bdf]", value):
        raise ValueError(f"{label} must be a canonical Iroha hash")


def _verify_return(
    report: Any,
    record: dict[str, Any],
    label: str,
    clean_text: Callable[[Any, str], str],
) -> None:
    if type(report) is not dict or report.keys() != _RETURN_KEYS:
        raise ValueError(f"{label} must contain the exact reported return fields")
    # The original has another sender, so it may carry the same message id as this return.
    clean_text(report["original_message_id"], f"{label}.original_message_id")
    disposition = clean_text(report["disposition"], f"{label}.disposition")
    if report["reason_code"] is not None:
        clean_text(report["reason_code"], f"{label}.reason_code")
    if disposition not in _RETURN_STATES:
        raise ValueError(f"{label}.disposition is unknown")
    if (
        record["metadata"]["message_type"] != "pacs.004"
        or record["state"] != _RETURN_STATES[disposition]
        or record["ledger_tx_queued"]
        or record["context"]["native_payment"] is not None
        or record["transaction_hash"] is not None
        or record["settled_at_ms"] is not None
    ):
        raise ValueError(f"{label} is inconsistent with the enclosing return record")

    payload = report["original_payload_hash"]
    transaction = report["original_transaction_hash"]
    if payload is not None and (
        type(payload) is not str
        or not re.fullmatch("[0-9a-f]{64}", payload)
        or payload == "0" * 64
    ):
        raise ValueError(
            f"{label}.original_payload_hash must be a canonical nonzero SHA-256"
        )
    if transaction is not None:
        _verify_transaction_hash(transaction, f"{label}.original_transaction_hash")
    if (
        (payload is None and transaction is None)
        or (disposition == "original_not_submitted" and transaction is not None)
        or (
            disposition in ("external_report", "original_rejected")
            and transaction is None
        )
    ):
        raise ValueError(f"{label} has an invalid original binding for its disposition")

    # Rust Quantity has a signed 512-bit mantissa and a maximum scale of 28.
    amount = clean_text(report["amount"], f"{label}.amount")
    if (
        len(amount) > 155
        or not re.fullmatch(r"(?:0|[1-9][0-9]*)(?:\.[0-9]{0,27}[1-9])?", amount)
        or not 0 < int(amount.replace(".", "")) < (1 << 511)
    ):
        raise ValueError(f"{label}.amount must be a positive canonical quantity")
    if clean_text(report["currency"], f"{label}.currency") not in _CURRENCIES:
        raise ValueError(f"{label}.currency must be a supported currency")


def _verify_native(
    payment: Any,
    attempted_hash: str | None,
    label: str,
    clean_text: Callable[[Any, str], str],
) -> None:
    if type(payment) is not dict or payment.keys() != {
        "intent_frame",
        "carrier",
        "business_settlement",
        "conflicting_intent",
    }:
        raise ValueError(f"{label} must contain the exact native payment fields")
    if type(payment["conflicting_intent"]) is not bool:
        raise ValueError(f"{label}.conflicting_intent must be a boolean")
    carrier = payment["carrier"]
    if attempted_hash is not None or carrier is not None:
        _verify_transaction_hash(attempted_hash, f"{label} enclosing transaction_hash")
    if carrier is not None:
        if type(carrier) is not dict or carrier.keys() != {
            "height",
            "applied",
            "rejection",
        }:
            raise ValueError(f"{label}.carrier must contain the exact carrier fields")
        if type(carrier["height"]) is not int or not 2 <= carrier["height"] < (1 << 64):
            raise ValueError(
                f"{label}.carrier.height must be a block height of at least two"
            )
        if type(carrier["applied"]) is not bool or carrier["applied"] != (
            carrier["rejection"] is None
        ):
            raise ValueError(
                f"{label}.carrier has inconsistent applied and rejection fields"
            )
        if carrier["applied"] and payment["business_settlement"] is None:
            raise ValueError(
                f"{label} is missing the applied carrier's business settlement"
            )
        if carrier["rejection"] is not None:
            clean_text(carrier["rejection"], f"{label}.carrier.rejection")
    settlement = payment["business_settlement"]
    if settlement is not None:
        if type(settlement) is not dict or settlement.keys() != {
            "receipt_frame",
            "nexus_fee_frame",
            "transaction_hash",
        }:
            raise ValueError(
                f"{label}.business_settlement must contain the exact settlement fields"
            )
        if payment["conflicting_intent"]:
            raise ValueError(
                f"{label} cannot have a settlement for a conflicting intent"
            )
        _verify_transaction_hash(
            settlement["transaction_hash"],
            f"{label}.business_settlement.transaction_hash",
        )
    # Recovery owns the typed Norito schemas, exact frame encoding, and
    # intent/receipt/fee binding. Send the already checked JSON, never a path.
    try:
        result = subprocess.run(
            ["iroha-verify-iso-native-payment"],
            input=json.dumps(payment, ensure_ascii=False, separators=(",", ":")).encode(
                "utf-8"
            ),
            stdout=subprocess.DEVNULL,
            stderr=subprocess.DEVNULL,
            timeout=30,
            check=False,
        )
    except OSError as error:
        raise ValueError(
            f"{label} requires the matching iroha-verify-iso-native-payment on PATH"
        ) from error
    except subprocess.TimeoutExpired as error:
        raise ValueError(f"{label} timed out validating the native payment") from error
    if result.returncode != 0:
        raise ValueError(f"{label} failed Torii native payment validation")


def verify_payment_context(
    record: dict[str, Any], label: str, clean_text: Callable[[Any, str], str]
) -> None:
    """Check both required nullable fields after the enclosing metadata is validated."""

    def payment_text(value: Any, field: str) -> str:
        text = clean_text(value, field)
        if re.search(r"[\x80-\x9f]", text):
            raise ValueError(f"{field} must not contain control characters")
        return text

    report = record["context"]["reported_return"]
    if report is not None:
        _verify_return(report, record, f"{label}.reported_return", payment_text)
    payment = record["context"]["native_payment"]
    if payment is not None:
        _verify_native(
            payment, record["transaction_hash"], f"{label}.native_payment", payment_text
        )


_PARTY_BINDING_FIELDS = (
    "originator_participant_id",
    "counterparty_participant_id",
    "originator_financial_id",
    "counterparty_financial_id",
    "pinned_profile_id",
    "pinned_signature_policy",
    "pinned_profile_policy_sha256",
)


@dataclass(slots=True)
class _OriginalBinding:
    parties: dict[str, str]
    payload_hash: str | None
    transaction_hash: str | None


def _bind_pending_return(
    pending: dict[tuple[str, str], _OriginalBinding], source: dict[str, Any], label: str
) -> None:
    report = source["context"]["reported_return"]
    if report is None or report["disposition"] != "pending_original":
        return
    parties = source["parties"]
    if parties["admitting_participant_id"] != parties["counterparty_participant_id"]:
        raise ValueError(
            f"{label} pending return must be admitted by the original counterparty"
        )
    binding = _OriginalBinding(
        {key: parties[key] for key in _PARTY_BINDING_FIELDS},
        report["original_payload_hash"],
        report["original_transaction_hash"],
    )
    # Message ids are unique per sender, and the originator sent the original payment.
    original = (parties["originator_participant_id"], report["original_message_id"])
    previous = pending.get(original)
    if previous is None:
        pending[original] = binding
        return
    if (
        previous.parties != binding.parties
        or (
            previous.payload_hash
            and binding.payload_hash
            and previous.payload_hash != binding.payload_hash
        )
        or (
            previous.transaction_hash
            and binding.transaction_hash
            and previous.transaction_hash != binding.transaction_hash
        )
    ):
        raise ValueError(
            f"{label} pending returns disagree about their original payment"
        )
    previous.payload_hash = previous.payload_hash or binding.payload_hash
    previous.transaction_hash = previous.transaction_hash or binding.transaction_hash


def _check_pending_original(
    binding: _OriginalBinding,
    row: dict[str, Any],
    source: dict[str, Any] | None,
    label: str,
) -> None:
    family = row["message_type"]
    if (
        not isinstance(family, str)
        or not (
            family in ("pacs.008", "pacs.009")
            or family.startswith(("pacs.008.", "pacs.009."))
        )
        or (
            binding.payload_hash is not None
            and binding.payload_hash != row["payload_hash"]
        )
        or (
            row["profile_id"] is not None
            and row["profile_id"] != binding.parties["pinned_profile_id"]
        )
    ):
        raise ValueError(
            f"{label} original payment index conflicts with its pending return"
        )
    if source is None:
        return
    parties = source["parties"]
    if any(parties[key] != expected for key, expected in binding.parties.items()):
        raise ValueError(
            f"{label} original payment parties or policy conflict with its pending return"
        )
    if binding.transaction_hash is not None:
        payment = source["context"]["native_payment"]
        business_hash = source["transaction_hash"]
        if payment is not None:
            settlement = payment["business_settlement"]
            business_hash = (
                None if settlement is None else settlement["transaction_hash"]
            )
        if business_hash != binding.transaction_hash:
            raise ValueError(
                f"{label} original business transaction conflicts with its pending return"
            )


def verify_payment_sources(
    rows: list[Any],
    label: str,
    read_source: Callable[[dict[str, Any], str], dict[str, Any] | None],
) -> bool:
    """Read each available source once and validate pending returns against their indexed originals."""
    pending: dict[tuple[str, str], _OriginalBinding] = {}
    missing = False
    # Visit reports first so only bindings needed by pending reports survive a source read.
    for offset, row in enumerate(rows):
        if type(row) is not dict:
            raise ValueError(f"{label}.records[{offset}] must be an object")
        if row.get("message_type") == "pacs.004":
            source_label = f"{label}.records[{offset}].source"
            source = read_source(row, source_label)
            if source is None:
                missing = True
            else:
                _bind_pending_return(pending, source, source_label)
            del source
    for offset, row in enumerate(rows):
        binding = pending.pop(
            (row.get("admitting_participant_id"), row.get("message_id")), None
        )
        source_label = f"{label}.records[{offset}].source"
        if row.get("message_type") == "pacs.004":
            if binding is not None:
                raise ValueError(
                    f"{source_label} pending return references another return"
                )
            continue
        source = read_source(row, source_label)
        if source is None:
            missing = True
        if binding is not None:
            _check_pending_original(binding, row, source, source_label)
        del source
    if pending:
        raise ValueError(
            f"{label} pending return is missing its original payment in the audit index"
        )
    return missing
