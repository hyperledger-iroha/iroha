#!/usr/bin/env python3
"""Translate the signed-row acquisition frontier from Rust to executable Lean rules.

The pinned rustc matches the complete selected items, including their attributes,
early returns, scan order and allocation calls. Only the indicated arithmetic and
comparisons vary in the accepted grammar. The kernel proof consumes their exact
values from the generated module. Run --check, or --write after reviewing a change.
"""

import argparse
from pathlib import Path
import re
from string import Template

from sumeragi_rust_source import (
    _declaration, _scope, _source_code, _token_pattern, match_rust_tokens, read_body,
)

ROOT = Path(__file__).resolve().parents[2]
CRATE = Path("crates/iroha_sumeragi/src")
ACQUISITION = CRATE / "availability/artifact/acquisition.rs"
SOURCE = ROOT / ACQUISITION
OUTPUT = ROOT / "formal/lean/Sumeragi/AvailabilityRustRules.lean"

_MODULES = {
    CRATE / "lib.rs": "pub mod availability;",
    CRATE / "availability.rs": "mod artifact;",
    CRATE / "availability/artifact.rs": "mod acquisition;",
}

# An additional trait or wildcard import can change method resolution. Local
# unrelated types and functions do not affect these items and remain admissible.
_IMPORTS = (
    """use super::{AvailabilityError, AvailabilitySource, AvailableBody, RowBytes,
        VerifiedAvailability, VerifiedManifest, VerifiedMaterial, verify_manifest,};""",
    """use crate::{bytes::ByteAdmissionError, crypto::Crypto,
        message::{PayloadChunk, PayloadManifest},};""",
    "use iroha_allocation::{AllocationBudget, ChargedBuffer, ChargedBufferError};",
    "use iroha_primitives::erasure::rs16::compact::{CodecAllocationError, CompactShape};",
)
_PRELUDE_NAMES = {"usize", "bool", "Option", "Result", "Some", "None", "Ok", "Err",
                  "iroha_allocation", "iroha_primitives"}


def _check_bindings(code: str) -> None:
    """Verify the module's imports and exclude local replacements for prelude names."""
    imports = []
    for match in re.finditer(r"\buse\b[^;]*;", code):
        if not _scope(code, match.start())[0]:
            imports.append(match.group())
    if len(imports) != len(_IMPORTS) or not all(
        any(re.fullmatch(_token_pattern(expected), item) for item in imports) for expected in _IMPORTS
    ):
        raise ValueError("unexpected imports in the acquisition module")
    for expected in _IMPORTS:
        _declaration(code, expected, None, str(ACQUISITION))

    declarations = r"\b(?:type|struct|enum|union|trait|mod|fn|static(?:\s+mut)?|const)\s+(?:r#)?(\w+)"
    for match in re.finditer(declarations, code):
        if match[1] in _PRELUDE_NAMES and not _scope(code, match.start())[0]:
            raise ValueError(f"shadowed acquisition module binding: {match[1]}")
    for match in re.finditer(r"\b(?:\w+\s*!\s*[({\[]|macro_rules\s*!|extern\s+crate\b)", code):
        if not _scope(code, match.start())[0]:
            raise ValueError("unreviewed crate binding or item macro in acquisition module")


# Literal skeletons close the entire method. Rust operators and literals captured
# at marked positions are the only variable tokens. Preserve every return before
# slot insertion, the exact loop slice and occupancy primitive, and the first
# fallible allocation after the reconstruction guard.
_STRUCT = """pub struct PayloadAcquisition {
    source: AvailabilitySource, manifest: PayloadManifest, shape: Option<CompactShape>,
    rows: Option<ChargedBuffer<Option<RowBytes>>>, ready_stripes: usize, frontier_rows: usize,
    material: Option<VerifiedMaterial>,
}"""

_NEW = """pub fn new(source: AvailabilitySource, manifest: PayloadManifest) -> Self {
    Self { source, manifest, shape: None, rows: None, ready_stripes: $INITIAL_STRIPE,
           frontier_rows: $INITIAL_ROWS, material: None, }
}"""

_PREPARE = """pub fn prepare(&mut self, budget: &AllocationBudget, crypto: &dyn Crypto,)
    -> Result<(), AcquisitionError> {
    self.manifest.availability.admit(budget).map_err(AcquisitionError::Bytes)?;
    if self.shape.is_none() {
        self.source.check_header(&self.manifest.header, crypto).map_err(AcquisitionError::Manifest)?;
        self.shape = Some(verify_manifest(self.source.instance(), self.source.config(),
            &self.manifest.header, &self.manifest.availability, budget, crypto,)
            .map_err(AcquisitionError::Manifest)?.table.shape,);
    }
    if self.material.is_some() { return Ok(()); }
    if let Some(rows) = &self.rows {
        if !rows.belongs_to(budget) {
            return Err(AcquisitionError::Bytes(ByteAdmissionError::ForeignBudget));
        }
    } else {
        let count = self.shape.expect("verified shape").chunk_count();
        let mut rows = ChargedBuffer::new(count, budget).map_err(AcquisitionError::Slots)?;
        for _ in 0..count { rows.push_reserved(None); }
        self.rows = Some(rows);
    }
    Ok(())
}"""

