"""Regenerate the compiled signing call sites and exercise their MIR trust boundary."""

import importlib
import os
from pathlib import Path

import pytest


@pytest.fixture
def gate(monkeypatch):
    monkeypatch.syspath_prepend(str(Path(__file__).resolve().parents[2] / "scripts/formal"))
    return importlib.import_module("sumeragi_sign_sites_mir")


@pytest.fixture
def reducer_mir(request):
    """The pinned reducer MIR: a retained file named by `SUMERAGI_REDUCER_MIR`, or a fresh compile."""
    retained = os.environ.get("SUMERAGI_REDUCER_MIR")
    if retained:
        return Path(retained).read_text(encoding="utf-8")
    return request.getfixturevalue("sumeragi_reducer_mir")


def replace_in_item(mir, header, old, new):
    """Require one mutation at one instruction in the named function or constant."""
    items = [line for line in mir.splitlines()
             if line.startswith(("fn ", "const ")) and header in line]
    assert len(items) == 1, (header, items)
    start = mir.index(items[0] + "\n")
    end = mir.index("\n}\n", start) + 2
    body = mir[start:end]
    assert body.count(old) == 1, (header, old)
    return mir[:start] + body.replace(old, new) + mir[end:]


ANSWER_PROBE = "::answer_probe(_1: &mut Core, _2: &PublicKey, _3: u64)"
SEND_PROPOSAL = "::send_proposal(_1: &mut Core, _2: Me, _3: AvailableBody, _4: std::option::Option<TimeoutCert>)"
BUILD_TIMEOUT = "::build_timeout(_1: &mut Core, _2: Me, _3: u64, _4: std::option::Option<Qc>)"
RECORD_VOTE = "::record_vote(_1: &mut Core, _2: Me, _3: VoteKind, _4: (Hash32, Hash32))"
RETRANSMIT_TICK = "::retransmit_tick(_1: &mut Core)"
CORE_SIGN = "::sign(_1: &mut Core, _2: usize, _3: SigningKind, _4: u64, _5: u64, _6: &[u8])"
CONFIG = "::config(_1: &Core, _2: u64)"
AUTHOR_PREPARE = "::prepare(_1: &mut PayloadAuthoring,"
PROVIDED_PREPARE = "fn Signer::sign_prepare("
PROVIDED_PROPOSAL = "fn Signer::sign_proposal("
TAG_SIG = "const TAG_SIG: &[u8] = {"
SIGNING_PREFIX = "fn signing_prefix("
VOTE_PREIMAGE = "fn vote_preimage("
STATEMENT = "fn statement("

NEW_BLOCK = "    bb7: {\n        return;"


def test_regenerates(gate, reducer_mir):
    assert gate.generate(reducer_mir) == gate.OUTPUT.read_text(encoding="utf-8")


def test_check_passes(gate, reducer_mir, monkeypatch):
    monkeypatch.setattr(gate.reader, "compile_mir", lambda: reducer_mir)
    assert gate.main(["--check"]) == 0


def test_inventory(gate, reducer_mir):
    facts = gate.checked(reducer_mir)
    assert {c: s[:3] for c, s in facts["sites"].items()} == {
        "intake::answer_probe": ("Echo", "echo_preimage", 5),
        "propose::send_proposal": ("Proposal", "prop_preimage", 1),
        "timeout::attest_load": ("Load", "load_preimage", 7),
        "timeout::build_timeout": ("Timeout", "tmo_preimage", 4),
        "votes::record_vote": ("Commit", "vote_preimage", 3),
    }
    assert set(facts["calls"]) == set(gate.SIGNER_CALLS)
    assert {m: p[:2] for m, p in facts["provided"].items()} == {
        "sign_prepare": ("vote_preimage", 2), "sign_proposal": ("prop_preimage", 1)}
    assert bytes(facts["tag"]) == b"sumeragi/sig"
    assert bytes(facts["availability"]) == b"sumeragi/availability/sign"


