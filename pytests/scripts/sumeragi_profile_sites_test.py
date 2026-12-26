"""Controls for the profile-dependent site gate: discovery, pinned table, mutations."""

import importlib
import json
import os
import re
from pathlib import Path

import pytest

ROOT = Path(__file__).resolve().parents[2]
ENTER = r"^fn round::<impl at crates/iroha_sumeragi/src/machine/round\.rs:[^\n>]+>::enter_height\("


@pytest.fixture(scope="module")
def gate():
    with pytest.MonkeyPatch.context() as patch:
        patch.syspath_prepend(str(ROOT / "scripts/formal"))
        yield importlib.import_module("sumeragi_profile_sites")


@pytest.fixture(scope="module")
def discovered(gate, sumeragi_reducer_mir):
    """One run of every registered translator on a recording MIR (slow)."""
    sources = gate.Sources()
    sources.note_closures(sumeragi_reducer_mir)
    return gate.reducer_items(sumeragi_reducer_mir), sources


def pinned():
    return json.loads((ROOT / "formal/lean/sumeragi_profile_sites.json").read_text(encoding="utf-8"))


def rebuild(gate, items, mir):
    """The same translator-read items, with their text taken from a changed MIR."""
    index = {(gate.normalize(h), c): (s, e) for s, e, h, c in gate.item_index(mir)}
    out = []
    for item in items:
        start, end = index[(gate.normalize(item.header), item.ctfe)]
        out.append(gate.Item(item.crate, mir[start:end].split("\n", 1)[0].removesuffix(" {"),
                             mir[start:end], item.ctfe, item.readers, item.section))
    return out


def change_item(mir, header, before, after):
    (start,) = re.finditer(header, mir, re.M)
    end = mir.index("\n}\n", start.end())
    body = mir[start.end():end]
    assert body.count(before) == 1, before
    return mir[:start.end()] + body.replace(before, after) + mir[end:]


def test_reducer_scan_caller_is_the_registry_function(gate, monkeypatch):
    """The whole-crate scan pins the same caller on each supported Python."""
    import sumeragi_reducer_refinement as registry

    callers = []

    def observe(_mir):
        callers.append([name for name in gate._stack().split(" < ") if name.startswith("reducer_refinement.")])
        return ""

    translators = gate._translators(registry)
    for _, translator in translators:
        monkeypatch.setattr(translator, "generate", observe)
    outputs = registry.programs("")
    assert len(outputs) == len(translators) > 0
    assert callers == [["reducer_refinement.programs"]] * len(translators)


def test_every_translator_runs_in_a_gate(gate):
    """A script that generates a Lean program is registered here or has its own `--check` step in CI."""
    import sumeragi_reducer_refinement as registry

    registered = {name for name, _ in gate._translators(registry)}
    assert "sumeragi_verified_tc_mir" in registered
    workflow = (ROOT / ".github/workflows/formal_lean.yml").read_text(encoding="utf-8")
    for path in sorted((ROOT / "scripts/formal").glob("sumeragi_*.py")):
        source = path.read_text(encoding="utf-8")
        if not (re.search(r"^OUTPUT = ", source, re.M) and re.search(r"^def generate\(", source, re.M)):
            continue
        if path.stem not in registered:
            assert f"scripts/formal/{path.name} --check" in workflow, f"no gate runs {path.name}"


def test_pool_collection_scan_uses_the_reviewed_caller(gate, monkeypatch, sumeragi_reducer_mir):
    """Each vote-pool closure lookup must originate directly in the collection translator."""
    import sumeragi_pool_mir as pool

    original = pool._collection_closure
    callers = []

    def observe(mir, name):
        callers.append([frame for frame in gate._stack().split(" < ") if frame.startswith("pool_mir.")])
        return original(mir, name)

    monkeypatch.setattr(pool, "_collection_closure", observe)
    pool._collection_programs(sumeragi_reducer_mir)
    assert callers == [["pool_mir._collection_programs"]] * 5


