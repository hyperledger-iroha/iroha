#!/usr/bin/env python3
"""Guard execution paths against erasing a node-local capacity refusal.

A refusal caused by node-local capacity comes back as a deferral, never as a
trap, status code, instruction rejection, block rejection or charged gas
(`crates/ivm/docs/syscalls.md`). Two source shapes erase
such a refusal and are reported here:

``decode-erasure``
    A statement calls a canonical Norito decoder and discards its error or
    maps it without a recognized deferral check. This covers a ``map_err``
    closure (including a named parameter used only to format rejection
    details), a ``map_err`` path to a local mapper that never names the
    deferral, ``ok``/``is_err``/``unwrap_or``/``map_or`` style calls, a
    ``let Ok(..) = .. else`` binding and a ``match`` whose arms never name the
    deferral. The decoder
    reports an allocator or enclosing-scope refusal as
    ``VmDeferral::DecodeDeferred``; ignoring it turns that into a
    deterministic fault. Use ``trap_unless_deferred`` or
    ``preserve_execution_deferral`` instead. In the AXT spend and FASTPQ
    artifact files (``AXT_SCOPE``) the plain ``norito`` decoders count as well;
    classify those with ``norito::core::classify_decode_attempt``.

``reserve-erasure``
    A statement calls ``try_reserve``/``try_reserve_exact`` and maps the
    allocator refusal to an error of its own. Use
    ``execution_attempt::reserve_for_execution`` (or the
    ``WorldTransaction`` method of the same name), which records
    ``ExecutionDeferral::AllocationUnavailable``. A mapping into a dedicated
    local category (``Deferred``, ``AllocationUnavailable``,
    ``PhysicalAllocation``, ``AllocatorRefusal``) is not reported; such a
    category must be classified as a deferral where it meets a rejection.

Findings are keyed by ``(path, enclosing function, kind)``, not by line
number, so unrelated edits do not churn the allowlist. Every accepted finding
names its reason in ``scripts/execution_deferral_erasure_allowlist.json``.
``--check`` fails on a finding that is not allowlisted and on an allowlist
entry that no longer matches any finding.
"""

from __future__ import annotations

import argparse
import bisect
import json
import re
import sys
from dataclasses import dataclass
from pathlib import Path
from typing import Iterable, Iterator

ROOT = Path(__file__).resolve().parents[1]
ALLOWLIST_PATH = ROOT / "scripts" / "execution_deferral_erasure_allowlist.json"

#: Paths (files or directories, relative to the repository root) whose decode
#: calls run inside guest execution or block validation.
DECODE_SCOPE: tuple[str, ...] = (
    "crates/ivm/src",
    "crates/ivm_abi/src",
    "crates/iroha_core/src/smartcontracts",
    "crates/iroha_core/src/block.rs",
    "crates/iroha_core/src/query",
    "crates/iroha_core/src/state",
    "crates/iroha_core/src/state.rs",
    "crates/iroha_core/src/executor.rs",
    "crates/iroha_core/src/runtime",
    "crates/iroha_core/src/sumeragi",
    "crates/iroha_core/src/block",
    "crates/iroha_core/src/execution_attempt.rs",
)

#: AXT files outside or inside that scope which decode with ``norito`` itself.
AXT_SCOPE: tuple[str, ...] = (
    "crates/iroha_data_model/src/nexus/axt.rs",
    "crates/iroha_data_model/src/nexus/axt",
    "crates/iroha_core/src/state/axt_source_transfer.rs",
    "crates/iroha_core/src/state/axt_source_transfer",
    "crates/iroha_core/src/state/axt_spend_issuer.rs",
    "crates/iroha_core/src/block/valid/axt_spend.rs",
    "crates/ivm_abi/src/axt.rs",
    "crates/fastpq_prover/src/axt_binding.rs",
    "crates/fastpq_prover/src/axt_binding",
)

#: Paths whose fallible reservations run inside instruction execution.
RESERVE_SCOPE: tuple[str, ...] = ("crates/iroha_core/src/smartcontracts/isi",)