@pytest.mark.parametrize(("header", "old", "new", "message"), [
    # (1) A new caller of Core::sign.
    (RETRANSMIT_TICK, NEW_BLOCK,
     "    bb7: {\n        _99 = Core::sign(copy _1, const 0_usize, move _98, const 0_u64, const 0_u64, copy _97)"
     " -> [return: bb5, unwind continue];",
     "unlisted Core::sign caller timers::retransmit_tick"),
    # (1) A renamed caller.
    (ANSWER_PROBE, "::answer_probe(_1:", "::answer_probe_again(_1:", "unlisted Core::sign caller intake::answer_probe_again"),
    # (1) A second Core::sign call in a listed caller.
    (BUILD_TIMEOUT, "    bb3: {\n",
     "    bb3: {\n        _99 = Core::sign(copy _1, move _14, move _15, move _16, copy _3, copy _17)"
     " -> [return: bb901, unwind: bb13];\n    }\n\n    bb901: {\n",
     "second Core::sign call in timeout::build_timeout"),
    # (2) build_timeout passes another SigningKind.
    (BUILD_TIMEOUT, "_15 = SigningKind::Timeout;", "_15 = SigningKind::Commit;",
     "timeout::build_timeout signs Commit over tmo_preimage"),
    # (2) record_vote's vote-kind guard has a terminator shape the path analysis does not decode.
    (RECORD_VOTE, "switchInt(move _17) -> [0: bb51, otherwise: bb7];", "switchInt(move _17) -> [otherwise: bb7, 0: bb51];",
     "votes::record_vote: switch"),
    # (2) record_vote's Core::sign call moves to the Prepare edge of the vote-kind guard.
    (RECORD_VOTE, "switchInt(move _17) -> [0: bb51, otherwise: bb7];", "switchInt(move _17) -> [0: bb7, otherwise: bb51];",
     "votes::record_vote signs Prepare over vote_preimage"),
    # (2) record_vote's kind choice no longer follows the vote kind.
    (RECORD_VOTE, "_8 = discriminant(_3);", "_8 = discriminant(_4);", "is not fixed by the vote kind"),
    # (2) record_vote's Commit arm passes the Prepare label.
    (RECORD_VOTE, "_7 = SigningKind::Commit;", "_7 = SigningKind::Prepare;",
     "votes::record_vote signs Prepare over vote_preimage"),
    # (3) build_timeout signs the bytes of another builder.
    (BUILD_TIMEOUT, "_8 = tmo_preimage(", "_8 = echo_preimage(", "signs Timeout over echo_preimage"),
    # (3) send_proposal signs a buffer that is mutated after it is built.
    (SEND_PROPOSAL, "    bb21: {\n        _49 = copy _35;", "    bb21: {\n        _999 = &mut _17;\n        _49 = copy _35;",
     "mutably or raw borrowed"),
    # (3) answer_probe's preimage operand has two definitions.
    (ANSWER_PROBE, "_56 = &_42;", "_56 = &_42;\n        _56 = &_43;", "has 2 definitions"),
    # (4) A new trait-object signing call in an unlisted function.
    (RETRANSMIT_TICK, NEW_BLOCK,
     "    bb7: {\n        _99 = <dyn Signer as Signer>::sign(copy _98, copy _97) -> [return: bb5, unwind continue];",
     "unlisted Signer signing call <dyn Signer as Signer>::sign in timers::retransmit_tick"),
    # (4) A sign_prepare call outside record_vote.
    (RETRANSMIT_TICK, NEW_BLOCK,
     "    bb7: {\n        _99 = <dyn Signer as Signer>::sign_prepare(copy _98, copy _97, copy _96)"
     " -> [return: bb5, unwind continue];",
     "unlisted Signer signing call"),
    # (4) A signing call on a concrete Signer.
    (RETRANSMIT_TICK, NEW_BLOCK,
     "    bb7: {\n        _99 = <FakeSigner as Signer>::sign(copy _98, copy _97) -> [return: bb5, unwind continue];",
     "unlisted Signer signing call <FakeSigner as Signer>::sign"),
    # (4) A new Signer method.
    (RETRANSMIT_TICK, NEW_BLOCK,
     "    bb7: {\n        _99 = <dyn Signer as Signer>::sign_echo(copy _98, copy _97) -> [return: bb5, unwind continue];",
     "unknown Signer method sign_echo"),
    # (4) Core::sign taken as a function value.
    (RETRANSMIT_TICK, "    bb7: {\n",
     "    bb7: {\n        _99 = Core::sign as for<'a> fn(&mut Core, usize, SigningKind, u64, u64, &'a [u8])"
     " (PointerCoercion(ReifyFnPointer, Implicit));\n",
     "without a call"),
    # (4) Another function named sign (a Signer implementation in the library).
    (CONFIG, ">::config(_1: &Core, _2: u64)", ">::sign(_1: &Core, _2: u64)", "signing method definitions"),
    # (5) answer_probe no longer signs through Core::sign.
    (ANSWER_PROBE, "_51 = Core::sign(", "_51 = Core::signing_outcome(", "Core::sign callers missing ['intake::answer_probe']"),
    # (5) The availability author no longer signs.
    (AUTHOR_PREPARE, "_207 = <dyn Signer as Signer>::sign(copy _6, copy _208)", "_207 = Signer::fake(copy _6, copy _208)",
     "Signer signing calls missing"),
    # Core::sign signs something other than its preimage argument.
    (CORE_SIGN, "<dyn Signer as Signer>::sign(copy _19, copy _6)", "<dyn Signer as Signer>::sign(copy _19, copy _9)",
     "Core::sign body"),
    # Core::sign gains an uninterpreted statement.
    (CORE_SIGN, "    bb1: {\n", "    bb1: {\n        nonsense;\n", "Core::sign body"),
    # The provided sign_prepare signs a Commit preimage.
    (PROVIDED_PREPARE, "_11 = VoteKind::Prepare;", "_11 = VoteKind::Commit;", "Signer::sign_prepare signs vote_preimage 3"),
    # The provided sign_proposal signs a timeout preimage.
    (PROVIDED_PROPOSAL, "_10 = prop_preimage(", "_10 = tmo_preimage(", "Signer::sign_proposal signs tmo_preimage"),
    # TAG_SIG becomes a prefix of the availability statement tag.
    (TAG_SIG, '_2 = const b"sumeragi/sig";', '_2 = const b"sumeragi/";', "overlaps TAG_SIG"),
    # The availability statement starts with TAG_SIG.
    (STATEMENT, '_13 = const b"sumeragi/availability/sign";', '_13 = const b"sumeragi/sig-availability";',
     "overlaps TAG_SIG"),
    # signing_prefix writes another tag first.
    (SIGNING_PREFIX, "_7 = const preimage::TAG_SIG;", "_7 = const preimage::TAG_BLOCK;", "signing_prefix bb1"),
    # vote_preimage clears its buffer after the prefix.
    (VOTE_PREIMAGE, "_10 = std::vec::Vec::<u8>::extend_from_slice(move _11, move _12)",
     "_10 = std::vec::Vec::<u8>::clear(move _11)", "borrowed for"),
])
def test_check_rejects_changed_semantics(gate, reducer_mir, monkeypatch, header, old, new, message):
    mutated = replace_in_item(reducer_mir, header, old, new)
    with pytest.raises(gate.Unsupported) as raised:
        gate.generate(mutated)
    if message:
        assert message in str(raised.value)
    monkeypatch.setattr(gate.reader, "compile_mir", lambda: mutated)
    assert gate.main(["--check"]) == 1


def test_kind_bytes_must_be_distinct(gate, reducer_mir, monkeypatch):
    old = "const KIND_TIMEOUT: u8 = const 4_u8;\n"
    assert reducer_mir.count(old) == 1
    mutated = reducer_mir.replace(old, "const KIND_TIMEOUT: u8 = const 3_u8;\n")
    with pytest.raises(gate.Unsupported, match="kind bytes not distinct"):
        gate.generate(mutated)
    monkeypatch.setattr(gate.reader, "compile_mir", lambda: mutated)
    assert gate.main(["--check"]) == 1


def test_changed_kind_byte_reaches_lean(gate, reducer_mir):
    # A renumbered (still distinct) kind byte is MIR-derived and changes the generated table.
    old = "const KIND_ECHO: u8 = const 5_u8;\n"
    assert reducer_mir.count(old) == 1
    changed = gate.generate(reducer_mir.replace(old, "const KIND_ECHO: u8 = const 9_u8;\n"))
    assert '⟨"intake::answer_probe", .echo, .echo, 9⟩' in changed
    assert "| .echo => some 9" in changed
    assert changed != gate.OUTPUT.read_text(encoding="utf-8")
