"""Assemble small ARM64 programs for the executable model without a compiler."""

import parliament_ballot_worker_image as worker_image

TEXT = 0x100004000
STUBS = {0x100009000: "_pthread_create", 0x100009010: "_malloc", 0x100009020: "_free"}


class Image(worker_image.Image):
    """The real model over given instructions. Only the file parser is replaced."""

    def __init__(self, functions, pointers=(), data=b"", data_at=0x10000A000, pads=None, imports=None):
        lines, self.sha256, address = {}, "synthetic", TEXT
        starts = {}
        for name, body in functions.items():
            starts[name] = address
            address += 4 * len(body)
        self.at = starts
        address = TEXT
        for body in functions.values():
            for instruction in body:
                op, _, operands = instruction.partition(" ")
                lines[address] = (op, self._link(operands.strip()))
                address += 4
        self.text = range(TEXT, address)
        self.code, self.starts, self.stubs = lines, sorted(starts.values()), dict(STUBS)
        self.names = {start: name for name, start in starts.items()}
        self.pointers = {starts[name] for name in pointers}
        self.imports = set(STUBS.values()) if imports is None else set(imports)
        self.sections = {("__TEXT", "__const"): {"address": data_at, "size": len(data), "offset": 0, "zerofill": False}}
        self.constants, self.functions = [], {}
        ends = [*self.starts[1:], self.text.stop]
        for start, end in zip(self.starts, ends, strict=True):
            self.functions[start] = worker_image.Function(start, end, self.names[start])
        for name, offsets in (pads or {}).items():
            self.functions[starts[name]].pads |= {starts[name] + 4 * offset for offset in offsets}
        self.references = self._references()
        self.taken = (self.references | self.pointers) & self.functions.keys()
        for function in self.functions.values():
            self._blocks(function, data)
        self._check_calls()

    def _link(self, operands):
        """Resolve `{name}`, `{name+3}` and `{name:page}` or `{name:low}` operands."""
        def address(match):
            name, part = match[1], match[2] or ""
            target = next((at for at, stub in STUBS.items() if stub == name), None) or self.at[name]
            if part.startswith("+"):
                target += 4 * int(part[1:])
            if part == ":page":
                target &= ~0xFFF
            return f"#{target & 0xfff:#x}" if part == ":low" else f"{target:#x}"
        return worker_image.re.sub(r"\{(\w+)(\+\d+|:page|:low)?\}", address, operands)
