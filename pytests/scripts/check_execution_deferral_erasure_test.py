"""Tests for the execution deferral erasure guard."""

from __future__ import annotations

import importlib.util
import json
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
SCRIPT_PATH = ROOT / "scripts" / "check_execution_deferral_erasure.py"
SPEC = importlib.util.spec_from_file_location("check_execution_deferral_erasure", SCRIPT_PATH)
assert SPEC is not None and SPEC.loader is not None
GUARD = importlib.util.module_from_spec(SPEC)
sys.modules[SPEC.name] = GUARD  # dataclasses resolve annotations through sys.modules
SPEC.loader.exec_module(GUARD)


def _kinds(source: str, kind: str) -> list[tuple[str, str]]:
    return [(finding.function, finding.kind) for finding in GUARD.scan_text("x.rs", source, [kind])]


def test_discarding_decode_closure_is_reported_with_its_function() -> None:
    source = """
fn decode_name(payload: &[u8]) -> Result<Name, VMError> {
    decode_canonical_norito::<Name>(payload).map_err(|_| VMError::Trap(VmTrap::DecodeError))
}
"""
    assert _kinds(source, "decode-erasure") == [("decode_name", "decode-erasure")]


def test_named_decoder_error_used_only_for_rejection_needs_review() -> None:
    source = """
fn validate_envelope(bytes: &[u8]) {
    decode_canonical_norito::<Envelope<K, V>>(bytes)
        .map_err(|err| reject(format!("invalid envelope {err}")))?;
}
fn validate_proof(bytes: &[u8]) {
    decode_canonical_norito(bytes).map_err(|err| {
        if let VMError::Deferred(original) = err {
            return BlockValidationError::ExecutionDeferred(original.into());
        }
        reject(format!("invalid proof {err}"))
    })?;
}
fn verify(bytes: &[u8]) {
    decode_canonical_norito(bytes).map_err(|err| {
        if err.execution_deferral().is_some() { return err; }
        record_rejection()
    })?;
}
"""
    assert _kinds(source, "decode-erasure") == [("validate_envelope", "decode-erasure")]


def test_block_mapper_must_return_the_original_local_refusal() -> None:
    source = """
fn map_error(error: ivm::VMError, height: u64) -> BlockValidationError {
    match crate::execution_attempt::ExecutionDeferred::try_from_vm_error(error) {
        Ok(owner) => BlockValidationError::ExecutionDeferred(owner),
        Err(error) => reject(error, height),
    }
}
fn validate(bytes: &[u8]) {
    decode_canonical_norito::<Proof>(bytes).map_err(|err| { map_error(err, height) })?;
}
"""
    assert _kinds(source, "decode-erasure") == []
    for broken in (
        source.replace("ExecutionDeferred(owner)", "InvalidProof"),
        source.replace("ExecutionDeferred(owner)", "ExecutionDeferred(other)"),
        source.replace("map_error(err,", "map_error(other,"),
        source.replace("try_from_vm_error(error)", "try_from_vm_error(other)"),
        source.replace("map_error(err, height)", "reject(map_error(err, height))"),
    ):
        assert _kinds(broken, "decode-erasure") == [("validate", "decode-erasure")]


def test_repository_scan_includes_core_query_and_state_decoders(tmp_path: Path) -> None:
    bad = "fn read() { decode_canonical_norito(b).map_err(|err| reject(err))?; }"
    for folder in ("query", "state"):
        path = tmp_path / "crates" / "iroha_core" / "src" / folder / "reader.rs"
        path.parent.mkdir(parents=True)
        path.write_text(bad, encoding="utf-8")
    findings = GUARD.scan_repository(tmp_path)
    assert [finding.path for finding in findings] == [
        "crates/iroha_core/src/query/reader.rs",
        "crates/iroha_core/src/state/reader.rs",
    ]


def test_deferral_preserving_decode_is_not_reported() -> None:
    source = """
fn decode_name(payload: &[u8]) -> Result<Name, VMError> {
    decode_canonical_norito(payload).map_err(trap_unless_deferred(VmTrap::DecodeError))
}
fn lookup(tlv: Tlv) -> Result<Lookup, VMError> {
    match tlv.type_id {
        PointerType::NoritoBytes => decode_canonical_norito::<Address>(tlv.payload)
            .map(Lookup::Address)
            .map_err(trap_unless_deferred(VmTrap::NoritoInvalid)),
        PointerType::Name => {
            let alias = decode_canonical_norito::<Name>(tlv.payload)
                .map_err(trap_unless_deferred(VmTrap::DecodeError))?;
            alias.parse().map_err(|_| VMError::Trap(VmTrap::NoritoInvalid))
        }
    }
}
"""
    assert _kinds(source, "decode-erasure") == []


