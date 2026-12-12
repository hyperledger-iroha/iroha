#!/usr/bin/env python3
"""Compare account QR responses from several peers with each other and with the QR vectors.

Purpose
    The comparison side of the four-validator QR proof (`specs/account_id_commitment.md`
    sections 8 and 10). `scripts/account_qr_roundtrip.py` decodes one response of
    `GET /v1/explorer/accounts/{account_id}/qr` and checks it against its own fields. This
    program takes the bodies that two or more peers returned for one account and requires:

    - the bodies to be byte for byte identical;
    - the symbol, read by `account_qr_roundtrip.py`'s reader, to carry the exact UTF-8 bytes
      of the canonical literal, at the version and level the body reports;
    - the level to be M, the level of the vectors (`fixtures/account/id_commitment_qr_vectors.json`
      `error_correction`), and the version to be the smallest version whose level-M byte
      capacity holds the literal (the capacity table of `scripts/account_id_commitment_vectors.py`);
    - the literal to start with the sentinel of the body's `network_prefix`.

    Two optional checks pin the account itself:

    - `--case ID` requires the literal, version, UTF-8 length and module matrix to equal the
      vectors' symbol of that case under the body's sentinel. The vectors hold symbols under
      the sentinels their `sentinels` field lists (the named `sora`, `test` and `dev`, and the
      numeric `n1` and `n65535`); any other sentinel is reported as uncovered.
    - `--expect-controller FILE` recomputes the account ID from a controller written in the
      shape of a vector's `controller` object (`kind` `single` with `algorithm` and
      `public_key_hex`, or `kind` `multisig` with `threshold` and `members`) with the
      reference algorithm of `scripts/account_id_commitment_vectors.py`, encodes it under the
      body's sentinel, and requires the body's literal to equal it.

    Both optional checks hold only for the commitment layout; before the cutover the literal
    embeds the controller and they fail. A third holds before and after it:

    - `--expect-sentinel S` requires the body's sentinel (the sentinel of its `network_prefix`)
      to be `S`, the sentinel of the chain discriminant the network is configured with.

Prerequisites
    Python 3.11 or later and the standard library. The program imports the reader and the
    reference algorithm from this directory; neither shares code with the Rust encoder.

Usage
    account_qr_vector_check.py --response A.json --response B.json
        [--vectors FILE] [--case V4] [--expect-controller CONTROLLER.json]
        [--expect-sentinel sora]

    The exit status is 0 when every check passes and 1 otherwise.
"""

from __future__ import annotations

import argparse
import json
import sys
from pathlib import Path
from typing import Any, Dict, List, Optional, Sequence, Tuple

SCRIPTS = Path(__file__).resolve().parent
ROOT = SCRIPTS.parent
if str(SCRIPTS) not in sys.path:
    sys.path.insert(0, str(SCRIPTS))

import account_id_commitment_vectors as reference  # noqa: E402
import account_qr_roundtrip as reader  # noqa: E402

DEFAULT_VECTORS = ROOT / "fixtures" / "account" / "id_commitment_qr_vectors.json"
REQUIRED_FIELDS = ("canonical_id", "literal", "network_prefix", "error_correction", "qr_version", "svg")
# Named chain discriminants (`crates/iroha_data_model/src/account/address.rs`); any other
# discriminant is written `n` followed by its decimal value.
NAMED_SENTINELS = {0x02F1: "sora", 0x0171: "test", 0x0000: "dev"}


def sentinel_for(network_prefix: int) -> str:
    """The I105 sentinel of a chain discriminant."""

    return NAMED_SENTINELS.get(network_prefix, f"n{network_prefix}")


def capacity_version(utf8_bytes: int) -> int:
    """The smallest QR version whose level-M byte capacity holds `utf8_bytes` bytes."""

    return reference.qr_version_m(utf8_bytes)


