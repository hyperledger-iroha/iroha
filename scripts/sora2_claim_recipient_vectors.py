#!/usr/bin/env python3
"""Generate or check `fixtures/account/sora2_claim_recipient_vectors.json`.

Purpose
    Shared vectors for the SORA 2 burn claim path
    (`specs/account_id_commitment.md` section 9.3.5). Each recipient case is a
    remark version and recipient literal with the answer pinned for it: the ID to
    pay and its class, or the review code. Each burn case is a set of burn
    remarks, with the claims and store records that consume or hold them, and
    the answer pinned for every row of the recipient table: the row's identity
    (hash and burn index) in table order, its exact amount, whether it is
    consumed, its holds, whether it is payable, and its resolution, and for the
    claims which are mints of another asset and which are XOR mints by an
    account that is not an approved claim signer. The adoption
    import's claim path (`iroha_adoption_import::sora2_claim`) and
    `scripts/sora2_claim_recipient_table.py` are both tested against the file.

Pinned answers
    The answers are written in this program, not taken from either
    implementation: a re-keying vector's answer is the one
    `fixtures/account/rekey_vectors.json` records (its new ID and class, its
    refusal category, or a derived account), a commitment vector's ID is the one
    `fixtures/account/id_commitment_vectors.json` records, and every other answer
    is a literal below. Generating the file runs the Python tool on every case
    and stops at the first answer that differs from the pinned one; the Rust tests
    compare their own answers with the file.

    The cases cover every positive, negative and derived re-keying vector; BLS,
    GOST and SM2 keys that are valid and invalid in each way the Rust codec
    checks; numeric chain sentinels, with payloads within and over the version 1
    bound and the version 2 bound; whitespace, with the version 1 bound checked
    first; and for rows the order of review (several burns, the reservation start
    block, the amount, the recipient, then the evidence for `D`), the order of
    rows within one transaction (by burn index, whatever the recipients), amounts
    that network XOR does and does not represent, consumption and holds, mints
    of an asset that a stranger defined, and burns whose remark cannot be read.

Review codes
    `surrounding_whitespace`; `retired:<category>` (a version 1 refusal of the
    retired decoder, named as `rekey_vectors.json` names them, with
    `resource_limit` for the literal bound); `derived_account`;
    `commitment:<ERR_*>` (a version 2 refusal of section 2's parser);
    `non_canonical_spelling`; `protocol_account`; `unassigned_curve`; and for
    rows `remark` (unreadable, or an unknown version), `several_burns`, `before_reservation_start`,
    `zero_amount`, `amount_not_xor_quantity` and `derived_inventory_unattested`.
    Hold codes include `claimed_after_height`,
    `store_claimed_not_consumed_at_height`, `store_has_unparseable_claimed_hash`,
    `unparseable_applied_claim_hash`.

Recipients
    A string, `{"rekey": "<case id>"}` (that re-keying vector's `sora` literal), or
    `{"prefix": p, "repeat": r, "count": n, "suffix": s}` for `p + r * n + s`,
    which keeps literals over the bounds small in the file.

Modes
    (default)   write the fixture
    --check     regenerate in memory and require the committed fixture to be
                byte-identical; exit 1 on drift

TODO: delete this program, its fixture and its tests with
`scripts/sora2_claim_recipient_table.py` after Minamoto's adoption (section 9.3.5,
plan step 6).
"""

from __future__ import annotations

import argparse
import json
import sys
from pathlib import Path
from typing import Any, Dict, List, Optional, Sequence, Tuple

SCRIPTS = Path(__file__).resolve().parent
if str(SCRIPTS) not in sys.path:
    sys.path.insert(0, str(SCRIPTS))

import sora2_claim_recipient_table as table  # noqa: E402  (sibling module)

rekey_vectors = table.rekey_vectors
commitment = table.commitment

ROOT = SCRIPTS.parent
FIXTURE = Path("fixtures/account/sora2_claim_recipient_vectors.json")
SCHEMA = "iroha.account.sora2-claim-recipient-vectors.v1"
SPEC_PROVENANCE = "specs/account_id_commitment.md section 9.3.5"
# The checkpoint `H` of every burn case: claims at or below it are consumed, above
# it they hold the burn and paid an adopted ID.
CHECKPOINT = 1000
# The network XOR definition of every burn case, and an asset a stranger defined.
XOR_DEFINITION = "00000000000040008000000000000001"
OTHER_DEFINITION = "00000000000040008000000000000002"
# The approved claim signer is R6's account, and the stranger is R7's.
SIGNER, STRANGER = "R6", "R7"


class VectorError(RuntimeError):
    """A case whose answer is not the one pinned for it."""


def expand(recipient: Any, rekey: Dict[str, Any]) -> str:
    """A case's recipient literal (see Recipients above)."""

    if isinstance(recipient, str):
        return recipient
    if "rekey" in recipient:
        case = rekey[recipient["rekey"]]
        return case["retired_i105"]["sora"] if "retired_i105" in case else case["i105"]
    return recipient["prefix"] + recipient["repeat"] * recipient["count"] + recipient["suffix"]


def outcome(resolved: Dict[str, Any]) -> Dict[str, Any]:
    """A recipient resolution as the file records it."""

    if "review_code" in resolved:
        return {"review": resolved["review_code"]}
    new = resolved["new_recipient"]["id_hex"]
    return {"pay": {"new_id_hex": new, "class": "multisig" if "multisig" in resolved else "single"}}


