#!/usr/bin/env python3
"""Build the SORA 2 burn claim recipient table for Minamoto's adoption.

Purpose
    `specs/account_id_commitment.md` section 9.3.5, plan steps 3 and 4: from SORA 2
    burn records and Minamoto claim transactions, produce

    * the recipient table: one row per burn with its SORA 2 hash, block, amount,
      the retired recipient, the new recipient or the reason for manual review,
      and whether the burn is consumed;
    * the consumed set at height H: every applied claim transaction at or below H
      whose `sora_v2_claim_tx_hash` the executor accepts;
    * the SORA 2 hashes claimed more than once, and the claims that name no burn,
      carry a hash the executor does not accept, come after H, were rejected,
      name an alias recipient, pay a different amount or a different recipient;
    * the reconciliation against an optional export of the claim application's
      store;
    * `claim_refusal`, the predicate the claim application applies after adoption.

    Every function is pure over JSON values. The output has sorted keys, a stable
    row order and canonical spellings, and carries the SHA-256 digest of its own
    canonical rendering without the `digest` field; it does not depend on the
    order of the input records.

Recipient resolution
    A remark is `{"type":"soraNexusXorClaim","version":N,"recipient":"..."}`. The
    explicit `version` selects the parser and nothing else does:

    * version 1: the retired-layout parser of `scripts/account_rekey_vectors.py`
      (the claim path's `AccountAddress` decoder for chain 753 with its canonical
      spelling check), then the derived table `D`, then `R` of section 9.3.2;
    * version 2: the commitment-form parser of
      `scripts/account_id_commitment_vectors.py`; single-key and multisig only.

    Manual review, with a reason: a recipient in `D`; a remark that is not exactly
    one such object; a malformed literal; an invalid key; an unassigned curve; a
    key this tool cannot validate (BLS, GOST, SM2: the Rust codec decides); a
    commitment-form literal in a version 1 remark; several burns in one SORA 2
    transaction (a claim names only the transaction hash). A multisig recipient is
    flagged: it must be registered with its policy before the claim unless State
    at H already holds it, and that takes its own transaction.

Hash spelling
    `normalize_claim_hash` accepts what the executor accepts
    (`iroha_core::executor::metadata_string` then `is_sora_v2_tx_hash_literal`):
    a JSON string, trimmed with Rust's `str::trim`, an optional lowercase `0x`,
    then exactly 64 ASCII hex digits of either case. It returns the lowercase
    digits without the prefix.

Inputs (JSON files; see `build_table` for the record fields)
    --burns   SORA 2 burn records
    --claims  Minamoto claim transactions
    --height  H
    --derived optional: `D` at H, as retired ID and protocol domain and fields
    --store   optional: export of the claim application's store

TODO: delete this program and its tests after Minamoto's adoption (section 9.3.5,
plan step 6: the recipient table is frozen and the version 1 parser is deleted).
"""

from __future__ import annotations

import argparse
import hashlib
import json
import sys
from decimal import Decimal, InvalidOperation
from pathlib import Path
from typing import Any, Dict, Iterable, List, Mapping, Optional, Sequence, Tuple

SCRIPTS = Path(__file__).resolve().parent
if str(SCRIPTS) not in sys.path:
    sys.path.insert(0, str(SCRIPTS))

import account_rekey_vectors as rekey_vectors  # noqa: E402  (sibling module)

commitment = rekey_vectors.commitment

SCHEMA = "iroha.sora2-claim-recipient-table.v1"
CLAIM_REMARK_TYPE = "soraNexusXorClaim"
# Section 9.3.5: from this SORA 2 block, each burned XOR reserves one Minamoto XOR.
RESERVATION_START_BLOCK = 25_867_650
OUTCOMES = ("applied", "rejected")

# `char::is_whitespace` (Unicode White_Space), which Rust's `str::trim` removes.
# Python's `str.strip()` also removes U+001C..U+001F, so it is not used.
RUST_WHITESPACE = frozenset(
    "\u0009\u000a\u000b\u000c\u000d \u0085        "
    "         　"
)