def test_discovery_finds_every_translator(gate, discovered):
    """Every registered program (namespace programs such as `verifier.tc` included) reads an item."""
    import sumeragi_reducer_refinement as registry
    items, _ = discovered
    readers = {r for item in items for r in item.readers}
    assert readers == {name.removeprefix("sumeragi_") for name, _ in gate._translators(registry)}
    assert "verifier_mir.tc" in readers
    assert any(i.name.endswith("enter_height(_1: &mut Core, _2: u64, _3: bool) -> ()") for i in items)


def test_pinned_table_matches(gate, discovered, sumeragi_reducer_mir):
    items, sources = discovered
    table = gate.build_table(items, sources)
    assert gate.check(table, pinned(), {"reducer"}) == []
    for path, source in gate.release_programs(sumeragi_reducer_mir, sources).items():
        assert path.read_text(encoding="utf-8") == source


def test_every_site_has_a_verdict_with_existing_theorems(gate):
    data = pinned()
    theorems = gate.lean_theorems()
    for row in data["sites"]:
        verdict = data["verdicts"][row["verdict"]]
        assert verdict["class"] in gate.VERDICT_CLASSES
        assert all(name in theorems for name in verdict.get("lean", []))
        if verdict["class"] in ("unreachable", "reachable-harmless", "same-in-both"):
            assert verdict.get("lean"), row["verdict"]


def test_added_overflow_assert_fails_check(gate, discovered, sumeragi_reducer_mir):
    """A new checked addition in a translator-read item is a new profile-dependent site."""
    items, sources = discovered
    mir = change_item(
        sumeragi_reducer_mir, ENTER,
        "        _19 = core::num::<impl u64>::saturating_add(move _20, const 2_u64) -> [return: bb11, unwind: bb90];\n",
        "        _200 = AddWithOverflow(copy _20, const 2_u64);\n"
        "        assert(!move (_200.1: bool), \"attempt to compute `{} + {}`, which would overflow\", "
        "copy _20, const 2_u64) -> [success: bb11, unwind: bb90];\n    }\n\n    bb200: {\n"
        "        _19 = core::num::<impl u64>::saturating_add(move _20, const 2_u64) -> [return: bb11, unwind: bb90];\n")
    table = gate.build_table(rebuild(gate, items, mir), sources)
    problems = gate.check(table, pinned(), {"reducer"})
    assert any(p.startswith("new site:") and "enter_height" in p and " add " in p for p in problems), problems


def test_removed_overflow_assert_fails_check(gate, discovered, sumeragi_reducer_mir):
    items, sources = discovered
    mir = change_item(
        sumeragi_reducer_mir, ENTER,
        "attempt to compute `{} * {}`, which would overflow",
        "attempt to compute `{} / {}`, which would overflow")
    table = gate.build_table(rebuild(gate, items, mir), sources)
    problems = gate.check(table, pinned(), {"reducer"})
    assert any(p.startswith("site gone:") and " mul " in p for p in problems), problems


def test_unknown_assert_message_is_unsupported(gate, discovered, sumeragi_reducer_mir):
    items, sources = discovered
    mir = change_item(sumeragi_reducer_mir, ENTER,
                      "attempt to compute `{} * {}`, which would overflow", "a new runtime check")
    with pytest.raises(gate.Unsupported, match="unrecognized MIR assert message"):
        gate.build_table(rebuild(gate, items, mir), sources)


def test_unmatched_debug_assert_is_unsupported(gate, discovered, sumeragi_reducer_mir):
    """The source debug_assert! must map to exactly one MIR panic chain."""
    items, sources = discovered
    mir = change_item(sumeragi_reducer_mir, ENTER, "entering height", "entering_height")
    with pytest.raises(gate.Unsupported, match="expected one MIR panic chain"):
        gate.build_table(rebuild(gate, items, mir), sources)


