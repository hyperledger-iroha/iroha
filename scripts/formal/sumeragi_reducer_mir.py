"""Read the pinned compiler's unoptimized MIR for the production Sumeragi library."""

from __future__ import annotations

import argparse
import os
import re
import subprocess
import tempfile
import tomllib
from pathlib import Path

from isi_catalog import ROOT


class Unsupported(ValueError):
    """The compiler output is outside the audited MIR fragment."""


def compile_library(package: str, output: Path) -> None:
    """Emit production MIR with identical compiler flags for the reducer and node."""
    pinned = tomllib.loads((ROOT / "rust-toolchain.toml").read_text())["toolchain"]["channel"]
    rustc = subprocess.check_output(["rustup", "which", "--toolchain", pinned, "rustc"],
                                    text=True, cwd=ROOT).strip()
    version = subprocess.check_output([rustc, "--version"], text=True, cwd=ROOT).split()
    if version[:2] != ["rustc", pinned]:
        raise Unsupported("unexpected Rust compiler version")
    env = {**os.environ, "RUSTC": rustc, "CARGO_ENCODED_RUSTFLAGS": ""}
    subprocess.run(
        ["cargo", f"+{pinned}", "rustc", "--locked", "-p", package,
         "--lib", "--profile", "dev", "--", "-Copt-level=0", "-Cdebug-assertions=yes",
         "-Coverflow-checks=yes", "-Cpanic=unwind", f"--emit=mir={output}"],
        cwd=ROOT, env=env, check=True,
    )


def compile_mir() -> str:
    """Read the reducer's MIR while retaining the worktree's ordinary Cargo target."""
    with tempfile.TemporaryDirectory(prefix="sumeragi-reducer-mir-") as directory:
        output = Path(directory) / "core.mir"
        compile_library("iroha_sumeragi", output)
        return output.read_text(encoding="utf-8")


def function_header(header: str) -> tuple[str, str, str]:
    """Split a pinned MIR function at its outer parameter list.

    Both parameter and result types can themselves contain a callback's
    `) -> `. A truncated parameter list would hide later locals from the
    writer inventories. Reject malformed delimiters or argument slots.
    """
    error = f"unrecognized MIR function header: {header}"
    match = re.fullmatch(r"fn ([^()\n]+)\((.*) \{", header)
    if not match:
        raise Unsupported(error)
    signature = match[2]
    closing = {"(": ")", "[": "]", "{": "}", "<": ">"}
    stack = [")"]
    end = None
    start, slot = 0, 1
    for i, char in enumerate(signature):
        if char == ">" and i and signature[i - 1] == "-":
            continue
        if end is None and len(stack) == 1 and char in ",)":
            if i or char != ")":
                if not re.fullmatch(rf"_{slot}: \S.*", signature[start:i]):
                    raise Unsupported(error)
                slot += 1
            if char == ",":
                if not signature.startswith(", ", i):
                    raise Unsupported(error)
                start = i + 2
            else:
                end = i
        if char in closing:
            stack.append(closing[char])
        elif char in ")]}>":
            if not stack or stack.pop() != char:
                raise Unsupported(error)
    if stack or end is None or not re.fullmatch(r"\) -> \S.*", signature[end:]):
        raise Unsupported(error)
    return match[1], signature[:end], signature[end + len(") -> "):]


def method(mir: str, path: str, name: str, signature: str) -> str:
    """Resolve an inherent or derived method by its compiler owner location and full ABI."""
    header = (r"^fn [\w:]*<impl at " + re.escape(path) + r":\d+:\d+: \d+:\d+>::"
              + re.escape(name + signature) + r" \{$")
    hits = list(re.finditer(header, mir, re.M))
    if len(hits) != 1:
        raise Unsupported(f"expected exactly one {path}::{name}{signature}")
    end = mir.find("\n}", hits[0].end())
    if end < 0:
        raise Unsupported(f"unterminated MIR item {name}")
    return mir[hits[0].start():end + 2]


