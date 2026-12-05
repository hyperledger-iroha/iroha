"""Lower the final borrowed-vector validation loop of Core::applied_config_updates."""

import re

from isi_catalog import ROOT, rust_item
from rust_text import mask_rust_comments
from sumeragi_commit_height_ir import ROUND
from sumeragi_reducer_mir import Unsupported, blocks, fields, method
from sumeragi_window_mir import Corridor

OUTPUT = ROOT / "formal/lean/Sumeragi/CompiledPlanValidationProgram.lean"
SIGNATURE = "(_1: &Core, _2: u64, _3: &BlockHeader, _4: AppliedConfig) -> std::option::Option<std::vec::Vec<(u64, ConfigSlot)>>"
VEC = "std::vec::Vec<(u64, ConfigSlot)>"
SLOT = "types::ConfigSlot"
PAIR = "(u64, types::ConfigSlot)"


def require(ok, detail):
    if not ok:
        raise Unsupported(f"applied_config_updates validation: {detail}")


def tags(source):
    """Check implicit enum discriminants even when both variants are reordered."""
    declaration = mask_rust_comments(source).strip()
    variants = re.fullmatch(r"pub\s+enum\s+ConfigSlot\s*\{(.*)\}", declaration, re.S)
    require(variants, "ConfigSlot declaration")
    rest = variants[1].strip()
    names = []
    while rest:
        m = re.match(r"(Ready)\s*\(\s*HeightConfig\s*\)\s*,", rest) or re.match(
            r"(PendingBoundary)\s*\{(?:\s*\w+\s*:\s*[\w:]+\s*,)+\s*\}\s*,", rest)
        require(m and m[1] not in names, rest)
        names.append(m[1])
        rest = rest[m.end():].strip()
    require(set(names) == {"Ready", "PendingBoundary"}, names)
    return names.index("Ready"), names.index("PendingBoundary")


def lower(graph, layouts, discriminants):
    result = {}
    pattern = re.compile(r"(_\d+) = std::boxed::box_assume_init_into_vec_unsafe::<\(u64, ConfigSlot\), ([12])>"
                         r"\(copy _\d+\) -> \[return: (bb\d+), unwind(?:: bb\d+| continue)\];")
    for rows in graph.values():
        if build := pattern.fullmatch(rows[-1]):
            require(build[2] not in result, "repeated candidate constructor")
            result[build[2]] = (build[1], build[3])
    require(set(result) == {"1", "2"} and result["1"][0] == result["2"][0], "candidate vector origin")
    require(result["1"][0] not in {"_0", "_1", "_2", "_3", "_4"} and result["1"][1] != result["2"][1],
            "unexpected candidate alias or convergence before drop flags")
    ready, pending = discriminants
    c = Corridor(graph, {"@self": "_1", "@height": "_2", "@header": "_3", "@outcome": "_4",
                         "@return": "_0", "@updates": result["1"][0], "%one": result["1"][1],
                         "%two": result["2"][1]})
    c.check("%one", "@oneDrop = const false;", "goto -> %start;")
    c.check("%two", "@twoLater = const false;", "@twoNext = const false;", "goto -> %start;")
    c.check("%start", "@items = &@updates;",
            f"@borrowed = <&{VEC} as IntoIterator>::into_iter(move @items) -> [return: %init];")
    c.check("%init", "@iterator = move @borrowed;", "goto -> %next;")
    c.check("%next", "@it = &mut @iterator;",
            "@pair = <std::slice::Iter<'_, (u64, ConfigSlot)> as Iterator>::next(copy @it) -> [return: %tag];")
    c.check("%tag", "@pairTag = discriminant(@pair);",
            "switchInt(move @pairTag) -> [0: %success, 1: %split, otherwise: %invalidTag];")
    c.check("%success", "@owned = move @updates;",
            f"@return = std::option::Option::<{VEC}>::Some(move @owned);", "goto -> %end;")
    c.check("%end", "return;")
    c.check("%invalidTag", "unreachable;")
    p = f"((@pair as Some).0: &{PAIR})"
    c.check("%split", f"@first = no_retag copy {p};", "@key = &((*@first).0: u64);",
            f"@second = no_retag copy {p};", f"@slot = &((*@second).1: {SLOT});",
            "@kind = discriminant((*@slot));",
            f"switchInt(move @kind) -> [{ready}: %validate, {pending}: %lookup, otherwise: %invalidTag];")
    c.check("%validate", "@config = &(((*@slot) as Ready).0: types::HeightConfig);",
            "@checked = validate_height(copy @config, const core::num::<impl u64>::MAX) -> [return: %status];")
    rows = graph.get(c.bindings["%status"], [])
    check = re.search(r"::(is_err|is_ok)\(", rows[-1]) if rows else None
    require(check, "validator result")
    c.check("%status", "@answer = &@checked;",
            f"@reject = std::result::Result::<(), ConfigError>::{check[1]}(move @answer) -> [return: %guard];")
    c.check("%guard", "switchInt(move @reject) -> [0: %lookup, otherwise: %badConfig];")
    reject = f"@return = std::option::Option::<{VEC}>::None;"
    c.check("%badConfig", reject, "goto -> %dropVec;")
    configs = f"((*@self).{layouts['Core']['configs']}: std::collections::BTreeMap<u64, types::ConfigSlot>)"
    c.check("%lookup", f"@map = &{configs};",
            "@found = BTreeMap::<u64, ConfigSlot>::get::<u64>(move @map, copy @key) -> [return: %foundTag];")
    c.check("%foundTag", "@present = discriminant(@found);",
            "switchInt(move @present) -> [1: %existing, 0: %next, otherwise: %invalidTag];")
    c.check("%existing", f"@old = copy ((@found as Some).0: &{SLOT});", "@both = (copy @old, copy @slot);",
            f"@l = no_retag copy (@both.0: &{SLOT});", "@oldTag = discriminant((*@l));",
            f"switchInt(move @oldTag) -> [{pending}: %oldPending, {ready}: %equal, otherwise: %invalidTag];")
    c.check("%oldPending", f"@r = no_retag copy (@both.1: &{SLOT});", "@newTag = discriminant((*@r));",
            f"switchInt(move @newTag) -> [{ready}: %replace, {pending}: %equal, otherwise: %invalidTag];")
    rows = graph.get(c.bindings["%equal"], [])
    eq = re.search(r"<&ConfigSlot as PartialEq>::(eq|ne)\(", rows[-1]) if rows else None
    require(eq, "complete slot equality")
    c.check("%equal", "@left = &@old;", "@right = &@slot;",
            f"@areEqual = <&ConfigSlot as PartialEq>::{eq[1]}(move @left, move @right) -> [return: %same];")
    rows = graph.get(c.bindings["%replace"], [])
    cmp = re.search(r" = (Eq|Ne)\(", rows[-2]) if len(rows) >= 2 else None
    require(cmp, "boundary match")
    c.check("%replace", f"@previous = no_retag copy (@both.0: &{SLOT});",
            f"@boundary = &(((*@previous) as PendingBoundary).{layouts['ConfigSlot::PendingBoundary']['boundary_height']}: u64);",
            "@ref = &@boundary;", "@seen = no_retag copy (*@ref);", "@at = copy (*@seen);",
            f"@head = copy ((*@header).{layouts['BlockHeader']['height']}: u64);",
            f"@matches = {cmp[1]}(move @at, move @head);",
            "switchInt(move @matches) -> [0: %equal, otherwise: %next];")
    c.check("%same", "switchInt(move @areEqual) -> [0: %conflict, otherwise: %next];")
    c.check("%conflict", reject, "goto -> %dropVec;")
    c.check("%dropVec", "drop(@updates) -> [return: %cleanup];")
    c.check("%cleanup", "@outTag = discriminant(@outcome);",
            "switchInt(move @outTag) -> [0: %continuation, 1: %boundary, otherwise: %invalidTag];")
    c.check("%continuation", "switchInt(copy @keepOne) -> [0: %end, otherwise: %discardOne];")
    c.check("%discardOne", f"drop(((@outcome as Continuation).0: {SLOT})) -> [return: %end];")
    c.check("%boundary", "switchInt(copy @keepNext) -> [0: %later, otherwise: %discardNext];")
    c.check("%discardNext", "drop(((@outcome as Boundary).0: types::HeightConfig)) -> [return: %later];")
    c.check("%later", "switchInt(copy @keepLater) -> [0: %end, otherwise: %discardLater];")
    c.check("%discardLater", "drop(((@outcome as Boundary).1: types::HeightConfig)) -> [return: %end];")
    return check[1], cmp[1], eq[1]