def test_profile_cfg_in_read_source_is_unsupported(gate, discovered, monkeypatch):
    items, _ = discovered
    sources = gate.Sources()
    path = "crates/iroha_sumeragi/src/machine/round.rs"
    text = (ROOT / path).read_text(encoding="utf-8")
    marker = "        // The stage-1 hint needs the topology"
    assert text.count(marker) == 1
    changed = text.replace(marker, "        if cfg!(debug_assertions) {}\n" + marker)
    original = gate.Sources.load

    def load(self, p):
        if p == path and p not in self.cache:
            starts = [0] + [m.end() for m in re.finditer("\n", changed)]
            self.cache[p] = (changed, gate.mask_rust_comments(changed), starts)
        return original(self, p)

    monkeypatch.setattr(gate.Sources, "load", load)
    enter = [i for i in items if "enter_height(" in i.name]
    with pytest.raises(gate.Unsupported, match="cfg on the build profile"):
        gate.build_table(enter, sources)


def test_release_program_takes_the_release_edge(gate, discovered, sumeragi_reducer_mir):
    _, sources = discovered
    (source,) = gate.release_programs(sumeragi_reducer_mir, sources).values()
    gate_def = source[source.index("def gate"):source.index("inductive Op")]
    assert ".panic" not in gate_def and ".admitted" in gate_def
    assert "namespace Sumeragi.ProfileSites.EnterRelease\n" in source


def test_release_program_follows_the_mir(gate, discovered, sumeragi_reducer_mir):
    """Swapping the parent-height branch changes the release-edge program, so `--check` fails."""
    _, sources = discovered
    mir = change_item(sumeragi_reducer_mir, ENTER,
                      "switchInt(move _14) -> [0: bb10, otherwise: bb9];",
                      "switchInt(move _14) -> [0: bb9, otherwise: bb10];")
    ((path, source),) = gate.release_programs(mir, sources).items()
    assert source != path.read_text(encoding="utf-8")
    assert "then .admitted else .wait" in source


def test_release_program_rejects_an_unknown_comparison(gate, discovered, sumeragi_reducer_mir):
    _, sources = discovered
    mir = change_item(sumeragi_reducer_mir, ENTER,
                      "_14 = Lt(move _15, move _16);", "_14 = Le(move _15, move _16);")
    with pytest.raises(gate.Unsupported):
        gate.release_programs(mir, sources)


def item_of(gate, mir, header):
    (start,) = re.finditer(header, mir, re.M)
    end = mir.index("\n}\n", start.end()) + 3
    return gate.Item("iroha_sumeragi", mir[start.start():end].split("\n", 1)[0].removesuffix(" {"),
                     mir[start.start():end])


DERIVED = r"^fn api::<impl at crates/iroha_sumeragi/src/api\.rs:18:61: 18:75>::deserialize\(_1: &Archived<ApplicationControlContext>\)"
GENERATED = r"^fn message::<impl at crates/iroha_sumeragi/src/message\.rs:631:1: 631:17>::availability_frames\("


def test_sourceless_panic_must_be_decided_by_a_match(gate, sumeragi_reducer_mir):
    """Derive output has no source; its panic is accepted only behind an enum discriminant."""
    sources = gate.Sources()
    item = item_of(gate, sumeragi_reducer_mir, DERIVED)
    assert sources.span(item) is None
    rows, counts = gate.item_sites(item, sources)
    assert rows == [] and counts["panic"] == 1
    changed = gate.Item(item.crate, item.header, item.text.replace("_3 = discriminant(_2);", "_3 = const 1_isize;"))
    with pytest.raises(gate.Unsupported, match="could be a debug_assert"):
        gate.item_sites(changed, sources)