def row_outcome(row: Dict[str, Any]) -> Dict[str, Any]:
    """A recipient table row as the file records it: its identity, exact amount,
    consumption, holds, payability and resolution (the ID the remark resolves to,
    which a held or consumed row still has, or the review code)."""

    if "review_code" in row:
        resolution: Dict[str, Any] = {"review": row["review_code"]}
    else:
        resolution = {"recipient": {"new_id_hex": row["new_recipient"]["id_hex"],
                                    "class": "multisig" if "multisig" in row else "single"}}
    return {"sora2_tx_hash": row["sora2_tx_hash"], "burn_index": row["burn_index"], "amount": row["amount"],
            "consumed": row["consumed"], "holds": row["payment_holds"], "payable": row["payable"],
            "resolution": resolution}


def derived_records(fixture: Dict[str, Any]) -> List[Dict[str, Any]]:
    """`D`: the derived vectors of the re-keying fixture, as the table reads them."""

    return [{"retired_id_hex": d["retired_id_hex"], "domain_ascii": d["domain_ascii"], "fields_hex": d["fields_hex"]}
            for d in fixture["derived"]]


# Independent of the implementations and of the records supplied to each case.
INVENTORY = {"height": CHECKPOINT, "count": 4,
             "sha256": "70c816b3b0c882cb267ba63869671f0c4bd9f0de4aad4522ebc6fccf907dec41"}


def claim_authorities(rekey: Dict[str, Any]) -> List[str]:
    """The approved claim signer's retired ID, at or below the checkpoint, and its adopted ID."""

    return [rekey[SIGNER]["retired_id_hex"], rekey[SIGNER]["new_id_hex"]]


def remark_of(burn: Dict[str, Any], rekey: Dict[str, Any]) -> Dict[str, str]:
    """A burn's remark as the table reads it: the unreadable bytes, or the claim object."""

    if "remark_hex" in burn:
        return {"remark_hex": burn["remark_hex"]}
    return {"remark": json.dumps({"type": table.CLAIM_REMARK_TYPE, "version": burn["version"],
                                  "recipient": expand(burn["recipient"], rekey)}, separators=(",", ":"))}


def burn_answer(case: Dict[str, Any], rekey: Dict[str, Any], fixture: Dict[str, Any]) -> Dict[str, Any]:
    """The table's answer to a burn case, as the file records it: its rows, and the
    positions in `claims` of the two evidence lists."""

    records = [{"sora2_tx_hash": b["sora2_tx_hash"], "burn_index": b["burn_index"], "block": b["sora2_block"],
                "amount": b["amount"], **remark_of(b, rekey)} for b in case["burns"]]
    claims = [{"minamoto_tx_hash": f"{case['case_id']}-claim-{number}", "mint_index": 0, "height": c["height"],
               "outcome": "applied" if c["applied"] else "rejected", "amount": c["amount"],
               "asset_definition_hex": c["asset_definition_hex"], "authority_hex": c["authority_hex"],
               "mint_destination_hex": c["destination_hex"], "sora_v2_claim_tx_hash": c["sora2_tx_hash"],
               "sora_nexus_claim_recipient": expand(c["recipient"], rekey)}
              for number, c in enumerate(case["claims"])]
    inventory = INVENTORY if case["derived"] == "attested" else None
    store = [{"sora_v2_claim_tx_hash": s["sora2_tx_hash"], "claimed": s["claimed"]} for s in case["store"]]
    built = table.build_table(records, claims, CHECKPOINT, derived_records(fixture), store,
                              definition=XOR_DEFINITION, authorities=claim_authorities(rekey), inventory=inventory)
    names = [claim["minamoto_tx_hash"] for claim in claims]

    def positions(key: str) -> List[int]:
        return sorted(names.index(entry["minamoto_tx_hash"]) for entry in built[key])

    return {"rows": [row_outcome(row) for row in built["rows"]],
            "other_asset_mints": positions("other_asset_mints"),
            "unexpected_authorities": positions("unexpected_authorities")}


# ---- keys ---------------------------------------------------------------------


def _single(curve_id: int, key: bytes) -> str:
    return commitment.i105_encode(rekey_vectors.retired_single_id(curve_id, key), "sora")


def _curve(algorithm: str) -> int:
    return next(curve for curve, name in rekey_vectors.ALGORITHM_BY_CURVE.items() if name == algorithm)


def _bls_g1_off_curve() -> bytes:
    x = 1
    while True:
        if rekey_vectors._fp_sqrt((x ** 3 + 4) % rekey_vectors.BLS_P) is None:
            return bytes([0x80 | (x >> 376)]) + (x % (1 << 376)).to_bytes(47, "big")
        x += 1


def _bls_g1_outside_subgroup() -> bytes:
    x = 1
    while True:
        encoded = (x | (0x80 << 376)).to_bytes(48, "big")
        reason, _ = rekey_vectors.bls_decompress("bls_normal", encoded)
        if reason is None and rekey_vectors.bls_rejection("bls_normal", encoded) is not None:
            return encoded
        x += 1


def _bls_g2(c1: int, c0: int, flags: int = 0x80) -> bytes:
    return bytes([flags | (c1 >> 376)]) + (c1 % (1 << 376)).to_bytes(47, "big") + c0.to_bytes(48, "big")