class InputError(ValueError):
    """An input record that is not of the documented shape."""


class Review(Exception):
    """A recipient that is listed for manual review instead of being paid."""

    def __init__(self, reason: str, details: Optional[Dict[str, Any]] = None) -> None:
        super().__init__(reason)
        self.reason = reason
        self.details = details or {}


# ---- spellings --------------------------------------------------------------


def rust_trim(value: str) -> str:
    start, end = 0, len(value)
    while start < end and value[start] in RUST_WHITESPACE:
        start += 1
    while end > start and value[end - 1] in RUST_WHITESPACE:
        end -= 1
    return value[start:end]


def normalize_claim_hash(value: Any) -> Optional[str]:
    """The executor's reading of `sora_v2_claim_tx_hash`; `None` where it would not
    treat the transaction as a claim of a SORA 2 hash."""

    if not isinstance(value, str):
        return None
    trimmed = rust_trim(value)
    digits = trimmed[2:] if trimmed.startswith("0x") else trimmed
    if len(digits) != 64 or any(c not in "0123456789abcdefABCDEF" for c in digits):
        return None
    return digits.lower()


def canonical_amount(value: Any, what: str) -> Decimal:
    if not isinstance(value, str):
        raise InputError(f"{what}: amount must be a decimal string")
    try:
        amount = Decimal(value)
    except InvalidOperation as error:
        raise InputError(f"{what}: amount {value!r} is not a decimal") from error
    if not amount.is_finite() or amount < 0:
        raise InputError(f"{what}: amount {value!r} is not a finite non-negative decimal")
    return amount


def amount_text(amount: Decimal) -> str:
    return format(amount.normalize(), "f")


def _integer(record: Mapping[str, Any], key: str, what: str) -> int:
    value = record.get(key)
    if type(value) is not int or value < 0:
        raise InputError(f"{what}: `{key}` must be a non-negative integer")
    return value


# ---- remarks ----------------------------------------------------------------


def _object_without_repeats(pairs: List[Tuple[str, Any]]) -> Dict[str, Any]:
    keys = [key for key, _ in pairs]
    if len(set(keys)) != len(keys):
        raise Review("remark repeats a JSON key")
    return dict(pairs)


def _reject_constant(name: str) -> Any:
    raise Review(f"remark contains the non-JSON constant {name}")


def is_text(value: str) -> bool:
    """No lone surrogate: JSON admits `\\ud800`, UTF-8 output does not."""

    return not any("\ud800" <= c <= "\udfff" for c in value)


def escaped(value: Any) -> str:
    """A JSON value as ASCII JSON text, for echoing input that may not be text."""

    return json.dumps(value, ensure_ascii=True, sort_keys=True)


def remark_text(burn: Mapping[str, Any], what: str) -> str:
    """The remark as text: `remark` (text) or `remark_hex` (its UTF-8 bytes in hex,
    with or without `0x`). Exactly one of the two is given."""

    if ("remark" in burn) == ("remark_hex" in burn):
        raise InputError(f"{what}: give exactly one of `remark` and `remark_hex`")
    if "remark" in burn:
        if not isinstance(burn["remark"], str):
            raise InputError(f"{what}: `remark` must be a string")
        return burn["remark"]
    raw = burn["remark_hex"]
    if not isinstance(raw, str):
        raise InputError(f"{what}: `remark_hex` must be a string")
    digits = raw[2:] if raw.startswith("0x") else raw
    try:
        data = bytes.fromhex(digits) if all(c in "0123456789abcdefABCDEF" for c in digits) else None
    except ValueError:
        data = None
    if data is None:
        raise InputError(f"{what}: `remark_hex` is not hex")
    try:
        return data.decode("utf-8")
    except UnicodeDecodeError as error:
        raise Review("remark is not UTF-8") from error