def test_macro_generated_method_scans_its_macro(gate, sumeragi_reducer_mir, monkeypatch):
    sources = gate.Sources()
    item = item_of(gate, sumeragi_reducer_mir, GENERATED)
    path, start, stop = sources.span(item)
    assert path == "crates/iroha_sumeragi/src/message.rs"
    assert sources.load(path)[0][start:stop].startswith("macro_rules! availability_iterators")
    original = gate.Sources.load

    def load(self, p):
        if p == path and p not in self.cache:
            text = (ROOT / p).read_text(encoding="utf-8").replace(
                "macro_rules! availability_iterators", "macro_rules! renamed_iterators")
            self.cache[p] = (text, gate.mask_rust_comments(text), [0] + [m.end() for m in re.finditer("\n", text)])
        return original(self, p)

    monkeypatch.setattr(gate.Sources, "load", load)
    with pytest.raises(gate.Unsupported, match="expected one macro_rules! availability_iterators"):
        gate.Sources().span(item)


SMALL = ("fn a() -> () {\n    bb0: {\n        return;\n    }\n}\n\n"
         "fn b() -> () {\n    bb0: {\n        return;\n    }\n}\n\n"
         "fn c() -> () {\n    bb0: {\n        return;\n    }\n}\n")


def fake_translator(source, monkeypatch):
    import sys
    import types
    module = types.ModuleType("sumeragi_fake_index")
    exec(source, module.__dict__)
    monkeypatch.setitem(sys.modules, module.__name__, module)
    return module


def test_index_slices_are_read_only_when_inspected(gate, monkeypatch):
    """Slicing every body records nothing; a str method, a `re` call or a pattern method does."""
    module = fake_translator(
        "import re\nRETURN = re.compile(r'return')\n"
        "def index(mir):\n"
        "    return [mir[m.start():mir.find('\\n}', m.start())] for m in re.finditer(r'^fn ', mir, re.M)]\n",
        monkeypatch)
    recording = gate._Recording(SMALL)
    recording.reads = set()
    saved = []
    gate._Recording.current = "sumeragi_fake_index"
    gate._patch_re(saved)
    try:
        bodies = module.index(recording)
        assert recording.reads == set()
        bodies[0].splitlines()
        module.RETURN.search(bodies[1])
        assert {start for start, *_ in recording.reads} == {0, SMALL.index("fn b")}
    finally:
        gate._Recording.current = None
        for target, name, value in reversed(saved):
            setattr(target, name, value)
    import re
    assert isinstance(module.RETURN, re.Pattern)
    reads, scans, _ = gate._classify(recording.reads, gate.item_index(SMALL))
    assert set(reads) == {0, SMALL.index("fn b")} and scans == set()


def test_whole_crate_scan_is_pinned(gate):
    """A stack that inspects (almost) every body is a scan: not attributed, and checked."""
    index = gate.item_index(SMALL)
    reads = {(s, e, "sumeragi_t", "t.search") for s, e, *_ in index} | {(0, 20, "sumeragi_t", "t.lower")}
    attributed, scans, _ = gate._classify(reads, index)
    assert attributed == {0: {"t"}} and scans == {"t: t.search"}
    b = SMALL.index("fn b")
    header_only = {(b + 3, b + 4, "sumeragi_t", "t.name")}
    assert gate._classify(header_only, index) == ({}, set(), {"prefix": 0, "header": 1})
    table = gate.Table(scans=sorted(scans))
    problems = gate.check(table, {"scans": []}, {"reducer"})
    assert problems == ["new whole-crate scan: t: t.search"]
    assert gate.check(gate.Table(scans=[]), {"scans": ["t: t.search"]}, {"reducer"}) == [
        "whole-crate scan gone: t: t.search"]


def test_namespace_translator_is_labelled_and_counted(gate):
    """A `SimpleNamespace(OUTPUT=..., generate=...)` exposed by a translator module is a program."""
    import types
    from pathlib import Path
    module = types.ModuleType("sumeragi_two_mir")
    module.OUTPUT, module.generate = Path("A.lean"), lambda mir: "a"
    module.tc = types.SimpleNamespace(OUTPUT=Path("B.lean"), generate=lambda mir: "b")
    registry = types.ModuleType("registry")
    registry.two = module
    assert [name for name, _ in gate._translators(registry)] == ["sumeragi_two_mir", "sumeragi_two_mir.tc"]


