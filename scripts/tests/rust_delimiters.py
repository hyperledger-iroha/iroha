"""Find Rust source spans for the fixture and schema guards.

Uses only the Python standard library. No files or environment variables
are read. The guards supply source text and consume offsets into that text.
"""

from __future__ import annotations

import re
from collections.abc import Iterator


class GuardError(AssertionError):
    """A checked source region is malformed or violates its contract."""


# Match character literals as a unit so lifetime apostrophes remain ordinary
# source. Raw strings close only at a quote followed by the opening hash count.
_TOKEN = re.compile(
    r'//|/\*|b?r(?P<hashes>#*)"|b?"'
    r"|'(?:\\.|[^\\])'|[(){}\[\]]",
    re.DOTALL,
)
_BLOCK_MARKER = re.compile(r"/\*|\*/")
_PAIRS = {"(": ")", "[": "]", "{": "}"}


def delimiters(source: str, start: int, *, literal_name: str) -> Iterator[tuple[int, str]]:
    """Yield delimiter positions outside comments and literals, starting at start."""
    cursor = start
    while match := _TOKEN.search(source, cursor):
        token = match[0]
        cursor = match.end()
        if token == "//":
            newline = source.find("\n", cursor)
            if newline < 0:
                return
            cursor = newline + 1
        elif token == "/*":
            depth = 1
            for marker in _BLOCK_MARKER.finditer(source, cursor):
                depth += 1 if marker[0] == "/*" else -1
                if depth == 0:
                    cursor = marker.end()
                    break
            else:
                raise GuardError("unterminated Rust block comment")
        elif match["hashes"] is not None:
            terminator = '"' + match["hashes"]
            end = source.find(terminator, cursor)
            if end < 0:
                raise GuardError("unterminated Rust raw string")
            cursor = end + len(terminator)
        elif token in ('"', 'b"'):
            while cursor < len(source) and source[cursor] != '"':
                cursor += 2 if source[cursor] == "\\" else 1
            if cursor >= len(source):
                raise GuardError(f"unterminated Rust {literal_name}")
            cursor += 1
        elif not token.startswith("'"):
            yield match.start(), token


def matching_delimiter(source: str, opening: int, *, literal_name: str = "string literal") -> int:
    """Return the original closing offset, checking all three Rust group types."""
    expected: list[str] = []
    for index, token in delimiters(source, opening, literal_name=literal_name):
        if token in _PAIRS:
            expected.append(_PAIRS[token])
        elif not expected or expected.pop() != token:
            raise GuardError(f"unbalanced Rust delimiter at byte {index}")
        elif not expected:
            return index
    raise GuardError("unterminated Rust delimiter")