def _bls_g2_off_curve() -> bytes:
    c0 = 1
    while True:
        encoded = _bls_g2(0, c0)
        if rekey_vectors.bls_decompress("bls_small", encoded)[0] == "BLS x coordinate is not on the curve":
            return encoded
        c0 += 1


def _bls_g2_outside_subgroup() -> bytes:
    c0 = 1
    while True:
        encoded = _bls_g2(0, c0)
        reason, _ = rekey_vectors.bls_decompress("bls_small", encoded)
        if reason is None and rekey_vectors.bls_rejection("bls_small", encoded) is not None:
            return encoded
        c0 += 1


# The IDs the valid keys of `key_cases` pay: the commitment (section 3) of each
# key, pinned when the cases were written and checked against both implementations.
KEY_CASE_PAYS = {
    "K1": "0403eddf9c4ddd32d6ccec97fbbf70e031be053a4a136d2fbf5995189cc00c8edd3b6cc9d7c464975c88d13a2e86ff9d1303",
    "K7": "040523bcea664fe66d6601b0efc14b0e27c6d3d80c226f44b1c96d1ffc22a62d7f8bb5f0f666da59b5ed8c96f29a3a6a444b",
    "G1": "040af0f1f54699e5e98367dcccf0e28bbda6015572e17682ff9e8e66b980ae85e438491f552ba12eb9d284724560d682ef3f",
    "G4": "040b11124f7b2b0f868b6389ace1f4bb23cb6a1589de874fa1088032a4b209e6676aa23098ee5287bcf4aae9eb929f16c086",
    "G7": "040cdbfcc16264a2b7b8f23747a27716b5aecbb8838f6af3f3c1619a59a5461398b38c6353aad6adcfa9daa467946e173c68",
    "G10": "040dc6e529d77c028be31f11e5dd57ad1d44a81303e1628effa1efb9b9d2a585aabc2b9cb93b9ad00493ff5587709741db03",
    "G13": "040eb713a8fb397c6d302d28ea605d208a9c949203bcb477b6fbe76d449f7adf52bc8002af3b781bab792efa091f1b434983",
    "S1": "040fb8c940f1628f83813617aaab3e5e07f2b89a8169bbbfbab04c445e8170455a0d7c6d159096bbae1d11eb071fad69cfaf",
}


def key_cases(rekey: Dict[str, Any]) -> List[Tuple[str, str, str, str]]:
    """`(case_id, note, literal, expected code or "pay")` for keys of BLS, GOST and SM2;
    a "pay" case pays its `KEY_CASE_PAYS` ID."""

    def key_of(case_id: str) -> bytes:
        return bytes.fromhex(rekey[case_id]["retired_id_hex"])[4:]

    p = rekey_vectors.BLS_P
    g1, g2 = key_of("R8"), key_of("R9")
    cases = [
        ("K1", "BLS normal key of R8 with the larger-y flag flipped: the negated point, also in the subgroup",
         _single(3, bytes([g1[0] ^ 0x20]) + g1[1:]), "pay"),
        ("K2", "BLS normal x with no curve point", _single(3, _bls_g1_off_curve()), "retired:invalid_key"),
        ("K3", "BLS normal point on the curve outside the prime-order subgroup",
         _single(3, _bls_g1_outside_subgroup()), "retired:invalid_key"),
        ("K4", "BLS normal key of R8 without the compression flag", _single(3, bytes([g1[0] & 0x7F]) + g1[1:]),
         "retired:invalid_key"),
        ("K5", "BLS normal point at infinity (0xc0, then zeros)", _single(3, bytes([0xC0]) + bytes(47)),
         "retired:invalid_key"),
        ("K6", "BLS normal x = p", _single(3, bytes([0x80 | (p >> 376)]) + (p % (1 << 376)).to_bytes(47, "big")),
         "retired:invalid_key"),
        ("K7", "BLS small key of R9 with the larger-y flag flipped", _single(5, bytes([g2[0] ^ 0x20]) + g2[1:]),
         "pay"),
        ("K8", "BLS small x with no curve point", _single(5, _bls_g2_off_curve()), "retired:invalid_key"),
        ("K9", "BLS small point on the curve outside the prime-order subgroup",
         _single(5, _bls_g2_outside_subgroup()), "retired:invalid_key"),
        ("K10", "BLS small key of R9 with x.c0 = p", _single(5, g2[:48] + p.to_bytes(48, "big")),
         "retired:invalid_key"),
    ]
    for number, (case_id, algorithm) in enumerate(
            (("R11", "gost3410-2012-256-paramset-a"), ("R12", "gost3410-2012-256-paramset-b"),
             ("R13", "gost3410-2012-256-paramset-c"), ("R14", "gost3410-2012-512-paramset-a"),
             ("R15", "gost3410-2012-512-paramset-b"))):
        key = key_of(case_id)
        half = len(key) // 2
        prime = int(rekey_vectors.GOST_CURVES[algorithm][0], 16)
        y = int.from_bytes(key[half:], "little")
        curve = _curve(algorithm)
        cases += [
            (f"G{3 * number + 1}", f"{algorithm} key of {case_id} negated: (x, p - y)",
             _single(curve, key[:half] + (prime - y).to_bytes(half, "little")), "pay"),
            (f"G{3 * number + 2}", f"{algorithm} key of {case_id} with y + 1: off the curve",
             _single(curve, key[:half] + ((y + 1) % prime).to_bytes(half, "little")), "retired:invalid_key"),
            (f"G{3 * number + 3}", f"{algorithm} key of {case_id} with x = p",
             _single(curve, prime.to_bytes(half, "little") + key[half:]), "retired:invalid_key"),
        ]
    retired = bytes.fromhex(rekey["R16"]["retired_id_hex"])
    key = retired[5:] if retired[1] == rekey_vectors.TAG_SINGLE_EXTENDED else retired[4:]
    distid = int.from_bytes(key[:2], "big")
    head, point = key[:2 + distid], key[2 + distid:]
    y = int.from_bytes(point[33:], "big")
    sm2_p = rekey_vectors.SM2_P
    cases += [
        ("S1", "SM2 key of R16 negated: (x, p - y)",
         _single(_curve("sm2"), head + b"\x04" + point[1:33] + (sm2_p - y).to_bytes(32, "big")), "pay"),
        ("S2", "SM2 key of R16 with y + 1: off the curve",
         _single(_curve("sm2"), head + b"\x04" + point[1:33] + ((y + 1) % sm2_p).to_bytes(32, "big")),
         "retired:invalid_key"),
        ("S3", "SM2 key of R16 with zero coordinates", _single(_curve("sm2"), head + b"\x04" + bytes(64)),
         "retired:invalid_key"),
        ("S4", "SM2 key of R16 with x = p", _single(_curve("sm2"), head + b"\x04" + sm2_p.to_bytes(32, "big")
                                                   + point[33:]), "retired:invalid_key"),
    ]
    return cases


