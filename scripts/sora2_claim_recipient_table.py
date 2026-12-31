#!/usr/bin/env python3
"""Build the SORA 2 burn claim recipient table for Minamoto's adoption.

Purpose
    `specs/account_id_commitment.md` section 9.3.5, plan steps 3 and 4: from SORA 2
    burn records, Minamoto claim transactions, the derived table `D` at H and the
    claim application's store, produce

    * the recipient table: one row per burn with its SORA 2 hash, block, amount,
      the retired recipient, the new recipient or the reason for manual review,
      whether the burn is consumed at H, and whether it is payable;
    * the consumed set at height H: every applied mint of the network XOR
      definition at or below H whose `sora_v2_claim_tx_hash` the executor accepts;
    * the SORA 2 hashes claimed more than once, and the claims that name no burn,
      carry a hash the executor does not accept, come after H, were rejected,
      name an alias recipient, pay a different amount or a different recipient,
      or whose metadata recipient is not the mint's destination;
    * the applied mints of any other asset (`other_asset_mints`), and the applied
      XOR mints signed by an account that is not an approved claim signer
      (`unexpected_authorities`);
    * the reconciliation against an export of the claim application's store;
    * the payment exclusions (`payment_exclusions`) and `claim_refusal`, the
      predicate the claim application applies after adoption.

    Every function is pure over JSON values. The output has sorted keys, a stable
    row order and canonical spellings, and carries the SHA-256 digest of its own
    canonical rendering without the `digest` field; it does not depend on the
    order of the input records.

What counts as a payment
    Any account can attach the claim metadata to any transaction, and can mint an
    asset that it defined. Only an applied mint of the network XOR definition
    (`--network-xor-definition`) therefore consumes a burn at or below H, holds
    it above H, or holds every burn when its hash is unreadable. A mint of any
    other asset is kept as evidence and never consumes, holds or blocks a claim:
    its destination and authority are not decoded, since an ID that the
    re-keying refuses must not refuse the whole input. An XOR mint by an
    account outside `--claim-authorities` still counts as a payment. That list
    only reports.

Payability
    A row is payable (`payable: true`) only when its burn is not consumed at H, it
    is not listed for review, and nothing holds it.

    Review (`review_code`, `review_reason`) follows the adoption import's
    `recipient_table` order. First check for several burns in one SORA 2
    transaction, since a claim names only the transaction hash. Next review
    burns before SORA 2 block 25,867,650, when one burned XOR began reserving
    one Minamoto XOR. Check zero amounts (`zero_amount`) and amounts beyond
    network precision (more than nine fractional digits) before checking the
    remark and recipient. Finally, a version 1 recipient that would be paid
    requires inventory evidence for `D` (`derived_inventory_unattested`).
    A verified burn whose remark cannot be read, a burn without a remark
    included, stays in the table as a `remark` review with the remark's original
    bytes (`remark_hex`). It is never dropped.

    Holds (`payment_holds`): an applied claim of the hash above H; a store record
    that marks the hash claimed while no applied claim at or below H does; a store
    record marked claimed whose hash the executor would not accept, which may
    name any burn, so it holds every row. While section 11 item 20 is open,
    the conservative default is to hold every row until each applied mint
    with an unreadable burn hash is reconciled, on either side of H.
    A hold preserves the resolution and historical `consumed` flag.

    `payment_exclusions` lists the consumed hashes at H and these holds. The
    claim application refuses a hash with `claim_refusal(value, exclusions)`,
    where `exclusions` is a `PaymentExclusions`: the published one
    (`PaymentExclusions.from_table`) with the application's own payments and
    reservations since the table was built added. It must reserve a hash durably
    before it signs the mint that pays it (section 9.3.1, blocker 1); this
    program decides nothing between runs.

The derived table and its evidence
    `D` decides whether a version 1 recipient is a derived account, which maps to
    a protocol ID nobody can spend from; it cannot be recognized from the
    recipient's bytes. Supply the records as `--derived` and the independently
    published `{"height": H, "count": n, "sha256": hex}` as `--derived-inventory`.
    The caller authenticates the inventory against the checkpoint publication
    (section 9.3.1, blocker 2). Hashing the submitted records alone cannot
    establish completeness. The table refuses mismatched evidence and includes
    the checked inventory in `inputs`. Without it every otherwise eligible
    version 1 row goes to review as `derived_inventory_unattested`.

    The digest (`derived_inventory_sha256`, the adoption import's
    `DerivedInventory::of`) is SHA-256 over `iroha:sora2-claim:derived-inventory:v1`
    and then, for each record in the byte order of its retired ID, the retired ID,
    the domain's ASCII bytes and the number of fields, then each field, every
    byte string preceded by its length and every length and count an unsigned
    64-bit big-endian integer.

Recipient resolution
    A remark is `{"type":"soraNexusXorClaim","version":N,"recipient":"..."}`. The
    explicit `version` selects the parser and nothing else does:

    * version 1: the retired-layout parser of `scripts/account_rekey_vectors.py`
      (the claim path's `AccountAddress` decoder for chain 753 with its canonical
      spelling check, every key validated as `iroha_crypto` validates it), then the
      derived table `D`, then `R` of section 9.3.2;
    * version 2: `AccountIdBytes::from_i105_for_discriminant` for chain 753, with
      its 16,384-symbol bound and its numeric-sentinel readings; single-key and
      multisig only.

    Manual review, with a code: a recipient in `D`; a malformed literal; a version
    1 literal longer than the decoder's bound (`resource_limit`, below); an invalid
    key; an unassigned curve; a commitment-form literal in a version 1 remark; a
    protocol ID or a non-canonical spelling in a version 2 remark. A multisig
    recipient is flagged: it must be registered with its policy before the claim
    unless State at H already holds it, and that takes its own transaction.

    A version 1 literal is checked against the Rust claim path's bound before
    anything else, its surrounding whitespace included
    (`remark_v1::exceeds_payload_bound`; decoding grows with the square of the
    length): more than 65,536 symbols after a named sentinel or after any
    canonical numeric sentinel, or more than that plus the longest sentinel (six
    symbols) in all, is a `resource_limit` review. Metadata recipients use the bounds
    of the layout at the mint height. A remark nested deeper than 32 JSON levels is a
    `remark` review before it is parsed (a claim remark is one flat object).

    `fixtures/account/sora2_claim_recipient_vectors.json` pins these answers; the
    adoption import's claim path gives the same ones.

Hash spelling
    `normalize_claim_hash` accepts what the executor accepts
    (`iroha_core::executor::metadata_string` then `is_sora_v2_tx_hash_literal`):
    a JSON string, trimmed with Rust's `str::trim`, an optional lowercase `0x`,
    then exactly 64 ASCII hex digits of either case. It returns the lowercase
    digits without the prefix. It reads claim metadata and store records.

    A burn record's hash comes from SORA 2's history, not from a claimant, and
    has one accepted spelling (`history_hash`, the adoption import's
    `Sora2TxHash::from_hex`): exactly 64 lowercase hex digits without a prefix.
    Any other spelling refuses the whole input, so two records of one
    transaction are never split into a readable and an unreadable one.

Amounts
    Decimal strings in a narrower syntax than `Numeric`'s parser: ASCII digits,
    optionally a point and more digits, no sign, exponent or separator, at most
    1,024 characters. In `Numeric`'s range: at most 28 fractional digits after
    trailing zeros are removed and a mantissa below 2^511, checked on the digits
    after leading zeros are removed, so the interpreter's integer conversion
    limit never changes what is accepted. They are compared and written exactly,
    with integers, never through a decimal context. A zero burn stays in
    review with its original decimal spelling. A positive burn can be paid
    only if the network XOR quantity represents it exactly (`XorQuantity`,
    at most nine fractional digits). Other amounts are recorded exactly
    for review (`amount_not_xor_quantity`).

Inputs (JSON files without repeated keys; see `build_table` for the record fields)
    --burns   SORA 2 burn records
    --claims  one record per mint of a Minamoto transaction that carries the claim
              metadata, with the asset definition, the signing authority and the
              mint's destination: retired IDs at or below H, adopted 50-byte IDs
              above it
    --height  H
    --network-xor-definition the network XOR asset definition (its UUID in hex)
    --claim-authorities the approved claim signers, a list of IDs in hex
    --derived the records of `D` at H
    --derived-inventory independently authenticated evidence, required for version 1 payment
    --store   the claim application's store export

TODO: delete this program and its tests after Minamoto's adoption (section 9.3.5,
plan step 6: the recipient table is frozen and the version 1 parser is deleted).
"""