def test_input_ir_includes_both_custody_interfaces(gate):
    declarations = {row for row in gate.input_ir_declarations() if row[3] == "input_ir interface"}
    (applied,) = [row for row in declarations if "fn applied(" in row[2]]
    (admit,) = [row for row in declarations if "fn admit(" in row[2]]
    assert applied[1] == "ExecSched" and applied[3] == "input_ir interface"
    assert admit[0].endswith("/driver/custody.rs") and admit[1] is None
    pattern = gate._fn_pattern(*admit[:3])
    header = ("fn driver::custody::admit(_1: &mut BodyLedger, _2: &iroha_sumeragi::Core, "
              "_3: &dyn iroha_sumeragi::crypto::Crypto, _4: u64, _5: iroha_sumeragi::api::Event) "
              "-> std::option::Option<iroha_sumeragi::api::Event> {")
    assert pattern.fullmatch(header)
    assert not pattern.fullmatch(header.replace("custody::admit(", "retirement::admit("))
    assert not pattern.fullmatch(header.replace("BodyLedger", "OtherLedger"))


def test_input_ir_records_custody_readers_with_their_source_paths(gate):
    path = "crates/iroha_core/src/sumeragi/driver/"
    reads = {(file, owner, re.search(r"\bfn\s+(\w+)\s*\(", decl)[1], role)
             for file, owner, decl, role in gate.input_ir_declarations()}
    assert (path + "exec.rs", "ExecSched", "applied", "input_ir body") in reads
    assert (path + "custody.rs", None, "admit", "input_ir body") in reads
    assert (path + "custody.rs", None, "refuses", "input_ir interface") in reads


@pytest.mark.parametrize("name", ["admit", "refuses"])
def test_custody_free_functions_require_exact_path_and_event_ownership(gate, name):
    path = "crates/iroha_core/src/sumeragi/driver/custody.rs"
    decl = f"fn {name}(ledger: &mut BodyLedger,"
    pattern = gate._fn_pattern(path, None, decl)
    header = gate._CUSTODY_HEADERS[name]
    assert pattern.match(header + " {")
    other = "_5: &" if name == "admit" else "_5: "
    wrong = header.replace("_5: " if name == "admit" else "_5: &", other)
    assert not pattern.match(wrong + " {")
    with pytest.raises(gate.Unsupported, match="unsupported input_ir free function declaration"):
        gate._fn_pattern(path, None, decl.replace("BodyLedger", "OtherLedger"))
    with pytest.raises(gate.Unsupported, match="unreviewed input_ir free function"):
        gate._fn_pattern(path.replace("custody", "other"), None, decl)
    with pytest.raises(gate.Unsupported, match="unreviewed input_ir free function"):
        gate._fn_pattern(path, None, decl.replace(name, "new_admission"))
    sources = gate.Sources()
    file, start, end = sources.span(gate.Item("iroha_core", header, ""))
    assert file == path
    assert sources.load(file)[0][start:end].startswith(f"fn {name}(")


@pytest.mark.skipif(not os.environ.get("SUMERAGI_CORE_MIR"), reason="needs a retained iroha_core MIR")
def test_core_section_matches(gate, discovered, sumeragi_reducer_mir):
    items, sources = discovered
    extra = gate.core_items(Path(os.environ["SUMERAGI_CORE_MIR"]), sumeragi_reducer_mir)
    for item in extra:
        sources.note_closures(item.text)
    table = gate.build_table(gate.with_node_items(items, extra), sources)
    assert gate.check(table, pinned(), {"reducer", "node"}) == []
    data = pinned()
    current = {gate.row_key(r) for r in table.rows if r["section"] == "node"}
    pins = {gate.row_key(r) for r in data["sites"] if r["section"] == "node"}
    assert current == pins