# ---- literals -----------------------------------------------------------------


def literal_cases(rekey: Dict[str, Any], vectors: Dict[str, Any]) -> List[Dict[str, Any]]:
    bound, longest = 65_536, 6
    v2_bound = 16_384
    r1 = bytes.fromhex(rekey["R1"]["retired_id_hex"])
    v1_id = bytes.fromhex(vectors["V1"]["id_hex"])
    unassigned = bytes([commitment.HEADER_SINGLE, 0x06]) + v1_id[2:]

    def repeat(prefix: str, symbol: str, count: int, suffix: str = "") -> Dict[str, Any]:
        return {"prefix": prefix, "repeat": symbol, "count": count, "suffix": suffix}

    return [
        {"case_id": "L1", "version": 1, "recipient": repeat("n1", "!", bound + 1),
         "note": "numeric sentinel n1 with a payload one symbol over the bound, within the whole-literal "
                 "cap: a resource refusal before any symbol is decoded"},
        {"case_id": "L2", "version": 1, "recipient": repeat("n1", "!", bound),
         "note": "numeric sentinel n1 with a payload at the bound: decoded, `!` is not an I105 symbol"},
        {"case_id": "L3", "version": 1, "recipient": repeat("n12", "2", bound),
         "note": "n12 with 65,536 symbols after it: the one-digit reading n1 has 65,537"},
        {"case_id": "L4", "version": 1, "recipient": repeat("n753", "!", bound + 1),
         "note": "753 is named `sora`, so n753 is no sentinel, but its readings n7 and n75 are over the bound"},
        {"case_id": "L5", "version": 1, "recipient": repeat("sora", "2", bound + 1),
         "note": "named sentinel with a payload one symbol over the bound"},
        {"case_id": "L6", "version": 1, "recipient": repeat("", "x", bound + longest + 1),
         "note": "no sentinel, one symbol over the whole-literal cap"},
        {"case_id": "L7", "version": 1, "recipient": repeat("", "x", bound + longest),
         "note": "no sentinel, at the whole-literal cap: decoded, and refused for its sentinel"},
        {"case_id": "L8", "version": 1, "recipient": commitment.i105_encode(r1, "n12"),
         "note": "R1 under the numeric sentinel n12: decodes for chain 12, not 753"},
        {"case_id": "L9", "version": 1, "recipient": commitment.i105_encode(r1, "n65535"),
         "note": "R1 under the five-digit sentinel n65535"},
        {"case_id": "L10", "version": 1, "recipient": "n753" + commitment.i105_encode(r1, "sora")[4:],
         "note": "R1's payload after n753: no reading decodes"},
        {"case_id": "L11", "version": 1, "recipient": "n0" + commitment.i105_encode(r1, "sora")[4:],
         "note": "n0 is not a sentinel (0 is named `dev`), and n01 has a leading zero"},
        {"case_id": "L12", "version": 1, "recipient": commitment.i105_encode(r1, "dev"),
         "note": "R1 under the `dev` sentinel"},
        {"case_id": "L13", "version": 1, "recipient": " " + commitment.i105_encode(r1, "sora"),
         "note": "a leading space"},
        {"case_id": "L14", "version": 1, "recipient": "﻿" + commitment.i105_encode(r1, "sora"),
         "note": "a leading U+FEFF, which JavaScript's trim removes"},
        {"case_id": "L15", "version": 2, "recipient": vectors["V1"]["i105"]["sora"],
         "note": "section 10 V1, single key"},
        {"case_id": "L16", "version": 2, "recipient": vectors["V5"]["i105"]["sora"],
         "note": "section 10 V5, multisig"},
        {"case_id": "L17", "version": 2, "recipient": vectors["V7"]["i105"]["sora"],
         "note": "section 10 V7, a protocol ID"},
        {"case_id": "L18", "version": 2, "recipient": commitment.i105_encode(r1, "sora"),
         "note": "a retired literal in a version 2 remark"},
        {"case_id": "L19", "version": 2, "recipient": repeat("sora", "2", v2_bound + 1),
         "note": "version 2 payload one symbol over section 2's bound"},
        {"case_id": "L20", "version": 2, "recipient": repeat("n1", "2", v2_bound + 1),
         "note": "version 2 numeric reading over section 2's bound"},
        {"case_id": "L21", "version": 2, "recipient": commitment.i105_encode(v1_id, "test"),
         "note": "V1 under the `test` sentinel"},
        {"case_id": "L22", "version": 2, "recipient": commitment.i105_encode(v1_id, "n12"),
         "note": "V1 under the numeric sentinel n12"},
        {"case_id": "L23", "version": 2, "recipient": commitment.i105_encode(unassigned, "sora"),
         "note": "a single-key ID with the unassigned curve 0x06"},
        {"case_id": "L24", "version": 2, "recipient": vectors["V1"]["i105"]["sora"][:-1] + "0",
         "note": "V1 with its last symbol outside the alphabet"},
        {"case_id": "L25", "version": 2, "recipient": vectors["V1"]["i105"]["sora"] + " ",
         "note": "V1 with a trailing space"},
        {"case_id": "L26", "version": 2, "recipient": repeat("n1", "2", 61 + 6, ""),
         "note": "version 2 numeric readings n1 and n12 of a payload longer than an ID literal's: only one "
                 "is converted"},
    ]


