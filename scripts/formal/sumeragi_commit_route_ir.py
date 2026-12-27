"""Check CommitBlock routing and enqueue from production iroha_core MIR.

Requires Python 3.11+, the repository's pinned Rust compiler and Cargo. The
ordinary worktree target is reused. Only normal paths are interpreted. The
O1/O2 barrier, durable watermark, iterator and allocator retain their separate
specifications. Use --refresh after reviewing changed routing behavior.
Pass --mir FILE to read one emission shared with the other node checks.
"""

from __future__ import annotations

import argparse
import re
import tempfile
from pathlib import Path

from isi_catalog import ROOT, rust_item
from rust_text import mask_rust_comments
from sumeragi_commit_height_ir import successor_blocks, switch
from sumeragi_reducer_mir import Unsupported, blocks, compile_library

OUTPUT = ROOT / "formal/lean/Sumeragi/CompiledCommitRouteProgram.lean"
DRIVER = "crates/iroha_core/src/sumeragi/driver/"
API = "crates/iroha_sumeragi/src/api.rs"


def enum_tags(path: str, name: str) -> dict[str, int]:
    """Only admit implicit consecutive discriminants and ordinary payload fields."""
    source = mask_rust_comments(rust_item(f"{path}::pub enum {name} {{")[2]).strip()
    prefix = f"pub enum {name} {{"
    if not source.startswith(prefix) or not source.endswith("}"):
        raise Unsupported(f"unsupported {name} enum")
    body = source[len(prefix) : -1].strip()
    tags = {}
    while body:
        variant = re.match(r"(\w+)\s*(?:\{[\w\s:<>,()]*\}|\([\w\s:<>,]+\))?\s*,", body)
        if not variant or variant[1] in tags:
            raise Unsupported(f"unsupported {name} variant near {body[:70]}")
        tags[variant[1]] = len(tags)
        body = body[variant.end() :].strip()
    return tags


ACTION = "iroha_sumeragi::api::Action"
BODY = "iroha_sumeragi::availability::AvailableBody"
RECORD = "SafetyRecord"  # rustc prints this unique name trimmed
QC = "iroha_sumeragi::message::Qc"
KERNEL = "driver::Kernel"
BARRIER = "barrier::Barrier"
EXEC = "ExecSched"
OPT = "std::option::Option"
METHODS = {
    "route": ("mod.rs", f"(_1: &mut {KERNEL}, _2: std::vec::Vec<{ACTION}>) -> ()"),
    "effect": ("mod.rs", f"(_1: &mut {KERNEL}, _2: {ACTION}) -> ()"),
    "complete": ("mod.rs", f"(_1: &mut {KERNEL}, _2: u64, _3: driver::Completion) -> ()"),
    "commit": ("exec.rs", f"(_1: &mut {EXEC}, _2: {BODY}, _3: {QC}) -> ()"),
    "halted": ("exec.rs", f"(_1: &{EXEC}) -> {OPT}<HaltReason>"),
    "persisting": ("barrier.rs", f"(_1: &mut {BARRIER}, _2: u64) -> ()"),
    "admit": ("barrier.rs", f"(_1: &mut {BARRIER}, _2: {ACTION}) -> {OPT}<{ACTION}>"),
}
ARRAY = f"std::vec::Vec<{ACTION}>"
ITER = f"std::vec::IntoIter<{ACTION}>"
STACK = {KERNEL: "kernel", BARRIER: "barrier", EXEC: "exec"}
LOCAL = r"(_\d+)"
NORMAL = r" -> \[return: (bb\d+), unwind(?:: bb\d+| continue| unreachable)\];"


def require(ok, detail):
    if not ok:
        raise Unsupported(f"unreviewed node commit MIR: {detail}")


