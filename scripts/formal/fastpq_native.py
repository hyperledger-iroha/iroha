#!/usr/bin/env python3
"""Bind Lean's AArch64 words and call slots to a rustc Mach-O object.

Use the unlinked 1.99.1 development profile with one codegen unit. The
relocations distinguish BL placeholders with identical instruction bits.
No disassembler or execution of the supplied object is needed.
"""

from __future__ import annotations

import argparse
from pathlib import Path
import struct
import subprocess

TARGET = Path(__file__).resolve().parents[2] / "formal/lean/Fastpq/Security/NativeImage.lean"
OWNERS = {
    "charge": ("deep_engine26verification_payload_bytes",),
    "limits": ("deep_proof29decode_limits_with_allocation",),
    "segment": ("14VerifierLimits11for_segment",),
    "exact": ("14VerifierLimits5exact",),
    **{prefix + kind: (marker, air)
       for prefix, marker in [("entry", "DeepVerifier22verify_frame_committed"),
                              ("commit", "deep_engine16verify_committed")]
       for kind, air in [("Axt", "21AxtTransferSegmentAir"),
                         ("Effect", "25ExecutionEffectSegmentAir")]},
}
CALLS = {
    "copy": "_memcpy", "segment": "14VerifierLimits11for_segment",
    "exact": "14VerifierLimits5exact", "payload": "deep_engine26verification_payload_bytes",
    "minimum": "4core3cmp3Ord3min", "newLimits": "12DecodeLimits3new",
    "borrow": "6as_ref", "work": "4workE", "erase": "7map_err",
    "observe": "20observe_verification", "drop": "9drop_glue",
    "abort": "16panic_in_cleanup", "resume": "__Unwind_Resume",
    "overflow": "18panic_const_mul_overflow",
}


def object_bytes(path: Path) -> bytes:
    """Require one object, without choosing among duplicate archive members."""
    if path.suffix != ".rlib":
        return path.read_bytes()
    members = subprocess.check_output(["ar", "-t", str(path)], text=True).splitlines()
    names = [s for s in members if s.endswith(".o")]
    if len(names) != 1:
        raise ValueError("expected a single FASTPQ codegen unit")
    return subprocess.check_output(["ar", "-p", str(path), names[0]])


def text_section(data: bytes):
    """Read the 64-bit little-endian __text section, symbol and relocation tables."""
    magic, cpu, _, kind, count, size, _, _ = struct.unpack_from("<8I", data)
    if (magic, cpu, kind) != (0xfeedfacf, 0x100000c, 1):
        raise ValueError("expected an arm64 Mach-O object")
    offset, table, text = 32, None, None
    for _ in range(count):
        cmd, n = struct.unpack_from("<II", data, offset)
        if n < 8 or offset + n > 32 + size:
            raise ValueError("bad load command extent")
        if cmd == 2:
            if table is not None:
                raise ValueError("duplicate symbol table")
            table = struct.unpack_from("<4I", data, offset + 8)
        if cmd == 0x19:
            sections, = struct.unpack_from("<I", data, offset + 64)
            for j in range(sections):
                loc = offset + 72 + 80*j
                name, seg, addr, length, raw, _, rel, nrel = struct.unpack_from("<16s16sQQ4I", data, loc)
                if (name.rstrip(b"\0"), seg.rstrip(b"\0")) == (b"__text", b"__TEXT"):
                    if text is not None or j or addr or raw + length > len(data):
                        raise ValueError("unexpected text layout")
                    text = data[raw:raw+length], rel, nrel
        offset += n
    if offset != 32 + size or not text or not table:
        raise ValueError("missing code or symbols")
    code, rel, nrel = text
    pos, num, start, length = table
    strings = data[start:start+length]
    names, symbols, calls = [], {}, {}
    for i in range(num):
        name, ty, sec, _, addr = struct.unpack_from("<IBBHQ", data, pos + 16*i)
        symbol = strings[name:strings.index(b"\0", name)].decode("utf8")
        names.append(symbol)
        if sec == 1 and ty & 14 == 14 and symbol.startswith("__R"):
            symbols[symbol] = addr
    for i in range(nrel):
        pc, info = struct.unpack_from("<II", data, rel + 8*i)
        if info >> 28 == 2:
            if (info >> 24) != 0x2d or pc in calls or pc % 4:
                raise ValueError("unexpected BR26 relocation")
            calls[pc] = names[info & 0xffffff]
    return code, symbols, calls


