"""Recognize the production applied_config_updates prefix and lower its checked strides and arrays.

Follow every normal edge from entry to an early return or the first borrow of
the candidate Vec by the validation iterator. Keep complete operand identities,
including compiler pointer-check temporaries. Collection, Box and checked-u64
operations use their normal-return semantics on owned Rust values.
"""

import re

from isi_catalog import ROOT, rust_item
from rust_text import mask_rust_comments
from sumeragi_commit_height_ir import ROUND, successor_blocks
from sumeragi_reducer_mir import Unsupported, blocks, fields, method
from sumeragi_resume_mir import config_projection
from sumeragi_signer_keys_mir import TYPES

OUTPUT = ROOT / "formal/lean/Sumeragi/CompiledPlanProgram.lean"
SIGNATURE = ("(_1: &Core, _2: u64, _3: &BlockHeader, _4: AppliedConfig) -> "
             "std::option::Option<std::vec::Vec<(u64, ConfigSlot)>>")
ITER = "<&std::vec::Vec<(u64, ConfigSlot)> as IntoIterator>::into_iter"
ARRAY = re.compile(r"(.+) = \[((?:move _\d+)(?:, move _\d+)*)\];")
LOCAL = r"(_\d+)"


def require(condition, message):
    if not condition:
        raise Unsupported(f"unsupported config planner MIR: {message}")


def projections(mir):
    """Map integer field projections to named Rust fields independently of the candidate trace."""
    fields_of = {t: fields(mir, t) for t in ("Core", "BlockHeader", "HeightConfig", "AppliedConfig::Boundary",
                                              "AppliedConfig::Continuation", "ConfigSlot::PendingBoundary")}
    # EpochConfig is Copy and has no named aggregate in this crate's MIR;
    # check its unconditional declaration when interpreting its MIR field order.
    source = mask_rust_comments(rust_item(TYPES + "::struct EpochConfig")[2])
    m = re.fullmatch(r"pub struct EpochConfig\s*\{((?:\s*pub \w+: [\w:]+,)+\s*)\}\s*", source.strip())
    require(m, "EpochConfig declaration")
    epoch = re.findall(r"pub (\w+):", m[1])
    fields_of["EpochConfig"] = {field: i for i, field in enumerate(epoch)}
    return fields_of


def aliases(layout):
    # Substrings retain the receiver/register and type on both sides. The
    # aliases on projections below are restricted further by the full CFG.
    exact = {
        ("Core", "configs"): ("((*_1).", "std::collections::BTreeMap<u64, types::ConfigSlot>"),
        ("BlockHeader", "epoch"): ("((*_3).", "types::EpochId"),
        ("AppliedConfig::Boundary", "next"): ("((_4 as Boundary).", "types::HeightConfig"),
        ("AppliedConfig::Boundary", "after_next"): ("((_4 as Boundary).", "types::HeightConfig"),
        ("AppliedConfig::Continuation", "after_next"): ("((_4 as Continuation).", "types::ConfigSlot"),
    }
    result = {prefix + str(layout[typ][name]) + ": " + ty + ")": typ + "." + name
              for (typ, name), (prefix, ty) in exact.items()}
    for base in ("(*_8)", "_50", "_51"):
        result[f"({base}.{layout['HeightConfig']['epoch']}: std::boxed::Box<types::EpochConfig>)"] = base + ".epoch"
    for typ, name, ty, base in [
        ("EpochConfig", "id", "types::EpochId", r"\(\*(?:_143|_150|_154)\)"),
        ("EpochConfig", "last_height", "u64", r"\(\*(?:_145|_146|_147|_149)\)"),
        ("ConfigSlot::PendingBoundary", "boundary_height", "u64", r"\(\(\*(?:_29|_124)\) as PendingBoundary\)"),
        ("ConfigSlot::PendingBoundary", "predecessor", "types::EpochId", r"\(\(\*(?:_29|_125)\) as PendingBoundary\)"),
    ]:
        key = re.compile(r"\((" + base + r")\." + str(layout[typ][name]) + ": " + re.escape(ty) + r"\)")
        result[key] = r"\1." + name
    return result