def read_items(path: Path):
    """Stream exact owner+ABI methods and named MIR aggregates for field layouts."""
    found = {}
    layouts = {}
    header = re.compile(
        r"fn [\w:]*<impl at " + re.escape(DRIVER) + r"([\w.]+):\d+:\d+: \d+:\d+>::(\w+)(\(.*\) -> .+) \{\n"
    )
    aggregate = re.compile(r"        _\d+ = (driver::Kernel|barrier::Barrier|ExecSched) \{ (.*) \};\n")
    with path.open(encoding="utf-8") as lines:
        for line in lines:
            if line.startswith("fn gated(") and line.strip() == f"fn gated(_1: &{ACTION}) -> bool {{":
                name = "gated"
            elif line.startswith("fn ") and DRIVER in line and (h := header.fullmatch(line)):
                name = h[2]
                if METHODS.get(name) != (h[1], h[3]):
                    continue
            elif line.startswith("        _") and (row := aggregate.fullmatch(line)):
                names = [field.split(": ", 1)[0] for field in re.split(r", (?=\w+: )", row[2])]
                require(all(name.isidentifier() for name in names) and len(set(names)) == len(names), row[1])
                require(layouts.setdefault(STACK[row[1]], names) == names, row[1])
                continue
            else:
                continue
            require(name not in found, name)
            body = [line]
            for line in lines:
                body.append(line)
                if line == "}\n":
                    break
            found[name] = blocks("".join(body).strip())
    require(set(found) == set(METHODS) | {"gated"} and len(layouts) == 3, "missing owners or layouts")
    return found, layouts


def tagged(name, tag, *fields):
    return (name, tag, fields)


def some(value):
    return tagged("Some", 1, value)


NONE = tagged("None", 0)


