#!/usr/bin/env python3
"""Structure of a compiled canonical worker: functions, blocks, calls, landing pads.

Prerequisites: Python 3.11+ and Xcode's llvm-objdump and dyld_info for a macOS
ARM64 executable. Nothing is built or run. The other accounting scripts import
this module; the command line prints a short summary of one executable.

The model covers every function of the executable, reached or not. It decodes no
pointer values: an indirect call is an edge to every function whose address the
executable takes. Anything that the model cannot represent is refused.
"""
from __future__ import annotations

import argparse
from bisect import bisect_right
from collections import defaultdict
from dataclasses import dataclass, field
import json
from pathlib import Path
import re
import subprocess

if __package__:
    from . import parliament_ballot_exception_coverage as eh, parliament_ballot_stack_audit as audit
else:
    import parliament_ballot_exception_coverage as eh
    import parliament_ballot_stack_audit as audit

require, digest = eh.require, eh.digest
CONDITIONAL = audit.CONDITIONAL
TRAPS = {"brk", "udf", "hlt"}


def tool(name: str, *arguments: str) -> str:
    """Return the text output of one read-only Xcode tool."""
    return subprocess.run(["xcrun", name, *arguments], check=True, capture_output=True, text=True).stdout


def split(operands: str) -> list[str]:
    """Split operands at the commas outside brackets and braces."""
    parts, depth, current = [], 0, ""
    for character in operands:
        depth += (character in "[{") - (character in "]}")
        if character == "," and not depth:
            parts.append(current.strip())
            current = ""
        else:
            current += character
    return [*parts, current.strip()] if current.strip() or parts else []


def number(text: str) -> int:
    """Read one immediate operand."""
    return int(text.lstrip("#"), 0)


@dataclass
class Function:
    """One function with its blocks. Edges stay inside the function."""
    start: int
    end: int
    name: str
    blocks: dict[int, list[int]] = field(default_factory=dict)
    edges: dict[int, set[int]] = field(default_factory=dict)
    calls: list[tuple[int, int, str]] = field(default_factory=list)   # address, target, call|tail
    indirect: list[int] = field(default_factory=list)
    frame: int = 0
    largest_step: int = 0
    decrements: set[int] = field(default_factory=set)
    pads: set[int] = field(default_factory=set)
    protected: list[tuple[int, int, int | None]] = field(default_factory=list)