_VERIFIED = """fn verified(&self) -> VerifiedManifest<'_> {
    VerifiedManifest {
        table: VerifiedAvailability {
            header: &self.manifest.header, bytes: self.manifest.availability.as_slice(),
            shape: self.shape.expect("prepare authenticated immutable fields"),
            block_hash: self.source.block_hash(),
        },
        frame: &self.manifest.availability, config: self.source.manifest_config(),
    }
}"""

_PUSH_ATTR = '#[allow(clippy::result_large_err, reason = "return the actual received byte owner")]'
_PUSH = _PUSH_ATTR + """
pub fn push(&mut self, mut chunk: PayloadChunk, budget: &AllocationBudget, crypto: &dyn Crypto,)
    -> Result<bool, (PayloadChunk, AcquisitionError)> {
    let accept = |this: &mut Self, chunk: &mut PayloadChunk| {
        this.prepare(budget, crypto)?;
        if chunk.instance != this.source.instance() || chunk.height != this.source.height()
            || chunk.block_hash != this.source.block_hash() {
            return Err(AcquisitionError::Row(AvailabilityError::Source));
        }
        if !this.verified().accepts_row(chunk.index as usize, chunk.bytes.as_slice(), crypto) {
            return Err(AcquisitionError::Row(AvailabilityError::Digest));
        }
        chunk.bytes.admit(budget).map_err(AcquisitionError::Bytes)?;
        Ok(())
    };
    if let Err(error) = accept(self, &mut chunk) { return Err((chunk, error)); }
    if self.material.is_some() { return Ok(false); }
    let rows = self.rows.as_mut().expect("prepared slots").as_mut_slice();
    let index = chunk.index as usize;
    let slot = &mut rows[index];
    if slot.is_some() { return Ok(false); }
    *slot = Some(chunk.bytes);
    let layout = self.source.config().epoch.da_layout;
    let k = usize::from(layout.data_shards);
    let width = k $WIDTH_OP usize::from(layout.parity_shards);
    if index $STRIPE_OP width $FRONT_CMP self.ready_stripes {
        self.frontier_rows += $ROW_STEP;
        if self.frontier_rows $THRESHOLD_CMP k {
            self.ready_stripes += $ENTER_STEP;
            for stripe in rows[self.ready_stripes $SCAN_OP width..].chunks_exact(width) {
                self.frontier_rows = stripe.iter().flatten().count();
                if self.frontier_rows $GAP_CMP k { break; }
                self.ready_stripes += $SCAN_STEP;
            }
        }
    }
    Ok(true)
}"""

_COMPLETE_ATTR = '#[allow(clippy::result_large_err, reason = "retain source, received owners and completed output")]'
_COMPLETE = _COMPLETE_ATTR + """
pub fn complete(mut self, budget: &AllocationBudget, crypto: &dyn Crypto,)
    -> Result<AvailableBody, (Self, AcquisitionError)> {
    if let Err(error) = self.reconstruct(budget, crypto) { return Err((self, error)); }
    match self.material.take().expect("reconstructed custody").finish(budget) {
        Ok(body) => Ok(body),
        Err((material, error)) => {
            self.material = Some(material);
            Err((self, AcquisitionError::Bytes(error)))
        }
    }
}"""

_RECONSTRUCT = """fn reconstruct(&mut self, budget: &AllocationBudget, crypto: &dyn Crypto,)
    -> Result<(), AcquisitionError> {
    self.prepare(budget, crypto)?;
    if self.material.is_some() { return Ok(()); }
    if self.ready_stripes $INCOMPLETE_CMP self.shape.expect("verified shape").stripe_count() {
        return Err(AcquisitionError::Incomplete);
    }
    let rows = self.rows.as_ref().expect("prepared slots").as_slice();
    let mut refs = ChargedBuffer::new(rows.len(), budget).map_err(AcquisitionError::Slots)?;
    for row in rows { refs.push_reserved(row.as_ref().map(crate::bytes::ByteSequence::as_slice)); }
    let verified = self.verified();
    let material = verified.reconstruct(refs.as_slice(), budget, crypto)?;
    drop(refs);
    self.rows = None;
    self.material = Some(material);
    Ok(())
}"""