def test_reservation_mapped_to_rejection_is_reported_but_local_categories_are_not() -> None:
    source = """
fn erases(n: usize) -> Result<Vec<u8>, Error> {
    let mut out = Vec::new();
    out.try_reserve_exact(n).map_err(|_| Error::CapacityLimit)?;
    Ok(out)
}
fn keeps(n: usize) -> Result<Vec<u8>, ExecutionAttemptError<Error>> {
    let mut out = Vec::new();
    out.try_reserve_exact(n).map_err(|_| {
        ExecutionAttemptError::Deferred(ExecutionDeferral::AllocationUnavailable.into())
    })?;
    query_reservation(out.try_reserve(n))?;
    Ok(out)
}
"""
    assert _kinds(source, "reserve-erasure") == [("erases", "reserve-erasure")]


def test_test_code_comments_and_strings_are_ignored() -> None:
    source = """
// decode_canonical_norito(p).map_err(|_| trap)
fn message() -> &'static str {
    "decode_canonical_norito(p).map_err(|_| trap)"
}
#[cfg(test)]
mod tests {
    fn helper(p: &[u8]) { let _ = decode_canonical_norito::<u8>(p).map_err(|_| ()); }
}
#[test]
fn standalone() { let _ = decode_canonical_norito::<u8>(&[]).map_err(|_| ()); }
"""
    assert _kinds(source, "decode-erasure") == []


def test_char_literals_do_not_hide_following_code() -> None:
    source = """
fn prefix(key: &str) -> bool { key.starts_with('/') && key.ends_with('\\'') }
fn decode_name(payload: &[u8]) -> Result<Name, VMError> {
    decode_canonical_norito::<Name>(payload).map_err(|_| VMError::Trap(VmTrap::DecodeError))
}
"""
    assert _kinds(source, "decode-erasure") == [("decode_name", "decode-erasure")]


def test_check_reports_new_findings_and_stale_entries() -> None:
    finding = GUARD.Finding("a.rs", "f", "decode-erasure", 3)
    stale = {"path": "b.rs", "function": "g", "kind": "reserve-erasure", "reason": "fixed"}
    allowed = {"path": "a.rs", "function": "f", "kind": "decode-erasure", "reason": "shim"}
    problems = GUARD.check([finding], [stale])
    assert any("a.rs:3" in problem for problem in problems)
    assert any("stale allowlist entry b.rs" in problem for problem in problems)
    assert GUARD.check([finding], [allowed]) == []


def test_allowlist_entries_have_reasons(tmp_path: Path) -> None:
    empty_reason = tmp_path / "allowlist.json"
    empty_reason.write_text(
        json.dumps({"entries": [{"path": "a.rs", "function": "f", "kind": "decode-erasure", "reason": " "}]}),
        encoding="utf-8",
    )
    try:
        GUARD.load_allowlist(empty_reason)
    except ValueError as error:
        assert "empty reason" in str(error)
    else:
        raise AssertionError("an entry without a reason must be refused")


def test_repository_has_no_unreviewed_erasure() -> None:
    assert GUARD.check(GUARD.scan_repository(ROOT), GUARD.load_allowlist()) == []


def test_every_way_of_dropping_the_decoder_error_is_reported() -> None:
    call = "decode_canonical_norito::<Item<K, V>>(bytes, [1, 2])"
    for body in (
        f"{call}.ok()?;",
        f"if {call}.is_err() {{ return reject(); }}",
        f"let item = {call}.unwrap_or_default();",
        f"{call}.map_or_else(|_| fallback(), |item| item);",
        f"let Ok(item) = {call} else {{ return Err(reject()); }};",
        f"if let Ok(item) = ivm::codec::{call} {{ use_it(item); }}",
        f"match {call} {{ Ok(item) => item, Err(_) => return Ok(ERR_DECODE), }};",
        f"{call}.map_err(Error::from_read)?;",
    ):
        source = f"fn read(bytes: &[u8]) -> [u8; 32] {{ {body} }}"
        assert _kinds(source, "decode-erasure") == [("read", "decode-erasure")], body


def test_kept_deferrals_are_accepted_in_a_match_and_through_a_local_mapper() -> None:
    source = """
fn read(bytes: &[u8]) -> Result<u64, VMError> {
    let item = match decode_canonical_norito(bytes) {
        Ok(item) => item,
        Err(error) if error.execution_deferral().is_some() => return Err(error),
        Err(_) => return Ok(ERR_DECODE),
    };
    decode_canonical_norito(bytes).map_err(Status::from_read)
}
fn from_read(error: VMError) -> Status {
    match error { VMError::Deferred(original) => Status::Deferred(original), _ => Status::Rejected }
}
"""
    assert _kinds(source, "decode-erasure") == []
    lossy = source.replace("VMError::Deferred(original) => Status::Deferred(original), ", "")
    assert _kinds(lossy, "decode-erasure") == [("read", "decode-erasure")]


def test_plain_norito_decoders_count_only_in_the_spend_files() -> None:
    source = "fn read(b: &[u8]) { norito::decode_canonical::<Proof>(b).map_err(|_| Error::Proof)?; }"
    found = GUARD.scan_text("crates/iroha_data_model/src/nexus/axt.rs", source, ["decode-erasure"])
    assert [finding.function for finding in found] == ["read"]
    assert _kinds(source, "decode-erasure") == []