def parse_remark(text: str) -> Tuple[int, str]:
    """`(version, recipient)` of a claim remark; `Review` for anything else."""

    try:
        value = json.loads(text, object_pairs_hook=_object_without_repeats, parse_constant=_reject_constant)
    except json.JSONDecodeError as error:
        raise Review("remark is not JSON") from error
    if not isinstance(value, dict):
        raise Review("remark is not a JSON object")
    if value.get("type") != CLAIM_REMARK_TYPE:
        raise Review(f"remark type is not {CLAIM_REMARK_TYPE}")
    if set(value) != {"type", "version", "recipient"}:
        raise Review("remark keys are not exactly type, version and recipient")
    version = value["version"]
    if type(version) is not int or version not in (1, 2):
        raise Review(f"remark version {json.dumps(version)} is not the JSON integer 1 or 2")
    recipient = value["recipient"]
    if not isinstance(recipient, str):
        raise Review("remark recipient is not a string")
    if not is_text(recipient):
        raise Review("remark recipient is not Unicode text (lone surrogate)")
    return version, recipient


# ---- recipients -------------------------------------------------------------


def derived_index(derived: Optional[Iterable[Mapping[str, Any]]]) -> Dict[str, Dict[str, Any]]:
    """`D` at H keyed by retired ID hex, each with the protocol ID it maps to."""

    index: Dict[str, Dict[str, Any]] = {}
    for number, entry in enumerate(derived or ()):
        what = f"derived record {number}"
        try:
            retired = bytes.fromhex(entry["retired_id_hex"])
            domain = entry["domain_ascii"].encode("ascii")
            fields = [bytes.fromhex(field) for field in entry["fields_hex"]]
        except (KeyError, TypeError, ValueError, AttributeError, UnicodeEncodeError) as error:
            raise InputError(f"{what}: needs retired_id_hex, domain_ascii and fields_hex") from error
        if retired.hex() in index:
            raise InputError(f"{what}: retired ID {retired.hex()} repeats")
        _, protocol = commitment.protocol_id(domain, fields)
        index[retired.hex()] = {"domain_ascii": entry["domain_ascii"], "protocol_id_hex": protocol.hex()}
    return index


def _new_recipient(identifier: bytes) -> Dict[str, str]:
    return {"id_hex": identifier.hex(), "i105": commitment.i105_encode(identifier, "sora")}


def _policy(controller: "rekey_vectors.RetiredController") -> Dict[str, Any]:
    return {
        "version": controller.version,
        "threshold": controller.threshold,
        "members": [
            {"algorithm": m.algorithm, "weight": m.weight, "public_key_hex": m.key.hex()}
            for m in controller.members
        ],
    }


def resolve_version_1(recipient: str, derived: Mapping[str, Mapping[str, Any]]) -> Dict[str, Any]:
    """Validate a retired literal, apply `D`, then `R`."""

    if rust_trim(recipient) != recipient or rekey_vectors.js_trim(recipient) != recipient:
        raise Review("recipient has surrounding whitespace")
    try:
        retired, controller = rekey_vectors.decode_retired_literal(recipient)
    except rekey_vectors.RetiredIdError as error:
        raise Review(f"{rekey_vectors.refusal_category(error)}: {error.code} ({error.detail})") from error
    resolved: Dict[str, Any] = {"retired_id_hex": retired.hex()}
    entry = derived.get(retired.hex())
    if entry is not None:
        raise Review(
            f"derived protocol account (D, domain {entry['domain_ascii']}): maps to protocol ID "
            f"{entry['protocol_id_hex']}, which no key controls",
            resolved,
        )
    if controller.key_check != "full":
        unchecked = sorted({a for a in controller.algorithms if a not in rekey_vectors.FULLY_CHECKED})
        raise Review(f"key validity of {', '.join(unchecked)} is not checked by this tool; "
                     "confirm with the Rust codec", resolved)
    resolved["new_recipient"] = _new_recipient(rekey_vectors.rekey(retired).new_id)
    if controller.kind == "multisig":
        resolved["multisig"] = {"policy": _policy(controller),
                                "needs_registration_unless_in_state_at_h": True}
    return resolved