def identify(symbol: str, owner: str) -> str:
    """The two monomorphizations must call the matching relation owners."""
    if "deep_engine16verify_committed" in symbol and "7map_err" not in symbol:
        name = "body" if symbol.startswith("__RNC") else "committed"
    else:
        hits = [name for name, needle in CALLS.items() if needle in symbol]
        if len(hits) != 1:
            raise ValueError(f"unreviewed call {symbol}")
        name = hits[0]
    if name in ("body", "committed", "erase", "observe") and OWNERS[owner][-1] not in symbol:
        raise ValueError(f"wrong monomorphization for {owner}")
    return name


def extract(data: bytes):
    """Preserve code through the first return, including internally skipped cleanup blocks."""
    code, symbols, calls = text_section(data)
    for owner, parts in OWNERS.items():
        hits = [(s,a) for s,a in symbols.items() if not s.startswith("__RNC")
                and "13fastpq_prover7backend" in s and all(p in s for p in parts)
                and "7map_err" not in s and "4core" not in s]
        if len(hits) != 1:
            raise ValueError(f"expected one symbol for {owner}, got {hits}")
        symbol, base = hits[0]
        end = min((a for a in symbols.values() if a > base), default=len(code))
        words, labels = [], []
        for pos in range(base, end, 4):
            word, = struct.unpack_from("<I", code, pos)
            if pos in calls or word >> 26 == 0b100101:
                if pos not in calls or word != 0x94000000:
                    raise ValueError("missing call relocation or unexpected addend")
                labels.append((len(words), identify(calls[pos], owner), calls[pos]))
            words.append(word)
            if word == 0xd65f03c0:
                break
        if not words or words[-1] != 0xd65f03c0:
            raise ValueError(f"no RET for {owner}")
        yield owner, symbol, words, labels


def render(items):
    """Quote the exact words and resolved call identities, with byte-independent PCs."""
    out = ['/-! AArch64 object words captured by scripts/formal/fastpq_native.py.',
           'Offsets count 32-bit instructions from the symbol start. -/', '',
           '-- Rust: crates/fastpq_prover/src/backend/deep_engine.rs::const fn verification_payload_bytes(',
           '-- Rust: crates/fastpq_prover/src/backend/deep_proof.rs::fn decode_limits_with_allocation(',
           '-- Rust: crates/fastpq_prover/src/backend/deep_engine.rs::fn verify_committed(',
           '-- Rust: crates/fastpq_prover/src/backend/compact_public_api.rs::fn verify_frame_committed(',
           '', 'namespace Fastpq.Security.Native', '',
           'inductive Call where','  | ' + ' | '.join([*CALLS,'body','committed']),
           '  deriving DecidableEq, Repr', '',
           'structure Image where','  words : List Nat', '  calls : List (Nat × Call)', '']
    for owner, symbol, words, labels in items:
        out.append('-- ' + symbol)
        out.extend(f'-- +{i} {sym}' for i,_,sym in labels)
        out.append(f'def {owner} : Image := ⟨[')
        out.append(',\n'.join('  ' + ', '.join(hex(w) for w in words[i:i+6])
                             for i in range(0,len(words),6)) + '],')
        out.append('  [' + ', '.join(f'({i},.{tag})' for i,tag,_ in labels) + ']⟩\n')
    out.extend(['end Fastpq.Security.Native', ''])
    return '\n'.join(out)


def main():
    """Check the supplied build. Regeneration requires explicit output selection."""
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("object", type=Path)
    parser.add_argument("--emit", type=Path)
    args = parser.parse_args()
    items = list(extract(object_bytes(args.object.resolve())))
    generated = render(items)
    if args.emit:
        args.emit.write_text(generated, encoding='utf-8')
    elif generated != TARGET.read_text(encoding='utf-8'):
        parser.error("native words or relocation targets differ from the Lean image")
    else:
        print(f"Matched {len(items)} AArch64 routines, {sum(len(r[2]) for r in items)} words "
              f"and {sum(len(r[3]) for r in items)} relocated calls.")


if __name__ == "__main__":
    main()