def test_unlabelled_program_fails_closed(gate, monkeypatch):
    """A program the gate runs but the recorder cannot label is a registry change."""
    import sys
    import types
    from pathlib import Path
    module = types.ModuleType("sumeragi_two_mir")
    module.OUTPUT, module.generate = Path("A.lean"), lambda mir: "a"
    hidden = types.SimpleNamespace(OUTPUT=Path("H.lean"), generate=lambda mir: "h")
    registry = types.ModuleType("sumeragi_reducer_refinement")
    registry.two = module
    registry.programs = lambda mir: {t.OUTPUT: t.generate(mir) for t in (module, hidden)}
    monkeypatch.setitem(sys.modules, "sumeragi_reducer_refinement", registry)
    with pytest.raises(gate.Unsupported, match=r"unlabelled outputs \['H.lean'\]"):
        gate.reducer_reads(SMALL)
    module.tc = hidden
    registry.programs = lambda mir: {t.OUTPUT: t.generate(mir) for t in (module, module.tc, module.tc)}
    with pytest.raises(gate.Unsupported, match="translator registry changed"):
        gate.reducer_reads(SMALL)


def test_reused_translator_counts_once_and_reads_for_the_outer(gate, monkeypatch):
    """A translator that runs another registered translator's checks is still one program per
    translator; the bodies read inside the reused call are the outer translator's reads too."""
    import sys
    import types
    from pathlib import Path
    inner = types.ModuleType("sumeragi_inner_mir")
    inner.OUTPUT = Path("I.lean")
    inner.generate = lambda mir: mir[:SMALL.index("fn b")].splitlines()[0]
    outer = types.ModuleType("sumeragi_outer_mir")
    outer.OUTPUT = Path("O.lean")
    outer.generate = lambda mir: inner.generate(mir) + mir[SMALL.index("fn c"):].splitlines()[0]
    registry = types.ModuleType("sumeragi_reducer_refinement")
    registry.outer, registry.inner = outer, inner
    registry.programs = lambda mir: {t.OUTPUT: t.generate(mir) for t in (outer, inner)}
    monkeypatch.setitem(sys.modules, "sumeragi_reducer_refinement", registry)
    reads = gate.reducer_reads(SMALL)
    assert reads[0] == {"inner_mir", "outer_mir"}
    assert reads[SMALL.index("fn c")] == {"outer_mir"}
    assert SMALL.index("fn b") not in reads
    assert gate.REUSED == {"sumeragi_outer_mir": ["sumeragi_inner_mir"]}


def translator_module(name, source, output):
    import types
    from pathlib import Path
    module = types.ModuleType(name)
    exec(source, module.__dict__)
    module.OUTPUT = Path(output)
    return module


def test_whole_text_lines_and_groups_are_attributed(gate, monkeypatch):
    """Lines of the whole text and `re` groups taken from it are slices: inspecting one records
    its item. The whole-text search itself is pinned with its operations, and a translator that
    reads the text only through a copy the recorder cannot follow fails closed."""
    import sys
    import types
    groups = translator_module("sumeragi_groups_mir", (
        "import re\n"
        "def generate(mir):\n"
        "    m = re.search(r'^fn c\\(\\) -> \\(\\) \\{\\n(.*?)^\\}', mir, re.M | re.S)\n"
        "    return m.group(1).strip()\n"), "G.lean")
    lines = translator_module("sumeragi_lines_mir", (
        "def generate(mir, at=" + str(SMALL.splitlines().index("fn b() -> () {") + 2) + "):\n"
        "    return mir.splitlines()[at].strip()\n"), "L.lean")
    registry = types.ModuleType("sumeragi_reducer_refinement")
    registry.groups, registry.lines = groups, lines
    registry.programs = lambda mir: {t.OUTPUT: t.generate(mir) for t in (groups, lines)}
    monkeypatch.setitem(sys.modules, "sumeragi_reducer_refinement", registry)
    reads = gate.reducer_reads(SMALL)
    assert reads.pop(-2) == {"groups_mir [whole text: re.search]"}
    assert reads == {SMALL.index("fn c"): {"groups_mir"}, SMALL.index("fn b"): {"lines_mir"}}
    copy = translator_module("sumeragi_copy_mir", "def generate(mir):\n    return str(mir)[:2].strip()\n", "C.lean")
    registry.copy = copy
    registry.programs = lambda mir: {t.OUTPUT: t.generate(mir) for t in (groups, lines, copy)}
    with pytest.raises(gate.Unsupported, match=r"cannot follow: \['copy_mir: copy_mir.generate \[__str__\]'\]"):
        gate.reducer_reads(SMALL)
    copy.generate = lambda mir: "".join(c for c in "fn")
    with pytest.raises(gate.Unsupported, match=r"inspected no MIR text the recorder saw: \['sumeragi_copy_mir'\]"):
        gate.reducer_reads(SMALL)