def prefix(item):
    graph = blocks(item)
    starts = [(k, rows) for k, rows in graph.items() if any(ITER in row for row in rows)]
    require(len(starts) == 1, "ambiguous validation iterator")
    stop, lines = starts[0]
    bindings = re.findall(r"debug updates => (_\d+);", item)
    call = r"(_\d+) = " + re.escape(ITER) + r"\(move (_\d+)\) -> \[return: bb\d+, unwind: bb\d+\];"
    end = re.fullmatch(call, lines[-1])
    require(len(bindings) == 1 and len(lines) == 2 and end and lines[0] == f"{end[2]} = &{bindings[0]};",
            "iterator must borrow the candidate vector")
    pending = ["bb0"]
    included = {}
    while pending:
        block = pending.pop()
        if block in included:
            continue
        require(block in graph, f"missing normal successor {block}")
        if block == stop:
            included[block] = ["observe " + bindings[0] + ";"]
            continue
        rows = graph[block]
        included[block] = rows
        if rows[-1] not in ("return;", "unreachable;"):
            pending.extend(successor_blocks(rows[-1]))
    require(stop in included, "candidate vector never reaches validation")
    return included


# Rustc emits these two patterns before accessing a box. Keep the complete
# input/output register lists: collapsing an assertion must not conceal an
# overwrite of some other live register.
ADDRESS = (LOCAL + r" = copy " + LOCAL + r" as \*const \(\) \(PtrToPtr\); " +
           LOCAL + r" = copy \1 as usize \(Transmute\); ")
ALIGN = re.compile(ADDRESS + LOCAL + r" = Sub\(const <(.+) as std::mem::SizedTypeProperties>::ALIGN, const 1_usize\); " +
                   LOCAL + r" = BitAnd\(copy \3, copy \4\); " + LOCAL + r" = Eq\(copy \6, const 0_usize\); " +
                   r'assert\(copy \7, "misaligned pointer dereference: address must be a multiple of \{\} but is \{\}", '
                   r"const <\5 as std::mem::SizedTypeProperties>::ALIGN, copy \3\) -> \[success: (bb\d+), unwind unreachable\];$")
NULLREF = re.compile(ADDRESS + LOCAL + r" = Eq\(copy \3, const 0_usize\); " + LOCAL +
                     r" = BitAnd\(copy \4, const true\); " + LOCAL + r" = Not\(copy \5\); " +
                     r'assert\(copy \6, "null reference produced"\) -> \[success: (bb\d+), unwind unreachable\];$')
NULLPTR = re.compile(ADDRESS + LOCAL + r" = Ne\(const <(.+) as std::mem::SizedTypeProperties>::SIZE, const 0_usize\); " +
                     LOCAL + r" = Eq\(copy \3, const 0_usize\); " + LOCAL + r" = BitAnd\(copy \6, copy \4\); " +
                     LOCAL + r" = Not\(copy \7\); " +
                     r'assert\(copy \8, "null pointer dereference occurred"\) -> \[success: (bb\d+), unwind unreachable\];$')


def compact(rows, names):
    raw = " ".join(rows)
    for label, pattern in (("align", ALIGN), ("nonnullRef", NULLREF), ("nonnullPtr", NULLPTR)):
        m = pattern.search(raw)
        if m:
            raw = raw[:m.start()] + label + "(" + ", ".join(m.groups()) + ");"
            break
    for old, new in names.items():
        raw = old.sub(new, raw) if isinstance(old, re.Pattern) else raw.replace(old, new)
    raw = re.sub(r" -> \[return: (bb\d+), unwind(?:: bb\d+| continue)\];", r" => \1;", raw)
    for full, short in (("std::option::Option", "@Option"), ("std::vec::Vec", "@Vec"),
                        ("std::mem::MaybeUninit", "@Uninit"), ("std::ptr::Unique", "@Unique"),
                        ("std::mem::ManuallyDrop", "@ManuallyDrop"), ("std::mem::MaybeDangling", "@MaybeDangling")):
        raw = raw.replace(full, short)
    return raw