# The pinned answers of `literal_cases` (L15 and L16 pay the commitment vectors).
LITERAL_REVIEWS = {
    "L1": "retired:resource_limit", "L2": "retired:malformed_literal", "L3": "retired:resource_limit",
    "L4": "retired:resource_limit", "L5": "retired:resource_limit", "L6": "retired:resource_limit",
    "L7": "retired:malformed_literal", "L8": "retired:wrong_network", "L9": "retired:wrong_network",
    "L10": "retired:bad_checksum", "L11": "retired:malformed_literal", "L12": "retired:wrong_network",
    "L13": "surrounding_whitespace", "L14": "surrounding_whitespace", "L17": "protocol_account",
    "L18": "commitment:ERR_INVALID_NORM_VERSION", "L19": "commitment:ERR_DECODE_RESOURCE_LIMIT",
    "L20": "commitment:ERR_DECODE_RESOURCE_LIMIT", "L21": "commitment:ERR_UNEXPECTED_NETWORK_PREFIX",
    "L22": "commitment:ERR_UNEXPECTED_NETWORK_PREFIX", "L23": "unassigned_curve",
    "L24": "commitment:ERR_INVALID_I105_CHAR", "L25": "surrounding_whitespace",
    "L26": "commitment:ERR_CHECKSUM_MISMATCH", "L27": "retired:resource_limit", "L28": "retired:resource_limit",
    "L29": "surrounding_whitespace",
}
LITERAL_PAYS = {"L15": ("V1", "single"), "L16": ("V5", "multisig")}


def length_cases() -> List[Dict[str, Any]]:
    """Version 1 literals whose surrounding whitespace counts toward the bound."""

    bound = 65_536

    def repeat(prefix: str, symbol: str, count: int, suffix: str = "") -> Dict[str, Any]:
        return {"prefix": prefix, "repeat": symbol, "count": count, "suffix": suffix}

    return [
        {"case_id": "L27", "version": 1, "recipient": repeat("sora", "2", bound, " "),
         "note": "a payload at the bound and a trailing space, one symbol over: the bound is checked first"},
        {"case_id": "L28", "version": 1, "recipient": repeat("", "x", bound + 6, "\n"),
         "note": "no sentinel, the whole-literal cap and a trailing newline: the bound is checked first"},
        {"case_id": "L29", "version": 1, "recipient": repeat("sora", "2", bound - 1, " "),
         "note": "a payload one under the bound and a trailing space: within the bound, so whitespace"},
    ]