class PathRun:
    """Specialize one reachable path. Unknown instructions, operands and cycles fail closed."""

    def __init__(self, graph, locals_, layouts, calls, live_across_loop):
        self.graph = graph
        self.locals = locals_.copy()
        self.layouts = layouts
        self.calls = calls
        self.trace = []
        self.loop = None
        self.live_across_loop = live_across_loop

    def value(self, expr):
        expr = re.sub(r"^(?:copy |move |&mut |&)", "", expr)
        if expr in self.locals:
            return self.locals[expr]
        if expr in ("const true", "const false"):
            return expr == "const true"
        if read := re.fullmatch(r"\(\*" + LOCAL + r"\)", expr):
            return self.value(read[1])
        if fld := re.fullmatch(r"\(\(\*" + LOCAL + r"\)\.(\d+): .+\)", expr):
            owner = self.value(fld[1])
            name = self.layouts[owner][int(fld[2])]
            return self.calls.get(("field", owner, name), (owner, name))
        if pair_field := re.fullmatch(r"\(" + LOCAL + r"\.(0|1): (?:u64|std::option::Option<u64>)\)", expr):
            pair = self.value(pair_field[1])
            require(isinstance(pair, tuple) and len(pair) == 2, expr)
            return pair[int(pair_field[2])]
        if pair := re.fullmatch(r"\((\(\(_\d+ as Some\)\.0: \(u64, u64\)\))\.(0|1): u64\)", expr):
            value = self.value(pair[1])
            require(isinstance(value, tuple) and len(value) == 2, expr)
            return value[int(pair[2])]
        if field := re.fullmatch(r"\(\((.*) as (\w+)\)\.(\d+): .+\)", expr):
            value = self.value(field[1])
            require(isinstance(value, tuple) and value[0] == field[2], expr)
            return value[2][int(field[3])]
        if disc := re.fullmatch(r"discriminant\((.+)\)", expr):
            value = self.value(disc[1])
            require(isinstance(value, tuple) and len(value) == 3, expr)
            return value[1]
        if inv := re.fullmatch(r"Not\((.+)\)", expr):
            val = self.value(inv[1])
            require(isinstance(val, bool), expr)
            return not val
        if opt := re.fullmatch(
            re.escape(OPT) + r"::<(?:" + re.escape(ACTION) + r"|u64)>::Some\((.+)\)", expr
        ):
            return some(self.value(opt[1]))
        if expr == f"{OPT}::<{ACTION}>::None":
            return NONE
        if job := re.fullmatch(r"exec::Commit \{ block: (.+), qc: (.+) \}", expr):
            return ("job", self.value(job[1]), self.value(job[2]))
        raise Unsupported(f"unsupported or unbound MIR value: {expr}")

    def run(self):
        current = "bb0"
        visited = set()
        while current in self.graph:
            if self.loop and current == self.loop[0]:
                # Every origin needed at the next iteration (or its empty exit)
                # must survive an arbitrary present element in the same local.
                require(all(self.value(k) == v for k, v in self.loop[1].items()), "changed loop input")
                return "repeat"
            require(current not in visited, f"unexpected cycle at {current}")
            visited.add(current)
            body = self.graph[current]
            # Forget temporaries except the kernel, iterator and any origin the
            # checked loop exit needs. A repeat must preserve all three.
            if f"<{ITER} as Iterator>::next(" in body[-1]:
                place = re.fullmatch(LOCAL + r" = &mut " + LOCAL + ";", body[0])
                require(place and len(body) == 2 and self.loop is None, "unsupported iteration header")
                live = {k: v for k, v in self.locals.items() if v in self.live_across_loop}
                require(set(live.values()) == set(self.live_across_loop), "missing loop input")
                live.update({"_1": self.locals["_1"], place[2]: self.value(place[2])})
                self.loop = (current, live)
                self.locals = live.copy()
            for line in body[:-1]:
                assign = re.fullmatch(LOCAL + r" = (.+);", line)
                if assign:
                    self.locals[assign[1]] = self.value(assign[2])
                elif store := re.fullmatch(
                    r"(\(\(\*_1\)\.\d+: std::option::Option<u64>\)) = move " + LOCAL + ";", line
                ):
                    require(
                        self.value(store[1]) == ("barrier", "pending")
                        and self.value(store[2]) == some("new seq"),
                        line,
                    )
                    self.trace.append("pending")
                elif write := re.fullmatch(r"(\(\(\*_1\)\.\d+: u64\)) = copy _2;", line):
                    require(self.value(write[1]) == ("kernel", "now") and self.value("_2") == "now", line)
                    self.trace.append("clock")
                else:
                    raise Unsupported(f"unsupported MIR statement: {line}")
            end = body[-1]
            if end == "return;":
                return "return"
            if end.startswith("switchInt("):
                var, targets = switch(end)
                tag = self.value(var)
                require(isinstance(tag, int), end)
                current = targets.get(str(int(tag)), targets["otherwise"])
                continue
            if jump := re.fullmatch(r"goto -> (bb\d+);", end):
                current = jump[1]
                continue
            if drop := re.fullmatch(r"drop\(" + LOCAL + r"\)" + NORMAL, end):
                require(self.value(drop[1]) in self.calls.get("drops", ()), end)
                current = drop[2]
                continue
            call = re.fullmatch(LOCAL + r" = (.+)\((.*?)\)" + NORMAL, end)
            require(call, end)
            args = tuple(self.value(arg) for arg in call[3].split(", "))
            key = (call[2], *args)
            require(key in self.calls, f"{key!r}")
            result, event = self.calls[key]
            self.locals[call[1]] = result
            self.trace.append(event)
            current = call[4]
        raise Unsupported(f"missing reachable block: {current}")


def observe(graph, args, layouts, leaves, exit="return", live_across_loop=()):
    run = PathRun(graph, {f"_{i}": v for i, v in enumerate(args, 1)}, layouts, leaves, live_across_loop)
    require(run.run() == exit, "wrong normal exit or loop backedge")
    return run.trace, run.locals.get("_0")