def translate(item, layout):
    graph = prefix(item)
    names = aliases(layout)
    strides = {}
    arrays = {}
    lines = []
    for block in sorted(graph, key=lambda b: int(b[2:])):
        rows = graph[block].copy()
        # Carry the actual u64 literals to Lean, including a changed but
        # otherwise well-typed stride.
        for i, row in enumerate(rows):
            add = re.fullmatch(r"(_\d+) = core::num::<impl u64>::checked_add\((?:copy|move) _\d+, const (\d+)_u64\).*", row)
            if add:
                require(add[1] not in strides and int(add[2]) < 2**64, "duplicate or invalid stride")
                strides[add[1]] = int(add[2])
                rows[i] = row.replace("const " + add[2] + "_u64", "@stride")
            array = ARRAY.fullmatch(row)
            if array:
                regs = re.findall(LOCAL, array[2])
                require(len(regs) in (1, 2) and len(regs) not in arrays, "unexpected candidate array")
                names_by_reg = {"_48": "(later, slot)"} if len(regs) == 1 else {
                    "_78": "(nextHeight, .ready next)", "_81": "(later, .ready afterNext)"}
                require(all(reg in names_by_reg for reg in regs), "array element did not originate at an update tuple")
                arrays[len(regs)] = ", ".join(names_by_reg[reg] for reg in regs)
                rows[i] = array[1] + f" = @array{len(regs)};"
        lines.append(block + ": " + compact(rows, names))
    observed = "\n".join(lines)
    if observed != EXPECTED:
        detail = next((row for row in lines if row not in EXPECTED.splitlines()), "missing candidate instruction")
        raise Unsupported(f"unrecognized plan prefix: {detail}")
    return strides, arrays