#: Canonical decoders whose error carries a node-local refusal.
DECODERS: tuple[str, ...] = (
    "decode_canonical_norito",
    "decode_canonical_norito_with_limits",
    "decode_abi_canonical_norito",
    "decode_tlv_typed",
)

_CALL_TAIL = r"\s*(?:::\s*<[^;{}]*?>\s*)?\("
DECODE_CALL = re.compile(r"\b(?:" + "|".join(DECODERS) + r")\b" + _CALL_TAIL)
#: The same decoders without the VM error wrapper, checked in ``AXT_SCOPE``.
NORITO_CALL = re.compile(
    r"\bnorito\s*::\s*(?:core\s*::\s*)?(?:decode_canonical(?:_with_limits)?|decode_from_bytes)\b" + _CALL_TAIL
)
DECODE_MAP = re.compile(r"\.\s*map_err\s*\(\s*(?:move\s+)?\|\s*(\w+)\s*(?::[^|]*)?\|")
DECODE_MAP_PATH = re.compile(r"\.\s*map_err\s*\(\s*((?:\w+\s*::\s*)*\w+)\s*,?\s*\)")
DISCARD_CALL = re.compile(r"\s*\.\s*(?:ok|is_ok|is_err|is_ok_and|is_err_and|unwrap_or\w*|map_or\w*|ok_or\w*)\s*\(")
LET_OK = re.compile(r"\blet\s+Ok\s*\([^;={}]*\)\s*=\s*(?:\w+\s*::\s*)*$")
MATCH_ON = re.compile(r"\bmatch\s+(?:\w+\s*::\s*)*$")
DEFERRAL_CHECK = re.compile(r"\b(?:execution_deferral\s*\(|VMError\s*::\s*Deferred\b)")
RESERVE_CALL = re.compile(r"\.try_reserve(?:_exact)?\s*\(")
RESERVE_ERASURE = re.compile(r"\.map_err\(|\.is_err\(\)|\.ok\(\)|\.unwrap_or")
LOCAL_CATEGORY = re.compile(r"\b(?:Deferred|AllocationUnavailable|PhysicalAllocation|AllocatorRefusal)\b")
RAW_STRING_START = re.compile(r'r(#*)"')
CHAR_LITERAL = re.compile(r"'(?:\\(?:x[0-9A-Fa-f]{2}|u\{[0-9A-Fa-f]+\}|.)|[^\\'\n])'")
FN_ITEM = re.compile(r"\bfn\s+([A-Za-z_][A-Za-z0-9_]*)")
TEST_MODULE = re.compile(r"#\s*\[\s*cfg\s*\(\s*test\s*\)\s*\]\s*(?:pub(?:\([^)]*\))?\s+)?mod\s+\w+\s*\{")
TEST_FN = re.compile(r"#\s*\[\s*(?:test|cfg\s*\(\s*test\s*\))\s*\]\s*(?:#\s*\[[^\]]*\]\s*)*(?:pub(?:\([^)]*\))?\s+)?(?:const\s+)?fn\s")


@dataclass(frozen=True, order=True)
class Finding:
    """One erasure shape inside one function of one file."""

    path: str
    function: str
    kind: str
    line: int = 0

    def key(self) -> tuple[str, str, str]:
        """Identity used for allowlist matching (line numbers are informational)."""
        return (self.path, self.function, self.kind)