from __future__ import annotations

import argparse
import dataclasses
import hashlib
import json
import re
import sys
from pathlib import Path
from typing import Any, Dict, FrozenSet, Iterable, List, Mapping, Optional, Sequence, Set, Tuple

SCRIPTS = Path(__file__).resolve().parent
if str(SCRIPTS) not in sys.path:
    sys.path.insert(0, str(SCRIPTS))

import account_rekey_vectors as rekey_vectors  # noqa: E402  (sibling module)
from account_rekey_vectors import (  # noqa: E402
    LONGEST_SENTINEL_SYMBOLS, MAX_PAYLOAD_SYMBOLS, exceeds_payload_bound, numeric_sentinel_digits,
)

commitment = rekey_vectors.commitment

SCHEMA = "iroha.sora2-claim-recipient-table.v1"
CLAIM_REMARK_TYPE = "soraNexusXorClaim"
SORA = rekey_vectors.SORA
# Section 9.3.5: from this SORA 2 block, each burned XOR reserves one Minamoto XOR.
RESERVATION_START_BLOCK = 25_867_650
OUTCOMES = ("applied", "rejected")
# `account::commitment::MAX_I105_PAYLOAD_SYMBOLS`, and the payload of the longest
# 50-byte ID literal (60 digits and the checksum).
COMMITMENT_MAX_PAYLOAD_SYMBOLS = 16_384
LONGEST_ID_PAYLOAD_SYMBOLS = 60 + commitment.CHECKSUM_LEN
# `iroha_primitives::numeric`: `MAX_DECIMAL_SCALE` and the 512-bit signed mantissa.
MAX_AMOUNT_SCALE = 28
AMOUNT_MANTISSA_BOUND = 1 << 511
AMOUNT_MANTISSA_DIGITS = len(str(AMOUNT_MANTISSA_BOUND))
AMOUNT_TEXT_LIMIT = 1024
# `iroha_primitives::numeric::XOR_QUANTITY_SCALE`: network XOR has nine decimals.
XOR_QUANTITY_SCALE = 9
# The adoption import's `BurnRemark` fields: `burn_index: u32`, `sora2_block: u64`.
BURN_INDEX_LIMIT = (1 << 32) - 1
BLOCK_LIMIT = (1 << 64) - 1
# A claim remark is one flat object; nesting deeper than this is reviewed unparsed.
MAX_REMARK_DEPTH = 32
DERIVED_INVENTORY_DOMAIN = b"iroha:sora2-claim:derived-inventory:v1"
# Retired IDs carry one key or a u16 count of weighted keys (sections 3.2 and 9.3.2).
MIN_KEY_BYTES = min(entry[3] for entry in commitment.ALGORITHMS)
MAX_KEY_BYTES = max(entry[4] for entry in commitment.ALGORITHMS)
MAX_RETIRED_ID_BYTES = 7 + 0xFFFF * (5 + MAX_KEY_BYTES)
HEX_BYTES = re.compile(r"[0-9a-f]+")
HISTORY_HASH = re.compile(r"[0-9a-f]{64}")
# `AssetDefinitionId::from_uuid_bytes`: a version 4 UUID of the RFC 4122 variant.
DEFINITION_HEX = re.compile(r"[0-9a-f]{12}4[0-9a-f]{3}[89ab][0-9a-f]{15}")
DECIMAL = re.compile(r"([0-9]+)(?:\.([0-9]+))?")

# `char::is_whitespace` (Unicode White_Space), which Rust's `str::trim` removes.
# Python's `str.strip()` also removes U+001C..U+001F, so it is not used.
RUST_WHITESPACE = frozenset(
    "\u0009\u000a\u000b\u000c\u000d \u0085        "
    "         　"
)

Amount = Tuple[int, int]  # (mantissa, scale), trailing fractional zeros removed


class InputError(ValueError):
    """An input record that is not of the documented shape."""


class Review(Exception):
    """A recipient that is listed for manual review instead of being paid."""

    def __init__(self, code: str, reason: str, details: Optional[Dict[str, Any]] = None) -> None:
        super().__init__(reason)
        self.code = code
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


def history_hash(value: Any) -> Optional[str]:
    """A SORA 2 transaction hash as a burn record from SORA 2's history spells it:
    exactly 64 lowercase hex digits without a prefix (the adoption import's
    `Sora2TxHash::from_hex`); `None` for any other value or spelling."""

    if not isinstance(value, str) or HISTORY_HASH.fullmatch(value) is None:
        return None
    return value


def canonical_amount(value: Any, what: str) -> Amount:
    """A decimal string as `Numeric`'s canonical `(mantissa, scale)`.

    The range is checked on the digits after leading zeros are removed, before
    any integer conversion, so the interpreter's conversion limit
    (`sys.set_int_max_str_digits`) never changes the answer."""

    if not isinstance(value, str):
        raise InputError(f"{what}: amount must be a decimal string")
    match = DECIMAL.fullmatch(value) if len(value) <= AMOUNT_TEXT_LIMIT else None
    if match is None:
        raise InputError(f"{what}: amount {value[:80]!r} is not ASCII digits with an optional fraction "
                         f"of at most {AMOUNT_TEXT_LIMIT} characters")
    whole, fraction = match.group(1), (match.group(2) or "").rstrip("0")
    if len(fraction) > MAX_AMOUNT_SCALE:
        raise InputError(f"{what}: amount {value[:80]!r} has more than {MAX_AMOUNT_SCALE} fractional digits")
    digits = (whole + fraction).lstrip("0")
    if len(digits) > AMOUNT_MANTISSA_DIGITS or (digits and int(digits) >= AMOUNT_MANTISSA_BOUND):
        raise InputError(f"{what}: amount {value[:80]!r} is outside Numeric's range")
    mantissa = int(digits) if digits else 0
    return mantissa, len(fraction) if mantissa else 0


def is_xor_quantity(amount: Amount) -> bool:
    """Whether the network XOR quantity represents `amount` exactly
    (`XorQuantity::try_from_quantity`: at most nine fractional digits)."""

    return amount[1] <= XOR_QUANTITY_SCALE


def amount_text(amount: Amount) -> str:
    """The exact canonical decimal text of an amount."""

    mantissa, scale = amount
    digits = str(mantissa)
    if scale == 0:
        return digits
    digits = digits.rjust(scale + 1, "0")
    return f"{digits[:-scale]}.{digits[-scale:]}"


def _integer(record: Mapping[str, Any], key: str, what: str, limit: int = BLOCK_LIMIT) -> int:
    value = record.get(key)
    if type(value) is not int or value < 0 or value > limit:
        raise InputError(f"{what}: `{key}` must be an integer from 0 to {limit}")
    return value


# ---- remarks ----------------------------------------------------------------


def _object_without_repeats(pairs: List[Tuple[str, Any]]) -> Dict[str, Any]:
    keys = [key for key, _ in pairs]
    if len(set(keys)) != len(keys):
        raise Review("remark", "remark repeats a JSON key")
    return dict(pairs)


def _reject_constant(name: str) -> Any:
    raise Review("remark", f"remark contains the non-JSON constant {name}")


def is_text(value: str) -> bool:
    """No lone surrogate: JSON admits `\\ud800`, UTF-8 output does not."""

    return not any("\ud800" <= c <= "\udfff" for c in value)


def escaped(value: Any) -> str:
    """A JSON value as ASCII JSON text, for echoing input that may not be text."""

    return json.dumps(value, ensure_ascii=True, sort_keys=True)