def resolve_version_2(recipient: str) -> Dict[str, Any]:
    """Read a commitment-form literal (section 2): single-key or multisig only."""

    if rust_trim(recipient) != recipient or rekey_vectors.js_trim(recipient) != recipient:
        raise Review("recipient has surrounding whitespace")
    if not recipient.startswith("sora"):
        raise Review("malformed literal: not a `sora` commitment-form literal")
    try:
        identifier = commitment.i105_decode(recipient, "sora")
    except commitment.IdError as error:
        raise Review(f"malformed literal: {error.code}") from error
    except (KeyError, ValueError) as error:
        raise Review("malformed literal: not an I105 commitment-form literal") from error
    if commitment.i105_encode(identifier, "sora") != recipient:
        raise Review("malformed literal: not the canonical I105 spelling")
    parsed = commitment.parse_id(identifier)
    if parsed["class"] == "protocol":
        raise Review("protocol-class recipient: no key controls it")
    if parsed["class"] == "single" and parsed["curve_id"] not in rekey_vectors.ALGORITHM_BY_CURVE:
        raise Review(f"unassigned curve {parsed['curve_id']:#04x}")
    resolved: Dict[str, Any] = {"new_recipient": _new_recipient(identifier)}
    if parsed["class"] == "multisig":
        resolved["multisig"] = {"policy": None, "needs_registration_unless_in_state_at_h": True}
    return resolved


def resolve_recipient(remark: str, derived: Mapping[str, Mapping[str, Any]]) -> Dict[str, Any]:
    """Resolve one remark: `version`, `remark_recipient` (the literal the remark
    names; for version 1 the retired recipient), `retired_id_hex` for a decoded
    retired literal, and either `new_recipient` or `review_reason`."""

    try:
        version, recipient = parse_remark(remark)
    except Review as review:
        return {"version": None, "remark_recipient": None, "review_reason": review.reason}
    out: Dict[str, Any] = {"version": version, "remark_recipient": recipient}
    try:
        out.update(resolve_version_1(recipient, derived) if version == 1 else resolve_version_2(recipient))
    except Review as review:
        out.update(review.details)
        out["review_reason"] = review.reason
    return out


def claim_recipient(value: Any) -> Dict[str, Any]:
    """The executor's reading of `sora_nexus_claim_recipient` on Minamoto today
    (`metadata_string`, then `parse_account_literal_with_world`): a retired literal
    without `@`, otherwise an alias to resolve against State."""

    if not isinstance(value, str) or not rust_trim(value):
        return {"kind": "absent"}
    literal = rust_trim(value)
    if not is_text(literal):
        return {"kind": "unparseable", "literal": escaped(literal), "error": "not Unicode text"}
    if "@" in literal:
        return {"kind": "alias", "alias": literal}
    try:
        retired, _ = rekey_vectors.decode_retired_literal(literal)
    except rekey_vectors.RetiredIdError as error:
        return {"kind": "unparseable", "literal": literal, "error": error.code}
    return {"kind": "retired", "retired_id_hex": retired.hex()}


# ---- table ------------------------------------------------------------------


def _burns(burns: Sequence[Mapping[str, Any]]) -> List[Dict[str, Any]]:
    out, seen = [], set()
    for number, burn in enumerate(burns):
        what = f"burn record {number}"
        if not isinstance(burn, Mapping):
            raise InputError(f"{what}: not an object")
        tx_hash = normalize_claim_hash(burn.get("sora2_tx_hash"))
        if tx_hash is None:
            raise InputError(f"{what}: `sora2_tx_hash` is not a 64-digit hex hash")
        index = burn.get("burn_index", 0)
        if type(index) is not int or index < 0:
            raise InputError(f"{what}: `burn_index` must be a non-negative integer")
        if (tx_hash, index) in seen:
            raise InputError(f"{what}: burn {tx_hash} index {index} repeats")
        seen.add((tx_hash, index))
        record = {
            "sora2_tx_hash": tx_hash,
            "burn_index": index,
            "block": _integer(burn, "block", what),
            "amount": canonical_amount(burn.get("amount"), what),
            "remark": None,
            "remark_review": None,
        }
        try:
            record["remark"] = remark_text(burn, what)
        except Review as review:
            record["remark_review"] = review.reason
        out.append(record)
    return sorted(out, key=lambda b: (b["block"], b["sora2_tx_hash"], b["burn_index"]))