def strip_comments_and_literals(source: str) -> str:
    """Blank comments, string and char literals, keeping offsets and newlines.

    The result has the same length as ``source`` so offsets map back to lines.
    """
    out = list(source)
    i = 0
    length = len(source)

    def blank(start: int, end: int) -> None:
        for j in range(start, min(end, length)):
            if out[j] != "\n":
                out[j] = " "

    while i < length:
        ch = source[i]
        nxt = source[i + 1] if i + 1 < length else ""
        if ch == "/" and nxt == "/":
            end = source.find("\n", i)
            end = length if end == -1 else end
            blank(i, end)
            i = end
        elif ch == "/" and nxt == "*":
            depth = 1
            j = i + 2
            while j < length and depth:
                if source.startswith("/*", j):
                    depth += 1
                    j += 2
                elif source.startswith("*/", j):
                    depth -= 1
                    j += 2
                else:
                    j += 1
            blank(i, j)
            i = j
        elif ch == "r" and nxt in '#"' and not _ident_char(source, i - 1) and RAW_STRING_START.match(source, i):
            hashes = len(RAW_STRING_START.match(source, i).group(1))
            start_quote = i + 1 + hashes
            terminator = '"' + "#" * hashes
            end = source.find(terminator, start_quote + 1)
            end = length if end == -1 else end + len(terminator)
            blank(i, end)
            i = end
        elif ch == "b" and nxt == '"' and not _ident_char(source, i - 1):
            end = _string_end(source, i + 1)
            blank(i, end)
            i = end
        elif ch == '"':
            end = _string_end(source, i)
            blank(i, end)
            i = end
        elif ch == "'":
            literal = CHAR_LITERAL.match(source, i)
            if literal:
                blank(i, literal.end())
                i = literal.end()
            else:
                i += 1  # a lifetime such as `'a`
        else:
            i += 1
    return "".join(out)


def _ident_char(source: str, index: int) -> bool:
    return index >= 0 and (source[index].isalnum() or source[index] == "_")


def _string_end(source: str, quote: int) -> int:
    j = quote + 1
    while j < len(source):
        if source[j] == "\\":
            j += 2
            continue
        if source[j] == '"':
            return j + 1
        j += 1
    return len(source)


def _matching_brace(text: str, open_index: int) -> int:
    depth = 0
    for j in range(open_index, len(text)):
        if text[j] == "{":
            depth += 1
        elif text[j] == "}":
            depth -= 1
            if depth == 0:
                return j
    return len(text) - 1


def test_ranges(text: str) -> list[tuple[int, int]]:
    """Byte ranges of `#[cfg(test)] mod` blocks and `#[test]`/`#[cfg(test)]` functions."""
    ranges = []
    for match in TEST_MODULE.finditer(text):
        ranges.append((match.start(), _matching_brace(text, match.end() - 1)))
    for match in TEST_FN.finditer(text):
        brace = text.find("{", match.end())
        if brace != -1:
            ranges.append((match.start(), _matching_brace(text, brace)))
    return ranges


def function_spans(text: str) -> list[tuple[int, int, str]]:
    """``(body_start, body_end, name)`` for every function item with a body."""
    spans = []
    for match in FN_ITEM.finditer(text):
        j = match.end()
        depth = 0
        while j < len(text):
            ch = text[j]
            if text.startswith("->", j):
                j += 2  # not a closing angle bracket
                continue
            if ch in "(<[":
                depth += 1
            elif ch in ")>]":
                depth -= 1
            elif ch == ";" and depth <= 0:
                break  # trait method or extern declaration without a body
            elif ch == "{" and depth <= 0:
                spans.append((j, _matching_brace(text, j), match.group(1)))
                break
            j += 1
    return spans


def enclosing_function(spans: list[tuple[int, int, str]], offset: int) -> str:
    """Innermost function whose body contains ``offset``."""
    best: tuple[int, int, str] | None = None
    for start, end, name in spans:
        if start <= offset <= end and (best is None or start > best[0]):
            best = (start, end, name)
    return best[2] if best else "<module>"


def statement_window(text: str, start: int) -> str:
    """The expression chain starting at ``start``.

    It ends at a `;` or `,` at its own nesting depth, or at the closer of the
    bracket that encloses it (a call argument, match arm or block tail).
    """
    depth = 0
    j = start
    while j < len(text):
        ch = text[j]
        if ch in "([{":
            depth += 1
        elif ch in ")]}":
            if depth == 0:
                return text[start:j]
            depth -= 1
        elif ch in ";," and depth == 0:
            return text[start:j]
        j += 1
    return text[start:]


