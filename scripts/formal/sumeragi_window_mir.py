"""Lower the validated install loop and configuration-window prune in on_block_applied."""

import re

from isi_catalog import ROOT
from sumeragi_applied_mir import LOCATION, SIGNATURE
from sumeragi_commit_height_ir import ROUND
from sumeragi_reducer_mir import Unsupported, blocks, fields, method

OUTPUT = ROOT / "formal/lean/Sumeragi/CompiledWindowProgram.lean"
PAIR = "(u64, types::ConfigSlot)"
MAP = "std::collections::BTreeMap<u64, types::ConfigSlot>"


def require(ok, detail):
    if not ok:
        raise Unsupported(f"on_block_applied window: {detail}")


class Corridor:
    """Match whole blocks with consistent, disjoint names for MIR locals and successors."""

    def __init__(self, graph, bindings):
        self.graph = graph
        self.bindings = bindings.copy()

    def check(self, label, *patterns):
        block = self.bindings[label]
        lines = self.graph.get(block, [])
        require(len(lines) == len(patterns), f"unexpected instructions in {block}")
        for actual, pattern in zip(lines, patterns):
            # Erase only the unwind edge of a normal-return call or drop.
            line = re.sub(r", unwind(?:: bb\d+| continue)\];$", "];", actual)
            pieces = re.split(r"([@%][a-zA-Z]+)", pattern)
            parts = []
            new = {}
            for token in pieces:
                if token in self.bindings:
                    parts.append(re.escape(self.bindings[token]))
                elif token in new:
                    parts.append(f"(?P={new[token]})")
                elif token.startswith(("@", "%")) and token[1:].isalpha():
                    name = token[1:]
                    parts.append(f"(?P<{name}>" + (r"_\d+" if token[0] == "@" else r"bb\d+") + ")")
                    new[token] = name
                else:
                    parts.append(re.escape(token))
            m = re.fullmatch("".join(parts), line)
            require(m, actual)
            for token, name in new.items():
                value = m[name]
                require(value not in self.bindings.values(), f"unexpected alias {value} for {token}")
                self.bindings[token] = value


def remember_frame(mir, core):
    """In this helper self is read only for w or borrowed at recent_headers.
    The called functions have no access to the containing Core on normal paths.
    """
    graph = blocks(method(mir, ROUND, "remember_header", "(_1: &mut Core, _2: BlockHeader) -> ()"))
    c = Corridor(graph, {"%start": "bb0", "@self": "_1", "@header": "_2", "@unit": "_0"})
    q = f"((*@self).{core['recent_headers']}: std::collections::VecDeque<machine::DemotionRecord>)"
    c.check("%start", "@flag = const false;", "@flag = const true;",
            f"@w = copy ((*@self).{core['w']}: u64);",
            "@converted = <usize as TryFrom<u64>>::try_from(move @w) -> [return: %unwrap];")
    c.check("%unwrap", "@size = std::result::Result::<usize, TryFromIntError>::unwrap_or(move @converted, const core::num::<impl usize>::MAX) -> [return: %limit];")
    c.check("%limit", "@cap = core::num::<impl usize>::saturating_add(move @size, const 2_usize) -> [return: %len];")
    c.check("%len", f"@history = &{q};", "@length = VecDeque::<DemotionRecord>::len(move @history) -> [return: %check];")
    c.check("%check", "@full = Eq(move @length, copy @cap);", "switchInt(move @full) -> [0: %convert, otherwise: %pop];")
    c.check("%pop", f"@first = &mut {q};", "@old = VecDeque::<DemotionRecord>::pop_front(move @first) -> [return: %drop];")
    c.check("%drop", "drop(@old) -> [return: %convert];")
    c.check("%convert", f"@last = &mut {q};", "@flag = const false;", "@h = move @header;",
            "@record = <BlockHeader as Into<DemotionRecord>>::into(move @h) -> [return: %append];")
    c.check("%append", "@done = VecDeque::<DemotionRecord>::push_back(move @last, move @record) -> [return: %end];")
    c.check("%end", "return;")
    require(set(graph) == {v for k, v in c.bindings.items() if k.startswith("%")}, "extra remember_header block")


def retain_predicate(mir, item):
    sites = re.findall(r"BTreeMap::<u64, ConfigSlot>::retain::<(" + LOCATION + ")>", item)
    require(len(sites) == 1, "ambiguous retain closure")
    site, = sites
    closure = method(mir, ROUND, "on_block_applied::{closure#1}",
                     f"(_1: &mut {site}, _2: &u64, _3: &mut ConfigSlot) -> bool")
    graph = blocks(closure)
    require(set(graph) == {"bb0"}, "retain must have a single pure basic block")
    c = Corridor(graph, {"%closure": "bb0", "@return": "_0", "@env": "_1", "@key": "_2", "@slot": "_3"})
    ops = {"Ge": "≥", "Gt": ">", "Le": "≤", "Lt": "<", "Eq": "=", "Ne": "≠"}
    compare = [m for line in graph["bb0"] if (m := re.fullmatch(r"_0 = (\w+)\(move (_\d+), move (_\d+)\);", line))]
    require(len(compare) == 1 and compare[0][1] in ops, "retain comparison")
    op, left, right = compare[0].groups()
    c.check("%closure", "@height = copy (*@key);", "@captured = no_retag copy ((*@env).0: &u64);",
            "@floor = copy (*@captured);", f"@return = {op}(move {left}, move {right});", "return;")
    names = {c.bindings["@height"]: "i", c.bindings["@floor"]: "floor"}
    require(left in names and right in names, "retain operands")
    return site, f"{names[left]} {ops[op]} {names[right]}"