class Image:
    """A parsed executable. `functions` maps every function start to its model."""

    def __init__(self, data: bytes, disassembly: str, starts: str, stubs: str, fixups: str):
        self.sha256 = digest(data)
        image = eh.parse_macho(data)
        text = image["sections"][("__TEXT", "__text")]
        self.text = range(text["address"], text["address"] + text["size"])
        listed = sorted(audit.parse_starts(starts))
        require(listed == sorted(image["function_starts"]), "tool and executable disagree on function starts")
        raw, names = audit.parse_disassembly(disassembly)
        # Symbols inside operands are display text only. Keep the address.
        self.code = {address: (op, re.sub(r"(0x[0-9a-f]+) <.*$", r"\1", operands))
                     for address, (op, operands) in raw.items()}
        self.names, self.starts, self.stubs = names, listed, audit.parse_stubs(stubs)
        self.sections = image["sections"]
        self.pointers, self.imports, descriptors = self._fixups(fixups, self.sections)
        require(set(self.stubs.values()) <= self.imports, "native stub missing from imports")
        self.thread_storage = thread_storage(data, self.sections, descriptors)
        self.constants: list[tuple[int, int]] = []
        self.functions: dict[int, Function] = {}
        for index, start in enumerate(listed):
            end = listed[index + 1] if index + 1 < len(listed) else self.text.stop
            if self._is_constant(start, end):
                self.constants.append((start, end))
            else:
                self.functions[start] = Function(start, end, names.get(start, f"function_{start:x}"))
        self._landing_pads(data, image)
        self.references = self._references()
        self.taken = (self.references | self.pointers) & self.functions.keys()
        for function in self.functions.values():
            self._blocks(function, data)
        self._check_calls()

    @classmethod
    def load(cls, path: Path) -> "Image":
        """Disassemble one executable and refuse a file that changes meanwhile."""
        path = Path(path)
        data = path.read_bytes()
        image = cls(data, tool("llvm-objdump", "--disassemble", "--disassemble-zeroes", "--demangle",
                               "--no-show-raw-insn", str(path)),
                    tool("llvm-objdump", "--macho", "--function-starts=both", str(path)),
                    tool("llvm-objdump", "--macho", "--indirect-symbols", str(path)),
                    tool("dyld_info", "-fixups", "-imports", str(path)))
        require(digest(path.read_bytes()) == image.sha256, "executable changed while it was read")
        return image

    @staticmethod
    def _fixups(text: str, sections: dict) -> tuple[set[int], set[str], set[int]]:
        """Reconcile dyld's independent import and fixup tables with the mapped sections."""
        lines = [line.strip() for line in text.splitlines() if line.strip()]
        require(lines, "executable has no relocations")
        require(lines[0].endswith(" [arm64]:") and lines[1:2] == ["-imports:"]
                and lines.count("-fixups:") == 1, "missing or ambiguous import and fixup tables")
        boundary = lines.index("-fixups:")
        declared = set()
        for line in lines[2:boundary]:
            match = re.fullmatch(r"(\S+)\s+\(from (libSystem(?:\.B\.dylib)?)\)(?:\s+\[weak-import\])?", line)
            require(match is not None, "unreviewed import or provider")
            name, library = match.groups()
            require((library, name) not in declared, "duplicate import")
            declared.add((library, name))
        require(boundary + 1 < len(lines) and
                lines[boundary + 1].split() == ["segment", "section", "address", "type", "target"],
                "missing fixup header")
        pointers, imported, descriptors, seen = set(), set(), set(), set()
        for line in lines[boundary + 2:]:
            fields = line.split()
            require(len(fields) == 5 or (len(fields) == 6 and fields[-1] == "[weak-import]"),
                    "malformed relocation")
            segment, section, source, kind, target = fields[:5]
            owner = sections.get((segment, section))
            require(owner is not None and not owner["zerofill"] and re.fullmatch(r"0x[\da-fA-F]+", source),
                    "unmapped relocation")
            address = int(source, 16)
            require(0 <= address - owner["address"] <= owner["size"] - 8 and address % 8 == 0,
                    "relocation outside its section")
            # A lazy pointer has an initial rebase and a later lazy bind.
            key = (address, kind)
            require(key not in seen and (kind == "lazy-bind" or all(
                (address, op) not in seen for op in ("bind", "weak-bind", "rebase"))),
                "duplicate relocation")
            seen.add(key)
            if kind == "rebase":
                require(len(fields) == 5 and re.fullmatch(r"0x[\da-fA-F]+", target)
                        and not section.startswith("__thread"), "unreviewed rebase")
                pointers.add(int(target, 16))
                continue
            library, sep, name = target.partition("/")
            require(kind in ("bind", "weak-bind", "lazy-bind") and sep and (library, name) in declared,
                    "unreviewed fixup or undeclared import")
            require((kind == "lazy-bind") == (section == "__la_symbol_ptr"), "unexpected lazy binding")
            imported.add((library, name))
            if section.startswith("__thread") or name == "__tlv_bootstrap":
                require(section == "__thread_vars" and name == "__tlv_bootstrap" and kind == "bind",
                        "unreviewed thread-local binding")
                descriptors.add(address)
        require(pointers and imported, "executable has no relocations")
        require(declared == imported, "import table and fixups disagree")
        require(all((address, "rebase") in seen for address, kind in seen if kind == "lazy-bind"),
                "lazy binding lacks its initial rebase")
        return pointers, {name for _, name in imported}, descriptors

    def function_at(self, address: int) -> int:
        """Return the start of the function that contains an address."""
        require(address in self.text, "address outside the text section")
        return self.starts[bisect_right(self.starts, address) - 1]

    def _is_constant(self, start: int, end: int) -> bool:
        """Recognize a table inside the text section, such as SHA-256 constants.

        Decoding data as code produces unknown words or branches that leave the
        section. The caller later refuses any control edge into such a range.
        """
        for address in range(start, end, 4):
            if address not in self.code or self.code[address][0] in ("<unknown>", ".long", ".word"):
                return True
            op, operands = self.code[address]
            if op in ("b", "bl") or op in CONDITIONAL:
                target = split(operands)[-1]
                if not re.fullmatch(r"0x[0-9a-f]+", target) or not (
                        int(target, 16) in self.text or int(target, 16) in self.stubs):
                    return True
        return False

    def _landing_pads(self, data: bytes, image: dict) -> None:
        """Attach the protected intervals and landing pads of the exception tables."""
        table = image["sections"][("__TEXT", "__gcc_except_tab")]
        for entry in eh.parse_unwind(data, image)["entries"]:
            if entry["lsda"] is None:
                continue
            offset = entry["lsda"] - table["address"]
            require(0 <= offset < table["size"], "exception table outside its section")
            raw = eh.bounded_range(data, table["offset"] + offset, table["size"] - offset)
            require(entry["start"] in self.functions, "exception table without a function")
            function = self.functions[entry["start"]]
            for row in eh.parse_lsda(raw, entry["start"], entry["end"])["rows"]:
                function.protected.append((row["start"], row["end"], row["landing_pad"]))
                if row["landing_pad"] is not None:
                    function.pads.add(row["landing_pad"])

    def _jump_table(self, function: Function, branch: int, data: bytes) -> set[int]:
        """Targets of a compiled `match`, or nothing for an indirect tail call.

        The compiler emits `add xT, xBase, xEntry, lsl #2; br xT` with a table of one
        or two byte entries. Entries are read up to the next object that the program
        refers to, or up to the first one that leaves the function. A later entry
        cannot be valid. Extra targets only split blocks and add edges.
        """
        target = split(self.code[branch][1])[0]
        window = {}
        for address in range(branch - 4, max(function.start, branch - 64) - 4, -4):
            op, operands = self.code[address]
            if op in ("bl", "blr", "br", "b", "ret"):
                break
            parts = split(operands)
            if op in ("add", "adr", "adrp", "ldrb", "ldrh"):
                window.setdefault((op, parts[0]), (address, parts))
        scaled = window.get(("add", target), (0, []))[1]
        if len(scaled) != 4 or scaled[3] != "lsl #2":
            return set()
        entry = "w" + scaled[2][1:]
        load = next((window[op, entry][1] for op in ("ldrb", "ldrh") if (op, entry) in window), None)
        base = window.get(("adr", scaled[1]), (0, []))[1]
        require(load is not None and base, f"unknown computed branch at {branch:#x}")
        width = 2 if ("ldrh", entry) in window else 1
        # The table address may be computed far away. Take every one that the
        # function ever puts into that register.
        register = split(load[1].strip("[]"))[0]
        pages, tables = set(), set()
        for address in range(function.start, function.end, 4):
            op, operands = self.code[address]
            parts = split(operands)
            if op == "adrp" and parts[0] == register:
                pages.add(int(parts[1], 16) & ~0xFFF)
            elif op == "add" and parts[:2] == [register, register] and parts[2].startswith("#"):
                tables.add(number(parts[2]))
        targets = set()
        for table in (page + low for page in pages for low in tables):
            targets |= self._table_entries(function, table, int(base[1], 16), width, data)
        require(targets, f"unknown jump table at {branch:#x}")
        return targets

    def _table_entries(self, function: Function, table: int, base: int, width: int, data: bytes) -> set[int]:
        """Read one jump table up to the next object or the first foreign target."""
        section = next((part for part in self.sections.values() if not part["zerofill"]
                        and part["address"] <= table < part["address"] + part["size"]), None)
        if section is None or table not in self.references:
            return set()
        limit = min([section["address"] + section["size"], *(other for other in self.objects if other > table)])
        targets = set()
        for address in range(table, limit - width + 1, width):
            offset = section["offset"] + address - section["address"]
            target = base + 4 * int.from_bytes(data[offset:offset + width], "little")
            if not function.start <= target < function.end:
                break
            targets.add(target)
        return targets

    def _blocks(self, function: Function, data: bytes) -> None:
        """Split one function into blocks and record calls and stack use."""
        inside = range(function.start, function.end)
        heads, stops = {function.start, *function.pads}, {}
        for address in range(function.start, function.end, 4):
            op, operands = self.code[address]
            targets: tuple[int, ...] = ()
            if op in ("b", "bl") or op in CONDITIONAL:
                target = int(split(operands)[-1], 16)
                if target in inside and op != "bl":
                    targets = (target,)
                else:
                    function.calls.append((address, target, "call" if op == "bl" else "tail"))
                if op == "bl":
                    continue
                stops[address] = targets + (() if op == "b" else (address + 4,))
            elif op in ("ret", "br") or op in TRAPS:
                if op == "br":
                    targets = tuple(self._jump_table(function, address, data))
                    if not targets:
                        function.indirect.append(address)
                stops[address] = targets
            elif op.startswith(("ret", "bra", "blra", "eret", "drps")):
                raise ValueError(f"unsupported branch {op} at {address:#x}")
            else:
                if op == "blr":
                    function.indirect.append(address)
                self._stack(function, address, op, operands)
                continue
            heads.update(targets)
            heads.add(address + 4)
        ordered = sorted(head for head in heads if head in inside)
        require(all(head % 4 == 0 for head in ordered), "misaligned block")
        for index, head in enumerate(ordered):
            end = ordered[index + 1] if index + 1 < len(ordered) else function.end
            members = list(range(head, end, 4))
            following = stops.get(members[-1], (end,))
            function.blocks[head] = members
            # A call that never returns can end the function. There is no edge then.
            function.edges[head] = {target for target in following if target in inside}
        if function.decrements:
            loops = repeated(function)
            require(not any(loops[head] and function.decrements.intersection(members)
                            for head, members in function.blocks.items()),
                    f"stack decrement inside a loop in {function.name[:60]}")

    @staticmethod
    def _stack(function: Function, address: int, op: str, operands: str) -> None:
        """Add every stack decrement, in any block. Refuse a variable one."""
        parts = split(operands)
        size = 0
        if parts and parts[0] == "sp" and op in ("sub", "add"):
            require(len(parts) >= 3 and parts[1] == "sp" and re.fullmatch(r"#(0x[0-9a-f]+|\d+)", parts[2]) is not None
                    and parts[3:] in ([], ["lsl #12"], ["lsl #0xc"]), f"variable stack frame at {address:#x}")
            if op == "sub":
                size = number(parts[2]) << (12 if len(parts) > 3 else 0)
        elif parts and parts[0] in ("sp", "wsp") and op not in ("cmp", "cmn", "tst"):
            require(op == "mov" and parts == ["sp", "x29"], f"unsupported stack write at {address:#x}")
        elif "[sp" in operands and operands.endswith("]!"):
            match = re.search(r"\[sp, #(-?(?:0x[0-9a-f]+|\d+))\]!$", operands)
            require(match is not None, f"unsupported stack update at {address:#x}")
            size = max(0, -int(match[1], 0))
        elif "[sp]" in parts[:-1]:
            require(parts[-2] == "[sp]" and re.fullmatch(r"#-?(0x[0-9a-f]+|\d+)", parts[-1]),
                    f"unsupported stack update at {address:#x}")
            size = max(0, -number(parts[-1]))
        if size:
            function.decrements.add(address)
        function.frame += size
        function.largest_step = max(function.largest_step, size)

    def _references(self) -> set[int]:
        """Addresses that instructions compute, in the text or in constant data.

        `objects` holds only addresses that certainly start an object, because a wrong
        one would cut a jump table short. A missing one merely lengthens the reading.
        """
        self._uses: dict[int, list[tuple[Function, int]]] = defaultdict(list)
        certain = set(self.pointers)
        for function in self.functions.values():
            # Blocks depend on the jump tables we are about to locate. Gather
            # candidate pages first, including those on a backward edge. At a
            # join the preceding instruction need not be the predecessor.
            pages = defaultdict(set)
            heads = set(function.pads)
            computed = False
            for address in range(function.start, function.end, 4):
                op, operands = self.code[address]
                if op == "adrp":
                    register, page = split(operands)
                    pages[register].add(int(page, 16) & ~0xFFF)
                elif op in ("b", "bl") or op in CONDITIONAL:
                    heads.add(int(split(operands)[-1], 16))
                elif op == "br":
                    computed = True
            local = {}
            for address in range(function.start, function.end, 4):
                if computed or address in heads:
                    local.clear()
                op, operands = self.code[address]
                if op not in ("adr", "adrp", "add"):
                    continue
                parts = split(operands)
                if op == "adr":
                    self._uses[int(parts[1], 16)].append((function, address))
                elif op == "adrp":
                    local[parts[0]] = int(parts[1], 16) & ~0xFFF
                elif op == "add" and len(parts) == 3 and parts[1] in pages and parts[2].startswith("#"):
                    source, offset = parts[1], number(parts[2])
                    candidates = (local[source],) if source in local else pages[source]
                    for page in candidates:
                        self._uses[page + offset].append((function, address))
                    before = self.code[address - 4] if address > function.start else ("", "")
                    if parts[0] == parts[1] and before[0] == "adrp" and split(before[1])[0] == parts[0]:
                        certain.add((int(split(before[1])[1], 16) & ~0xFFF) + offset)
        self.objects = sorted(certain)
        return set(self._uses)

    def _check_calls(self) -> None:
        """Refuse a direct call or tail call that leaves the analyzed code."""
        for function in self.functions.values():
            for address, target, _ in function.calls:
                require(target in self.stubs or target in self.text, f"call outside the text at {address:#x}")
                require(not any(start <= target < end for start, end in self.constants), "call into constants")

    # Derived relations -------------------------------------------------------

    def callees(self, function: Function) -> set[int]:
        """Direct targets inside the executable. A jump into a body counts as its owner."""
        return {self.function_at(target) for _, target, _ in function.calls if target not in self.stubs}

    def callers(self) -> dict[int, list[tuple[int, int]]]:
        """Map each function to the functions and addresses that call it directly."""
        result = defaultdict(list)
        for function in self.functions.values():
            for address, target, _ in function.calls:
                if target not in self.stubs:
                    result[self.function_at(target)].append((function.start, address))
        return result

    def materialized(self, target: int) -> list[tuple[Function, int]]:
        """Return every instruction that completes this address in a register."""
        return list(self._uses.get(target, ()))

    def block_of(self, address: int) -> tuple[Function, int]:
        """Return the function and block head that contain an instruction."""
        function = self.functions[self.function_at(address)]
        heads = sorted(function.blocks)
        return function, heads[bisect_right(heads, address) - 1]