_METHODS = {
    "state": ("pub struct PayloadAcquisition", _STRUCT),
    "new": ("pub fn new(", _NEW),
    "prepare": ("pub fn prepare(", _PREPARE),
    "verified": ("fn verified(", _VERIFIED),
    "push": (_PUSH_ATTR + " pub fn push(", _PUSH),
    "complete": (_COMPLETE_ATTR + " pub fn complete(", _COMPLETE),
    "reconstruct": ("fn reconstruct(", _RECONSTRUCT),
}

_CAPTURE = re.compile(r"\$([A-Z_]+)")


def _extract(template: str, item: str, name: str) -> dict[str, str]:
    """Extract named tokens with their exact positions in the complete method."""
    parts = _CAPTURE.split(_source_code(template))
    if len(parts) == 1:
        return {}
    pattern = []
    for i, part in enumerate(parts):
        if i % 2 == 0:
            pattern.append(_token_pattern(part))
        else:
            if part.endswith("_CMP"):
                fragment = r"==|!=|<=|>=|<|>"
            elif part.endswith("_OP"):
                fragment = r"[+*/%]"
            else:
                fragment = r"0|[1-9][0-9]{0,4}"
            pattern.append(f"(?P<{part}>{fragment})")
    match = re.fullmatch(r"\s*".join(pattern), _source_code(item).strip())
    if match is None:
        raise ValueError(f"{name}: unsupported Rust acquisition rule")
    return match.groupdict()


def _compare(a: str, op: str, b: str) -> str:
    if op in ("==", "!="):
        return f"{a} {op} {b}"
    return f"decide ({a} {op} {b})"


def _lean(t: dict[str, str]) -> str:
    return f"""import Sumeragi.AvailabilityFrontier

/-! Generated by `scripts/formal/sumeragi_availability_refinement.py --write`
from the production acquisition constructor, row-admission and reconstruction rules. -/
namespace Sumeragi.Availability.NativeRules

def initial : Frontier.Cursor := ⟨{t["INITIAL_STRIPE"]}, {t["INITIAL_ROWS"]}⟩
def width (k parity : Nat) : Nat := k {t["WIDTH_OP"]} parity
def stripeOf (index width : Nat) : Nat := index {t["STRIPE_OP"]} width
def atFront (stripe ready : Nat) : Bool := {_compare("stripe", t["FRONT_CMP"], "ready")}
def incrementRows (rows : Nat) : Nat := rows + {t["ROW_STEP"]}
def hitsThreshold (rows k : Nat) : Bool := {_compare("rows", t["THRESHOLD_CMP"], "k")}
def nextStripe (ready : Nat) : Nat := ready + {t["ENTER_STEP"]}
def scanStart (ready width : Nat) : Nat := ready {t["SCAN_OP"]} width
def short (count k : Nat) : Bool := {_compare("count", t["GAP_CMP"], "k")}
def scanNextStripe (ready : Nat) : Nat := ready + {t["SCAN_STEP"]}
def incomplete (ready stripes : Nat) : Bool := {_compare("ready", t["INCOMPLETE_CMP"], "stripes")}

end Sumeragi.Availability.NativeRules
"""


def generate(source: str, *, root: Path = ROOT) -> str:
    """Check active module ownership and translate the supplied acquisition source."""
    for path, link in _MODULES.items():
        code = _source_code((root / path).read_text(encoding="utf-8"))
        _declaration(code, link, None, str(path))
    code = _source_code(source)
    _check_bindings(code)
    items, patterns, captures = {}, {}, {}
    for name, (prefix, template) in _METHODS.items():
        owner = None if name == "state" else "PayloadAcquisition"
        item = read_body(source, code, _source_code(prefix), owner, str(ACQUISITION))
        values = _extract(template, item, name)
        items[name] = item
        patterns[name] = Template(template).substitute(values)
        captures.update(values)
    match_rust_tokens(items, patterns, root)
    return _lean(captures)


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__)
    mode = parser.add_mutually_exclusive_group(required=True)
    mode.add_argument("--check", action="store_true", help="check the generated Lean rules")
    mode.add_argument("--write", action="store_true", help="write the generated Lean rules for review")
    args = parser.parse_args()
    try:
        generated = generate(SOURCE.read_text(encoding="utf-8"))
        if args.write:
            OUTPUT.write_text(generated, encoding="utf-8")
        elif generated != OUTPUT.read_text(encoding="utf-8"):
            raise ValueError("availability frontier rules are stale. Review the change and run --write")
    except (ValueError, OSError) as error:
        parser.exit(1, f"{error}\n")
    print("The acquisition constructor, admission, stripe scan and reconstruction guard match the generated Lean rules.")


if __name__ == "__main__":
    main()