def lower(graph, core, tip, site):
    # Enter the Some edge of the unique planner call (its original arguments
    # and guard are checked by CompiledApplied). Reject any other first store.
    planner = [(name, m) for name, rows in graph.items()
               if (m := re.fullmatch(r"(_\d+) = round::<impl Core>::applied_config_updates\(.+\) -> "
                                     r"\[return: (bb\d+), unwind(?:: bb\d+| continue)\];", rows[-1]))]
    require(len(planner) == 1, "missing or duplicate planner call")
    _, call = planner[0]
    c = Corridor(graph, {"@self": "_1", "@height": "_2", "@hash": "_3", "@header": "_4", "@config": "_5",
                         "@unit": "_0", "@result": call[1], "%tag": call[2]})
    c.check("%tag", "@tag = discriminant(@result);",
            "switchInt(move @tag) -> [1: %some, 0: %halt, otherwise: %unreachable];")
    c.check("%unreachable", "unreachable;")
    watermark = f"((*@self).{core['applied']}: u64) = copy @height;"
    stores = [name for name, rows in graph.items() for line in rows
              if line.startswith(f"((*_1).{core['applied']}: u64) = ")]
    require(stores == [c.bindings["%some"]], "ambiguous applied-watermark store")
    c.check("%some", "@flag = const true;", f"@updates = move ((@result as Some).0: std::vec::Vec<{PAIR}>);",
            watermark, "@flag = const false;", "@owned = move @updates;",
            "@iterator = <std::vec::Vec<(u64, ConfigSlot)> as IntoIterator>::into_iter(move @owned) -> [return: %init];")
    c.check("%init", "@iter = move @iterator;", "goto -> %next;")
    c.check("%next", "@it = &mut @iter;",
            "@item = <std::vec::IntoIter<(u64, ConfigSlot)> as Iterator>::next(copy @it) -> [return: %itemTag];")
    c.check("%itemTag", "@which = discriminant(@item);",
            "switchInt(move @which) -> [0: %exhausted, 1: %insert, otherwise: %unreachable];")
    pair = f"((@item as Some).0: {PAIR})"
    configs = f"((*@self).{core['configs']}: {MAP})"
    c.check("%insert", f"@key = copy ({pair}.0: u64);", f"@slot = move ({pair}.1: types::ConfigSlot);",
            f"@map = &mut {configs};",
            "@replaced = BTreeMap::<u64, ConfigSlot>::insert(move @map, copy @key, copy @slot) -> [return: %continue];")
    c.check("%continue", "drop(@replaced) -> [return: %next];")
    c.check("%exhausted", "drop(@iter) -> [return: %remember];")
    c.check("%remember", "@headerFlag = const false;", "@original = move @header;",
            "@seen = round::<impl Core>::remember_header(copy @self, move @original) -> [return: %floor];")
    rows = graph.get(c.bindings["%floor"], [])
    amount = re.search(r"const (\d+)_u64\)", rows[-1]) if rows else None
    require(amount and int(amount[1]) < 2**64, "retention offset")
    c.check("%floor", f"@tipHeight = copy (((*@self).{core['tip']}: machine::Tip).{tip['height']}: u64);",
            f"@floor = core::num::<impl u64>::saturating_sub(move @tipHeight, const {amount[1]}_u64) -> [return: %retain];")
    # Bind the identical rustc closure type at construction, call and definition.
    # Use a token so its source location is never interpreted as a local name.
    c.bindings["@closureType"] = site
    c.check("%retain", f"@prune = &mut {configs};", "@ref = &@floor;",
            "@closure = @closureType { floor: move @ref };",
            "@retained = BTreeMap::<u64, ConfigSlot>::retain::<@closureType>(move @prune, move @closure) -> [return: %after];")
    # The observation is at the normal return of retain, before the first
    # anchoring arithmetic. A jump back into the translated loop is rejected.
    c.check("%after", "@anchor = core::num::<impl u64>::saturating_add(copy @height, const 2_u64) -> [return: %anchorTip];")
    return int(amount[1])


def generate(mir):
    item = method(mir, ROUND, "on_block_applied", SIGNATURE)
    core, tip = fields(mir, "Core"), fields(mir, "Tip")
    remember_frame(mir, core)
    site, compare = retain_predicate(mir, item)
    offset = lower(blocks(item), core, tip, site)
    return f"""import Sumeragi.AppliedNotice

/-! Generated from the production acknowledgement loop and retain closure. -/
namespace Sumeragi.CompiledWindow
open AppliedNotice

def insertAll (w : Window) : List (UInt64 × Slot) → Window
  | [] => w
  | (key, slot) :: tail =>
    insertAll (fun i => if i = key then some slot else w i) tail

/-- At the normal return of retain, before the anchoring check. The second
component is the original header passed to remember_header. -/
def run (s : State) (applied : UInt64) (header : Nat) (xs : List (UInt64 × Slot)) : State × Nat :=
  let changed := insertAll s.slots xs
  let floor := UInt64.ofNat (s.tip.height.toNat - {offset})
  ({{s with applied := applied, slots := fun i => if {compare} then changed i else none}}, header)

end Sumeragi.CompiledWindow
"""