def check_loop(graph):
    """Every normal arm after Some must return to the same untouched iterator.

    This includes arms for actions other than PersistSafety or CommitBlock.
    Their internal effects remain opaque, but none can consume the next item,
    replace the vector iterator, or return early and skip a subsequent commit.
    """
    headers = [bb for bb, body in graph.items() if f"<{ITER} as Iterator>::next(" in body[-1]]
    require(len(headers) == 1, "expected one action iterator")
    header = headers[0]
    body = graph[header]
    borrow = re.fullmatch(LOCAL + r" = &mut " + LOCAL + ";", body[0])
    next_ = re.fullmatch(
        LOCAL + " = " + re.escape(f"<{ITER} as Iterator>::next") + r"\(copy " + LOCAL + r"\)" + NORMAL,
        body[-1],
    )
    require(len(body) == 2 and borrow and next_ and next_[2] == borrow[1], "next() receiver")
    branch = graph[next_[3]]
    discr = re.fullmatch(LOCAL + r" = discriminant\(" + LOCAL + r"\);", branch[0])
    tested, targets = switch(branch[-1])
    require(
        len(branch) == 2
        and discr
        and discr[1] == tested
        and discr[2] == next_[1]
        and {"0", "1"} <= targets.keys(),
        "next() option",
    )
    reserved = re.compile(r"\b(?:" + borrow[1] + "|" + borrow[2] + r")\b")
    safe = {header}

    def visit(bb, path):
        if bb in safe:
            return
        require(bb in graph and bb not in path, "unexpected cycle in action loop")
        body = graph[bb]
        require(not any(reserved.search(line) for line in body), "action arm accessed the iterator")
        if body[-1] != "unreachable;":
            for after in successor_blocks(body[-1]):
                visit(after, path | {bb})
        safe.add(bb)

    visit(targets["1"], set())