def burn_cases(rekey: Dict[str, Any], vectors: Dict[str, Any]) -> List[Dict[str, Any]]:
    """The burn cases with their pinned rows."""

    start = 25_867_650
    r1, r2 = {"rekey": "R1"}, {"rekey": "R2"}

    def tx(n: int) -> str:
        return f"{n:064x}"

    def burn(n: int, block: int, recipient: Any, version: int = 1, amount: str = "1",
             index: int = 0) -> Dict[str, Any]:
        return {"sora2_tx_hash": tx(n), "burn_index": index, "sora2_block": block, "amount": amount,
                "version": version, "recipient": recipient}

    def bad_remark(n: int, block: int, remark_hex: str, amount: str = "1", index: int = 0) -> Dict[str, Any]:
        return {"sora2_tx_hash": tx(n), "burn_index": index, "sora2_block": block, "amount": amount,
                "remark_hex": remark_hex}

    def claim(n: int, height: int, paid: str, applied: bool = True, *, signer: str = SIGNER,
              definition: str = XOR_DEFINITION, amount: str = "1") -> Dict[str, Any]:
        layout = "retired_id_hex" if height <= CHECKPOINT else "new_id_hex"
        recipient = {"rekey": paid} if height <= CHECKPOINT else rekey[paid]["new_i105"]["sora"]
        return {"height": height, "applied": applied, "sora2_tx_hash": "0x" + tx(n), "recipient": recipient,
                "authority_hex": rekey[signer][layout], "asset_definition_hex": definition,
                "destination_hex": rekey[paid][layout], "amount": amount}

    def foreign(n: int, height: int, paid: str, amount: str = "1") -> Dict[str, Any]:
        return claim(n, height, paid, signer=STRANGER, definition=OTHER_DEFINITION, amount=amount)

    def pays(case_id: str) -> Dict[str, Any]:
        if case_id in vectors:
            return {"recipient": {"new_id_hex": vectors[case_id]["id_hex"], "class": vectors[case_id]["class"]}}
        entry = rekey[case_id]
        return {"recipient": {"new_id_hex": entry["new_id_hex"],
                              "class": "multisig" if entry["class"] == "multisig" else "single"}}

    def review(code: str) -> Dict[str, Any]:
        return {"review": code}

    def row(n: int, resolution: Dict[str, Any], *, payable: bool, index: int = 0, amount: str = "1",
            consumed: bool = False, holds: Sequence[str] = ()) -> Dict[str, Any]:
        return {"sora2_tx_hash": tx(n), "burn_index": index, "amount": amount, "consumed": consumed,
                "holds": list(holds), "payable": payable, "resolution": resolution}

    def case(case_id: str, note: str, burns: List[Dict[str, Any]], rows: List[Dict[str, Any]], *,
             claims: Sequence[Dict[str, Any]] = (), store: Sequence[Dict[str, Any]] = (),
             derived: str = "attested", other: Sequence[int] = (), unexpected: Sequence[int] = ()) -> Dict[str, Any]:
        return {"case_id": case_id, "note": note, "derived": derived, "burns": burns, "claims": list(claims),
                "store": list(store), "rows": rows, "other_asset_mints": list(other),
                "unexpected_authorities": list(unexpected)}

    v1_literal = {"rekey": "R22"}  # R22's key is section 10's V1 key
    v1 = vectors["V1"]["i105"]["sora"]
    unreadable = "store_has_unparseable_claimed_hash"
    unresolved = "unparseable_applied_claim_hash"
    return [
        case("B1", "a burn at the reservation start block", [burn(1, start, r1)],
             [row(1, pays("R1"), payable=True)]),
        case("B2", "a burn one block before it", [burn(2, start - 1, r1)],
             [row(2, review("before_reservation_start"), payable=False)]),
        case("B3", "two burns in one transaction, burn 0 naming R2 and burn 1 naming R1: rows follow the burn "
                   "index, not the recipient", [burn(3, start, r1, index=1), burn(3, start, r2, index=0)],
             [row(3, review("several_burns"), payable=False, index=0),
              row(3, review("several_burns"), payable=False, index=1)]),
        case("B4", "two burns in one transaction before the start: several burns first",
             [burn(4, start - 5, r1), burn(4, start - 5, r2, index=1)],
             [row(4, review("several_burns"), payable=False),
              row(4, review("several_burns"), payable=False, index=1)]),
        case("B5", "an unresolvable recipient before the start: the start first",
             [burn(5, start - 1, {"rekey": "RL3"})], [row(5, review("before_reservation_start"), payable=False)]),
        case("B6", "a derived recipient at the start", [burn(6, start, {"rekey": "D1"})],
             [row(6, review("derived_account"), payable=False)]),
        case("B7", "an amount with nine fractional digits: network XOR represents it",
             [burn(7, start, r1, amount="0.000000001")], [row(7, pays("R1"), payable=True, amount="0.000000001")]),
        case("B8", "an amount with ten fractional digits: network XOR does not represent it",
             [burn(8, start, r1, amount="0.0000000001")],
             [row(8, review("amount_not_xor_quantity"), payable=False, amount="0.0000000001")]),
        case("B9", "an amount with eighteen fractional digits before the start: the start first",
             [burn(9, start - 1, r1, amount="1.000000000000000001")],
             [row(9, review("before_reservation_start"), payable=False, amount="1.000000000000000001")]),
        case("B10", "an amount of thirty integer digits and nine fractional digits, written exactly",
             [burn(10, start, {"rekey": "R4"}, amount="123456789012345678901234567890.123456789")],
             [row(10, pays("R4"), payable=True, amount="123456789012345678901234567890.123456789")]),
        case("B11", "without evidence for D a version 1 recipient that would be paid is reviewed; a version 2 "
                    "recipient is paid", [burn(11, start, r1), burn(12, start + 1, v1, version=2),
                                          burn(13, start + 2, {"rekey": "RL3"})],
             [row(11, review("derived_inventory_unattested"), payable=False),
              row(12, pays("V1"), payable=True), row(13, review("retired:bad_checksum"), payable=False)],
             derived="unattested"),
        case("B12", "a burn claimed at the checkpoint is consumed; a rejected claim consumes nothing",
             [burn(14, start, r1), burn(15, start + 1, r2)],
             [row(14, pays("R1"), payable=False, consumed=True), row(15, pays("R2"), payable=True)],
             claims=[claim(14, CHECKPOINT, "R1"), claim(15, CHECKPOINT - 1, "R2", applied=False)]),
        case("B13", "a burn claimed after the checkpoint, to the adopted ID, is held, not consumed",
             [burn(16, start, r1)],
             [row(16, pays("R1"), payable=False, holds=["claimed_after_height"])],
             claims=[claim(16, CHECKPOINT + 1, "R1")]),
        case("B14", "a burn the store marks claimed without an applied claim at the checkpoint is held",
             [burn(17, start, r1)], [row(17, pays("R1"), payable=False, holds=["store_claimed_not_consumed_at_height"])],
             store=[{"sora2_tx_hash": tx(17).upper(), "claimed": True}]),
        case("B15", "a claimed store record whose hash the executor does not accept holds every burn",
             [burn(18, start, r1), burn(19, start, v1_literal)],
             [row(18, pays("R1"), payable=False, holds=[unreadable]),
              row(19, pays("R22"), payable=False, holds=[unreadable])],
             store=[{"sora2_tx_hash": "0X" + tx(18), "claimed": True},
                    {"sora2_tx_hash": tx(19), "claimed": False}]),
        case("B16", "an unreadable applied hash at H holds even an unrelated burn",
             [burn(20, start, r1), burn(21, start, v1, version=2)],
             [row(20, pays("R1"), payable=False, holds=[unresolved]),
              row(21, pays("V1"), payable=False, holds=[unresolved])],
             claims=[{**claim(20, CHECKPOINT, "R1"), "sora2_tx_hash": "0X" + tx(20)}]),
        case("B17", "an unreadable applied hash after H holds payment without consuming a burn",
             [burn(22, start, r2)], [row(22, pays("R2"), payable=False, holds=[unresolved])],
             claims=[{**claim(22, CHECKPOINT + 1, "R2"), "sora2_tx_hash": "unknown"}]),
        case("B18", "an unknown version has no parser even with a valid commitment recipient",
             [burn(23, start, v1, version=3)], [row(23, review("remark"), payable=False)]),
        case("B19", "a zero burn reserves no XOR for either recipient version",
             [burn(24, start, r1, amount="0"), burn(25, start, v1, version=2, amount="0")],
             [row(24, review("zero_amount"), payable=False, amount="0"),
              row(25, review("zero_amount"), payable=False, amount="0")]),
        case("B20", "a stranger's mints of its own asset at the checkpoint, for the exact amount and another "
                    "one, consume nothing", [burn(26, start, r1), burn(27, start + 1, r2)],
             [row(26, pays("R1"), payable=True), row(27, pays("R2"), payable=True)],
             claims=[foreign(26, CHECKPOINT, "R1"), foreign(27, CHECKPOINT, "R2", amount="7")], other=[0, 1]),
        case("B21", "the same mints after the checkpoint hold nothing",
             [burn(28, start, r1), burn(29, start + 1, r2)],
             [row(28, pays("R1"), payable=True), row(29, pays("R2"), payable=True)],
             claims=[foreign(28, CHECKPOINT + 1, "R1"), foreign(29, CHECKPOINT + 1, "R2", amount="7")],
             other=[0, 1]),
        case("B22", "an unreadable hash on a mint of another asset holds nothing on either side of the checkpoint",
             [burn(30, start, r1)], [row(30, pays("R1"), payable=True)],
             claims=[{**foreign(30, CHECKPOINT, "R1"), "sora2_tx_hash": "0X" + tx(30)},
                     {**foreign(30, CHECKPOINT + 1, "R1"), "sora2_tx_hash": "unknown"}], other=[0, 1]),
        case("B23", "an XOR mint by an account that is not an approved claim signer still counts as a payment",
             [burn(31, start, r1), burn(32, start + 1, r2)],
             [row(31, pays("R1"), payable=False, consumed=True),
              row(32, pays("R2"), payable=False, holds=["claimed_after_height"])],
             claims=[claim(31, CHECKPOINT, "R1", signer=STRANGER),
                     claim(32, CHECKPOINT + 1, "R2", signer=STRANGER)], unexpected=[0, 1]),
        case("B24", "a remark that is not JSON, not UTF-8 or absent is reviewed beside a payable burn",
             [bad_remark(33, start, b"not json".hex()), burn(34, start + 1, r1), bad_remark(35, start + 2, "ff00"),
              bad_remark(36, start + 3, "")],
             [row(33, review("remark"), payable=False), row(34, pays("R1"), payable=True),
              row(35, review("remark"), payable=False), row(36, review("remark"), payable=False)]),
        case("B25", "an unreadable remark is reviewed last: several burns, the start and a zero amount come first",
             [bad_remark(38, start - 1, "ff00"), burn(37, start, r1), bad_remark(37, start, "ff00", index=1),
              bad_remark(39, start + 1, "ff00", amount="0")],
             [row(38, review("before_reservation_start"), payable=False),
              row(37, review("several_burns"), payable=False),
              row(37, review("several_burns"), payable=False, index=1),
              row(39, review("zero_amount"), payable=False, amount="0")]),
        case("B26", "a mint of another asset beside the payment is not a second payment", [burn(40, start, r1)],
             [row(40, pays("R1"), payable=False, consumed=True)],
             claims=[claim(40, CHECKPOINT, "R1"), foreign(40, CHECKPOINT, "R1")], other=[1]),
    ]