def test_whole_text_characters_and_split_pieces_are_slices(gate):
    """`mir[i]` and `mir.split(sep)` give slices with their offsets, so reading a body one
    character or one piece at a time is recorded; a whitespace split is not followed."""
    recording = gate._Recording(SMALL)
    recording.reads, recording.whole = set(), set()
    gate._Recording.current = "sumeragi_t"
    try:
        pieces = recording.split("\n\n")
        assert pieces == SMALL.split("\n\n") and [p._start for p in pieces] == [0, SMALL.index("fn b"),
                                                                              SMALL.index("fn c")]
        assert recording.split("\n", 1) == SMALL.split("\n", 1)
        c = SMALL.index("fn c") + 20
        assert recording[c] == SMALL[c] and recording[-1] == SMALL[-1]
        assert {(s, e) for s, e, *_ in recording.reads} == {(0, len(pieces[0])), (c, c + 1),
                                                            (len(SMALL) - 1, len(SMALL))} | {
            (p._start, p._start + len(p)) for p in pieces + recording.split("\n", 1)}
        recording.split()
        assert {op for *_, op in recording.whole} == {"split on whitespace"}
    finally:
        gate._Recording.current = None



def test_refresh_moves_an_item_into_the_rebuilt_section(gate):
    """A section that is not rebuilt keeps its pins, except items the rebuilt section now reads."""
    def row(section, item):
        return {"section": section, "crate": "c", "item": item, "block": "bb0", "op": "add",
                "types": [], "detail": "", "line": "", "verdict": "v"}
    table = gate.Table(items={"fn x": {"section": "reducer", "crate": "c", "readers": ["r"]}},
                       counts={"fn x": {}}, scans=[])
    pinned = {"items": {"fn x": {"section": "node", "crate": "c", "readers": ["n"]},
                        "fn y": {"section": "node", "crate": "c", "readers": ["n"]}},
              "sites": [row("node", "fn x"), row("node", "fn y")]}
    out = gate.refresh(table, pinned)
    assert out["items"]["fn x"]["section"] == "reducer" and out["items"]["fn y"]["section"] == "node"
    assert [r["item"] for r in out["sites"]] == ["fn y"]


BLANK = r"^fn restart::<impl at crates/iroha_sumeragi/src/machine/restart\.rs:[^\n>]+>::blank\("


def test_capacity_premise_follows_the_mir(gate, discovered, sumeragi_reducer_mir):
    """`recent_headers_capacity` covers restart.rs:176 only while `skip` is a saturating_sub of the
    same vector's length; a different callee there fails `--check`."""
    items, sources = discovered
    mir = change_item(sumeragi_reducer_mir, BLANK, "core::num::<impl usize>::saturating_sub(move _31",
                      "core::num::<impl usize>::wrapping_sub(move _31")
    table = gate.build_table(rebuild(gate, items, mir), sources)
    problems = gate.check(table, pinned(), {"reducer"})
    assert any("recent-headers-capacity premise fails" in p and "blank" in p for p in problems), problems


