"""Exercise the signing source gate against the actual Rust methods and Lean renderings.

Requires Lake and the pinned toolchain. Each control changes one in-memory method
copy, so the test never writes a consensus source file.
"""

from __future__ import annotations

import importlib
from pathlib import Path

import pytest

ROOT = Path(__file__).resolve().parents[2]


@pytest.fixture(scope="module")
def signing():
    with pytest.MonkeyPatch.context() as patch:
        patch.syspath_prepend(str(ROOT / "scripts/formal"))
        gate = importlib.import_module("sumeragi_signing_refinement")
        yield gate, gate.sources(), gate.lean_fragments()


def replace_once(text, original, replacement):
    assert text.count(original) == 1, f"control must change exactly one copy of {original!r}"
    return text.replace(original, replacement, 1)


def rejects(signing, method, changed):
    gate, methods, fragments = signing
    with pytest.raises(ValueError):
        gate.check_methods({**methods, method: changed}, fragments)


def test_live_methods_match_proved_terms(signing):
    gate, methods, fragments = signing
    gate.check_methods(methods, fragments)


def test_token_comparison_accepts_whitespace_and_comments(signing):
    gate, methods, fragments = signing
    changed = replace_once(methods["prepare"], "t >= view", "t /* durable timeout */\n >=   view")
    gate.check_methods({**methods, "prepare": changed}, fragments)


@pytest.mark.parametrize(
    ("method", "original", "replacement"),
    [
        ("resume", "self.proposal.as_ref()", "self.timeout.as_ref()"),
        ("resume", "saturating_add(1)", "wrapping_add(1)"),
        ("resume", ".max()", ".min()"),
        ("resume", "unwrap_or(0)", "unwrap_or(1)"),
        ("timeout", "self.timeout.as_ref()", "self.prepare.as_ref()"),
        ("prepare", "t >= view", "t > view"),
        ("commit", "t >= view", "t > view"),
        ("commit", "q.view == view", "q.view <= view"),
        ("commit", "(q.block_hash, q.result)", "(q.result, q.block_hash)"),
        ("commit", "VoteKind::Commit, (bh, result)", "VoteKind::Commit, (result, bh)"),
        ("prepare", "reserved.view > view", "reserved.view >= view"),
        ("prepare", "reserved.block_hash != bh", "false"),
        ("prepare", "reserved.result != result", "false"),
        (
            "prepare",
            "reserved.block_hash != bh || reserved.result",
            "reserved.block_hash != bh && reserved.result",
        ),
        ("prepare", "previous.view != view", "previous.view == view"),
        ("prepare", "record.prepare_signature = None;", "();"),
    ],
)
def test_changed_signing_rules_are_rejected(signing, method, original, replacement):
    rejects(signing, method, replace_once(signing[1][method], original, replacement))


@pytest.mark.parametrize("method", ["prepare", "commit"])
def test_fence_must_execute_before_voting(signing, method):
    source = signing[1][method]
    begin = source.index('#[cfg(not(sumeragi_mutation = "MS4"))]')
    end = source.index("}", begin) + 1
    guard = source[begin:end]
    without_guard = replace_once(source, guard, "")
    call = f"self.cast_vote(me, VoteKind::{method.capitalize()}, (bh, result));"
    rejects(signing, method, replace_once(without_guard, call, f"{call}\n{guard}"))


@pytest.mark.parametrize("method", ["prepare", "commit"])
def test_an_unreachable_copy_of_a_fence_cannot_match(signing, method):
    source = signing[1][method]
    begin = source.index('#[cfg(not(sumeragi_mutation = "MS4"))]')
    end = source.index("}", begin) + 1
    guard = source[begin:end]
    rejects(signing, method, replace_once(source, guard, f"if false {{ {guard} }}"))


def test_late_prepare_reservation_cannot_match(signing):
    source = signing[1]["prepare"]
    reservation = source.index(".and_then(|r| r.prepare)")
    begin = source.rindex("if self", 0, reservation)
    end = source.index("if self.certified_results", reservation)
    guard = source[begin:end].rstrip()
    without_guard = replace_once(source, guard, "")
    call = "self.cast_vote(me, VoteKind::Prepare, (bh, result));"
    rejects(signing, "prepare", replace_once(without_guard, call, f"{call}\n{guard}"))


def test_missing_proved_store_is_rejected(signing):
    gate, methods, fragments = signing
    with pytest.raises(ValueError):
        gate.check_methods(methods, {key: text for key, text in fragments.items() if key != "store"})


