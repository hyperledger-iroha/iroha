"""Lower the normal BlockApplied continuation from window retention through return."""

import re

from isi_catalog import ROOT
from sumeragi_applied_mir import LOCATION, SIGNATURE
from sumeragi_commit_height_ir import MACHINE, ROUND
from sumeragi_reducer_mir import Unsupported, blocks, fields, method
from sumeragi_signer_keys_mir import EXPECTED, TYPES, normalize
from sumeragi_window_mir import Corridor

OUTPUT = ROOT / "formal/lean/Sumeragi/CompiledResumeProgram.lean"
INTAKE = "crates/iroha_sumeragi/src/machine/intake.rs"


def require(ok, detail):
    if not ok:
        raise Unsupported(f"on_block_applied continuation: {detail}")


def config_projection(mir, core):
    """Reuse the compiler-checked config/ready bodies from signer selection."""
    typ = "std::option::Option<&HeightConfig>"
    for name, path, args in [("config", MACHINE, "_1: &Core, _2: u64"), ("ready", TYPES, "_1: &ConfigSlot")]:
        graph = blocks(method(mir, path, name, f"({args}) -> {typ}"))
        aliases = {f"((*_1).{core['configs']}: std::collections::BTreeMap<u64, types::ConfigSlot>)": "Core.configs"}
        parsed = normalize(typ + "\n" + "\n".join(k + ": " + " ".join(v) for k, v in graph.items()), aliases)
        require(parsed == EXPECTED[name], name)


def anchor_frame(mir, core, tip):
    """Check every normal instruction, including pointer-safety checks. The
    two writable borrows are keys and probe. The complete Core is reborrowed
    only for methods taking &Core. The key iterator cannot alias the tip,
    watermark, configs, genesis, active height or awaiting flag.
    """
    graph = blocks(method(mir, INTAKE, "check_anchoring", "(_1: &mut Core) -> ()"))
    q = {
        f"(((*_1).{core['tip']}: machine::Tip).{tip['height']}: u64)": "Core.tip.height",
        f"((*_1).{core['probe_epoch']}: std::option::Option<types::EpochId>)": "Core.probe_epoch",
        f"((*_1).{core['keys']}: std::vec::Vec<machine::LocalKey>)": "Core.keys",
        f"((*_1).{core['probe']}: std::collections::BTreeMap<types::PublicKey, u64>)": "Core.probe",
    }
    # The shared Core reborrow in bb0 is confined to the local-key vector.
    any_key = blocks(method(mir, MACHINE, "any_unanchored", "(_1: &Core) -> bool"))
    location = re.findall(r"Iterator>::any::<(\{closure@" + re.escape(MACHINE) + r":\d+:\d+: \d+:\d+\})>", "\n".join(any_key.get("bb2", [])))
    require(len(location) == 1, "any_unanchored predicate")
    predicate, = location
    condition = blocks(method(mir, MACHINE, "any_unanchored::{closure#0}",
                              f"(_1: &mut {predicate}, _2: &machine::LocalKey) -> bool"))
    require(condition == {"bb0": ["_0 = copy ((*_2).3: bool);", "return;"]}, "any_unanchored key read")
    require(instructions(any_key, {**q, predicate: "keyPredicate"}) == ANY_KEY, "any_unanchored frame")
    # The pure iterator closures take only a LocalKey reference or compare
    # public keys against a local Vec. Bind their exact types to the uses.
    for n, receiver, arg, result in [(0, "&mut ", "&machine::LocalKey", "types::PublicKey"),
                                     (1, "&", "&types::PublicKey", "bool")]:
        name = "check_anchoring::{closure#" + str(n) + "}"
        sites = set(re.findall(r"\{closure@" + re.escape(INTAKE) + r":\d+:\d+: \d+:\d+\}",
                               "\n".join(x for rows in graph.values() for x in rows)))
        found = [site for site in sites
                 if f"::{name}(_1: {receiver}{site}, _2: {arg}) -> {result} {{" in mir]
        require(len(found) == 1, name)
        site, = found
        q[site] = f"closure{n}"
        closure = blocks(method(mir, INTAKE, name, f"(_1: {receiver}{site}, _2: {arg}) -> {result}"))
        actual = instructions(closure, q)
        require(actual == ANCHOR_CLOSURES[n], name)
    require(instructions(graph, q) == ANCHOR, "unexpected anchoring frame or callback")


def instructions(graph, aliases):
    text = normalize("\n".join(b + ": " + " ".join(rows) for b, rows in graph.items()), aliases)
    return re.sub(r", unwind: bb\d+\];", ";", text)