def generate(graphs, layouts, tags):
    """Run each choice of relevant discriminant with distinct payload origins."""
    check_loop(graphs["route"])
    check_loop(graphs["complete"])
    action = tagged("CommitBlock", tags["action"]["CommitBlock"], "body", "qc")
    recovery = tags["halt"]["PublicationRecoveryRequired"]
    kernel = "kernel"
    barrier = (kernel, "barrier")
    exec_ = (kernel, "exec")
    persist = (kernel, "persist")
    custody = (kernel, "custody")
    metrics = "metrics"
    now = (kernel, "now")
    q = "qc"
    job = ("job", "body", q)
    queued = ("arc", job)
    iter_ = "action iterator"
    next_ = f"<{ITER} as Iterator>::next"
    into = f"<{ARRAY} as IntoIterator>::into_iter"

    def run(name, args, leaves, exit="return", live_across_loop=()):
        return observe(graphs[name], args, layouts, leaves, exit, live_across_loop)

    # Check the original guarded call to hold with this exact sequence and action.
    tr, gated = run("gated", [action], {})
    require(tr == [] and type(gated) is bool, "gated result")
    for pending in (NONE, some("seq")):
        values = {
            ("field", "barrier", "pending"): pending,
            ("gated", action): (gated, "gated"),
            (f"{BARRIER}::hold", "barrier", "seq", action): (None, "hold"),
        }
        tr, result = run("admit", ["barrier", action], values)
        expected = ([], some(action)) if pending == NONE else (["gated", "hold"], NONE)
        require((tr, result) == expected, "CommitBlock pending-safety admission")

    def iterate(source, element):
        return {(into, source): (iter_, "iter"), (next_, iter_): (element, "next"), "drops": (iter_,)}

    # An earlier PersistSafety on this same vector raises the barrier even
    # when an older record with the same key had to be superseded first.
    record = tagged("PersistSafety", tags["action"]["PersistSafety"], "original record")
    tr, _ = run("persisting", ["barrier", "new seq"], {})
    require(tr == ["pending"], tr)

    def route_leaves(original, metrics_result, element):
        return {
            ("iroha_sumeragi::Core::control_work_context", (kernel, "core")): ("context", "context"),
            ("ExecSched::retain_control_context", exec_, "context"): (None, "retain"),
            (f"{OPT}::<sumeragi::metrics::InstanceMetrics>::as_mut", (kernel, "metrics")): (
                metrics_result,
                "metrics",
            ),
            ("sumeragi::metrics::InstanceMetrics::action", metrics, now, original): (None, "record"),
            (f"{KERNEL}::collect", kernel): (None, "collect"),
            **iterate("input batch", element),
        }

    for observe_metrics in (NONE, some(metrics)):
        for prior in (NONE, some("old seq")):
            leaves = {
                **route_leaves(record, observe_metrics, some(record)),
                (f"<Box<{RECORD}> as AsRef<{RECORD}>>::as_ref", "original record"): ("borrowed record", "borrow"),
                ("RecordLock::of", "borrowed record"): ("record lock", "lock"),
                ("SignedViews::of", "borrowed record"): ("signed views", "views"),
                ("BodyLedger::record_routed", custody, "new seq", prior, "record lock", "signed views"): (
                    None, "track"
                ),
                ("PersistQueue::push_record", persist, "original record"): (("new seq", prior), "push"),
                (f"{BARRIER}::superseded", barrier, "old seq", "new seq"): (None, "redirect"),
                (f"{BARRIER}::persisting", barrier, "new seq"): (None, "persisting"),
            }
            tr, _ = run("route", [kernel, "input batch"], leaves, "repeat")
            prefix = ["context", "retain", "iter", "next", "metrics"] + (
                [] if observe_metrics == NONE else ["record"]
            )
            redirects = [] if prior == NONE else ["redirect"]
            require(tr == prefix + ["borrow", "lock", "views", "push"] + redirects + ["persisting", "track"], tr)

    forwards = []
    for admitted in (NONE, some("admitted occurrence")):
        choices = set()
        for observe_metrics in (NONE, some(metrics)):
            for element in (NONE, some(action)):
                prefix = ["context", "retain", "iter", "next"]
                leaves = {
                    **route_leaves(action, observe_metrics, element),
                    (f"{BARRIER}::admit", barrier, action): (admitted, "admit"),
                    (f"{KERNEL}::effect", kernel, "admitted occurrence"): (None, "effect"),
                }
                tr, _ = run(
                    "route", [kernel, "input batch"], leaves, "return" if element == NONE else "repeat"
                )
                if element == NONE:
                    require(tr == prefix + ["collect"], tr)
                else:
                    prefix += ["metrics"] + ([] if observe_metrics == NONE else ["record"]) + ["admit"]
                    require(tr == prefix or tr == prefix + ["effect"], tr)
                    choices.add(tr != prefix)
        require(len(choices) == 1, "metrics changed routing")
        forwards.append(choices.pop())

    # Specialize the whole successful Persisted arm, including the loop's
    # empty exit and repeat edge. A raw completion sequence never substitutes
    # for the return value of PersistQueue::done.
    completion = tagged("Persisted", tags["completion"]["Persisted"], "reported seq", tagged("Ok", 0))
    for element in (NONE, some("released occurrence")):
        leaves = {
            ("PersistQueue::done", persist, "reported seq"): ("watermark", "done"),
            (f"{KERNEL}::acknowledge_dispatched_prepare", kernel, "reported seq", "watermark"): (None, "ack prepare"),
            (f"{BARRIER}::release", barrier, "watermark"): ("released batch", "release"),
            (f"{KERNEL}::release_bodies", kernel, "watermark"): (None, "release bodies"),
            (f"{KERNEL}::effect", kernel, "released occurrence"): (None, "effect"),
            (f"{KERNEL}::collect", kernel): (None, "collect"),
            **iterate("released batch", element),
        }
        tr, _ = run(
            "complete", [kernel, "now", completion], leaves, "return" if element == NONE else "repeat",
            live_across_loop=("watermark",),
        )
        tail = ["release bodies", "collect"] if element == NONE else ["effect"]
        require(tr == ["clock", "done", "ack prepare", "release", "iter", "next"] + tail, tr)

    failure = tagged(
        "Persisted", tags["completion"]["Persisted"], "reported seq", tagged("Err", 1, "original write")
    )
    for retry in (NONE, some(("old seq", "new seq"))):
        leaves = {
            ("PersistQueue::failed", persist, "reported seq", "original write", "now"): (retry, "failed"),
            (f"{BARRIER}::superseded", barrier, "old seq", "new seq"): (None, "redirect"),
            ("BodyLedger::superseded", custody, "old seq"): (None, "forget"),
            (f"{KERNEL}::collect", kernel): (None, "collect"),
        }
        tr, _ = run("complete", [kernel, "now", failure], leaves)
        redirects = [] if retry == NONE else ["redirect", "forget"]
        require(tr == ["clock", "failed"] + redirects + ["collect"], tr)

    # The field used by ExecSched::halted is precisely its own halt slot.
    tr, value = run("halted", ["exec"], {})
    require(tr == [] and value == ("exec", "halted"), "halted accessor")
    guards = {False: set(), True: set()}
    for halt in [NONE] + [some(tagged(h, i)) for h, i in tags["halt"].items()]:
        leaves = {
            ("ExecSched::halted", exec_): (halt, "halted"),
            ("ExecSched::commit", exec_, "body", q): (None, "commit"),
            "drops": (action,),
        }
        tr, _ = run("effect", [kernel, action], leaves)
        require(tr in (["halted"], ["halted", "commit"]), tr)
        guards[halt != NONE and halt[2][0][1] == recovery].add("commit" in tr)
    require(all(len(s) == 1 for s in guards.values()), "inconsistent non-recovery branch")
    append = []
    for halted in (False, True):
        leaves = {
            (f"{OPT}::<HaltReason>::is_some", ("exec", "halted")): (halted, "halted"),
            ("commit_queued", q): (None, "audit"),
            ("std::sync::Arc::<exec::Commit>::new", job): (queued, "arc"),
            (
                "std::collections::VecDeque::<std::sync::Arc<exec::Commit>>::push_back",
                ("exec", "commits"),
                queued,
            ): (None, "append"),
            "drops": ("body", q),
        }
        tr, _ = run("commit", ["exec", "body", q], leaves)
        require(tr in (["halted"], ["halted", "audit", "arc", "append"]), tr)
        append.append("append" in tr)

    def boolean(name, answers):
        no, yes = (str(v).lower() for v in answers)
        return f"def {name} : Bool → Bool\n  | false => {no}\n  | true => {yes}\n"

    return (
        "/-! Generated from production iroha_core MIR by sumeragi_commit_route_ir.py. -/\n"
        "namespace Sumeragi.CompiledCommitRoute\n\n"
        + boolean("forwards", forwards)
        + "\n"
        + boolean("releases", [False, True])
        + "\n"
        + boolean("callsCommit", [guards[False].pop(), guards[True].pop()])
        + "\n"
        + boolean("appends", append)
        + "\nend Sumeragi.CompiledCommitRoute\n"
    )