def _claims(claims: Sequence[Mapping[str, Any]]) -> List[Dict[str, Any]]:
    out, seen = [], set()
    for number, claim in enumerate(claims):
        what = f"claim record {number}"
        if not isinstance(claim, Mapping):
            raise InputError(f"{what}: not an object")
        tx_hash = claim.get("minamoto_tx_hash")
        if not isinstance(tx_hash, str) or not tx_hash:
            raise InputError(f"{what}: `minamoto_tx_hash` must be a string")
        if tx_hash in seen:
            raise InputError(f"{what}: Minamoto transaction {tx_hash} repeats")
        seen.add(tx_hash)
        if claim.get("outcome") not in OUTCOMES:
            raise InputError(f"{what}: `outcome` must be one of {', '.join(OUTCOMES)}")
        if "sora_v2_claim_tx_hash" not in claim:
            raise InputError(f"{what}: `sora_v2_claim_tx_hash` metadata is missing")
        out.append({
            "minamoto_tx_hash": tx_hash,
            "height": _integer(claim, "height", what),
            "outcome": claim["outcome"],
            "metadata_hash": escaped(claim["sora_v2_claim_tx_hash"]),
            "sora2_tx_hash": normalize_claim_hash(claim["sora_v2_claim_tx_hash"]),
            "recipient": claim_recipient(claim.get("sora_nexus_claim_recipient")),
            "recipient_metadata": escaped(claim.get("sora_nexus_claim_recipient")),
            "amount": canonical_amount(claim.get("amount"), what),
        })
    return sorted(out, key=lambda c: (c["height"], c["minamoto_tx_hash"]))


def _claim_view(claim: Mapping[str, Any]) -> Dict[str, Any]:
    return {
        "minamoto_tx_hash": claim["minamoto_tx_hash"],
        "height": claim["height"],
        "sora2_tx_hash": claim["sora2_tx_hash"],
        "recipient": claim["recipient"],
        "amount": amount_text(claim["amount"]),
    }


def consumed_set(claims: Sequence[Mapping[str, Any]], height: int) -> List[str]:
    """SORA 2 hashes of applied claims at or below `height` (records from `_claims`)."""

    return sorted({c["sora2_tx_hash"] for c in claims
                   if c["outcome"] == "applied" and c["height"] <= height and c["sora2_tx_hash"]})


def claim_refusal(value: Any, consumed: Iterable[str]) -> Optional[str]:
    """Why the claim application must refuse a claim of `value` after adoption, or
    `None` when the hash is claimable (section 9.3.5, plan step 3). Claims the
    application makes after H are added to `consumed` by the application."""

    normalized = normalize_claim_hash(value)
    if normalized is None:
        return "not a SORA 2 transaction hash the executor accepts"
    if normalized in set(consumed):
        return "SORA 2 hash already claimed"
    return None


def _reconcile(store: Sequence[Mapping[str, Any]], consumed: Sequence[str]) -> Dict[str, Any]:
    claimed, unparseable, repeated = set(), [], set()
    for number, record in enumerate(store):
        what = f"store record {number}"
        if not isinstance(record, Mapping) or type(record.get("claimed")) is not bool:
            raise InputError(f"{what}: needs `sora_v2_claim_tx_hash` and a boolean `claimed`")
        normalized = normalize_claim_hash(record.get("sora_v2_claim_tx_hash"))
        if normalized is None:
            unparseable.append(escaped(record.get("sora_v2_claim_tx_hash")))
            continue
        if record["claimed"]:
            if normalized in claimed:
                repeated.add(normalized)
            claimed.add(normalized)
    on_chain = set(consumed)
    return {
        "claimed_in_store_not_consumed_on_chain": sorted(claimed - on_chain),
        "consumed_on_chain_not_claimed_in_store": sorted(on_chain - claimed),
        "store_hashes_claimed_twice": sorted(repeated),
        "store_unparseable_hashes": sorted(unparseable),
    }