def forwards_vm_deferral(
    body: str, argument: str, text: str, spans: list[tuple[int, int, str]]
) -> bool:
    """Recognize a direct call to one local mapper that returns the original refusal.

    Check the mapper as well as the call. A function name alone cannot establish
    that the local refusal reaches block validation.
    """
    call = re.fullmatch(
        rf"\s*(\w+)\s*\(\s*{re.escape(argument)}\s*,[\w\s,.]*\)\s*",
        body.strip().removeprefix("{").removesuffix("}"),
    )
    if not call:
        return False
    definitions = [(start, end) for start, end, name in spans if name == call[1]]
    if len(definitions) != 1:
        return False
    start, end = definitions[0]
    signature = text[text.rfind("fn ", 0, start):start]
    first = re.match(r"fn\s+\w+\s*\(\s*(\w+)\s*:\s*(?:ivm::)?VMError\s*,", signature)
    if not first:
        return False
    return bool(re.match(
        rf"\s*match\s+(?:[\w:]+::)?ExecutionDeferred::try_from_vm_error\(\s*{first[1]}\s*\)\s*\{{"
        r"\s*Ok\(\s*(\w+)\s*\)\s*=>\s*BlockValidationError::ExecutionDeferred\(\s*\1\s*\)\s*,",
        text[start + 1:end],
    ))


def _closing(text: str, open_index: int) -> int:
    """Index after the bracket that closes the one at ``open_index``."""
    depth = 0
    for j in range(open_index, len(text)):
        if text[j] in "([{":
            depth += 1
        elif text[j] in ")]}":
            depth -= 1
            if depth == 0:
                return j + 1
    return len(text)


def mapper_keeps_deferral(path: str, text: str, spans: list[tuple[int, int, str]]) -> bool:
    """A `map_err(path)` mapper is accepted only when its one local body names the deferral."""
    name = re.split(r"\s*::\s*", path)[-1]
    bodies = [text[start:end] for start, end, span in spans if span == name]
    return len(bodies) == 1 and bool(DEFERRAL_CHECK.search(bodies[0]))


def erases_decode(text: str, call: re.Match[str], spans: list[tuple[int, int, str]]) -> bool:
    """Whether the statement around one decoder call loses its local refusal."""
    window = statement_window(text, call.end() - 1)
    before = text[max(0, call.start() - 200) : call.start()]
    if MATCH_ON.search(before):
        # The matched expression ends at the brace that opens the arms.
        arms = call.end() - 1 + _closing(window, 0)
        rest = text[arms:]
        if rest.lstrip().startswith("{"):
            opening = arms + len(rest) - len(rest.lstrip())
            return not DEFERRAL_CHECK.search(text[opening : _closing(text, opening)])
    if LET_OK.search(before):
        return True
    mapping = DECODE_MAP.search(window)
    if mapping is not None:
        body = statement_window(window, mapping.end())
        return mapping[1].startswith("_") or not (
            DEFERRAL_CHECK.search(body) or forwards_vm_deferral(body, mapping[1], text, spans)
        )
    mapper = DECODE_MAP_PATH.search(window)
    if mapper is not None:
        return not mapper_keeps_deferral(mapper[1], text, spans)
    return bool(DISCARD_CALL.match(window[_closing(window, 0) :]))


def scan_text(relative: str, source: str, kinds: Iterable[str]) -> list[Finding]:
    """Return the erasure findings of one file."""
    text = strip_comments_and_literals(source)
    excluded = test_ranges(text)
    spans = function_spans(text)
    findings: set[Finding] = set()

    def in_test(offset: int) -> bool:
        return any(start <= offset <= end for start, end in excluded)

    line_starts = [0] + [index + 1 for index, ch in enumerate(text) if ch == "\n"]

    def line_of(offset: int) -> int:
        return bisect.bisect_right(line_starts, offset)

    kinds = set(kinds)
    if "decode-erasure" in kinds:
        calls = list(DECODE_CALL.finditer(text))
        if _in_scope(relative, AXT_SCOPE):
            calls += NORITO_CALL.finditer(text)
        for match in calls:
            if text[max(0, match.start() - 3) : match.start()].rstrip().endswith("fn"):
                continue  # the decoder's own definition
            if in_test(match.start()):
                continue
            # Start at the argument list so commas in a generic type do not
            # terminate the expression.
            if erases_decode(text, match, spans):
                findings.add(
                    Finding(relative, enclosing_function(spans, match.start()), "decode-erasure", line_of(match.start()))
                )
    if "reserve-erasure" in kinds:
        for match in RESERVE_CALL.finditer(text):
            if in_test(match.start()):
                continue
            window = statement_window(text, match.start())
            if RESERVE_ERASURE.search(window) and not LOCAL_CATEGORY.search(window):
                findings.add(
                    Finding(relative, enclosing_function(spans, match.start()), "reserve-erasure", line_of(match.start()))
                )
    return sorted(findings)