def program(path):
    graphs, layouts = read_items(path)
    tags = {
        "action": enum_tags(API, "Action"),
        "halt": enum_tags(API, "HaltReason"),
        "completion": enum_tags(DRIVER + "mod.rs", "Completion"),
    }
    return generate(graphs, layouts, tags)


def current_program(retained: Path | None) -> str:
    """Translate a retained node MIR emission, or compile one for this run."""
    if retained is not None:
        return program(retained)
    with tempfile.TemporaryDirectory(prefix="sumeragi-commit-route-") as temp:
        mir = Path(temp) / "node.mir"
        compile_library("iroha_core", mir)
        return program(mir)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    mode = parser.add_mutually_exclusive_group(required=True)
    mode.add_argument("--check", action="store_true")
    mode.add_argument("--refresh", action="store_true")
    parser.add_argument("--mir", type=Path,
                        help="iroha_core library MIR already emitted by sumeragi_reducer_mir.py --emit (default: compile)")
    args = parser.parse_args()
    current = current_program(args.mir)
    if args.refresh:
        OUTPUT.write_text(current, encoding="utf-8")
    elif not OUTPUT.is_file() or OUTPUT.read_text(encoding="utf-8") != current:
        raise SystemExit("production node MIR differs from CompiledCommitRouteProgram")
    else:
        print("Production node MIR matches CommitBlock admission, durable release and FIFO enqueue.")


if __name__ == "__main__":
    main()