def blocks(item: str) -> dict[str, list[str]]:
    """Return every instruction of every normal block. Keep cleanup blocks out of normal edges."""
    lines = item.splitlines()
    if not lines or lines[-1] != "}":
        raise Unsupported("unterminated MIR body")
    first = next((i for i, line in enumerate(lines) if re.match(r"    bb\d+", line)), None)
    if first is None:
        raise Unsupported("missing basic block")
    result: dict[str, list[str]] = {}
    seen: set[str] = set()
    i = first
    while i < len(lines) - 1:
        if not lines[i]:
            i += 1
            continue
        header = re.fullmatch(r"    (bb\d+)( \(cleanup\))?: \{", lines[i])
        if not header or header[1] in seen:
            raise Unsupported(f"unexpected or duplicate block: {lines[i]}")
        seen.add(header[1])
        i += 1
        body = []
        while i < len(lines) - 1 and lines[i] != "    }":
            if not re.fullmatch(r"        \S.*;", lines[i]):
                raise Unsupported(f"unexpected MIR instruction: {lines[i]}")
            body.append(lines[i].strip())
            i += 1
        if not body or i >= len(lines) - 1:
            raise Unsupported(f"empty or unfinished {header[1]}")
        if not header[2]:
            result[header[1]] = body
        i += 1
    if "bb0" not in result:
        raise Unsupported("missing normal entry block")
    return result


def fields(mir: str, typ: str) -> dict[str, int]:
    """Recover the field order from rustc's named ADT aggregate rvalues."""
    pattern = r"^        _\d+ = " + re.escape(typ) + r" \{ (.*) \};$"
    layouts = set()
    for raw in re.findall(pattern, mir, re.M):
        names = []
        for field in re.split(r", (?=\w+: )", raw):
            binding = re.fullmatch(r"(\w+): (?:copy|move|const) .+", field)
            if not binding or binding[1] in names:
                raise Unsupported(f"unexpected {typ} aggregate field {field}")
            names.append(binding[1])
        layouts.add(tuple(names))
    if len(layouts) != 1:
        raise Unsupported(f"no unique MIR aggregate layout for {typ}")
    return {name: index for index, name in enumerate(layouts.pop())}


def check_signature_clones(mir: str) -> None:
    """Bind the abstract copy of a signature to each compiled storage clone.

    Both wrappers must forward only their own field. A PQ clone shares the same
    original bytes, never the pending allocation of an untrusted frame. As for
    the other collection operations, Arc and ChargedShared cloning are trusted
    to preserve their referents on normal return. The admitted owner's digest
    slot is cloned separately from the bytes and never supplies their value.
    """
    def check(path: str, typ: str, expected: tuple[str, ...]) -> None:
        item = method(mir, f"crates/iroha_sumeragi/src/{path}.rs", "clone", f"(_1: &{typ}) -> {typ}")
        actual = {bb: " ".join(rows) for bb, rows in blocks(item).items()}
        if actual != {f"bb{i}": row for i, row in enumerate(expected)}:
            raise Unsupported(f"unreviewed consensus signature clone: {typ}")

    for typ, width in (("IndividualWire", 3309), ("AggregateWire", 31 * 3309)):
        check("types/signatures", typ, (
            f"_3 = &((*_1).0: types::signatures::SignatureBytes<{width}>); "
            f"_2 = <SignatureBytes<{width}> as Clone>::clone(copy _3) -> [return: bb1, unwind continue];",
            f"_0 = {typ}(move _2); return;",
        ))
    check("types/signatures", "SignatureBytes<MAX>", (
        "_3 = &((*_1).0: types::signatures::Storage); "
        "_2 = <signatures::Storage as Clone>::clone(copy _3) -> [return: bb1, unwind continue];",
        "_0 = SignatureBytes::<MAX>(move _2); return;",
    ))
    check("types/signatures", "signatures::Storage", (
        "_2 = discriminant((*_1)); switchInt(move _2) -> [0: bb3, 1: bb2, otherwise: bb1];",
        "unreachable;",
        "_5 = &(((*_1) as Pq).0: bytes::ByteSequence<bytes::shared::SharedBytes<types::signatures::Domain>>); "
        "_6 = <ByteSequence<SharedBytes<Domain>> as Clone>::clone(copy _5) -> [return: bb4, unwind continue];",
        "_3 = &(((*_1) as Bls).0: [u8; 96]); _4 = copy (*_3); "
        "_0 = signatures::Storage::Bls(move _4); goto -> bb5;",
        "_0 = signatures::Storage::Pq(move _6); goto -> bb5;",
        "return;",
    ))
    check("bytes", "ByteSequence<S>", (
        "_3 = &((*_1).0: S); _2 = <S as Clone>::clone(copy _3) -> [return: bb1, unwind continue];",
        "_0 = ByteSequence::<S> { storage: move _2 }; return;",
    ))
    check("bytes/shared", "SharedBytes<D>", (
        "_3 = &((*_1).0: bytes::shared::Owner<1>); _4 = discriminant((*_3)); "
        "switchInt(move _4) -> [0: bb3, 1: bb2, otherwise: bb1];",
        "unreachable;",
        "_8 = &(((*_3) as Admitted).0: iroha_allocation::ChargedShared<iroha_allocation::ChargedBuffer<u8>>); "
        "_9 = &(((*_3) as Admitted).1: [std::sync::OnceLock<types::Hash32>; 1]); "
        "_10 = <ChargedShared<ChargedBuffer<u8>> as Clone>::clone(copy _8) -> [return: bb5, unwind continue];",
        "_5 = &(((*_3) as Untrusted).0: std::sync::Arc<std::vec::Vec<u8>>); "
        "_6 = <Arc<std::vec::Vec<u8>> as Clone>::clone(copy _5) -> [return: bb4, unwind continue];",
        "_7 = std::option::Option::<ChargedBuffer<u8>>::None; "
        "_2 = Owner::<1>::Untrusted { source: move _6, pending: move _7 }; goto -> bb7;",
        "_11 = <[OnceLock<Hash32>; 1] as Clone>::clone(copy _9) -> [return: bb6, unwind: bb8];",
        "_2 = Owner::<1>::Admitted(move _10, move _11); goto -> bb7;",
        "_12 = move _2; _0 = SharedBytes::<D> { owner: move _12, domain: const ZeroSized: PhantomData<D> }; return;",
    ))