def tail(graph, core, tip):
    exits = [m[1] for rows in graph.values()
             if (m := re.fullmatch(r"_\d+ = BTreeMap::<u64, ConfigSlot>::retain::<" + LOCATION +
                                   r">\(move _\d+, move _\d+\) -> \[return: (bb\d+), unwind(?:: bb\d+| continue)\];",
                                   rows[-1]))]
    require(len(exits) == 1, "window retention return")
    c = Corridor(graph, {"%start": exits[0], "@self": "_1", "@applied": "_2", "@hash": "_3", "@header": "_4",
                         "@configArg": "_5", "@unit": "_0"})
    tip_height = f"(((*@self).{core['tip']}: machine::Tip).{tip['height']}: u64)"

    def add(label, register, operand, target, *prefix):
        rows = graph.get(c.bindings[label], [])
        literal = re.search(r", const (\d+)_u64\)", rows[-1]) if rows else None
        require(literal and int(literal[1]) < 2**64, label)
        c.check(label, *prefix, f"{register} = core::num::<impl u64>::saturating_add({operand}, const {literal[1]}_u64) -> [return: {target}];")
        return int(literal[1])

    def compare(label, dst, operands, branch, *prefix):
        rows = graph.get(c.bindings[label], [])
        op = re.search(r" = (Eq|Ne)\(", rows[-2]) if len(rows) >= 2 else None
        require(op, label)
        c.check(label, *prefix, f"{dst} = {op[1]}({operands});", branch)
        return "==" if op[1] == "Eq" else "!="

    applied_delta = add("%start", "@lhs", "copy @applied", "%tip")
    tip_delta = add("%tip", "@rhs", "move @tipAtEntry", "%guard", f"@tipAtEntry = copy {tip_height};")
    anchor_op = compare("%guard", "@anchoring", "move @lhs, move @rhs",
                        "switchInt(move @anchoring) -> [0: %read, otherwise: %anchor];")
    c.check("%anchor", "@anchorDone = intake::<impl Core>::check_anchoring(copy @self) -> [return: %checked];")
    c.check("%checked", "goto -> %read;")
    c.check("%read", f"@waiting = copy ((*@self).{core['awaiting']}: bool);",
            "switchInt(move @waiting) -> [0: %active, otherwise: %waiting];")
    next_delta = add("%waiting", "@next", "move @tipAfter", "%lookup", f"@tipAfter = copy {tip_height};")
    c.check("%lookup", "@shared = &(*@self);", "@cfg = Core::config(move @shared, copy @next) -> [return: %found];")
    c.check("%found", "@ref = &@cfg;",
            "@present = std::option::Option::<&HeightConfig>::is_some(move @ref) -> [return: %choose];")
    c.check("%choose", "switchInt(move @present) -> [0: %exit, otherwise: %enter];")
    rows = graph.get(c.bindings["%enter"], [])
    late = re.search(r", const (true|false)\)", rows[-1]) if rows else None
    require(late, "entry mode")
    c.check("%enter", f"@enterDone = round::<impl Core>::enter_height(copy @self, copy @next, const {late[1]}) -> [return: %entered];")
    c.check("%entered", "goto -> %exit;")
    active_delta = add("%active", "@expected", "copy @applied", "%same")
    active_op = compare("%same", "@matches", "move @expected, move @round",
                        "switchInt(move @matches) -> [0: %exit, otherwise: %execute];",
                        f"@round = copy ((*@self).{core['height']}: u64);")
    c.check("%execute", "@execution = proposal::<impl Core>::maybe_execute(copy @self) -> [return: %executed];")
    c.check("%executed", "goto -> %exit;")
    c.check("%exit", "@dropFlag = const false;", "goto -> %done;")
    c.check("%done", "return;")
    return applied_delta, anchor_op, tip_delta, next_delta, late[1], active_delta, active_op


def generate(mir):
    item = method(mir, ROUND, "on_block_applied", SIGNATURE)
    core, tip = fields(mir, "Core"), fields(mir, "Tip")
    config_projection(mir, core)
    anchor_frame(mir, core, tip)
    a, op, t, n, late, d, active = tail(blocks(item), core, tip)
    return f"""import Sumeragi.HeightResume

/-! Generated from the normal return of BlockApplied's configuration retain
through the callback's normal exit. -/
namespace Sumeragi.CompiledResume
open AppliedNotice TipWindow

inductive Call where
  | wait | idle | maybeExecute | enter (target : UInt64) (late : Bool)
  deriving DecidableEq, Repr

def anchor (applied tip : UInt64) := sat applied {a} {op} sat tip {t}

/-- These operands are read after the optional check_anchoring call. -/
def dispatch (applied tip round : UInt64) (awaiting : Bool) (slots : Window) : Call :=
  if awaiting then
    let target := sat tip {n}
    match slots target with
    | some (.ready _) => .enter target {late}
    | _ => .wait
  else if sat applied {d} {active} round then .maybeExecute else .idle

end Sumeragi.CompiledResume
"""


