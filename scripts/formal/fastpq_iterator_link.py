#!/usr/bin/env python3
"""Capture the four arm64 bundle call sites of Enumerate::next and Vec::deref.

The two symbols are undefined flat-namespace imports. Read the caller and
import nlists independently from each file, as well as the stub, lazy
pointer, helper, rebase bytecode and the corresponding dyld requests.
"""

from __future__ import annotations

import argparse
from pathlib import Path
import struct

import fastpq_bundle_load as caller
import fastpq_decoded_image as image
from fastpq_link import region
from fastpq_native import object_bytes

TARGET = caller.TARGET.with_name("FastpqIteratorLink.lean")
IMPORTS = {"next": 0x3BD558, "deref": 0x3BD0C0}
INDICES = {"transfer": (247, 383), "effect": (393, 607)}


def uleb(data, i):
    """Decode an unsigned 64-bit dyld operand, including wrapped deltas."""
    value = 0
    for shift in range(0, 64, 7):
        if i >= len(data):
            break
        byte = data[i]
        i += 1
        value |= (byte & 127) << shift
        if byte < 128 and value < 2**64:
            return value, i
    raise ValueError("invalid dyld ULEB")


def eager(data):
    """Check that ordinary binds stay out of the lazy pointer array."""
    i = 0
    p = scope = name = None
    pointer = False
    bindings = {}
    while i < len(data):
        op = data[i]
        i += 1
        if op == 0:
            if (not any(data[i:]) and len(bindings) == 231 and
                    bindings.get(0x513AA8) == (0x11, b"dyld_stub_binder")):
                return
            raise ValueError("unexpected ordinary binder map")
        if op in (0x3E, 0x11):
            scope = op
        elif op == 0x40:
            end = data.index(0, i)
            name = data[i:end]
            i = end + 1
        elif op == 0x51:
            pointer = True
        elif op == 0x71:
            offset, i = uleb(data, i)
            p = 0x4F4000 + offset
        elif op == 0x80 and p is not None:
            offset, i = uleb(data, i)
            p = (p + offset) % 2**64
        elif op in (0x90, 0xA0, 0xB4):
            if (p is None or not pointer or not name or scope is None or p in bindings or
                    p % 8 or not 0x4F4000 <= p < 0x514000):
                raise ValueError("invalid ordinary bind location")
            bindings[p] = (scope, name)
            skip = 32 if op == 0xB4 else 0
            if op == 0xA0:
                skip, i = uleb(data, i)
            p = (p + 8 + skip) % 2**64
        else:
            raise ValueError("unexpected ordinary bind opcode")
    raise ValueError("unterminated ordinary bind stream")


def lazy(data):
    """Find all lazy record boundaries, rejecting duplicate or missing writes."""
    rows = {}
    i = 0
    while i < len(data):
        start = i
        if data[i] != 0x72:
            raise ValueError("unexpected lazy bind segment")
        offset, i = uleb(data, i+1)
        if (offset % 8 or offset >= 14640 or offset in rows or
                data[i:i+2] not in (b"\x3e\x40", b"\x11\x40")):
            raise ValueError("bad lazy pointer location or scope")
        end = data.index(0, i+2)
        if data[end:end+3] != b"\0\x90\0":
            raise ValueError("bad lazy binding terminator")
        i = end + 3
        rows[offset] = (start, data[start:i])
    if len(rows) != 1830:
        raise ValueError("incomplete lazy bind map")
    return rows


def table(blob, base, count, strings, length, selected):
    """Obtain the nlist, exact string bytes and absolute offset from this file."""
    ids = caller.indices(blob, base, count, strings, length)
    rows, names = {}, {}
    for symbol in selected:
        addr = base + 16*ids[symbol]
        rows[addr] = region(blob, addr, 16)
        offset, = struct.unpack_from("<I", rows[addr])
        names[strings+offset] = region(blob, strings+offset, len(symbol)+1)
    return ids, rows, names


