"""Isolate the production Pacemaker::level method for the Rust arithmetic proof.

Used by sumeragi_arithmetic_ir.py with Python 3.11+ and the repository checkout.
The scalar projection keeps the original method body, its normal cfg branches
and its two state-field declarations. All three inputs of the wrapper are free.
"""

import re
from pathlib import Path

from rust_text import mask_rust_comments

_SRC = Path(__file__).resolve().parents[2] / "crates/iroha_sumeragi/src"
_IMPORT = "use crate::{api::{ConfigError,LocalParams},types::{ChainParams,HeightConfig,Millis,fault_threshold},};"


def _block(source: str, header: str) -> str:
    """Read one immediate braced item with the expected declaration and attributes."""
    code = mask_rust_comments(source)
    hits = list(re.finditer(header + r"\s*\{", code))
    if len(hits) != 1:
        raise ValueError("expected one pacemaker declaration matching " + header)
    match = hits[0]
    prefix = code[:match.start()].rstrip()
    if prefix.count("{") != prefix.count("}") or (prefix and prefix[-1] not in ";}"):
        raise ValueError("pacemaker declaration has an unexpected scope or attribute")
    depth = 1
    for brace in re.finditer(r"[{}]", code[match.end():]):
        depth += 1 if brace[0] == "{" else -1
        if depth == 0:
            return source[match.end():match.end() + brace.start()]
    raise ValueError("unterminated pacemaker declaration")


def rust_source() -> str:
    """Return the adapter and unchanged method, rejecting unreviewed name resolution."""
    crate = mask_rust_comments((_SRC / "lib.rs").read_text())
    module = list(re.finditer(r"\bpub mod pacemaker\s*;", crate))
    if len(module) != 1:
        raise ValueError("expected the production pacemaker module")
    prefix = crate[:module[0].start()].rstrip()
    if not prefix.endswith((";", "}")) or prefix.count("{") != prefix.count("}"):
        raise ValueError("unexpected scope or attribute on pacemaker module")
    source = (_SRC / "pacemaker.rs").read_text()
    code = mask_rust_comments(source)
    # The production module imports neither scalar aliases nor conversion traits.
    # New bindings/macros in this scope require review before compiling an isolated method.
    imports = re.findall(r"\buse\b[^;]*;", code)
    if not imports or re.sub(r"\s+", "", imports[0]) != _IMPORT.replace(" ", ""):
        raise ValueError("unexpected pacemaker imports")
    for match in re.finditer(r"\b(?:use|trait|type|extern|macro_rules)\b|\b\w+!\s*[({]|#!\s*\[", code):
        prefix = code[:match.start()]
        if prefix.count("{") == prefix.count("}") and match.start() != code.index("use "):
            raise ValueError("unreviewed module binding in pacemaker source")
    if re.search(r"\b(?:struct|enum|union|mod)\s+(?:u32|u64|TryFrom|From)\b", code):
        raise ValueError("shadowed pacemaker scalar or conversion name")

    fields = _block(source, r"#\[derive\(Clone, Copy, Debug, PartialEq, Eq\)\]\s*pub struct Pacemaker")
    projected = []
    for name in ("start_level", "level_cap"):
        field = re.findall(r"(?:\A|,)\s*(" + name + r"\s*:\s*u32\s*,)", mask_rust_comments(fields))
        if len(field) != 1:
            raise ValueError(f"expected one unconditional u32 Pacemaker::{name} field")
        projected.append(field[0])

    methods = _block(source, r"\bimpl Pacemaker")
    signature = "pub fn level(&self, view: u64) -> u32"
    body = _block(methods, re.escape(signature))
    # Neither another cfg choice nor observation of the receiver's layout, an
    # address, module path or crate environment can be represented by three words.
    # Accept ordinary scalar expressions and local scalar names in this projection.
    guards = re.compile(r'#\[cfg\((?:not\(sumeragi_mutation = "ML1"\)|sumeragi_mutation = "ML1")\)\]')
    scalar = mask_rust_comments(guards.sub("", body))
    names = set(re.findall(r"\b[a-zA-Z_]\w*\b", scalar))
    locals_ = set(re.findall(r"\blet\s+(\w+)\s*=", scalar))
    allowed = {"let", "self", "start_level", "level_cap", "view", "u32", "u64", "from",
               "try_from", "saturating_add", "min", "unwrap_or"}
    if names - (allowed | locals_) or re.search(r"[#&*!{}]", scalar) or re.search(
        r"\bself\b(?!\s*\.\s*(?:start_level|level_cap)\b)", scalar
    ):
        raise ValueError("pacemaker level uses an unsupported cfg, operation or receiver access")
    return (
        "struct Pacemaker { " + " ".join(projected) + " }\n"
        f"impl Pacemaker {{ {signature} {{{body}}} }}\n"
        '#[unsafe(no_mangle)] pub extern "C" fn pm_level(start:u32, cap:u32, view:u64) -> u32 {\n'
        "    Pacemaker { start_level: start, level_cap: cap }.level(view)\n}\n"
    )