def _in_scope(relative: str, scope: Iterable[str]) -> bool:
    return any(relative == entry or relative.startswith(entry + "/") for entry in scope)


def _rust_files(root: Path, scope: Iterable[str]) -> Iterator[tuple[str, Path]]:
    for entry in scope:
        path = root / entry
        candidates = [path] if path.is_file() else sorted(path.rglob("*.rs"))
        for candidate in candidates:
            relative = candidate.relative_to(root).as_posix()
            name = candidate.name
            if "/tests/" in relative or name.endswith("_tests.rs") or name == "tests.rs":
                continue
            yield relative, candidate


def scan_repository(root: Path = ROOT) -> list[Finding]:
    """Findings across both scopes, one per (path, function, kind)."""
    by_key: dict[tuple[str, str, str], Finding] = {}
    for scope, kind in (
        (dict.fromkeys(DECODE_SCOPE + AXT_SCOPE), "decode-erasure"),
        (RESERVE_SCOPE, "reserve-erasure"),
    ):
        for relative, path in _rust_files(root, scope):
            source = path.read_text(encoding="utf-8")
            if kind == "decode-erasure" and not (
                any(name in source for name in DECODERS)
                or ("norito::" in source and _in_scope(relative, AXT_SCOPE))
            ):
                continue
            if kind == "reserve-erasure" and "try_reserve" not in source:
                continue
            for finding in scan_text(relative, source, [kind]):
                by_key.setdefault(finding.key(), finding)
    return sorted(by_key.values())


def load_allowlist(path: Path = ALLOWLIST_PATH) -> list[dict[str, str]]:
    """Read and validate the allowlist entries."""
    data = json.loads(path.read_text(encoding="utf-8"))
    entries = data.get("entries")
    if not isinstance(entries, list):
        raise ValueError(f"{path}: `entries` must be a list")
    for entry in entries:
        missing = {"path", "function", "kind", "reason"} - set(entry)
        if missing:
            raise ValueError(f"{path}: entry {entry} lacks {sorted(missing)}")
        if not entry["reason"].strip():
            raise ValueError(f"{path}: entry {entry} has an empty reason")
    return entries


def check(findings: list[Finding], allowlist: list[dict[str, str]]) -> list[str]:
    """Problems: unallowlisted findings and stale allowlist entries."""
    allowed = {(entry["path"], entry["function"], entry["kind"]) for entry in allowlist}
    found = {finding.key() for finding in findings}
    problems = []
    for finding in findings:
        if finding.key() not in allowed:
            hint = (
                "use trap_unless_deferred/preserve_execution_deferral"
                if finding.kind == "decode-erasure"
                else "use execution_attempt::reserve_for_execution"
            )
            problems.append(
                f"{finding.path}:{finding.line}: {finding.kind} in `{finding.function}`; {hint}"
            )
    for entry in allowlist:
        key = (entry["path"], entry["function"], entry["kind"])
        if key not in found:
            problems.append(
                f"stale allowlist entry {entry['path']} `{entry['function']}` {entry['kind']}: remove it"
            )
    return problems


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("--check", action="store_true", help="fail on new findings or stale entries")
    parser.add_argument("--list", action="store_true", help="print every finding")
    args = parser.parse_args(argv)
    findings = scan_repository(ROOT)
    if args.list or not args.check:
        for finding in findings:
            print(f"{finding.path}:{finding.line}: {finding.kind} in `{finding.function}`")
    if args.check:
        problems = check(findings, load_allowlist())
        for problem in problems:
            print(problem, file=sys.stderr)
        if problems:
            return 1
        print(f"execution deferral erasure guard: {len(findings)} allowlisted finding(s), no new ones")
    return 0


if __name__ == "__main__":
    sys.exit(main())