def components(graph: dict[int, set[int]]) -> list[list[int]]:
    """Strongly connected components in reverse topological order, without recursion."""
    index, low, stack, member, result = {}, {}, [], set(), []
    for root in graph:
        if root in index:
            continue
        work = [(root, iter(graph[root]))]
        index[root] = low[root] = len(index)
        stack.append(root)
        member.add(root)
        while work:
            node, edges = work[-1]
            for target in edges:
                if target not in index:
                    index[target] = low[target] = len(index)
                    stack.append(target)
                    member.add(target)
                    work.append((target, iter(graph[target])))
                    break
                if target in member:
                    low[node] = min(low[node], index[target])
            else:
                work.pop()
                if work:
                    low[work[-1][0]] = min(low[work[-1][0]], low[node])
                if low[node] == index[node]:
                    group = []
                    while not group or group[-1] != node:
                        group.append(stack.pop())
                        member.discard(group[-1])
                    result.append(group)
    return result


def reachable(function: Function, heads: set[int]) -> set[int]:
    """Blocks of one function that control can enter after any of the given blocks."""
    found, work = set(heads), list(heads)
    while work:
        for target in function.edges[work.pop()]:
            if target not in found:
                found.add(target)
                work.append(target)
    return found


def repeated(function: Function) -> dict[int, int]:
    """Loop depth of every block. Zero means at most one execution per call.

    Each cyclic group adds one level. Its header, the group's entry blocks, is
    then removed to expose inner loops.
    """
    depth = dict.fromkeys(function.blocks, 0)

    def visit(nodes: set[int]) -> None:
        graph = {node: function.edges[node] & nodes for node in nodes}
        for group in components(graph):
            inside = set(group)
            if len(group) == 1 and group[0] not in graph[group[0]]:
                continue
            for node in group:
                depth[node] += 1
            entries = {node for node in group if node == function.start or node in function.pads
                       or any(node in function.edges[other] for other in function.blocks if other not in inside)}
            require(entries, "cycle without an entry")
            visit(inside - entries)

    visit(set(function.blocks))
    return depth