# The accepted normal CFG. The iterator boundary and the entire rejection epilogue
# are both present. Arithmetic literals and array elements are emitted by translate.
EXPECTED = """bb0: _140 = const false; _139 = const false; _138 = const false; _137 = const false; _136 = const false; _135 = const false; _135 = const true; _136 = const true; _137 = const true; _6 = Core::config(copy _1, copy _2) => bb1;
bb1: _5 = <@Option<&HeightConfig> as Try>::branch(move _6) => bb2;
bb2: _7 = discriminant(_5); switchInt(move _7) -> [0: bb4, 1: bb5, otherwise: bb3];
bb3: unreachable;
bb4: _8 = copy ((_5 as Continue).0: &types::HeightConfig); _10 = &BlockHeader.epoch; _113 = no_retag copy (*_8).epoch; _143 = copy (_113.0: @Unique<types::EpochConfig>) as *const types::EpochConfig (BoxDerefTransmute); align(_216, _143, _217, _218, types::EpochId, _219, _220, bb119);
bb5: _0 = <@Option<@Vec<(u64, ConfigSlot)>> as FromResidual<@Option<Infallible>>>::from_residual(const @Option::<Infallible>::None) => bb133;
bb6: switchInt(move _9) -> [0: bb7, otherwise: bb10];
bb7: _114 = no_retag copy (*_8).epoch; _144 = copy (_114.0: @Unique<types::EpochConfig>) as *const types::EpochConfig (BoxDerefTransmute); align(_211, _144, _212, _213, types::EpochConfig, _214, _215, bb118);
bb8: switchInt(move _12) -> [0: bb10, otherwise: bb9];
bb9: _16 = core::num::<impl u64>::checked_add(copy _2, @stride) => bb11;
bb10: _0 = @Option::<@Vec<(u64, ConfigSlot)>>::None; goto -> bb82;
bb11: _15 = <@Option<u64> as Try>::branch(move _16) => bb12;
bb12: _17 = discriminant(_15); switchInt(move _17) -> [0: bb13, 1: bb14, otherwise: bb3];
bb13: _18 = copy ((_15 as Continue).0: u64); _14 = copy _18; _20 = core::num::<impl u64>::checked_add(copy _2, @stride) => bb15;
bb14: _0 = <@Option<@Vec<(u64, ConfigSlot)>> as FromResidual<@Option<Infallible>>>::from_residual(const @Option::<Infallible>::None) => bb134;
bb15: _19 = <@Option<u64> as Try>::branch(move _20) => bb16;
bb16: _21 = discriminant(_19); switchInt(move _21) -> [0: bb17, 1: bb18, otherwise: bb3];
bb17: _22 = copy ((_19 as Continue).0: u64); _24 = discriminant(_4); switchInt(move _24) -> [0: bb20, 1: bb19, otherwise: bb3];
bb18: _0 = <@Option<@Vec<(u64, ConfigSlot)>> as FromResidual<@Option<Infallible>>>::from_residual(const @Option::<Infallible>::None) => bb135;
bb19: _137 = const false; _139 = const true; _50 = move AppliedConfig::Boundary.next; _136 = const false; _138 = const true; _51 = move AppliedConfig::Boundary.after_next; _115 = no_retag copy (*_8).epoch; _145 = copy (_115.0: @Unique<types::EpochConfig>) as *const types::EpochConfig (BoxDerefTransmute); align(_206, _145, _207, _208, types::EpochConfig, _209, _210, bb117);
bb20: _135 = const false; _140 = const true; _25 = move AppliedConfig::Continuation.after_next; _116 = no_retag copy (*_8).epoch; _146 = copy (_116.0: @Unique<types::EpochConfig>) as *const types::EpochConfig (BoxDerefTransmute); align(_201, _146, _202, _203, types::EpochConfig, _204, _205, bb116);
bb21: _0 = @Option::<@Vec<(u64, ConfigSlot)>>::None; goto -> bb80;
bb22: _29 = &_25; _30 = discriminant((*_29)); switchInt(move _30) -> [0: bb24, 1: bb23, otherwise: bb3];
bb23: _34 = &((*_29) as PendingBoundary).boundary_height; _35 = &((*_29) as PendingBoundary).predecessor; _117 = no_retag copy (*_8).epoch; _147 = copy (_117.0: @Unique<types::EpochConfig>) as *const types::EpochConfig (BoxDerefTransmute); align(_196, _147, _197, _198, types::EpochConfig, _199, _200, bb115);
bb24: _31 = &(((*_29) as Ready).0: types::HeightConfig); _118 = no_retag copy (*_8).epoch; _148 = copy (_118.0: @Unique<types::EpochConfig>) as *const types::EpochConfig (BoxDerefTransmute); align(_191, _148, _192, _193, types::EpochConfig, _194, _195, bb114);
bb25: switchInt(move _32) -> [0: bb27, otherwise: bb26];
bb26: _28 = HeightConfig::same_authority(copy _31, copy _8) => bb136;
bb27: _28 = const false; goto -> bb33;
bb28: _37 = &_38; _41 = @Option::<u64>::Some(copy _22); _40 = &_41; _36 = <@Option<u64> as PartialEq>::eq(move _37, move _40) => bb29;
bb29: switchInt(move _36) -> [0: bb32, otherwise: bb30];
bb30: _43 = copy (*_34); _119 = no_retag copy (*_8).epoch; _149 = copy (_119.0: @Unique<types::EpochConfig>) as *const types::EpochConfig (BoxDerefTransmute); align(_186, _149, _187, _188, types::EpochConfig, _189, _190, bb113);
bb31: _120 = no_retag copy (*_8).epoch; _150 = copy (_120.0: @Unique<types::EpochConfig>) as *const types::EpochConfig (BoxDerefTransmute); align(_181, _150, _182, _183, types::EpochId, _184, _185, bb112);
bb32: _28 = const false; goto -> bb33;
bb33: _46 = copy _28; switchInt(move _46) -> [0: bb34, otherwise: bb35];
bb34: _0 = @Option::<@Vec<(u64, ConfigSlot)>>::None; goto -> bb80;
bb35: _47 = Box::<[(u64, ConfigSlot); 1]>::new_uninit() => bb36;
bb36: _140 = const false; _49 = move _25; _48 = (copy _22, move _49); _151 = copy (_47.0: @Unique<@Uninit<[(u64, types::ConfigSlot); 1]>>) as *const @Uninit<[(u64, types::ConfigSlot); 1]> (BoxDerefTransmute); align(_176, _151, _177, _178, @Uninit<[(u64, types::ConfigSlot); 1]>, _179, _180, bb111);
bb37: _140 = const false; goto -> bb59;
bb38: _55 = &_50; _54 = HeightConfig::follows(move _55, copy _8) => bb39;
bb39: switchInt(move _54) -> [0: bb55, otherwise: bb40];
bb40: _121 = no_retag copy _50.epoch; _152 = copy (_121.0: @Unique<types::EpochConfig>) as *const types::EpochConfig (BoxDerefTransmute); align(_171, _152, _172, _173, types::EpochConfig, _174, _175, bb110);
bb41: switchInt(move _56) -> [0: bb55, otherwise: bb42];
bb42: _59 = &_51; _60 = &_50; _58 = HeightConfig::same_authority(move _59, copy _60) => bb43;
bb43: switchInt(move _58) -> [0: bb55, otherwise: bb44];
bb44: _122 = no_retag copy _51.epoch; _153 = copy (_122.0: @Unique<types::EpochConfig>) as *const types::EpochConfig (BoxDerefTransmute); align(_166, _153, _167, _168, types::EpochConfig, _169, _170, bb109);
bb45: switchInt(move _61) -> [0: bb55, otherwise: bb46];
bb46: _65 = &Core.configs; _66 = &_14; _64 = BTreeMap::<u64, ConfigSlot>::get::<u64>(move _65, copy _66) => bb47;
bb47: _68 = discriminant(_64); switchInt(move _68) -> [1: bb49, 0: bb48, otherwise: bb3];
bb48: _63 = const false; goto -> bb54;
bb49: _123 = no_retag copy ((_64 as Some).0: &types::ConfigSlot); _67 = discriminant((*_123)); switchInt(move _67) -> [1: bb50, 0: bb48, otherwise: bb3];
bb50: _124 = no_retag copy ((_64 as Some).0: &types::ConfigSlot); _69 = &((*_124) as PendingBoundary).boundary_height; _70 = &_69; _125 = no_retag copy ((_64 as Some).0: &types::ConfigSlot); _71 = &((*_125) as PendingBoundary).predecessor; _72 = &_71; _126 = no_retag copy (*_70); _74 = copy (*_126); _73 = Eq(move _74, copy _2); switchInt(move _73) -> [0: bb48, otherwise: bb51];
bb51: _127 = no_retag copy (*_72); _128 = no_retag copy (*_8).epoch; _154 = copy (_128.0: @Unique<types::EpochConfig>) as *const types::EpochConfig (BoxDerefTransmute); align(_161, _154, _162, _163, types::EpochId, _164, _165, bb108);
bb52: switchInt(move _75) -> [0: bb48, otherwise: bb53];
bb53: _63 = const true; goto -> bb54;
bb54: switchInt(move _63) -> [0: bb55, otherwise: bb56];
bb55: _0 = @Option::<@Vec<(u64, ConfigSlot)>>::None; drop(_51) => bb78;
bb56: _77 = Box::<[(u64, ConfigSlot); 2]>::new_uninit() => bb57;
bb57: _139 = const false; _80 = move _50; _79 = ConfigSlot::Ready(move _80); _78 = (copy _14, move _79); _138 = const false; _83 = move _51; _82 = ConfigSlot::Ready(move _83); _81 = (copy _22, move _82); _155 = copy (_77.0: @Unique<@Uninit<[(u64, types::ConfigSlot); 2]>>) as *const @Uninit<[(u64, types::ConfigSlot); 2]> (BoxDerefTransmute); align(_156, _155, _157, _158, @Uninit<[(u64, types::ConfigSlot); 2]>, _159, _160, bb107);
bb58: _138 = const false; _139 = const false; goto -> bb59;
bb59: observe _23;
bb78: _138 = const false; drop(_50) => bb79;
bb79: _139 = const false; goto -> bb82;
bb80: drop(_25) => bb81;
bb81: _140 = const false; goto -> bb82;
bb82: _141 = discriminant(_4); switchInt(move _141) -> [0: bb86, 1: bb92, otherwise: bb3];
bb83: return;
bb86: switchInt(copy _135) -> [0: bb83, otherwise: bb87];
bb87: drop(AppliedConfig::Continuation.after_next) => bb83;
bb90: switchInt(copy _136) -> [0: bb83, otherwise: bb91];
bb91: drop(AppliedConfig::Boundary.after_next) => bb83;
bb92: switchInt(copy _137) -> [0: bb90, otherwise: bb93];
bb93: drop(AppliedConfig::Boundary.next) => bb90;
bb107: nonnullPtr(_286, _155, _287, _288, @Uninit<[(u64, types::ConfigSlot); 2]>, _289, _290, _291, bb132);
bb108: nonnullRef(_281, _154, _282, _283, _284, _285, bb131);
bb109: nonnullRef(_276, _153, _277, _278, _279, _280, bb130);
bb110: nonnullRef(_271, _152, _272, _273, _274, _275, bb129);
bb111: nonnullPtr(_265, _151, _266, _267, @Uninit<[(u64, types::ConfigSlot); 1]>, _268, _269, _270, bb128);
bb112: nonnullRef(_260, _150, _261, _262, _263, _264, bb127);
bb113: nonnullPtr(_254, _149, _255, _256, types::EpochConfig, _257, _258, _259, bb126);
bb114: nonnullRef(_249, _148, _250, _251, _252, _253, bb125);
bb115: nonnullPtr(_243, _147, _244, _245, types::EpochConfig, _246, _247, _248, bb124);
bb116: nonnullPtr(_237, _146, _238, _239, types::EpochConfig, _240, _241, _242, bb123);
bb117: nonnullPtr(_231, _145, _232, _233, types::EpochConfig, _234, _235, _236, bb122);
bb118: nonnullRef(_226, _144, _227, _228, _229, _230, bb121);
bb119: nonnullRef(_221, _143, _222, _223, _224, _225, bb120);
bb120: _11 = &(*_143).id; _9 = <EpochId as PartialEq>::ne(move _10, move _11) => bb6;
bb121: _13 = &(*_144); _12 = EpochConfig::contains(move _13, copy _2) => bb8;
bb122: _53 = copy (*_145).last_height; _52 = Ne(copy _2, move _53); switchInt(move _52) -> [0: bb38, otherwise: bb55];
bb123: _27 = copy (*_146).last_height; _26 = Eq(copy _2, move _27); switchInt(move _26) -> [0: bb22, otherwise: bb21];
bb124: _39 = copy (*_147).last_height; _38 = core::num::<impl u64>::checked_add(move _39, @stride) => bb28;
bb125: _33 = &(*_148); _32 = EpochConfig::contains(move _33, copy _22) => bb25;
bb126: _44 = copy (*_149).last_height; _42 = Eq(move _43, move _44); switchInt(move _42) -> [0: bb32, otherwise: bb31];
bb127: _45 = &(*_150).id; _28 = <EpochId as PartialEq>::eq(copy _35, move _45) => bb137;
bb128: ((((*_151).1: @ManuallyDrop<[(u64, types::ConfigSlot); 1]>).0: @MaybeDangling<[(u64, types::ConfigSlot); 1]>).0: [(u64, types::ConfigSlot); 1]) = @array1; _23 = std::boxed::box_assume_init_into_vec_unsafe::<(u64, ConfigSlot), 1>(copy _47) => bb37;
bb129: _57 = &(*_152); _56 = EpochConfig::contains(move _57, copy _14) => bb41;
bb130: _62 = &(*_153); _61 = EpochConfig::contains(move _62, copy _22) => bb45;
bb131: _76 = &(*_154).id; _75 = <EpochId as PartialEq>::eq(copy _127, move _76) => bb52;
bb132: ((((*_155).1: @ManuallyDrop<[(u64, types::ConfigSlot); 2]>).0: @MaybeDangling<[(u64, types::ConfigSlot); 2]>).0: [(u64, types::ConfigSlot); 2]) = @array2; _23 = std::boxed::box_assume_init_into_vec_unsafe::<(u64, ConfigSlot), 2>(copy _77) => bb58;
bb133: goto -> bb82;
bb134: goto -> bb82;
bb135: goto -> bb82;
bb136: goto -> bb33;
bb137: goto -> bb33;"""