LOCAL_DEFAULT = r"^fn api::<impl at crates/iroha_sumeragi/src/api\.rs:[^\n>]+>::default\(\) -> LocalParams \{$"
AUTHOR_PREPARE = r"^fn author::<impl at crates/iroha_sumeragi/src/availability/artifact/author\.rs:[^\n>]+>::prepare\("


def test_default_sizes_premise_follows_the_mir(gate, sumeragi_reducer_mir):
    """`default_sizes_fit` covers the constant steps of `LocalParams::default` only while they are
    16 * 1024 * 1024 + FRAME_OVERHEAD; a changed constant fails the premise."""
    item = item_of(gate, sumeragi_reducer_mir, LOCAL_DEFAULT)
    premise = gate.PREMISES["default-sizes"]
    assert [premise(item, {"block": b}) for b in ("bb0", "bb1", "bb2")] == [None, None, None]
    changed = gate.Item(item.crate, item.header, item.text.replace(
        "MulWithOverflow(const 16_u32, const 1024_u32)", "MulWithOverflow(const 8192_u32, const 1024_u32)"))
    assert "not a step default_sizes_fit proves" in premise(changed, {"block": "bb0"})
    assert "not a step default_sizes_fit proves" in premise(changed, {"block": "bb2"})


def test_replay_footprint_premise_pins_both_counts(gate, sumeragi_reducer_mir):
    """The checked usize addition alone does not identify the two pools."""
    header = r"^fn machine::<impl at crates/iroha_sumeragi/src/machine/mod\.rs:[^\n>]+>::footprint\("
    item = item_of(gate, sumeragi_reducer_mir, header)
    premise = gate.PREMISES["replay-footprint"]
    assert premise(item, {"block": "bb2"}) is None
    assert premise(item, {"block": "bb3"})
    for before, after in (
        ("Pools::len(move _4)", "Pools::capacity(move _4)"),
        (".70: machine::prepare_replay", ".71: machine::prepare_replay"),
        ("Vec::<Vote>::len(move _6)", "Vec::<Vote>::capacity(move _6)"),
        ("AddWithOverflow(copy _3, copy _5)", "AddWithOverflow(copy _3, copy _3)"),
        ("assert(!move (_7.1: bool)", "assert(move (_7.1: bool)"),
    ):
        assert item.text.count(before) == 1
        changed = gate.Item(item.crate, item.header, item.text.replace(before, after))
        assert "live pool length plus replay vector length" in premise(changed, {"block": "bb2"})


def test_author_table_premise_pins_its_reader(gate, sumeragi_reducer_mir):
    """The `syntactic-read` verdict on the availability author's arithmetic holds only while the
    sign-site translator is its only reader."""
    item = item_of(gate, sumeragi_reducer_mir, AUTHOR_PREPARE)
    premise = gate.PREMISES["author-table"]
    reviewed = gate.Item(item.crate, item.header, item.text, readers=("sign_sites_mir",))
    assert premise(reviewed, {}) is None
    lowered = gate.Item(item.crate, item.header, item.text, readers=("sign_sites_mir", "enter_mir"))
    assert "reviewed for ['sign_sites_mir'] only" in premise(lowered, {})


def test_a_span_over_several_items_must_be_a_prefix_or_suffix(gate):
    """`mir[:pos]` or `mir[pos:]` locates; a span over several bodies anywhere else names none of
    them and fails."""
    index = gate.item_index(SMALL)
    b, c = SMALL.index("fn b"), SMALL.index("fn c")
    prefix = {(0, c + 3, "sumeragi_t", "t.rfind")}
    assert gate._classify(prefix, index, len(SMALL))[2] == {"prefix": 1, "header": 0}
    with pytest.raises(gate.Unsupported, match="spans 2 items and is not a prefix or suffix"):
        gate._classify({(b + 20, c + 20, "sumeragi_t", "t.find")}, index, len(SMALL))