def check_vote_clone(mir: str) -> None:
    """Check every compiled field transfer before treating Vote::clone as a copy."""
    check_signature_clones(mir)
    for name, owner in (("VoteKind", "message"), ("Hash32", "types"), ("EpochId", "types")):
        item = method(mir, f"crates/iroha_sumeragi/src/{owner}.rs", "clone", f"(_1: &{name}) -> {name}")
        if blocks(item) != {"bb0": ["_0 = copy (*_1);", "return;"]}:
            raise Unsupported(f"unreviewed vote field clone: {name}")
    vote = method(mir, "crates/iroha_sumeragi/src/message.rs", "clone", "(_1: &Vote) -> Vote")
    names = ("kind", "instance", "epoch", "height", "view", "block_hash", "result", "signer", "sig")
    if fields(mir, "Vote") != {n: i for i, n in enumerate(names)}:
        raise Unsupported("unreviewed vote clone layout")
    types = ("message::VoteKind", "types::Hash32", "types::EpochId", "u64", "u64", "types::Hash32",
             "types::Hash32", "u32", "types::signatures::IndividualWire")
    expected: dict[str, list[str]] = {"bb0": []}
    bb = 0
    for i, typ in enumerate(types):
        dst, src = 2 + 2 * i, 3 + 2 * i
        rows = expected[f"bb{bb}"]
        rows.append(f"_{src} = &((*_1).{i}: {typ});")
        if typ in ("u64", "u32"):
            rows.append(f"_{dst} = copy (*_{src});")
        else:
            bb += 1
            rows.append(f"_{dst} = <{typ.split('::')[-1]} as Clone>::clone(copy _{src}) "
                        f"-> [return: bb{bb}, unwind continue];")
            expected[f"bb{bb}"] = []
    args = ", ".join(f"{name}: move _{2 + 2 * i}" for i, name in enumerate(names))
    expected[f"bb{bb}"] = ["_0 = Vote { " + args + " };", "return;"]
    if blocks(vote) != expected:
        raise Unsupported("unreviewed vote clone transfers")


def main() -> None:
    """Emit one production library's MIR to a named file for the checks that accept one."""
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--emit", nargs=2, metavar=("PACKAGE", "OUT"), required=True,
                        help="write the MIR of iroha_sumeragi or iroha_core to OUT")
    package, output = parser.parse_args().emit
    if package not in ("iroha_sumeragi", "iroha_core"):
        raise SystemExit(f"unsupported package {package}")
    compile_library(package, Path(output).resolve())


if __name__ == "__main__":
    main()