def _digest(records: Any) -> str:
    return hashlib.sha256(commitment.render(records).encode("utf-8")).hexdigest()


def _input_view(burns: List[Dict[str, Any]], claims: List[Dict[str, Any]]) -> Tuple[Any, Any]:
    burn_view = [{**b, "amount": amount_text(b["amount"]),
                  "remark": None if b["remark"] is None else escaped(b["remark"])} for b in burns]
    claim_view = [{key: (amount_text(value) if key == "amount" else value) for key, value in c.items()}
                  for c in claims]
    return burn_view, claim_view


def build_table(
    burns: Sequence[Mapping[str, Any]],
    claims: Sequence[Mapping[str, Any]],
    height: int,
    derived: Optional[Sequence[Mapping[str, Any]]] = None,
    store: Optional[Sequence[Mapping[str, Any]]] = None,
) -> Dict[str, Any]:
    """The recipient table and its lists.

    Burn record: `sora2_tx_hash`, `block`, `amount` (decimal string), `remark` or
    `remark_hex`, and `burn_index` when one SORA 2 transaction burned more than
    once. Claim record: `minamoto_tx_hash`, `height`, `outcome` (`applied` or
    `rejected`), `amount` (decimal string) and the transaction metadata values
    `sora_v2_claim_tx_hash` and `sora_nexus_claim_recipient` as committed.
    Derived record: `retired_id_hex`, `domain_ascii`, `fields_hex`. Store record:
    `sora_v2_claim_tx_hash` and boolean `claimed`.
    """

    if type(height) is not int or height < 0:
        raise InputError("height must be a non-negative integer")
    burn_records, claim_records = _burns(burns), _claims(claims)
    d_index = derived_index(derived)
    consumed = consumed_set(claim_records, height)
    applied = [c for c in claim_records if c["outcome"] == "applied" and c["height"] <= height]
    by_hash: Dict[str, List[Dict[str, Any]]] = {}
    for claim in applied:
        if claim["sora2_tx_hash"]:
            by_hash.setdefault(claim["sora2_tx_hash"], []).append(claim)
    burns_per_tx: Dict[str, int] = {}
    for burn in burn_records:
        burns_per_tx[burn["sora2_tx_hash"]] = burns_per_tx.get(burn["sora2_tx_hash"], 0) + 1

    rows, amount_mismatches, recipient_mismatches = [], [], []
    for burn in burn_records:
        if burn["remark_review"] is not None:
            resolved = {"version": None, "remark_recipient": None, "review_reason": burn["remark_review"]}
        else:
            resolved = resolve_recipient(burn["remark"], d_index)
        if burns_per_tx[burn["sora2_tx_hash"]] > 1 and "review_reason" not in resolved:
            resolved.pop("new_recipient", None)
            resolved["review_reason"] = ("several burns in one SORA 2 transaction; a claim names only "
                                         "the transaction hash")
        tx_claims = by_hash.get(burn["sora2_tx_hash"], [])
        row = {
            "sora2_tx_hash": burn["sora2_tx_hash"],
            "burn_index": burn["burn_index"],
            "block": burn["block"],
            "amount": amount_text(burn["amount"]),
            "before_reservation_start_block": burn["block"] < RESERVATION_START_BLOCK,
            "consumed": burn["sora2_tx_hash"] in consumed,
            "consumed_by": [c["minamoto_tx_hash"] for c in tx_claims],
            **resolved,
        }
        rows.append(row)
        for claim in tx_claims:
            if claim["amount"] != burn["amount"]:
                amount_mismatches.append({"sora2_tx_hash": burn["sora2_tx_hash"], "burn_index": burn["burn_index"],
                                          "burn_amount": row["amount"], "claim": _claim_view(claim),
                                          "before_reservation_start_block": row["before_reservation_start_block"]})
            paid = claim["recipient"].get("retired_id_hex")
            named = resolved.get("retired_id_hex")
            if paid is not None and named is not None and paid != named:
                recipient_mismatches.append({"sora2_tx_hash": burn["sora2_tx_hash"],
                                             "remark_retired_id_hex": named, "claim": _claim_view(claim)})

    burn_hashes = set(burns_per_tx)
    table: Dict[str, Any] = {
        "schema": SCHEMA,
        "specification": "specs/account_id_commitment.md section 9.3.5",
        "height": height,
        "reservation_start_block": RESERVATION_START_BLOCK,
        "inputs": {
            "burns_sha256": _digest(_input_view(burn_records, [])[0]),
            "claims_sha256": _digest(_input_view([], claim_records)[1]),
            "derived_sha256": _digest(sorted(d_index.items())) if derived is not None else None,
            "store_sha256": _digest(sorted(escaped(r) for r in store))
            if store is not None else None,
        },
        "rows": rows,
        "consumed_at_height": [_claim_view(c) for c in applied if c["sora2_tx_hash"]],
        "consumed_hashes": consumed,
        "claimed_more_than_once": [
            {"sora2_tx_hash": tx_hash, "claims": [_claim_view(c) for c in tx_claims]}
            for tx_hash, tx_claims in sorted(by_hash.items()) if len(tx_claims) > 1
        ],
        "orphan_claims": [_claim_view(c) for c in applied
                          if c["sora2_tx_hash"] and c["sora2_tx_hash"] not in burn_hashes],
        "unparseable_claim_hashes": [
            {"minamoto_tx_hash": c["minamoto_tx_hash"], "height": c["height"], "outcome": c["outcome"],
             "metadata_value": c["metadata_hash"]}
            for c in claim_records if c["sora2_tx_hash"] is None
        ],
        "claims_after_height": [_claim_view(c) for c in claim_records
                                if c["outcome"] == "applied" and c["height"] > height],
        "rejected_claims": [_claim_view(c) for c in claim_records if c["outcome"] == "rejected"],
        "alias_recipients_to_resolve_at_height": [
            {**_claim_view(c), "note": "resolve against State at H"}
            for c in claim_records if c["recipient"]["kind"] == "alias"
        ],
        "unparseable_claim_recipients": [_claim_view(c) for c in claim_records
                                         if c["recipient"]["kind"] in ("absent", "unparseable")],
        "amount_mismatches": amount_mismatches,
        "recipient_mismatches": recipient_mismatches,
        "reconciliation": _reconcile(store, consumed) if store is not None else None,
    }
    table["digest"] = _digest(table)
    return table


def render(table: Mapping[str, Any]) -> str:
    return commitment.render(table)


def _load(path: Optional[Path]) -> Any:
    return None if path is None else json.loads(path.read_text(encoding="utf-8"))


def main(arguments: Optional[Sequence[str]] = None) -> int:
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("--burns", type=Path, required=True)
    parser.add_argument("--claims", type=Path, required=True)
    parser.add_argument("--height", type=int, required=True)
    parser.add_argument("--derived", type=Path)
    parser.add_argument("--store", type=Path)
    parser.add_argument("--out", type=Path, help="write the table here instead of standard output")
    parsed = parser.parse_args(arguments)
    try:
        table = build_table(_load(parsed.burns), _load(parsed.claims), parsed.height,
                            _load(parsed.derived), _load(parsed.store))
    except (InputError, json.JSONDecodeError) as error:
        print(f"sora2 claim recipient table: {error}", file=sys.stderr)
        return 2
    text = render(table)
    if parsed.out is None:
        sys.stdout.write(text)
    else:
        parsed.out.write_text(text, encoding="utf-8")
        print(f"wrote {parsed.out}: {len(table['rows'])} rows, digest {table['digest']}")
    return 0


if __name__ == "__main__":
    sys.exit(main())