def read_remark(burn: Mapping[str, Any], what: str) -> Tuple[bytes, Optional[str]]:
    """The remark's original bytes and its text, `None` when they are not UTF-8.
    Exactly one of `remark` (text) and `remark_hex` (bytes in hex, with or without
    `0x`) is given. A burn without a remark is given as an empty `remark_hex`."""

    if ("remark" in burn) == ("remark_hex" in burn):
        raise InputError(f"{what}: give exactly one of `remark` and `remark_hex`")
    if "remark" in burn:
        if not isinstance(burn["remark"], str):
            raise InputError(f"{what}: `remark` must be a string")
        return burn["remark"].encode("utf-8", "surrogatepass"), burn["remark"]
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
        return data, data.decode("utf-8")
    except UnicodeDecodeError:
        return data, None


def json_depth_exceeds(text: str, limit: int) -> bool:
    """Whether arrays and objects in the JSON text `text` nest deeper than `limit`,
    counted outside strings in one pass, without parsing (so without recursion)."""

    depth, in_string, escape = 0, False, False
    for char in text:
        if in_string:
            if escape:
                escape = False
            elif char == "\\":
                escape = True
            elif char == '"':
                in_string = False
        elif char == '"':
            in_string = True
        elif char in "[{":
            depth += 1
            if depth > limit:
                return True
        elif char in "]}":
            depth -= 1
    return False


def _remark_integer(digits: str) -> int:
    """Only the integer version is meaningful. Bound conversion before int()."""

    if len(digits) > 20:
        raise Review("remark", "remark integer exceeds the version field")
    return int(digits)


def parse_remark(text: str) -> Tuple[int, str]:
    """`(version, recipient)` of a claim remark; `Review` for anything else. A
    remark nested deeper than `MAX_REMARK_DEPTH` is reviewed before it is parsed,
    so no remark can exhaust the parser's recursion."""

    if json_depth_exceeds(text, MAX_REMARK_DEPTH):
        raise Review("remark", f"remark nests JSON values deeper than {MAX_REMARK_DEPTH} levels")
    try:
        value = json.loads(text, object_pairs_hook=_object_without_repeats, parse_constant=_reject_constant,
                           parse_int=_remark_integer)
    except (json.JSONDecodeError, RecursionError) as error:
        raise Review("remark", "remark is not JSON") from error
    if not isinstance(value, dict):
        raise Review("remark", "remark is not a JSON object")
    if value.get("type") != CLAIM_REMARK_TYPE:
        raise Review("remark", f"remark type is not {CLAIM_REMARK_TYPE}")
    if set(value) != {"type", "version", "recipient"}:
        raise Review("remark", "remark keys are not exactly type, version and recipient")
    version = value["version"]
    if type(version) is not int or version not in (1, 2):
        raise Review("remark", f"remark version {json.dumps(version)} is not the JSON integer 1 or 2")
    recipient = value["recipient"]
    if not isinstance(recipient, str):
        raise Review("remark", "remark recipient is not a string")
    if not is_text(recipient):
        raise Review("remark", "remark recipient is not Unicode text (lone surrogate)")
    return version, recipient


# ---- recipients -------------------------------------------------------------


def derived_index(derived: Iterable[Mapping[str, Any]]) -> Dict[str, Dict[str, Any]]:
    """`D` at H keyed by retired ID hex, each with the protocol ID it maps to."""

    index: Dict[str, Dict[str, Any]] = {}
    for number, entry in enumerate(derived):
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
        index[retired.hex()] = {"domain_ascii": entry["domain_ascii"], "protocol_id_hex": protocol.hex(),
                                "fields_hex": [field.hex() for field in fields]}
    return index


def derived_inventory_sha256(index: Mapping[str, Mapping[str, Any]]) -> str:
    """The inventory digest of `D` (module docstring; the adoption import's
    `DerivedInventory::of`), over `derived_index`'s records."""

    def framed(data: bytes) -> bytes:
        return len(data).to_bytes(8, "big") + data

    digest = hashlib.sha256(DERIVED_INVENTORY_DOMAIN)
    for retired_hex in sorted(index):
        entry = index[retired_hex]
        digest.update(framed(bytes.fromhex(retired_hex)) + framed(entry["domain_ascii"].encode("ascii")))
        digest.update(len(entry["fields_hex"]).to_bytes(8, "big"))
        for field in entry["fields_hex"]:
            digest.update(framed(bytes.fromhex(field)))
    return digest.hexdigest()


def derived_inventory(derived: Sequence[Mapping[str, Any]], height: int,
                      inventory: Optional[Mapping[str, Any]]) -> Tuple[Dict[str, Dict[str, Any]], Optional[Dict[str, Any]]]:
    """Check D against the independently published count and SHA-256 at H."""

    if not isinstance(derived, Sequence) or isinstance(derived, (str, bytes)):
        raise InputError("`derived` must be a list of records")
    index = derived_index(derived)
    if inventory is None:
        return index, None
    if not isinstance(inventory, Mapping) or set(inventory) != {"height", "count", "sha256"}:
        raise InputError("`derived-inventory` must have exactly height, count and sha256")
    if type(inventory["height"]) is not int or inventory["height"] != height:
        raise InputError(f"derived inventory is at height {escaped(inventory['height'])}, not at H = {height}")
    if type(inventory["count"]) is not int or inventory["count"] != len(index):
        raise InputError(f"derived inventory names {escaped(inventory['count'])} records and holds {len(index)}")
    actual = derived_inventory_sha256(index)
    if inventory["sha256"] != actual:
        raise InputError(f"derived inventory names the digest {escaped(inventory['sha256'])[:80]}, records have {actual}")
    return index, {"height": height, "count": len(index), "sha256": actual}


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


def _retired_review(error: "rekey_vectors.RetiredIdError") -> Review:
    category = rekey_vectors.refusal_category(error)
    return Review(f"retired:{category}", f"{category}: {error.code} ({error.detail})")


def resolve_version_1(recipient: str, derived: Mapping[str, Mapping[str, Any]]) -> Dict[str, Any]:
    """Bound the literal (its whitespace included), then validate it as a retired
    literal, apply `D`, then `R`."""

    if exceeds_payload_bound(recipient):
        raise Review(
            "retired:resource_limit",
            f"resource_limit: ERR_DECODE_RESOURCE_LIMIT ({len(recipient)} symbols; the payload "
            f"bound is {MAX_PAYLOAD_SYMBOLS} after the sentinel)",
        )
    if rust_trim(recipient) != recipient or rekey_vectors.js_trim(recipient) != recipient:
        raise Review("surrounding_whitespace", "recipient has surrounding whitespace")
    try:
        retired, controller = rekey_vectors.decode_retired_literal(recipient)
    except rekey_vectors.RetiredIdError as error:
        raise _retired_review(error) from error
    resolved: Dict[str, Any] = {"retired_id_hex": retired.hex()}
    entry = derived.get(retired.hex())
    if entry is not None:
        raise Review(
            "derived_account",
            f"derived protocol account (D, domain {entry['domain_ascii']}): maps to protocol ID "
            f"{entry['protocol_id_hex']}, which no key controls",
            resolved,
        )
    resolved["new_recipient"] = _new_recipient(rekey_vectors.rekey(retired).new_id)
    if controller.kind == "multisig":
        resolved["multisig"] = {"policy": _policy(controller),
                                "needs_registration_unless_in_state_at_h": True}
    return resolved


def _commitment_payload_symbols(payload: str) -> int:
    """`check_i105_payload`: the bound, the alphabet, the minimum length."""

    symbols = len(payload)
    if symbols > COMMITMENT_MAX_PAYLOAD_SYMBOLS:
        raise commitment.IdError("ERR_DECODE_RESOURCE_LIMIT")
    if any(symbol not in commitment.SYMBOL_INDEX for symbol in payload):
        raise commitment.IdError("ERR_INVALID_I105_CHAR")
    if symbols <= commitment.CHECKSUM_LEN:
        raise commitment.IdError("ERR_I105_TOO_SHORT")
    return symbols


