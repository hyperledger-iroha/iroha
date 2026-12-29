#!/usr/bin/env python3
"""Compare the four Core test-MIR permit methods and three key predicates with their Lean block tables.

--check audits the retained text and its translation. Adding --mir PATH
also compares every byte of each selected item with rustc output, apart
from the checkout prefix and source coordinates in the impl and closure headers.
"""

from __future__ import annotations

import argparse
import hashlib
from pathlib import Path
import re

TOOLS = Path(__file__).resolve().parents[2] / "formal/lean/tools"
FIXTURE = TOOLS / "FastpqPermitMir.txt"
LEAN = TOOLS / "FastpqPermitMir.lean"
KEY = TOOLS / "FastpqPermitKey.lean"
SOURCE = "crates/iroha_core/src/state/fastpq_quantity_write_plan.rs"
HEADER = re.compile(r"^fn fastpq_quantity_write_plan::<impl at ([^>\n]+)>::(\w+(?:::\{closure#0\})?)\(", re.M)
SPAN = re.compile(rf"(?:[^<>\n]+/)?{re.escape(SOURCE)}:[0-9]+:[0-9]+: [0-9]+:[0-9]+")
CLOSURE = re.compile(r"(?<=\{closure@)" + SPAN.pattern + r"(?=\}, _2: )")
END = re.compile(r"^}$", re.M)
BLOCK = re.compile(r"^    bb([0-9]+)( \(cleanup\))?: \{\n((?:        [^\n]+\n)+)    }$", re.M)

# Pin the complete canonical items, including signatures, locals, assertions,
# moves, borrows and cleanup blocks. A changed fixture requires review too.
PINS = {
    "applied": "49d88f710c227c8f3bf4367a88bce578156d565b44ab49b769e6922b3a77b343",
    "drop": "f95463cd9914eeb3f228101190dfb51c1be4d7d57afe239e2ae1ed6c4113ce5b",
    "consume_matching": "802e437fe8bd7798504e367b5aeb1ca9f76ce773e21f6e1544c36016d5bee3e1",
    "finish": "05618333a4f2a84bb11cab1e623b34ccc5a6ec8fa602eb8cbd0986a431555809",
    "consume_balance::{closure#0}": "2ee9181e7329ef1449f876959f3dc07af00b2457bf5b704b0cf232f7880944c4",
    "consume_retirement::{closure#0}": "58119aa00e501d70ac1a52fe244d03130873598e68a0f254f2aa0691d7ac397d",
    "consume_supply::{closure#0}": "870aeced54647660fb826d2ada53687ccb2c2b0a0ff8f477bdfec8ee3246cc83",
}
PREDICATES = {
    "consume_balance::{closure#0}": "balanceCode",
    "consume_retirement::{closure#0}": "retireCode",
    "consume_supply::{closure#0}": "supplyCode",
}
TABLES = {
    "consume_matching": "consumeCode",
    "applied": "applyCode",
    "drop": "dropCode",
    "finish": "finishCode",
    **PREDICATES,
}


def items(text: str) -> dict[str, str]:
    """Extract unique owners without rewriting a byte of their bodies."""
    result = {}
    for match in HEADER.finditer(text):
        location, method = match.groups()
        if method not in TABLES:
            continue
        if method in result:
            raise ValueError(f"duplicate permit method {method}")
        if location != SOURCE and not SPAN.fullmatch(location):
            raise ValueError(f"unexpected impl location for {method}")
        end = END.search(text, match.end())
        if not end:
            raise ValueError(f"unterminated permit method {method}")
        item = text[match.start():match.start(1)] + SOURCE + text[match.end(1):end.end()]
        if method in PREDICATES:
            header, body = item.split("\n", 1)
            item = CLOSURE.sub(SOURCE, header) + "\n" + body
        result[method] = item
    missing = TABLES.keys() - result.keys()
    if missing:
        raise ValueError(f"missing permit methods {sorted(missing)}")
    return result