def build_fixture(root: Path) -> Dict[str, Any]:
    account = root / "fixtures/account"
    fixture = json.loads((account / "rekey_vectors.json").read_text(encoding="utf-8"))
    vectors = {v["case_id"]: v for v in json.loads(
        (account / "id_commitment_vectors.json").read_text(encoding="utf-8"))["positive"]}
    rekey = {case["case_id"]: case for group in ("positive", "negative", "derived") for case in fixture[group]}
    derived = table.derived_index(derived_records(fixture))

    recipients: List[Dict[str, Any]] = []
    for group in ("positive", "negative", "derived"):
        for case in fixture[group]:
            if group == "positive":
                expected = {"pay": {"new_id_hex": case["new_id_hex"],
                                    "class": "multisig" if case["class"] == "multisig" else "single"}}
            elif group == "negative":
                expected = {"review": f"retired:{case['refusal']}"}
            else:
                expected = {"review": "derived_account"}
            recipients.append({"case_id": f"rekey-{case['case_id']}", "version": 1,
                               "recipient": {"rekey": case["case_id"]},
                               "note": f"rekey_vectors.json {group} {case['case_id']}", "outcome": expected})
    for case_id, note, literal, shown in key_cases(rekey):
        expected = ({"pay": {"new_id_hex": KEY_CASE_PAYS[case_id], "class": "single"}} if shown == "pay"
                    else {"review": shown})
        recipients.append({"case_id": case_id, "version": 1, "recipient": literal, "note": note, "outcome": expected})
    for case in literal_cases(rekey, vectors) + length_cases():
        if case["case_id"] in LITERAL_PAYS:
            vector, class_name = LITERAL_PAYS[case["case_id"]]
            case["outcome"] = {"pay": {"new_id_hex": vectors[vector]["id_hex"], "class": class_name}}
        else:
            case["outcome"] = {"review": LITERAL_REVIEWS[case["case_id"]]}
        recipients.append(case)
    for case in recipients:
        answer = outcome(table.resolve_literal(case["version"], expand(case["recipient"], rekey), derived))
        if answer != case["outcome"]:
            raise VectorError(f"{case['case_id']}: the tool answers {answer}, pinned {case['outcome']}")

    burns = burn_cases(rekey, vectors)
    for case in burns:
        answer = burn_answer(case, rekey, fixture)
        pinned = {key: case[key] for key in answer}
        if answer != pinned:
            raise VectorError(f"{case['case_id']}: the tool answers {answer}, pinned {pinned}")

    return {
        "schema": SCHEMA,
        "specification": SPEC_PROVENANCE,
        "generator": "scripts/sora2_claim_recipient_vectors.py",
        "checkpoint": CHECKPOINT,
        "network_xor_definition_hex": XOR_DEFINITION,
        "claim_authorities": claim_authorities(rekey),
        "derived_inventory": {"count": INVENTORY["count"], "sha256": INVENTORY["sha256"]},
        "conventions": {
            "hex": "lowercase, no prefix",
            "chain_discriminant": table.SORA,
            "derived": "D is the derived vectors of fixtures/account/rekey_vectors.json; derived_inventory is "
                       "its count and digest (DerivedInventory::of, derived_inventory_sha256)",
            "recipient": "a string; {rekey: case id} for that re-keying vector's sora literal (i105 for a "
                         "negative); or {prefix, repeat, count, suffix} for prefix + repeat * count + suffix",
            "outcome": "pay: the new ID and its class; review: the review code",
            "burns": "a burn case's derived is attested (D with its evidence at the checkpoint) or unattested "
                     "(D's records without it); its claims are committed at their height, the destination "
                     "and authority being retired IDs at or below the checkpoint and adopted IDs above it; its "
                     "store is the claim application's store export; a burn has version and recipient, or the "
                     "remark_hex of a remark that cannot be read (empty: no remark)",
            "claims": "only an applied mint of network_xor_definition_hex is a payment; other_asset_mints and "
                      "unexpected_authorities are positions in the case's claims: applied mints of another "
                      "asset, and applied XOR mints by an account outside claim_authorities",
            "rows": "the recipient table's rows in its order (SORA 2 block, hash, burn index): identity, exact "
                    "amount, consumed, holds, payable, and the resolution (recipient: the ID the remark "
                    "resolves to, which a consumed or held row keeps; review: the review code)",
            "pinned": "every answer is pinned by the generator, not read from an implementation",
        },
        "recipients": recipients,
        "burns": burns,
    }


def run(root: Path, check: bool) -> str:
    fixture = build_fixture(root)
    text = commitment.render(fixture)
    target = root / FIXTURE
    summary = f"{len(fixture['recipients'])} recipient and {len(fixture['burns'])} burn cases"
    if check:
        if not target.is_file() or target.read_text(encoding="utf-8") != text:
            raise VectorError(f"{FIXTURE} is stale; rerun without --check")
        return f"{FIXTURE} matches: {summary}"
    target.write_text(text, encoding="utf-8")
    return f"wrote {FIXTURE}: {summary}"


def main(arguments: Optional[Sequence[str]] = None) -> int:
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("--check", action="store_true", help="compare instead of writing")
    parser.add_argument("--root", type=Path, default=ROOT, help="repository root (default: this checkout)")
    parsed = parser.parse_args(arguments)
    try:
        print(run(parsed.root.resolve(), parsed.check))
        return 0
    except VectorError as error:
        print(f"sora2 claim recipient vectors: {error}", file=sys.stderr)
        return 1


if __name__ == "__main__":
    sys.exit(main())