@pytest.fixture
def source_tree(signing, tmp_path, monkeypatch):
    gate = signing[0]
    real = gate.ROOT / gate.CORE
    copy = tmp_path / gate.CORE
    paths = ["lib.rs", "safety.rs", "types.rs", "message.rs",
             "machine/mod.rs", "machine/proposal.rs", "machine/votes.rs"]
    for path in paths:
        destination = copy / path
        destination.parent.mkdir(parents=True, exist_ok=True)
        destination.write_bytes((real / path).read_bytes())
    monkeypatch.setattr(gate, "ROOT", tmp_path)
    return gate, copy


@pytest.mark.parametrize(
    ("path", "original", "replacement"),
    [
        ("safety.rs", "impl SafetyRecord {", "impl RetiredSafetyRecord {"),
        ("safety.rs", "impl SafetyRecord {", "#[cfg(test)] impl SafetyRecord {"),
        ("safety.rs", "impl SafetyRecord {", "impl SafetyRecord { #![cfg(test)]"),
        ("safety.rs", "pub fn resume_view(", "#[cfg(test)] pub fn resume_view("),
        (
            "machine/proposal.rs", "pub(super) fn try_prepare(",
            "#[cfg_attr(not(test), cfg(any()))] pub(super) fn try_prepare(",
        ),
        ("machine/votes.rs", "impl Core {", "impl OtherCore {"),
        ("machine/votes.rs", "impl Core {", "impl Voting for Core {"),
        ("lib.rs", "mod machine;", '#[path = "alternate.rs"] mod machine;'),
        ("lib.rs", "pub mod safety;", "#[cfg(test)] pub mod safety;"),
        ("lib.rs", "pub mod message;", '#[path = "alternate.rs"] pub mod message;'),
        ("lib.rs", "pub mod types;", "#[cfg(test)] pub mod types;"),
        ("message.rs", "pub struct Qc {", "pub struct Qc(u64); pub struct Decoy {"),
        ("machine/mod.rs", "mod votes;", "#[cfg(test)] mod votes;"),
        ("machine/mod.rs", "mod proposal;", '#[path = "other.rs"] mod proposal;'),
    ],
)
def test_source_gate_requires_original_unconditional_owners(source_tree, path, original, replacement):
    gate, root = source_tree
    file = root / path
    file.write_text(replace_once(file.read_text(), original, replacement))
    with pytest.raises(ValueError):
        gate.sources()


@pytest.mark.parametrize(("prefix", "suffix"), [
    ("mod shadow {", "}"),
    ("shadow!(unused_tokens;", ");"),
    ("#[cfg(test)] mod tests {", "}"),
    ("#![cfg(test)]", ""),
])
def test_inner_module_and_macro_copies_cannot_supply_live_methods(source_tree, prefix, suffix):
    gate, root = source_tree
    file = root / "machine/votes.rs"
    file.write_text(f"{prefix}\n{file.read_text()}\n{suffix}\n")
    with pytest.raises(ValueError):
        gate.sources()


def test_comments_strings_and_unrelated_nested_attributes_do_not_change_ownership(source_tree, signing):
    gate, root = source_tree
    file = root / "machine/votes.rs"
    decoy = '''
        /* impl Core { /* } */ pub(super) fn try_commit() {} } */
        const DOC: &str = r##"impl Core { pub(super) fn try_commit() {} }"##;
        #[cfg(test)] mod unrelated { #![cfg(test)] }
    '''
    file.write_text(file.read_text() + decoy)
    assert gate.sources() == signing[1]


@pytest.mark.parametrize(("original", "replacement"), [
    ("pub [u8; 32]", "pub [u8; 31]"),
    ("pub [u8; 32]", "pub [u16; 32]"),
    ("pub [u8; 32]", "pub [u8; 32], pub u8"),
    ("Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default,",
     "Clone, Copy, Eq, PartialOrd, Ord, Hash, Default,"),
    ("pub struct Hash32(", "#[cfg(test)] pub struct Hash32("),
])
def test_digest_must_have_derived_equality_on_one_byte_array(source_tree, original, replacement):
    gate, root = source_tree
    file = root / "types.rs"
    file.write_text(replace_once(file.read_text(), original, replacement))
    with pytest.raises(ValueError):
        gate.sources()


@pytest.mark.parametrize(("path", "owner"), [("safety.rs", "RecordedVote"), ("message.rs", "Qc")])
@pytest.mark.parametrize(("original", "replacement"), [
    ("pub view: u64", "pub view: u32"),
    ("pub block_hash: Hash32", "pub block_hash: OtherDigest"),
    ("pub result: Hash32", "#[cfg(test)] pub result: Hash32"),
])
def test_vote_and_qc_must_carry_the_modeled_fields(source_tree, path, owner, original, replacement):
    gate, root = source_tree
    file = root / path
    text = file.read_text()
    start = text.index(f"pub struct {owner} {{")
    end = text.index("}", start)
    file.write_text(text[:start] + replace_once(text[start:end], original, replacement) + text[end:])
    with pytest.raises(ValueError):
        gate.sources()
