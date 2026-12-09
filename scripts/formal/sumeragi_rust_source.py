"""Locate unconditional Rust items and compare whole token trees via rustc.

Used by the Sumeragi signing and timeout source correspondence checks.
"""

from pathlib import Path
import re
import subprocess
import tempfile

from rust_text import mask_rust_comments

_DELIMITERS = re.compile(r"[()\[\]{};]")
_OPEN_FOR = {")": "(", "]": "[", "}": "{"}


def _scope(code, stop):
    """Return enclosing groups and the boundary of the immediate item prefix."""
    groups = []
    boundary = 0
    for mark in _DELIMITERS.finditer(code, 0, stop):
        token = mark.group()
        if token in "([{":
            groups.append((token, boundary, mark.start()))
            boundary = mark.end()
        elif token in _OPEN_FOR:
            if not groups or groups[-1][0] != _OPEN_FOR[token]:
                raise ValueError("Unbalanced Rust delimiters in consensus source")
            _, parent_boundary, _ = groups.pop()
            boundary = mark.end() if token == "}" else parent_boundary
        elif token == ";":
            boundary = mark.end()
    return groups, boundary


def _token_pattern(declaration):
    tokens = re.findall(r"\w+|[^\w\s]", declaration)
    return r"\s*".join(r"\b" + tok + r"\b" if tok.isidentifier() else re.escape(tok) for tok in tokens)


def _declaration(code, declaration, owner, path):
    pattern = _token_pattern(declaration)
    hits = list(re.finditer(pattern, code))
    if len(hits) != 1:
        raise ValueError(f"{path}: expected one declaration of {declaration}, found {len(hits)}")
    start = hits[0].start()
    groups, boundary = _scope(code, start)
    if len(groups) == 1:
        delimiter, begin, opening = groups[0]
        # An exact impl header also identifies a generic or trait implementation.
        expected = owner if owner and owner.startswith(("impl ", "pub trait ")) else f"impl {owner}"
        direct = owner is not None and delimiter == "{" and re.fullmatch(
            _token_pattern(expected), code[begin:opening].strip(),
        )
    else:
        direct = not groups and owner is None
    if not direct or code[boundary:start].strip():
        raise ValueError(f"{path}: {declaration} must be unconditional in {owner or 'the file module'}")

    for attr in re.finditer(r"#\s*!\s*\[", code):
        attr_groups, _ = _scope(code, attr.start())
        if attr_groups == groups[:len(attr_groups)]:
            raise ValueError(f"{path}: unexpected inner attribute on the owner of {declaration}")
    return hits[0]


def _source_code(text):
    # Ignore lexical decoys and harmless inner lint settings. Every replacement
    # preserves offsets into the original source handed to rustc for token matching.
    masked = mask_rust_comments(text)
    lint = r"#\s*!\s*\[\s*(?:allow|warn|deny|forbid|expect)\s*\([^()\[\]]*\)\s*\]"
    return re.sub(lint, lambda match: " " * len(match[0]), masked)


def read_body(text: str, code: str, declaration: str, owner: str | None, path: str) -> str:
    """Return the original tokens for an unconditional simple free or inherent function."""
    hit = _declaration(code, declaration, owner, path)
    opening = code.find("{", hit.end())
    if opening < 0:
        raise ValueError(f"{path}: missing {declaration} body")
    depth = 1
    for brace in re.compile(r"[{}]").finditer(code, opening + 1):
        depth += 1 if brace[0] == "{" else -1
        if depth == 0:
            return text[hit.start():brace.end()]
    raise ValueError(f"{path}: unclosed {declaration} body")


def match_rust_tokens(methods: dict[str, str], expected: dict[str, str], root: Path) -> None:
    """Use capture-free macro patterns, with the current checkout's pinned rustc."""
    if methods.keys() != expected.keys():
        raise ValueError("Incomplete set of Rust items or Lean rules")
    # Literal macro_rules matchers have no captures. rustc tokenizes both sides,
    # including Rust string literals, attributes and nested delimiter groups.
    # The surrounding methods are never executed by this comparison.
    checks = []
    for name, pattern in expected.items():
        if "$" in pattern:
            raise ValueError(f"Unexpected macro capture in {name} rule")
        checks.append(f"macro_rules! check_{name} {{ ({pattern}) => {{}}; }}\n"
                      f"check_{name}! {{ {methods[name]} }}\n")
    with tempfile.TemporaryDirectory(prefix="sumeragi-source-") as temp:
        result = subprocess.run(
            ["rustc", "--edition=2024", "--crate-type=lib", "--crate-name=sumeragi_source_rules",
             "--emit=metadata", "-o", str(Path(temp) / "rules.rmeta"), "-"],
            cwd=root, input="\n".join(checks), text=True, capture_output=True,
        )
    if result.returncode:
        raise ValueError(f"Rust items differ from the Lean rules\n{result.stderr}")