def thread_storage(data: bytes, sections: dict, bindings: set[int]) -> dict:
    """Measure one main-image TLS template and bind every descriptor to its bootstrap."""
    kinds = {"__thread_data": 0x11, "__thread_bss": 0x12, "__thread_vars": 0x13}
    tls = {(segment, name): field["flags"] for (segment, name), field in sections.items()
           if name.startswith("__thread") or 0x11 <= field["flags"] & 255 <= 0x15}
    require(tls == {("__DATA", name): kind for name, kind in kinds.items()},
            "unreviewed or missing thread-local sections")
    initial, zero, table = (sections["__DATA", name] for name in kinds)
    ranges = sorted((field["address"], field["address"] + field["size"])
                    for field in sections.values() if field["size"])
    require(all(a[1] <= b[0] for a, b in zip(ranges, ranges[1:])), "overlapping virtual sections")
    require(initial["address"] + initial["size"] == zero["address"] and zero["offset"] == 0
            and all(part["size"] > 0 and (part["size"] | part["address"]) % 8 == 0
                    for part in (initial, zero, table)), "invalid thread-local extent")
    size = initial["size"] + zero["size"]
    require(table["size"] % 24 == 0 and len(bindings) == table["size"] // 24,
            "incomplete thread-local table")
    offsets = set()
    for position in range(0, table["size"], 24):
        require(table["address"] + position in bindings, "misplaced thread-local binding")
        thunk, key, offset = eh.unpack(data, table["offset"] + position, "<3Q")
        require(thunk == key == 0 and offset < size and offset not in offsets, "invalid thread-local descriptor")
        offsets.add(offset)
    return {"initialized_bytes": initial["size"], "zero_fill_bytes": zero["size"],
            "template_bytes": size, "descriptor_bytes_separate": table["size"],
            "descriptor_count": len(offsets), "template_offsets": sorted(offsets),
            "initialized_sha256": digest(eh.bounded_range(data, initial["offset"], initial["size"]))}


def main(argv: list[str] | None = None) -> int:
    """Print a summary of one executable."""
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("executable", type=Path)
    image = Image.load(parser.parse_args(argv).executable)
    print(json.dumps({
        "sha256": image.sha256, "functions": len(image.functions), "constant_ranges": len(image.constants),
        "blocks": sum(len(function.blocks) for function in image.functions.values()),
        "indirect_calls": sum(len(function.indirect) for function in image.functions.values()),
        "functions_with_address_taken": len(image.taken), "imports": sorted(image.imports),
        "largest_frame": max(function.frame for function in image.functions.values()),
        "main_image_tls": image.thread_storage,
    }, indent=2))
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