# Audited normal MIR. The compiler inserts the null/alignment assertions
# on the boxed epoch; only a read of its id follows them.
ANCHOR = """bb0: _3 = &(*_1); _2 = Core::any_unanchored(move _3) => bb1;
bb1: switchInt(move _2) -> [0: bb25, otherwise: bb2];
bb2: _4 = copy Core.tip.height; _7 = &(*_1); _8 = core::num::<impl u64>::saturating_add(copy _4, const 2_u64) => bb3;
bb3: _6 = Core::config(move _7, move _8) => bb4;
bb4: _9 = discriminant(_6); switchInt(move _9) -> [1: bb5, 0: bb25, otherwise: bb19];
bb5: _5 = copy ((_6 as Some).0: &types::HeightConfig); _11 = &Core.probe_epoch; _38 = no_retag copy ((*_5).0: std::boxed::Box<types::EpochConfig>); _39 = copy (_38.0: std::ptr::Unique<types::EpochConfig>) as *const types::EpochConfig (BoxDerefTransmute); _40 = copy _39 as *const () (PtrToPtr); _41 = copy _40 as usize (Transmute); _42 = Sub(const <types::EpochConfig as std::mem::SizedTypeProperties>::ALIGN, const 1_usize); _43 = BitAnd(copy _41, copy _42); _44 = Eq(copy _43, const 0_usize); assert(copy _44, "misaligned pointer dereference: address must be a multiple of {} but is {}", const <types::EpochConfig as std::mem::SizedTypeProperties>::ALIGN, copy _41) success bb28, unwind unreachable];
bb6: switchInt(move _10) -> [0: bb7, otherwise: bb25];
bb7: _19 = &Core.keys; _18 = <@Vec<machine::LocalKey> as Deref>::deref(move _19) => bb8;
bb8: _17 = core::slice::<impl [machine::LocalKey]>::iter(copy _18) => bb9;
bb9: _16 = <std::slice::Iter<'_, machine::LocalKey> as Iterator>::map::<types::PublicKey, closure0>(move _17, const ZeroSized: closure0) => bb10;
bb10: _15 = <@Map<std::slice::Iter<'_, machine::LocalKey>, closure0> as Iterator>::collect::<@Vec<types::PublicKey>>(move _16) => bb11;
bb11: _21 = &((*_5).1: types::Committee); _23 = &_15; _22 = closure1 { keys: move _23 }; _24 = &Core.probe; _20 = anchored::<closure1>(copy _21, move _22, copy _24, copy _4) => bb12;
bb12: switchInt(move _20) -> [0: bb14, otherwise: bb13];
bb13: _25 = core::num::<impl u64>::saturating_add(copy _4, const 3_u64) => bb15;
bb14: drop(_15) => bb25;
bb15: _27 = &mut Core.keys; _26 = <&mut @Vec<machine::LocalKey> as IntoIterator>::into_iter(move _27) => bb16;
bb16: _28 = move _26; goto -> bb17;
bb17: _30 = &mut _28; _29 = <std::slice::IterMut<'_, machine::LocalKey> as Iterator>::next(copy _30) => bb18;
bb18: _31 = discriminant(_29); switchInt(move _31) -> [0: bb21, 1: bb20, otherwise: bb19];
bb19: unreachable;
bb20: _32 = move ((_29 as Some).0: &mut machine::LocalKey); _33 = copy ((*_32).3: bool); switchInt(move _33) -> [0: bb17, otherwise: bb22];
bb21: _37 = &mut Core.probe; _36 = BTreeMap::<types::PublicKey, u64>::clear(move _37) => bb24;
bb22: ((*_32).3: bool) = const false; _35 = copy ((*_32).2: u64); _34 = <u64 as std::cmp::Ord>::max(move _35, copy _25) => bb23;
bb23: ((*_32).2: u64) = move _34; goto -> bb17;
bb24: drop(_15) => bb25;
bb25: return;
bb28: _45 = copy _39 as *const () (PtrToPtr); _46 = copy _45 as usize (Transmute); _47 = Ne(const <types::EpochConfig as std::mem::SizedTypeProperties>::SIZE, const 0_usize); _48 = Eq(copy _46, const 0_usize); _49 = BitAnd(copy _48, copy _47); _50 = Not(copy _49); assert(copy _50, "null pointer dereference occurred") success bb29, unwind unreachable];
bb29: _14 = copy ((*_39).1: types::EpochId); _13 = @Option::<EpochId>::Some(move _14); _12 = &_13; _10 = <@Option<EpochId> as PartialEq>::ne(move _11, move _12) => bb6;"""

ANCHOR_CLOSURES = [
    """bb0: _3 = &((*_2).0: types::PublicKey); _0 = <types::PublicKey as Clone>::clone(move _3) => bb1;
bb1: return;""",
    """bb0: _4 = no_retag copy ((*_1).0: &@Vec<types::PublicKey>); _3 = <@Vec<types::PublicKey> as Deref>::deref(copy _4) => bb1;
bb1: _0 = core::slice::<impl [types::PublicKey]>::contains(copy _3, copy _2) => bb2;
bb2: return;""",
]

ANY_KEY = """bb0: _5 = &Core.keys; _4 = <@Vec<machine::LocalKey> as Deref>::deref(move _5) => bb1;
bb1: _3 = core::slice::<impl [machine::LocalKey]>::iter(copy _4) => bb2;
bb2: _2 = &mut _3; _0 = <std::slice::Iter<'_, machine::LocalKey> as Iterator>::any::<keyPredicate>(move _2, const ZeroSized: keyPredicate) => bb3;
bb3: return;"""