def generate(mir):
    layout = projections(mir)
    config_projection(mir, layout["Core"])
    plan = method(mir, ROUND, "applied_config_updates", SIGNATURE)
    return render(*translate(plan, layout))


def render(strides, arrays):
    return f"""import Sumeragi.AppliedNotice

/-! The production candidate vector at the validation iterator, including
the width-checked height operands, original slot values and array order. -/
namespace Sumeragi.CompiledPlan
open AppliedNotice

structure Helpers where
  contains : Epoch → UInt64 → Bool
  sameAuthority : Config → Config → Bool
  follows : Config → Config → Bool

def pendingAt (slots : Window) (nextHeight h : UInt64) (id : EpochId) : Bool :=
  match slots nextHeight with
  | some (.pending boundary predecessor) => boundary == h && predecessor == id
  | _ => false

def construct (ops : Helpers) (slots : Window) (current : Config) (h nextHeight later : UInt64) :
    Update → Option (List (UInt64 × Slot))
  | .continuation slot => do
    guard (h != current.epoch.last)
    let ok : Bool := match slot with
      | .ready next => ops.contains current.epoch later && ops.sameAuthority next current
      | .pending boundary predecessor =>
        ahead current.epoch.last {strides['_38']} == some later && boundary == current.epoch.last &&
          predecessor == current.epoch.id
    guard ok
    return [{arrays[1]}]
  | .boundary next afterNext => do
    guard (h == current.epoch.last && ops.follows next current && ops.contains next.epoch nextHeight &&
      ops.sameAuthority afterNext next && ops.contains afterNext.epoch later &&
      pendingAt slots nextHeight h current.epoch.id)
    return [{arrays[2]}]

def candidateWith (ops : Helpers) (slots : Window) (h : UInt64) (epoch : EpochId) (out : Update) := do
  let some (.ready current) := slots h | none
  guard (epoch == current.epoch.id && ops.contains current.epoch h)
  let nextHeight ← ahead h {strides['_16']}
  let later ← ahead h {strides['_20']}
  construct ops slots current h nextHeight later out

def epochHelpers : Helpers := ⟨Epoch.contains, Config.authority, Config.follows⟩

def candidate := candidateWith epochHelpers

end Sumeragi.CompiledPlan
"""