# Each non-drop block has one distinguishing operation in the reviewed
# method. Successor numbers are read separately from its actual terminator.
OPERATIONS = {
    "_5 = copy ((*_1).6: bool);": "entry",
    "::as_slice(": "length",
    "_6 = Eq(move _7, move _8);": "equal",
    "::Exhausted;": "exhausted",
    "_17 = Lt(copy _15, copy _16);": "inBounds",
    "::call_once(move _19, move _20)": "key",
    "switchInt(move _18)": "branch",
    "_22 = <&Q as PartialEq>::ne(move _23, move _25)": "before",
    "switchInt(move _22)": "branch",
    "_26 = <&Q as PartialEq>::ne(move _27, move _29)": "after",
    "switchInt(move _26)": "branch",
    "_30 = fastpq_quantity_write_plan::QuantityWritePlanError::Mismatch;": "mismatch",
    "applied: const false": "borrow",
    "switchInt(copy _34)": "owns",
    "AddWithOverflow(copy (*_3), const 1_usize)": "increment",
    "_2 = copy ((*_1).3: bool);": "applied",
    "(*_3) = const true;": "poison",
    "_2 = copy (_1.6: bool);": "failed",
    "_3 = fastpq_quantity_write_plan::QuantityWritePlanError::Mismatch;": "errMismatch",
    "_4 = Ne(move _5, move _6);": "unequal",
    "::Incomplete;": "incomplete",
    "return;": "ret",
    "resume;": "resume",
}
KEY_OPERATIONS = {
    "switchInt(move _3) -> [0:": "variant 0",
    "switchInt(move _3) -> [1:": "variant 1",
    "switchInt(move _3) -> [2:": "variant 2",
    "_0 = const false;": "assign false",
    "_0 = const true;": "assign true",
    " as Balance).0:": "balance",
    " as Supply).0:": "supply",
    " as Retire).0:": "retirement",
    "::Some(move _12)": "incarnation",
    "switchInt(move _6)": "branch",
    "switchInt(move _9)": "branch",
    "return;": "ret",
}
DROPS = {
    "consume_matching": ("dropKey", "cleanKey"),
    "applied": ("applyDrop", "cleanPermit"),
    "finish": ("dropPlan", "cleanPlan"),
}


def instruction(method: str, cleanup: bool, body: str) -> str:
    """Keep branch polarity and include every explicit unwind target."""
    term = body.splitlines()[-1].strip()
    if term.startswith("drop("):
        op = "okDrop" if "::Ok(const ());" in body else DROPS[method][cleanup]
    else:
        operations = KEY_OPERATIONS if method in PREDICATES else OPERATIONS
        matches = [name for pattern, name in operations.items() if pattern in body]
        if len(matches) != 1:
            raise ValueError(f"ambiguous or unsupported {method} block ending in {term}")
        op = matches[0]
    targets = re.findall(r"\bbb([0-9]+)\b", term.rsplit(" -> ", 1)[-1])
    return " ".join(["." + op, *targets])


def program(fixture: str, mir: str | None = None) -> str:
    """Lower all retained blocks only after validating their complete contents."""
    retained = items(fixture)
    if "\n\n".join(retained[name] for name in PINS) + "\n" != fixture:
        raise ValueError("noncanonical permit MIR fixture")
    actual = items(mir) if mir is not None else retained
    declarations = []
    for method, table in TABLES.items():
        text = actual[method]
        if text != retained[method]:
            raise ValueError(f"{method} differs from the retained permit MIR")
        if hashlib.sha256(text.encode()).hexdigest() != PINS[method]:
            raise ValueError(f"unreviewed permit MIR fixture for {method}")
        rows = []
        for index, cleanup, body in BLOCK.findall(text):
            if int(index) != len(rows):
                raise ValueError(f"unexpected {method} block number bb{index}")
            rows.append(instruction(method, bool(cleanup), body))
        if not rows or len(rows) != text.count("\n    bb"):
            raise ValueError(f"unparsed block in {method}")
        declarations.append(f"def {table} : List Block :=\n  [" + ",\n   ".join(rows) + "]")
    return "\n\n".join(declarations)


def check(lean: str, generated: str) -> None:
    """Require one exact declaration per table in the Lean sources."""
    for table in TABLES.values():
        if len(re.findall(rf"^def {table}\b", lean, re.M)) != 1:
            raise ValueError(f"expected one Lean declaration for {table}")
    for declaration in generated.split("\n\n"):
        if "\n" + declaration + "\n" not in "\n" + lean + "\n":
            raise ValueError("Lean permit code differs from the MIR projection")


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--check", action="store_true", required=True)
    parser.add_argument("--mir", type=Path, help="Core test MIR emitted by rustc")
    parser.add_argument("--print-lean", action="store_true", help="print the generated program")
    args = parser.parse_args()
    try:
        # Reading bytes avoids universal-newline translation in the exact MIR comparison.
        mir = args.mir.read_bytes().decode() if args.mir is not None else None
        generated = program(FIXTURE.read_bytes().decode(), mir)
        if args.print_lean:
            print(generated)
        check(LEAN.read_text(encoding="utf-8") + "\n" + KEY.read_text(encoding="utf-8"), generated)
    except (OSError, ValueError) as error:
        parser.error(str(error))
    if not args.print_lean:
        mode = "rustc output and retained fixture" if mir is not None else "retained fixture only"
        print(f"FASTPQ permit MIR checked ({mode}, four methods and three key predicates)")


if __name__ == "__main__":
    main()