def fixture_modules(symbol: Dict[str, Any]) -> List[List[bool]]:
    """Unpack the module rows of one vector symbol (each row packed MSB first, as hex)."""

    width = symbol["width"]
    rows = []
    for row in symbol["modules"]:
        packed = bytes.fromhex(row)
        rows.append([bool(packed[x // 8] & 0x80 >> x % 8) for x in range(width)])
    return rows


def controller_literal(controller: Dict[str, Any], sentinel: str) -> str:
    """The commitment-layout I105 literal of a controller in the vectors' `controller` shape."""

    kind = controller.get("kind")
    if kind == "single":
        algorithm = controller["algorithm"]
        if algorithm not in reference.CURVE:
            raise ValueError(f"unknown algorithm {algorithm!r}")
        _, identifier = reference.single_id(
            reference.CURVE[algorithm], bytes.fromhex(controller["public_key_hex"])
        )
    elif kind == "multisig":
        members = []
        for member in controller["members"]:
            if member["algorithm"] not in reference.CURVE:
                raise ValueError(f"unknown algorithm {member['algorithm']!r}")
            members.append(
                (member["algorithm"], int(member["weight"]), bytes.fromhex(member["public_key_hex"]))
            )
        _, identifier = reference.multisig_id(
            int(controller["threshold"]), reference.canonical_members(members)
        )
    else:
        raise ValueError(f"controller kind {kind!r} is neither single nor multisig")
    return reference.i105_encode(identifier, sentinel)


def check_responses(
    raw_bodies: Sequence[bytes],
    fixture: Dict[str, Any],
    case_id: Optional[str] = None,
    controller: Optional[Dict[str, Any]] = None,
    expected_sentinel: Optional[str] = None,
) -> Tuple[Optional[reader.Symbol], Dict[str, Any], List[str]]:
    """Check the bodies one account's QR route returned on several peers.

    Returns the decoded symbol (when the first body decodes), facts for the summary line, and
    every problem found.
    """

    problems: List[str] = []
    facts: Dict[str, Any] = {"responses": len(raw_bodies)}
    if not raw_bodies:
        return None, facts, ["no response was given"]
    for index, raw in enumerate(raw_bodies[1:], 1):
        if raw != raw_bodies[0]:
            problems.append(f"response {index} differs from response 0")
    try:
        body = json.loads(raw_bodies[0].decode("utf-8"))
    except (UnicodeDecodeError, json.JSONDecodeError) as error:
        return None, facts, problems + [f"response 0 is not JSON: {error}"]
    missing = [field for field in REQUIRED_FIELDS if field not in body]
    if missing:
        return None, facts, problems + [f"response 0 lacks {', '.join(missing)}"]
    try:
        symbol, own = reader.check_response(body)
    except reader.QrReadError as error:
        return None, facts, problems + [f"the symbol does not decode: {error}"]
    problems += own
    literal = body["literal"]
    utf8 = literal.encode("utf-8")
    facts.update(characters=len(literal), utf8_bytes=len(utf8))

    expected_level = fixture.get("error_correction")
    if expected_level != "M":
        problems.append(f"the vectors state level {expected_level!r}, not M")
    if body["error_correction"] != "M":
        problems.append(f"the response says level {body['error_correction']!r}, not M")
    if symbol.level != "M":
        problems.append(f"the symbol has level {symbol.level}, not M")

    try:
        version = capacity_version(len(utf8))
    except reference.VectorError as error:
        problems.append(str(error))
    else:
        facts["capacity_version"] = version
        if body["qr_version"] != version or symbol.version != version:
            problems.append(
                f"{len(utf8)} UTF-8 bytes need version {version} at level M; the response says "
                f"{body['qr_version']} and the symbol has {symbol.version}"
            )

    sentinel = sentinel_for(int(body["network_prefix"]))
    facts["sentinel"] = sentinel
    if not literal.startswith(sentinel):
        problems.append(f"the literal does not start with the sentinel {sentinel!r}")
    if expected_sentinel is not None and sentinel != expected_sentinel:
        problems.append(
            f"the network prefix {body['network_prefix']} has the sentinel {sentinel!r}, "
            f"not the expected {expected_sentinel!r}"
        )

    if case_id is not None:
        matches = [
            vector
            for vector in fixture.get("symbols", [])
            if vector["case_id"] == case_id and vector["sentinel"] == sentinel
        ]
        if not matches:
            covered = ", ".join(fixture.get("sentinels", []))
            problems.append(
                f"the vectors hold no symbol for {case_id} under the sentinel {sentinel!r} "
                f"(they cover {covered})"
            )
        else:
            vector = matches[0]
            if vector["literal"] != literal:
                problems.append(f"the literal is not the {case_id}/{sentinel} vector literal")
            if vector["utf8_bytes"] != len(utf8):
                problems.append(f"{len(utf8)} UTF-8 bytes, the {case_id} vector has {vector['utf8_bytes']}")
            if vector["version"] != symbol.version:
                problems.append(f"version {symbol.version}, the {case_id} vector has {vector['version']}")
            if fixture_modules(vector) != reader.modules_from_svg(body["svg"]):
                problems.append(f"the module matrix differs from the {case_id}/{sentinel} vector symbol")
            facts["vector"] = f"{case_id}/{sentinel}"

    if controller is not None:
        try:
            expected = controller_literal(controller, sentinel)
        except (KeyError, ValueError) as error:
            problems.append(f"the expected controller is malformed: {error}")
        else:
            if expected != literal:
                problems.append(
                    "the literal is not the commitment of the expected controller "
                    f"({len(literal)} characters, expected {len(expected)})"
                )
            facts["controller"] = controller.get("kind")
    return symbol, facts, problems


def summary(symbol: reader.Symbol, facts: Dict[str, Any]) -> str:
    """One line naming what was checked."""

    parts = [
        f"{facts['responses']} identical responses",
        f"{facts['characters']} characters, {facts['utf8_bytes']} UTF-8 bytes",
        f"sentinel {facts['sentinel']}",
        f"version {symbol.version}, level {symbol.level}, mask {symbol.mask}",
    ]
    if "vector" in facts:
        parts.append(f"equals vector {facts['vector']}")
    if "controller" in facts:
        parts.append(f"commitment of the expected {facts['controller']} controller")
    return "ok: " + "; ".join(parts)


def main(argv: Optional[Sequence[str]] = None) -> int:
    parser = argparse.ArgumentParser(
        description=__doc__.split("\n\n", 1)[0],
        formatter_class=argparse.RawDescriptionHelpFormatter,
    )
    parser.add_argument(
        "--response", action="append", required=True, help="a peer's JSON body (repeat per peer)"
    )
    parser.add_argument("--vectors", default=str(DEFAULT_VECTORS), help="QR vectors fixture")
    parser.add_argument("--case", help="vector case the account must equal (for example V4)")
    parser.add_argument(
        "--expect-controller", help="JSON controller, in the vectors' shape, the ID must commit to"
    )
    parser.add_argument(
        "--expect-sentinel", help="sentinel of the network's chain discriminant (for example sora)"
    )
    args = parser.parse_args(argv)
    raw_bodies = [Path(path).read_bytes() for path in args.response]
    fixture = json.loads(Path(args.vectors).read_text(encoding="utf-8"))
    controller = None
    if args.expect_controller is not None:
        controller = json.loads(Path(args.expect_controller).read_text(encoding="utf-8"))
    symbol, facts, problems = check_responses(
        raw_bodies, fixture, args.case, controller, args.expect_sentinel
    )
    for problem in problems:
        print(f"FAIL: {problem}", file=sys.stderr)
    if problems or symbol is None:
        return 1
    print(summary(symbol, facts))
    return 0


if __name__ == "__main__":
    sys.exit(main())