def _commitment_payload_bytes(payload: str) -> bytes:
    """`decode_i105_payload`: the checks, the conversion, the checksum."""

    _commitment_payload_symbols(payload)
    digits = [commitment.SYMBOL_INDEX[symbol] for symbol in payload]
    body, checksum = digits[:-commitment.CHECKSUM_LEN], digits[-commitment.CHECKSUM_LEN:]
    zeros = len(body) - len(body[next((i for i, d in enumerate(body) if d), len(body)):])
    number = 0
    for digit in body[zeros:]:
        number = number * 105 + digit
    data = b"\0" * zeros + (number.to_bytes((number.bit_length() + 7) // 8, "big") if number else b"")
    if commitment.i105_checksum(data) != checksum:
        raise commitment.IdError("ERR_CHECKSUM_MISMATCH")
    return data


def _commitment_numeric(rest: str, expected: int) -> Tuple[int, bytes]:
    """`decode_numeric_i105`: every reading is bounded before any conversion; each
    payload no longer than an ID literal's is converted, and of the longer ones
    only the reading under `expected`, else the first that passes its checks.
    The bound is checked on lengths, before any payload is copied."""

    if any(len(rest) - digits > COMMITMENT_MAX_PAYLOAD_SYMBOLS for digits in numeric_sentinel_digits(rest)):
        raise commitment.IdError("ERR_DECODE_RESOURCE_LIMIT")
    candidates = [rekey_vectors.numeric_candidate(rest, digits) for digits in range(1, 6)]
    checks: List[Optional[Tuple[bool, Any]]] = []
    for candidate in candidates:
        if candidate is None:
            checks.append(None)
            continue
        try:
            checks.append((True, _commitment_payload_symbols(candidate[1])))
        except commitment.IdError as error:
            checks.append((False, error.code))
    if (False, "ERR_DECODE_RESOURCE_LIMIT") in checks:
        raise commitment.IdError("ERR_DECODE_RESOURCE_LIMIT")
    long = [check is not None and check[0] and check[1] > LONGEST_ID_PAYLOAD_SYMBOLS for check in checks]
    preferred = next((i for i, c in enumerate(candidates) if c is not None and c[0] == expected), None)
    converted = preferred if preferred is not None and long[preferred] else next(
        (i for i in range(5) if long[i]), None)
    readings: List[Tuple[int, str, Any]] = []
    for index, candidate in enumerate(candidates):
        check = checks[index]
        if candidate is None or check is None:
            continue
        if not check[0]:
            readings.append((candidate[0], "undecodable", check[1]))
            continue
        if long[index] and index != converted:
            readings.append((candidate[0], "unread", None))
            continue
        try:
            data = _commitment_payload_bytes(candidate[1])
        except commitment.IdError as error:
            readings.append((candidate[0], "undecodable", error.code))
            continue
        try:
            commitment.parse_id(data)
        except commitment.IdError as error:
            readings.append((candidate[0], "refused", error.code))
            continue
        readings.append((candidate[0], "id", data))
    decoded = [(discriminant, value) for discriminant, kind, value in readings if kind == "id"]
    if len(decoded) > 1:
        raise commitment.IdError("ERR_UNSUPPORTED_ADDRESS_FORMAT")
    if decoded:
        return decoded[0]
    under_expected = next((r for r in readings if r[0] == expected), None)
    if under_expected is not None and under_expected[1] == "undecodable":
        raise commitment.IdError(under_expected[2])
    refused = next((r[2] for r in readings if r[1] == "refused"), None)
    undecodable = next((r[2] for r in readings if r[1] == "undecodable"), None)
    raise commitment.IdError(refused or undecodable or "ERR_MISSING_I105_SENTINEL")


def decode_commitment_literal(literal: str, expected: int = SORA) -> bytes:
    """`AccountIdBytes::from_i105_for_discriminant(literal, expected)` (section 2.4)."""

    for name, discriminant in rekey_vectors.SENTINELS.items():
        if literal.startswith(name):
            if len(literal) - len(name) > COMMITMENT_MAX_PAYLOAD_SYMBOLS:
                raise commitment.IdError("ERR_DECODE_RESOURCE_LIMIT")
            data = _commitment_payload_bytes(literal[len(name):])
            commitment.parse_id(data)
            found = discriminant
            break
    else:
        if not literal.startswith("n"):
            raise commitment.IdError("ERR_MISSING_I105_SENTINEL")
        # Even stripping the leading n would copy the entire suffix.
        digits = numeric_sentinel_digits(literal[1:LONGEST_SENTINEL_SYMBOLS])
        if not digits:
            raise commitment.IdError("ERR_MISSING_I105_SENTINEL")
        if len(literal) - 1 - min(digits) > COMMITMENT_MAX_PAYLOAD_SYMBOLS:
            raise commitment.IdError("ERR_DECODE_RESOURCE_LIMIT")
        found, data = _commitment_numeric(literal[1:], expected)
    if found != expected:
        raise commitment.IdError("ERR_UNEXPECTED_NETWORK_PREFIX")
    return data


def resolve_version_2(recipient: str) -> Dict[str, Any]:
    """Read a commitment-form literal (section 2): single-key or multisig only. A
    review after the literal decodes keeps the decoded ID (`decoded_id_hex`), which
    reconciliation compares with a claim's destination."""

    if rust_trim(recipient) != recipient or rekey_vectors.js_trim(recipient) != recipient:
        raise Review("surrounding_whitespace", "recipient has surrounding whitespace")
    try:
        identifier = decode_commitment_literal(recipient)
    except commitment.IdError as error:
        raise Review(f"commitment:{error.code}", f"malformed literal: {error.code}") from error
    decoded = {"decoded_id_hex": identifier.hex()}
    if commitment.i105_encode(identifier, "sora") != recipient:
        raise Review("non_canonical_spelling", "malformed literal: not the canonical I105 spelling", decoded)
    parsed = commitment.parse_id(identifier)
    if parsed["class"] == "protocol":
        raise Review("protocol_account", "protocol-class recipient: no key controls it", decoded)
    if parsed["class"] == "single" and parsed["curve_id"] not in rekey_vectors.ALGORITHM_BY_CURVE:
        raise Review("unassigned_curve", f"unassigned curve {parsed['curve_id']:#04x}", decoded)
    resolved: Dict[str, Any] = {"new_recipient": _new_recipient(identifier)}
    if parsed["class"] == "multisig":
        resolved["multisig"] = {"policy": None, "needs_registration_unless_in_state_at_h": True}
    return resolved


def resolve_literal(version: int, recipient: str, derived: Mapping[str, Mapping[str, Any]]) -> Dict[str, Any]:
    """Resolve a recipient with the parser its version selects: `retired_id_hex`
    for a decoded retired literal, and either `new_recipient` or `review_code` and
    `review_reason`. A version other than the integers 1 and 2 has no parser and is
    a `remark` review, as the adoption import's `TableReview::UnknownVersion` is."""

    try:
        if type(version) is not int or version not in (1, 2):
            raise Review("remark", f"remark version {escaped(version)} has no recipient parser")
        return resolve_version_1(recipient, derived) if version == 1 else resolve_version_2(recipient)
    except Review as review:
        return {**review.details, "review_code": review.code, "review_reason": review.reason}


def resolve_recipient(remark: str, derived: Mapping[str, Mapping[str, Any]]) -> Dict[str, Any]:
    """Resolve one remark: `version`, `remark_recipient` (the literal the remark
    names; for version 1 the retired recipient), and `resolve_literal`'s fields."""

    try:
        version, recipient = parse_remark(remark)
    except Review as review:
        return {"version": None, "remark_recipient": None, "review_code": review.code,
                "review_reason": review.reason}
    return {"version": version, "remark_recipient": recipient, **resolve_literal(version, recipient, derived)}


def claim_recipient(value: Any, *, adopted: bool) -> Dict[str, Any]:
    """Read the metadata with the layout at the claim height, after the
    executor's trimming. Aliases need a separate State lookup."""

    if not isinstance(value, str) or not rust_trim(value):
        return {"kind": "absent"}
    literal = rust_trim(value)
    if not is_text(literal):
        return {"kind": "unparseable", "literal": escaped(literal), "error": "not Unicode text"}
    if "@" in literal:
        return {"kind": "alias", "alias": literal}
    if adopted:
        try:
            return {"kind": "adopted", "new_id_hex": decode_commitment_literal(literal).hex()}
        except commitment.IdError as error:
            return {"kind": "unparseable", "literal": literal, "error": error.code}
    if exceeds_payload_bound(literal):
        return {"kind": "unparseable", "symbols": len(literal), "error": "ERR_DECODE_RESOURCE_LIMIT"}
    try:
        retired, _ = rekey_vectors.decode_retired_literal(literal)
    except rekey_vectors.RetiredIdError as error:
        return {"kind": "unparseable", "literal": literal, "error": error.code}
    return {"kind": "retired", "retired_id_hex": retired.hex()}


def _retired_mint_size_ok(value: str) -> bool:
    """Check the predecessor layout's size before matching or decoding the full hex.

    A single key has a four- or five-byte header with its key length.
    Multisig has a seven-byte header, then five bytes per member plus the
    key. Read only the four count digits to tighten its structural bound.
    """

    if len(value) % 2 or len(value) > 2 * MAX_RETIRED_ID_BYTES:
        return False
    size = len(value) // 2
    if value.startswith("0200"):
        return MIN_KEY_BYTES <= size - 4 <= 0xFF and value[6:8] == f"{size - 4:02x}"
    if value.startswith("0202"):
        return 0xFF < size - 5 <= MAX_KEY_BYTES and value[6:10] == f"{size - 5:04x}"
    if not value.startswith("0a01") or size < 7:
        return False
    try:
        count = int(value[10:14], 16)
    except ValueError:
        return False
    return count > 0 and count * (5 + MIN_KEY_BYTES) <= size - 7 <= count * (5 + MAX_KEY_BYTES)


def _mint_destination(claim: Mapping[str, Any], what: str, claim_height: int, height: int) -> str:
    """The mint's destination, the account the claim paid, in lowercase hex. The
    checkpoint selects the decoder: a claim at or below H paid a retired ID (the
    predecessor's layout), a claim above H the adopted 50-byte ID (section 2.3)."""

    value = claim.get("mint_destination_hex")
    layout = "retired ID" if claim_height <= height else "adopted 50-byte ID"
    if not isinstance(value, str):
        raise InputError(f"{what}: `mint_destination_hex` must be the destination's {layout} in lowercase hex")
    size_ok = _retired_mint_size_ok(value) if claim_height <= height else len(value) == 2 * commitment.ID_LEN
    if not size_ok:
        raise InputError(f"{what}: the mint destination at height {claim_height} has invalid length for a {layout}")
    if HEX_BYTES.fullmatch(value) is None:
        raise InputError(f"{what}: `mint_destination_hex` must be the destination's {layout} in lowercase hex")
    data = bytes.fromhex(value)
    try:
        if claim_height <= height:
            rekey_vectors.decode_retired_id(data)
        else:
            commitment.parse_id(data)
    except (rekey_vectors.RetiredIdError, commitment.IdError) as error:
        raise InputError(f"{what}: the mint destination at height {claim_height} is not a {layout}: "
                         f"{error.code}") from error
    return value


def _evidence_id(value: Any, what: str, key: str) -> str:
    """An account ID kept only as evidence: lowercase hex of plausible size, never
    decoded, because a stranger chooses the authority and the destination of its
    own mint and any ID the re-keying refuses would refuse the whole input."""

    if (not isinstance(value, str) or len(value) % 2 or not 0 < len(value) <= 2 * MAX_RETIRED_ID_BYTES
            or HEX_BYTES.fullmatch(value) is None):
        raise InputError(f"{what}: `{key}` must be an account ID in lowercase hex")
    return value


def _definition(value: Any, what: str) -> str:
    """An asset definition ID as the lowercase hex of its UUID bytes."""

    if not isinstance(value, str) or DEFINITION_HEX.fullmatch(value) is None:
        raise InputError(f"{what} must be an asset definition's version 4 UUID in 32 lowercase hex digits")
    return value


def _claim_authorities(authorities: Any) -> List[str]:
    """The approved claim signers, sorted. Retired and adopted IDs may both occur:
    their layouts cannot collide."""

    if not isinstance(authorities, Sequence) or isinstance(authorities, (str, bytes)):
        raise InputError("`claim-authorities` must be a list of account IDs")
    out = sorted(_evidence_id(value, f"claim authority {number}", "id") for number, value in enumerate(authorities))
    if len(set(out)) != len(out):
        raise InputError("`claim-authorities` repeats an account ID")
    return out


# ---- table ------------------------------------------------------------------


def _burns(burns: Sequence[Mapping[str, Any]]) -> List[Dict[str, Any]]:
    """The burn records in the adoption import's order (`VerifiedBurns`): SORA 2 block,
    hash, then the burn's index in its transaction. Each hash has the one spelling
    of `history_hash`, and a hash and index name one burn."""

    out, seen = [], set()
    for number, burn in enumerate(burns):
        what = f"burn record {number}"
        if not isinstance(burn, Mapping):
            raise InputError(f"{what}: not an object")
        tx_hash = history_hash(burn.get("sora2_tx_hash"))
        if tx_hash is None:
            raise InputError(f"{what}: `sora2_tx_hash` {escaped(burn.get('sora2_tx_hash'))[:80]} is not 64 "
                             "lowercase hex digits without a prefix (the one spelling of SORA 2's history)")
        index = burn.get("burn_index", 0)
        if type(index) is not int or index < 0 or index > BURN_INDEX_LIMIT:
            raise InputError(f"{what}: `burn_index` must be an integer from 0 to {BURN_INDEX_LIMIT}")
        if (tx_hash, index) in seen:
            raise InputError(f"{what}: burn {tx_hash} index {index} repeats")
        seen.add((tx_hash, index))
        amount = canonical_amount(burn.get("amount"), what)
        record = {
            "sora2_tx_hash": tx_hash,
            "burn_index": index,
            "block": _integer(burn, "block", what),
            "amount": amount,
            "amount_literal": burn["amount"] if amount[0] == 0 else amount_text(amount),
        }
        original, record["remark"] = read_remark(burn, what)
        record["remark_hex"] = original.hex()
        out.append(record)
    return sorted(out, key=lambda b: (b["block"], b["sora2_tx_hash"], b["burn_index"]))


def _claims(claims: Sequence[Mapping[str, Any]], height: int, definition: str) -> List[Dict[str, Any]]:
    """The claim records by height, transaction and mint. Only the destination of a
    mint of `definition`, the network XOR definition, is decoded."""

    out, seen = [], set()
    for number, claim in enumerate(claims):
        what = f"claim record {number}"
        if not isinstance(claim, Mapping):
            raise InputError(f"{what}: not an object")
        tx_hash = claim.get("minamoto_tx_hash")
        if not isinstance(tx_hash, str) or not tx_hash or not is_text(tx_hash):
            raise InputError(f"{what}: `minamoto_tx_hash` must be a string")
        mint_index = _integer(claim, "mint_index", what, BURN_INDEX_LIMIT)
        if (tx_hash, mint_index) in seen:
            raise InputError(f"{what}: Minamoto transaction {tx_hash} mint {mint_index} repeats")
        seen.add((tx_hash, mint_index))
        if claim.get("outcome") not in OUTCOMES:
            raise InputError(f"{what}: `outcome` must be one of {', '.join(OUTCOMES)}")
        if "sora_v2_claim_tx_hash" not in claim:
            raise InputError(f"{what}: `sora_v2_claim_tx_hash` metadata is missing")
        claim_height = _integer(claim, "height", what)
        minted = _definition(claim.get("asset_definition_hex"), f"{what}: `asset_definition_hex`")
        destination = (_mint_destination(claim, what, claim_height, height) if minted == definition
                       else _evidence_id(claim.get("mint_destination_hex"), what, "mint_destination_hex"))
        out.append({
            "minamoto_tx_hash": tx_hash,
            "mint_index": mint_index,
            "height": claim_height,
            "outcome": claim["outcome"],
            "metadata_hash": escaped(claim["sora_v2_claim_tx_hash"]),
            "sora2_tx_hash": normalize_claim_hash(claim["sora_v2_claim_tx_hash"]),
            "asset_definition_hex": minted,
            "authority_hex": _evidence_id(claim.get("authority_hex"), what, "authority_hex"),
            "mint_destination_hex": destination,
            "recipient_metadata": claim_recipient(claim.get("sora_nexus_claim_recipient"), adopted=claim_height > height),
            "recipient_metadata_value": escaped(claim.get("sora_nexus_claim_recipient")),
            "amount": canonical_amount(claim.get("amount"), what),
        })
    return sorted(out, key=lambda c: (c["height"], c["minamoto_tx_hash"], c["mint_index"]))


def _claim_view(claim: Mapping[str, Any]) -> Dict[str, Any]:
    return {
        "minamoto_tx_hash": claim["minamoto_tx_hash"],
        "mint_index": claim["mint_index"],
        "height": claim["height"],
        "sora2_tx_hash": claim["sora2_tx_hash"],
        "asset_definition_hex": claim["asset_definition_hex"],
        "authority_hex": claim["authority_hex"],
        "mint_destination_hex": claim["mint_destination_hex"],
        "recipient_metadata": claim["recipient_metadata"],
        "amount": amount_text(claim["amount"]),
    }


def consumed_set(claims: Sequence[Mapping[str, Any]], height: int) -> List[str]:
    """SORA 2 hashes of applied claims at or below `height` (XOR records from `_claims`)."""

    return sorted({c["sora2_tx_hash"] for c in claims
                   if c["outcome"] == "applied" and c["height"] <= height and c["sora2_tx_hash"]})


HOLD_REASONS = {
    "unparseable_applied_claim_hash": "an applied XOR mint has an unreadable SORA 2 hash, reconcile before payment",
    "claimed_after_height": "SORA 2 hash claimed after H",
    "store_claimed_not_consumed_at_height": "the claim application's store marks the SORA 2 hash claimed while "
                                            "no applied claim at or below H does: reconcile first",
    "store_has_unparseable_claimed_hash": "the claim application's store marks claimed a hash the executor "
                                          "does not accept, which may name any burn: every claim waits for "
                                          "reconciliation",
}


@dataclasses.dataclass(frozen=True)
class PaymentExclusions:
    """What excludes a SORA 2 hash from payment now (section 9.3.5, plan step 3),
    the adoption import's `PaymentExclusions`: the consumed set at H and the current
    holds. Every field is required: there is no exclusion set without the holds.
    A claim here is a mint of the network XOR definition.

    `consumed_at_height`: normalized hashes of applied claims at or below H.
    `claimed_after_height`: normalized hashes of applied claims above H, and the
    claim application's own payments since. `store_claimed_not_consumed_at_height`:
    hashes the application's store marks claimed (its durable reservations
    included) that no applied claim at or below H consumes.
    `store_unparseable_claimed_hashes`: store values marked claimed that the
    executor would not accept. `unparseable_applied_claims` lists Minamoto
    transaction IDs whose applied mints cannot be assigned a burn. Either
    unresolved list holds every claim until reconciliation."""

    consumed_at_height: FrozenSet[str]
    claimed_after_height: FrozenSet[str]
    store_claimed_not_consumed_at_height: FrozenSet[str]
    store_unparseable_claimed_hashes: Tuple[str, ...]
    unparseable_applied_claims: Tuple[str, ...]

    def __post_init__(self) -> None:
        for field in dataclasses.fields(self):
            value = getattr(self, field.name)
            if field.name in ("store_unparseable_claimed_hashes", "unparseable_applied_claims"):
                if not isinstance(value, tuple) or not all(isinstance(item, str) for item in value):
                    raise TypeError(f"PaymentExclusions.{field.name} must be a tuple of strings")
            elif not isinstance(value, frozenset) or any(history_hash(item) is None for item in value):
                raise TypeError(f"PaymentExclusions.{field.name} must be a frozenset of normalized hashes")

    @classmethod
    def from_table(cls, table: Mapping[str, Any]) -> "PaymentExclusions":
        """Read every exclusion list without treating a string as a list of keys."""

        published = table.get("payment_exclusions")
        if not isinstance(published, Mapping) or set(published) != {field.name for field in dataclasses.fields(cls)}:
            raise InputError("expected every payment exclusion list")
        for key, values in published.items():
            if not isinstance(values, list) or not all(isinstance(item, str) for item in values):
                raise InputError(f"payment_exclusions.{key} must be a list of strings")
        return cls(
            consumed_at_height=frozenset(published["consumed_at_height"]),
            claimed_after_height=frozenset(published["claimed_after_height"]),
            store_claimed_not_consumed_at_height=frozenset(published["store_claimed_not_consumed_at_height"]),
            store_unparseable_claimed_hashes=tuple(published["store_unparseable_claimed_hashes"]),
            unparseable_applied_claims=tuple(published["unparseable_applied_claims"]),
        )

    def holds(self, normalized: str) -> List[str]:
        """The holds on a normalized hash, in the order of `payment_holds`."""

        found = []
        if normalized in self.claimed_after_height:
            found.append("claimed_after_height")
        if normalized in self.store_claimed_not_consumed_at_height:
            found.append("store_claimed_not_consumed_at_height")
        if self.store_unparseable_claimed_hashes:
            found.append("store_has_unparseable_claimed_hash")
        # Conservative default while section 11 item 20 is open. An applied
        # mint with no readable burn hash can correspond to any payment.
        if self.unparseable_applied_claims:
            found.append("unparseable_applied_claim_hash")
        return found


def claim_refusal(value: Any, exclusions: PaymentExclusions) -> Optional[str]:
    """Why the claim application must refuse a claim of `value` now, or `None` when
    the hash alone does not exclude it (section 9.3.5, plan step 3): not a hash the
    executor accepts, consumed at H, then each hold of `exclusions`. The burns of
    the transaction, its recipient and its amount are decided after this (the adoption
    import's `decide_claims`)."""

    if not isinstance(exclusions, PaymentExclusions):
        raise TypeError("claim_refusal needs the current PaymentExclusions, not a consumed set alone")
    normalized = normalize_claim_hash(value)
    if normalized is None:
        return "not a SORA 2 transaction hash the executor accepts"
    if normalized in exclusions.consumed_at_height:
        return "SORA 2 hash already claimed"
    holds = exclusions.holds(normalized)
    if holds:
        return HOLD_REASONS[holds[0]]
    return None


def _reconcile(store: Sequence[Mapping[str, Any]], consumed: Sequence[str]) -> Dict[str, Any]:
    claimed, unparseable, unparseable_claimed, repeated = set(), [], [], set()
    for number, record in enumerate(store):
        what = f"store record {number}"
        if not isinstance(record, Mapping) or type(record.get("claimed")) is not bool:
            raise InputError(f"{what}: needs `sora_v2_claim_tx_hash` and a boolean `claimed`")
        normalized = normalize_claim_hash(record.get("sora_v2_claim_tx_hash"))
        if normalized is None:
            unparseable.append(escaped(record.get("sora_v2_claim_tx_hash")))
            if record["claimed"]:
                unparseable_claimed.append(escaped(record.get("sora_v2_claim_tx_hash")))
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
        "store_unparseable_claimed_hashes": sorted(unparseable_claimed),
    }


def _digest(records: Any) -> str:
    return hashlib.sha256(commitment.render(records).encode("utf-8")).hexdigest()


def _input_view(burns: List[Dict[str, Any]], claims: List[Dict[str, Any]]) -> Tuple[Any, Any]:
    # `remark_hex` has the original bytes, so two unreadable remarks never look alike.
    burn_view = [{key: value for key, value in b.items() if key != "remark"} for b in burns]
    for row in burn_view:
        row["amount"] = row.pop("amount_literal")
    claim_view = [{key: (amount_text(value) if key == "amount" else value) for key, value in c.items()}
                  for c in claims]
    return burn_view, claim_view


def _rekeyed_hex(retired_hex: str, derived: Mapping[str, Mapping[str, Any]]) -> str:
    """The ID a retired destination maps to: `D` first, then `R`."""

    entry = derived.get(retired_hex)
    if entry is not None:
        return entry["protocol_id_hex"]
    return rekey_vectors.rekey(bytes.fromhex(retired_hex)).new_id.hex()


def _comparison(resolved: Mapping[str, Any], d_index: Mapping[str, Any]) -> Dict[str, Optional[str]]:
    """The IDs a claim's destination is compared with, whatever the row's
    eligibility: the retired ID a version 1 remark names and the ID it maps to (`D`
    first, then `R`), or the ID a version 2 remark decodes to."""

    retired = resolved.get("retired_id_hex")
    if retired is not None:
        return {"retired_id_hex": retired, "new_id_hex": _rekeyed_hex(retired, d_index)}
    new = resolved.get("new_recipient", {}).get("id_hex") or resolved.get("decoded_id_hex")
    return {"retired_id_hex": None, "new_id_hex": new}


def _row_review(burn: Mapping[str, Any], burns_in_tx: int, d_index: Mapping[str, Any],
                attested: bool) -> Tuple[Dict[str, Any], Dict[str, Optional[str]]]:
    """The remark's resolution, then the row's review in the adoption import's order:
    several burns, the reservation start, the amount, the remark, the recipient,
    then a version 1 recipient without evidence for `D`. Also the IDs a claim's
    destination is compared with, kept before any review."""

    if burn["remark"] is None:
        resolved = {"version": None, "remark_recipient": None, "review_code": "remark",
                    "review_reason": "remark is not UTF-8"}
    else:
        resolved = resolve_recipient(burn["remark"], d_index)
    if resolved["version"] is None:
        resolved["remark_hex"] = burn["remark_hex"]
    comparison = _comparison(resolved, d_index)
    held: Optional[Tuple[str, str]] = None
    if burns_in_tx > 1:
        held = ("several_burns", f"several burns ({burns_in_tx}) in one SORA 2 transaction; a claim "
                                 "names only the transaction hash")
    elif burn["block"] < RESERVATION_START_BLOCK:
        held = ("before_reservation_start", f"burned before SORA 2 block {RESERVATION_START_BLOCK:,}, "
                                            "from which each burned XOR reserves one Minamoto XOR: "
                                            "eligibility and amount need review")
    elif burn["amount"][0] == 0:
        held = ("zero_amount", "a zero burn reserves no XOR")
    elif not is_xor_quantity(burn["amount"]):
        held = ("amount_not_xor_quantity", f"amount {amount_text(burn['amount'])} has {burn['amount'][1]} "
                                           f"fractional digits; network XOR has {XOR_QUANTITY_SCALE}")
    elif "review_code" not in resolved and resolved["version"] == 1 and not attested:
        held = ("derived_inventory_unattested", "version 1 recipient read without evidence that D is the "
                                                "complete derived inventory at H: it may be a derived account")
    if held is not None:
        resolved.pop("new_recipient", None)
        resolved["review_code"], resolved["review_reason"] = held
    return resolved, comparison


def _paid_elsewhere(claim: Mapping[str, Any], comparison: Mapping[str, Optional[str]],
                    d_index: Mapping[str, Any], height: int) -> bool:
    """Whether a claim's mint paid another account than the remark names: a
    retired destination (at or below H) against the retired ID, or mapped through
    `D` and `R` against a version 2 remark's ID; an adopted destination (above H)
    against the ID the remark maps to."""

    paid = claim["mint_destination_hex"]
    if claim["height"] <= height:
        if comparison["retired_id_hex"] is not None:
            return paid != comparison["retired_id_hex"]
        return comparison["new_id_hex"] is not None and _rekeyed_hex(paid, d_index) != comparison["new_id_hex"]
    return comparison["new_id_hex"] is not None and paid != comparison["new_id_hex"]


def build_table(
    burns: Sequence[Mapping[str, Any]],
    claims: Sequence[Mapping[str, Any]],
    height: int,
    derived: Sequence[Mapping[str, Any]],
    store: Sequence[Mapping[str, Any]],
    *,
    definition: str,
    authorities: Sequence[str],
    inventory: Optional[Mapping[str, Any]] = None,
) -> Dict[str, Any]:
    """The recipient table and its lists.

    Burn record: `sora2_tx_hash` (64 lowercase hex digits), `block`, `amount`
    (decimal string), `remark` or `remark_hex` (empty for a burn without a
    remark), and `burn_index`, the burn's position in its SORA 2 transaction (0
    when omitted). Claim record, one for each mint that an applied transaction
    executed (contracts and triggers included) or a rejected one names:
    `minamoto_tx_hash`, `mint_index` (the mint's position in the transaction),
    `height`, `outcome` (`applied` or `rejected`), `asset_definition_hex`,
    `authority_hex` (the signer), `amount` (decimal string),
    `mint_destination_hex` (the ID the mint paid), and the transaction metadata
    values `sora_v2_claim_tx_hash` and `sora_nexus_claim_recipient` as
    committed. IDs are retired at or below H and adopted above it. Derived:
    each record has `retired_id_hex`, `domain_ascii` and `fields_hex`.
    The independently published `inventory` attests D at H. Each store record
    carries `sora_v2_claim_tx_hash` and a boolean `claimed`.

    `definition` is the network XOR definition. `authorities` are the approved
    claim signers; the list changes nothing but `unexpected_authorities`.
    """

    if type(height) is not int or height < 0 or height > BLOCK_LIMIT:
        raise InputError("height must be an integer from 0 to 2^64 - 1")
    for name, records in (("burns", burns), ("claims", claims), ("store", store)):
        if not isinstance(records, Sequence) or isinstance(records, (str, bytes)):
            raise InputError(f"`{name}` must be a list of records")
    definition = _definition(definition, "`network-xor-definition`")
    approved = _claim_authorities(authorities)
    d_index, evidence = derived_inventory(derived, height, inventory)
    burn_records, claim_records = _burns(burns), _claims(claims, height, definition)
    # Only a mint of network XOR can be a payment (see "What counts as a payment").
    xor_records = [c for c in claim_records if c["asset_definition_hex"] == definition]
    consumed = consumed_set(xor_records, height)
    consumed_lookup = frozenset(consumed)
    reconciliation = _reconcile(store, consumed)
    applied = [c for c in xor_records if c["outcome"] == "applied" and c["height"] <= height]
    after = [c for c in xor_records if c["outcome"] == "applied" and c["height"] > height]
    by_hash: Dict[str, List[Dict[str, Any]]] = {}
    for claim in applied:
        if claim["sora2_tx_hash"]:
            by_hash.setdefault(claim["sora2_tx_hash"], []).append(claim)
    after_by_hash: Dict[str, List[Dict[str, Any]]] = {}
    for claim in after:
        if claim["sora2_tx_hash"]:
            after_by_hash.setdefault(claim["sora2_tx_hash"], []).append(claim)
    exclusions = PaymentExclusions(
        consumed_at_height=consumed_lookup,
        claimed_after_height=frozenset(after_by_hash),
        store_claimed_not_consumed_at_height=frozenset(reconciliation["claimed_in_store_not_consumed_on_chain"]),
        store_unparseable_claimed_hashes=tuple(reconciliation["store_unparseable_claimed_hashes"]),
        unparseable_applied_claims=tuple(c["minamoto_tx_hash"] for c in applied + after if c["sora2_tx_hash"] is None),
    )
    burns_per_tx: Dict[str, int] = {}
    for burn in burn_records:
        burns_per_tx[burn["sora2_tx_hash"]] = burns_per_tx.get(burn["sora2_tx_hash"], 0) + 1

    rows, amount_mismatches, recipient_mismatches = [], [], []
    for burn in burn_records:
        tx_hash = burn["sora2_tx_hash"]
        resolved, comparison = _row_review(burn, burns_per_tx[tx_hash], d_index, evidence is not None)
        tx_claims = by_hash.get(tx_hash, [])
        later_claims = after_by_hash.get(tx_hash, [])
        holds = exclusions.holds(tx_hash)
        consumed_here = tx_hash in consumed_lookup
        row = {
            "sora2_tx_hash": tx_hash,
            "burn_index": burn["burn_index"],
            "block": burn["block"],
            "amount": burn["amount_literal"],
            "before_reservation_start_block": burn["block"] < RESERVATION_START_BLOCK,
            "consumed": consumed_here,
            "consumed_by": [c["minamoto_tx_hash"] for c in tx_claims],
            "claimed_after_height_by": [c["minamoto_tx_hash"] for c in later_claims],
            "payment_holds": holds,
            "payable": not consumed_here and "review_code" not in resolved and not holds,
            **resolved,
        }
        rows.append(row)
        for claim in tx_claims + later_claims:
            if claim["amount"] != burn["amount"]:
                amount_mismatches.append({"sora2_tx_hash": tx_hash, "burn_index": burn["burn_index"],
                                          "burn_amount": row["amount"], "claim": _claim_view(claim),
                                          "before_reservation_start_block": row["before_reservation_start_block"]})
            if _paid_elsewhere(claim, comparison, d_index, height):
                recipient_mismatches.append({"sora2_tx_hash": tx_hash, "burn_index": burn["burn_index"],
                                             "remark_retired_id_hex": comparison["retired_id_hex"],
                                             "remark_new_id_hex": comparison["new_id_hex"],
                                             "claim": _claim_view(claim)})

    burn_hashes = set(burns_per_tx)
    table: Dict[str, Any] = {
        "schema": SCHEMA,
        "specification": "specs/account_id_commitment.md section 9.3.5",
        "height": height,
        "reservation_start_block": RESERVATION_START_BLOCK,
        "inputs": {
            "burns_sha256": _digest(_input_view(burn_records, [])[0]),
            "claims_sha256": _digest(_input_view([], claim_records)[1]),
            "derived_sha256": _digest(sorted(d_index.items())),
            "derived_inventory": evidence,
            "store_sha256": _digest(sorted(escaped(r) for r in store)),
            "network_xor_definition_hex": definition,
            "claim_authorities": approved,
        },
        "rows": rows,
        "payable_rows": sum(1 for row in rows if row["payable"]),
        "payment_exclusions": {
            "consumed_at_height": consumed,
            "claimed_after_height": sorted(exclusions.claimed_after_height),
            "store_claimed_not_consumed_at_height": sorted(exclusions.store_claimed_not_consumed_at_height),
            "store_unparseable_claimed_hashes": list(exclusions.store_unparseable_claimed_hashes),
            "unparseable_applied_claims": list(exclusions.unparseable_applied_claims),
        },
        "consumed_at_height": [_claim_view(c) for c in applied if c["sora2_tx_hash"]],
        "consumed_hashes": consumed,
        "claimed_more_than_once": [
            {"sora2_tx_hash": tx_hash, "claims": [_claim_view(c) for c in tx_claims]}
            for tx_hash in sorted(by_hash.keys() | after_by_hash.keys())
            if len(tx_claims := by_hash.get(tx_hash, []) + after_by_hash.get(tx_hash, [])) > 1
        ],
        "orphan_claims": [_claim_view(c) for c in applied + after
                          if c["sora2_tx_hash"] and c["sora2_tx_hash"] not in burn_hashes],
        "unparseable_claim_hashes": [
            {**_claim_view(c), "outcome": c["outcome"], "metadata_value": c["metadata_hash"]}
            for c in xor_records if c["sora2_tx_hash"] is None
        ],
        "claims_after_height": [_claim_view(c) for c in after],
        "rejected_claims": [_claim_view(c) for c in claim_records if c["outcome"] == "rejected"],
        "other_asset_mints": [
            {**_claim_view(c), "metadata_value": c["metadata_hash"]}
            for c in claim_records if c["outcome"] == "applied" and c["asset_definition_hex"] != definition
        ],
        "unexpected_authorities": [_claim_view(c) for c in applied + after if c["authority_hex"] not in approved],
        "alias_recipients_to_resolve_at_height": [
            {**_claim_view(c), "note": "resolve against State at H" if c["height"] <= height
                                       else "resolve against State at the claim height"}
            for c in xor_records if c["recipient_metadata"]["kind"] == "alias"
        ],
        "unparseable_claim_recipients": [_claim_view(c) for c in xor_records
                                         if c["recipient_metadata"]["kind"] in ("absent", "unparseable")],
        "metadata_recipient_not_mint_destination": [
            _claim_view(c) for c in xor_records
            if c["recipient_metadata"]["kind"] in ("retired", "adopted")
            and c["recipient_metadata"]["retired_id_hex" if c["height"] <= height else "new_id_hex"]
            != c["mint_destination_hex"]
        ],
        "amount_mismatches": amount_mismatches,
        "recipient_mismatches": recipient_mismatches,
        "reconciliation": reconciliation,
    }
    table["digest"] = _digest(table)
    return table


def render(table: Mapping[str, Any]) -> str:
    return commitment.render(table)


def _input_object(pairs: List[Tuple[str, Any]]) -> Dict[str, Any]:
    result = {}
    for key, value in pairs:
        if key in result:
            raise InputError(f"an input object repeats the key {escaped(key)}")
        result[key] = value
    return result


def _input_constant(name: str) -> Any:
    raise InputError(f"an input contains the non-JSON constant {name}")


def _load(path: Path) -> Any:
    """An input file as JSON. A repeated key in any object (which `json.loads`
    would resolve silently to its last value), a non-JSON constant or nesting the
    parser cannot hold refuses the input."""

    try:
        return json.loads(path.read_text(encoding="utf-8"), object_pairs_hook=_input_object,
                          parse_constant=_input_constant)
    except InputError:
        raise
    except ValueError as error:
        raise InputError(f"{path}: cannot read JSON: {error}") from error
    except RecursionError as error:
        raise InputError(f"{path}: nested too deeply to read") from error


def main(arguments: Optional[Sequence[str]] = None) -> int:
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("--burns", type=Path, required=True)
    parser.add_argument("--claims", type=Path, required=True)
    parser.add_argument("--height", type=int, required=True)
    parser.add_argument("--network-xor-definition", required=True, metavar="HEX",
                        help="the network XOR asset definition, its UUID bytes in lowercase hex")
    parser.add_argument("--claim-authorities", type=Path, required=True,
                        help="the list of approved claim signers' IDs in hex; XOR mints by others are reported")
    parser.add_argument("--derived", type=Path, required=True,
                        help="the list of derived records at H")
    parser.add_argument("--derived-inventory", type=Path,
                        help="independently published height, count and digest of D for version 1 payments")
    parser.add_argument("--store", type=Path, required=True, help="the claim application's store export")
    parser.add_argument("--out", type=Path, help="write the table here instead of standard output")
    parsed = parser.parse_args(arguments)
    try:
        table = build_table(_load(parsed.burns), _load(parsed.claims), parsed.height,
                            _load(parsed.derived), _load(parsed.store),
                            definition=parsed.network_xor_definition,
                            authorities=_load(parsed.claim_authorities),
                            inventory=_load(parsed.derived_inventory) if parsed.derived_inventory else None)
    except InputError as error:
        print(f"sora2 claim recipient table: {error}", file=sys.stderr)
        return 2
    text = render(table)
    if parsed.out is None:
        sys.stdout.write(text)
    else:
        parsed.out.write_text(text, encoding="utf-8")
        print(f"wrote {parsed.out}: {len(table['rows'])} rows, {table['payable_rows']} payable, "
              f"digest {table['digest']}")
    return 0


if __name__ == "__main__":
    sys.exit(main())