def imports(linked, ids):
    """Check each helper's binding record against the independent indirect symbols."""
    image.binding_layout(linked)
    if struct.unpack_from("<10I", linked, 1360) != (
            0x80000022, 48, 5373952, 1240, 5375192, 31760, 0, 0, 5406952, 232360):
        raise ValueError("unexpected dyld info")
    eager(region(linked, 5375192, 31760))
    stream = lazy(region(linked, 5406952, 232360))
    rows = {p: region(linked, p, n) for p, n in (
        (184, 80), (264, 80), (744, 72), (896, 80), (976, 72), (1048, 80),
        (1360, 48), (1432, 80), (3924900, 24), (8314312+4*1830, 4),
        (7944632+16*23104, 16), (8329032+4717435, 17))}
    for dest in IMPORTS.values():
        name = caller.LABELS[dest]
        slot = (dest-3902940)//12
        rows[dest] = region(linked, dest, 12)
        for k in (slot, 1849+slot):
            loc = 8314312 + 4*k
            rows[loc] = region(linked, loc, 4)
            if int.from_bytes(rows[loc], "little") != ids[name]:
                raise ValueError("wrong indirect iterator symbol")
        cell = 5324800+8*slot
        rows[cell] = region(linked, cell, 8)
        helper = int.from_bytes(rows[cell], "little")
        if not 3924924 <= helper < 3924900+21984 or (helper-3924924) % 12:
            raise ValueError("bad iterator helper address")
        rows[helper] = region(linked, helper, 12)
        pos, code = stream[8*slot]
        if (int.from_bytes(rows[helper][8:], "little") != pos or
                code[3:] != b"\x3e\x40" + name.encode() + b"\0\x90\0"):
            raise ValueError("wrong iterator lazy request")
        rows[5406952+pos] = code
    return rows


def render(obj, linked):
    """Generate only the independently captured facts used by IteratorLink."""
    names = [caller.LABELS[x] for x in [*IMPORTS.values(), *(w[2] for w in caller.OWNERS)]]
    old, before, old_names = table(obj, 7309040, 30125, 7791040, 5403592, names)
    new, after, new_names = table(linked, 7944632, 23105, 8329032, 5089216, names)
    after.update(imports(linked, new))
    fixes = caller.records(obj)
    output = ["def name : External → String"]
    for key, addr in IMPORTS.items():
        output.append(f'  | .{key} => "{caller.LABELS[addr]}"')
    output.extend(["", "def owner : Relation → String"])
    for key, (_, start, addr, _, _) in zip(INDICES, caller.OWNERS, strict=True):
        output.append(f'  | .{key} => "{caller.LABELS[addr]}"')
        for index, dest in zip(INDICES[key], IMPORTS.values(), strict=True):
            pc = start+4*index
            loc = addr+4*index
            if pc not in fixes or fixes[pc][1] != old[caller.LABELS[dest]]:
                raise ValueError("wrong iterator relocation")
            pos = fixes[pc][0]
            before[1192+pc] = region(obj, 1192+pc, 4)
            before[pos] = region(obj, pos, 8)
            after[loc] = region(linked, loc, 4)
    for key, ids in (("oldIndex", old), ("newIndex", new)):
        output.extend(["", f"def {key} : External → Nat"])
        for tag, addr in IMPORTS.items():
            output.append(f"  | .{tag} => {ids[caller.LABELS[addr]]}")
        output.extend(["", f"def {key}OfOwner : Relation → Nat"])
        for tag, (_, _, addr, _, _) in zip(INDICES, caller.OWNERS, strict=True):
            output.append(f"  | .{tag} => {ids[caller.LABELS[addr]]}")
    for key, rows in (("objectRows", before), ("imageRows", after)):
        text = [f"({p},[{','.join(map(str, raw))}])" for p, raw in sorted(rows.items())]
        output.extend(["", f"def {key} : Records :=", "  [" + ",\n   ".join(text) + "]"])
    for key, rows in (("objectNames", old_names), ("imageNames", new_names)):
        text = [f"({p},{len(raw)},0x{raw.hex()})" for p, raw in sorted(rows.items())]
        output.extend(["", f"def {key} : SymbolNames.Table :=", "  [" + ",\n   ".join(text) + "]"])
    code = region(linked, 5373952, 1240)
    parts = [",".join(map(str, code[j:j+24])) for j in range(0, len(code), 24)]
    output.extend(["", "def rebaseBytes : List Nat :=", "  [" + ",\n   ".join(parts) + "]"])
    return "\n".join(output)


def check(obj, linked, source):
    data = render(obj, linked)
    if source.count("def name : External") != 1 or f"\n{data}\n" not in source:
        raise ValueError("stale iterator capture")
    caller.check(obj, linked, caller.TARGET.read_text(encoding="utf-8"),
                 caller.TARGET.with_name("FastpqBundleLoad.lean").read_text(encoding="utf-8"))


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--check", action="store_true", help="compare Lean capture (default)")
    parser.add_argument("rlib", type=Path)
    parser.add_argument("bundle", type=Path)
    args = parser.parse_args()
    check(object_bytes(args.rlib), args.bundle.read_bytes(), TARGET.read_text(encoding="utf-8"))
    print("Checked four caller relocations, two lazy imports, 1240 rebase bytes "
          "and disjoint ordinary and lazy bind destinations.")


if __name__ == "__main__":
    main()