def generate(mir):
    signature = r"^fn validate_height\(_1: &HeightConfig, _2: u64\) -> std::result::Result<\(\), ConfigError> \{$"
    require(len(re.findall(signature, mir, re.M)) == 1, "validate_height signature")
    item = method(mir, ROUND, "applied_config_updates", SIGNATURE)
    layouts = {n: fields(mir, n) for n in ("BlockHeader", "Core", "ConfigSlot::PendingBoundary")}
    variants = tags(rust_item("crates/iroha_sumeragi/src/types.rs::enum ConfigSlot")[2])
    validator, boundary, equality = lower(blocks(item), layouts, variants)
    ok = "validateHeight c (2^64-1)" if validator == "is_err" else "!(validateHeight c (2^64-1))"
    cmp = "==" if boundary == "Eq" else "!="
    same = "equal old update.2" if equality == "eq" else "!(equal old update.2)"
    return f"""import Sumeragi.AppliedNotice

/-! Generated from the production applied_config_updates validation loop. -/
namespace Sumeragi.CompiledPlanValidation
open AppliedNotice

/-- validateHeight reports normal success of the Rust validator at the supplied
budget. equal compares the complete old and new ConfigSlot values. -/
def accepts (validateHeight : Config → UInt64 → Bool) (equal : Slot → Slot → Bool)
    (slots : Window) (headerHeight : UInt64) (update : UInt64 × Slot) : Bool :=
  let valid := match update.2 with | .ready c => {ok} | .pending .. => true
  if valid then
    match slots update.1 with
    | none => true
    | some old =>
      match old, update.2 with
      | .pending atHeight _, .ready _ => if atHeight {cmp} headerHeight then true else {same}
      | _, _ => {same}
  else false

def scan (accept : UInt64 × Slot → Bool) (original : List (UInt64 × Slot)) :
    List (UInt64 × Slot) → Option (List (UInt64 × Slot))
  | [] => some original
  | x :: rest => if accept x then scan accept original rest else none

def validate (validateHeight : Config → UInt64 → Bool) (equal : Slot → Slot → Bool)
    (slots : Window) (headerHeight : UInt64) (candidates : Option (List (UInt64 × Slot))) :=
  candidates.bind fun xs => scan (accepts validateHeight equal slots headerHeight) xs xs

end Sumeragi.CompiledPlanValidation
"""
