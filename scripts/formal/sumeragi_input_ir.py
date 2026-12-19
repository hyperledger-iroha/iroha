#!/usr/bin/env python3
"""Compile Kernel::next_input and Kernel::handle and translate their reachable MIR.

The isolated methods use opaque clock, FIFO, lock, applied-height, custody, reducer and routing interfaces. The
translator follows the compiler's actual continuations and moved values.
Requires Python 3.11+ and the pinned rustc. No Cargo target is created.
"""

from __future__ import annotations

import argparse
import re
import subprocess
import tempfile
import tomllib
from pathlib import Path

from isi_catalog import ROOT
from sumeragi_rust_source import _declaration, _source_code, match_rust_tokens, read_body

DRIVER = ROOT / "crates/iroha_core/src/sumeragi/driver/mod.rs"
OUTPUT = ROOT / "formal/lean/Sumeragi/InputProgram.lean"
REG = r"_\d+"
EDGE = r" -> \[return: bb(\d+), unwind unreachable\];"

# Keep the production method and its natural Option/Try control flow. The
# leaves are typed Rust calls. Their effects are supplied by InputMachine.
# Guard::drop is present so rustc emits both releases. None of this Rust is
# linked or executed, and no external FFI implementation is needed.
INTERFACES = """
type Millis = u64;
pub enum Event { Tick, Other(u64), Message { from: u64, msg: u64 } }
pub struct Core;
pub struct Local;
pub struct Ingress;
pub struct Guard<'a>(&'a mut Ingress);
pub struct Action(pub u64);
pub struct ExecSched;
pub trait Crypto {}
mod custody {
    use super::*;
    pub struct BodyLedger;
    unsafe extern "Rust" {
        pub safe fn admit(ledger: &mut BodyLedger, core: &Core, hasher: &dyn Crypto,
                     applied: u64, event: Event) -> Option<Event>;
    }
}
pub struct Kernel {
    now: Millis, core: Core, local: Local, ingress: Ingress,
    exec: ExecSched, custody: custody::BodyLedger, hasher: Box<dyn Crypto>,
}
unsafe extern "Rust" {
    fn reduce(c: &mut Core, now: Millis, event: Event) -> Vec<Action>;
    fn route_actions(k: &mut Kernel, actions: Vec<Action>);
    fn read_applied(exec: &ExecSched) -> u64;
    fn wakeup(c: &Core) -> Millis;
    fn pop_local(q: &mut Local) -> Option<Event>;
    fn pop_message(q: &mut Ingress) -> Option<(u64,u64)>;
}
impl Core {
    fn handle(&mut self, now: Millis, event: Event) -> Vec<Action> { unsafe { reduce(self,now,event) } }
}
impl Kernel { fn route(&mut self, actions: Vec<Action>) { unsafe { route_actions(self,actions) } } }
impl ExecSched { fn applied(&self) -> u64 { unsafe { read_applied(self) } } }
impl Core { fn next_wakeup(&self) -> Millis { unsafe { wakeup(self) } } }
impl Local { fn pop_front(&mut self) -> Option<Event> { unsafe { pop_local(self) } } }
impl Ingress { fn lock(&mut self) -> Guard<'_> { Guard(self) } }
impl Guard<'_> { fn pop(&mut self) -> Option<(u64,u64)> { unsafe { pop_message(self.0) } } }
impl Drop for Guard<'_> { fn drop(&mut self) {} }
"""


def use_leaves(tree: str, prefix: str = "") -> set[str]:
    """Read the production imports supplying names in the isolated method."""
    output = set()
    start = depth = 0
    for i, char in enumerate(tree + ","):
        if char == "{":
            depth += 1
        elif char == "}":
            depth -= 1
        elif char == "," and depth == 0:
            item = tree[start:i]
            start = i + 1
            if not item:
                continue
            if group := re.fullmatch(r"(\w+)::\{(.*)\}", item):
                output.update(use_leaves(group[2], prefix + group[1] + "::"))
            elif re.fullmatch(r"\w+(?:::\w+)*", item):
                output.add(prefix + item)
            else:
                raise ValueError(f"unsupported Rust use tree {item}")
    if depth:
        raise ValueError("unbalanced Rust use tree")
    return output


def check_interfaces(code: str, root: Path) -> None:
    for group, required in (
        ("std", {"std::collections::VecDeque", "std::sync::Arc"}),
        ("iroha_sumeragi", {"iroha_sumeragi::Core", "iroha_sumeragi::api::Event", "iroha_sumeragi::api::Action",
                            "iroha_sumeragi::types::Millis", "iroha_sumeragi::crypto::Crypto"}),
        ("self", {"self::ingress::Ingress", "self::exec::ExecSched"}),
    ):
        owner = _declaration(code, f"use {group}::{{", None, str(DRIVER))
        tree = code[owner.start():code.index(";", owner.end())].removeprefix("use")
        # Strip whitespace only after excluding aliases and path rebinding syntax.
        if re.search(r"\bas\b", tree) or not required <= use_leaves("".join(tree.split())):
            raise ValueError(f"unexpected {group} bindings for Kernel input")
    _declaration(code, "use parking_lot::Mutex;", None, str(DRIVER))
    _declaration(code, "pub fn route(&mut self, actions: Vec<Action>) {", "Kernel", str(DRIVER))
    _declaration(code, "pub mod custody;", None, str(DRIVER))
    _declaration(code, "pub mod exec;", None, str(DRIVER))
    signatures = (
        ("crates/iroha_sumeragi/src/types.rs", None, "pub type Millis = u64;"),
        ("crates/iroha_sumeragi/src/machine/mod.rs", "Core",
         "pub fn handle(&mut self, now: Millis, event: Event) -> Vec<Action> {"),
        ("crates/iroha_sumeragi/src/machine/timers.rs", "Core", "pub fn next_wakeup(&self) -> Millis {"),
        ("crates/iroha_core/src/sumeragi/driver/ingress.rs", "Ingress",
         "pub fn pop(&mut self) -> Option<(PublicKey, WireMessage)> {"),
        ("crates/iroha_core/src/sumeragi/driver/exec.rs", "ExecSched",
         "pub fn applied(&self) -> u64 {"),
        ("crates/iroha_core/src/sumeragi/driver/custody.rs", None,
         "pub fn admit(ledger: &mut BodyLedger, core: &Core, hasher: &dyn Crypto, "
         "applied: u64, event: Event,) -> Option<Event> {"),
    )
    for path, owner, signature in signatures:
        _declaration(_source_code((root / path).read_text(encoding="utf-8")), signature, owner, path)


def check_admission(executor: str, custody: str) -> None:
    """Pin the watermark, identity of accepted events and the non-body pass.

    Capacity accounting after the first match remains opaque. Select through
    the first complete statement, so inserting an earlier refusal fails too.
    """
    code = _source_code(custody)
    exec_path, custody_path = (str(DRIVER.with_name(p)) for p in ("exec.rs", "custody.rs"))
    applied = read_body(executor, _source_code(executor), "pub fn applied(", "ExecSched", exec_path)
    admit = read_body(custody, code, "pub fn admit(ledger: &mut BodyLedger,", None, custody_path)
    # The literal in the test-only attribute is masked for source discovery.
    # rustc checks that literal and the attribute itself below.
    head = _declaration(code, "#[cfg_attr(all(test, sumeragi_core_mutation = ), allow(dead_code))] "
                        "fn refuses(ledger: &mut BodyLedger,", None, custody_path)
    prefix = custody[head.start():code.index(";", head.end()) + 1] + "}"
    match_rust_tokens({"applied": applied, "admit": admit, "refuses": prefix}, {
        "applied": "pub fn applied(&self) -> u64 { self.applied }",
        "admit": """
            pub fn admit(ledger: &mut BodyLedger, core: &Core, hasher: &dyn Crypto,
                         applied: u64, event: Event,) -> Option<Event> {
                #[cfg(all(test, sumeragi_core_mutation = "HC821"))]
                let _ = (ledger, core, hasher, applied);
                #[cfg(not(all(test, sumeragi_core_mutation = "HC821")))]
                if refuses(ledger, core, hasher, applied, &event) {
                    ledger.refused = ledger.refused.saturating_add(1);
                    return None;
                }
                Some(event)
            }
        """,
        "refuses": """
            #[cfg_attr(all(test, sumeragi_core_mutation = "HC821"), allow(dead_code))]
            fn refuses(ledger: &mut BodyLedger, core: &Core, hasher: &dyn Crypto,
                       applied: u64, event: &Event,) -> bool {
                let (body, authored) = match event {
                    Event::BodyAvailable { block } => (block, false),
                    Event::PayloadAuthored { body, .. } => (body, true),
                    _ => return false,
                };
            }
        """,
    }, ROOT)


def method(name: str = "next_input") -> str:
    original = DRIVER.read_text(encoding="utf-8")
    code = _source_code(original)
    check_interfaces(code, ROOT)
    decl = _declaration(code, "pub struct Kernel {", None, str(DRIVER))
    fields = code[decl.end():code.index("}", decl.end())]
    for field, ty in (("core", "Core"), ("local", "VecDeque<Event>"),
                      ("ingress", "Arc<Mutex<Ingress>>"), ("now", "Millis"),
                      ("exec", "ExecSched"), ("custody", "custody::BodyLedger"), ("hasher", "Box<dyn Crypto>")):
        if len(re.findall(rf"(?:^|,)\s*{field}\s*:\s*{ty}\s*,", fields)) != 1:
            raise ValueError(f"unreviewed Kernel field {field}")
    declarations = {"next_input": "pub fn next_input(",
                    "handle": "pub fn handle(&mut self, now: Millis, event: Event)"}
    return read_body(original, code, declarations[name], "Kernel", str(DRIVER))


def compile_mir(body: str) -> str:
    expected = tomllib.loads((ROOT / "rust-toolchain.toml").read_text())["toolchain"]["channel"]
    compiler = subprocess.check_output(["rustc", "-vV"], cwd=ROOT, text=True)
    if f"release: {expected}" not in compiler.splitlines():
        raise ValueError(f"expected rustc {expected}")
    with tempfile.TemporaryDirectory(prefix="sumeragi-input-mir-") as directory:
        rust = Path(directory) / "selector.rs"
        mir = rust.with_suffix(".mir")
        rust.write_text(INTERFACES + "\nimpl Kernel {\n" + body + "\n}\n", encoding="utf-8")
        subprocess.run(["rustc", "--edition=2024", "--crate-type=lib", "--emit=mir", "-C",
                        "opt-level=0", "-C", "panic=abort", str(rust), "-o", str(mir)],
                       cwd=ROOT, check=True)
        return mir.read_text(encoding="utf-8")


def blocks_of(mir: str, name: str = "next_input") -> dict[str, list[str]]:
    signatures = {"next_input": "next_input(_1: &mut Kernel, _2: u64) -> Option<Event>",
                  "handle": "handle(_1: &mut Kernel, _2: u64, _3: Event) -> ()"}
    methods = re.findall(r"^fn <impl at [^\n]+>::" + re.escape(signatures[name])
                         + r" \{\n(.*?)^}", mir, re.M | re.S)
    if len(methods) != 1:
        raise ValueError("expected one compiled selector")
    _, start, text = methods[0].partition("    bb0: {")
    blocks = {}
    # Consume the entire block list. Ignore only rustc's debug scopes and
    # register declarations before bb0. Unknown executable lines fail closed.
    pattern = re.compile(r"\s*bb(\d+): \{\n((?:        [^\n]+\n)+)    \}")
    rest = (start + text).strip()
    while rest:
        block = pattern.match(rest)
        if not block or block[1] in blocks:
            raise ValueError("unexpected MIR block list")
        blocks[block[1]] = [s.strip() for s in block[2].splitlines()]
        rest = rest[block.end():].strip()
    if not blocks:
        raise ValueError("missing selector entry")
    return blocks


def scalar(rhs: str, env: dict[str, tuple]) -> tuple:
    def value(reg):
        return env[reg]

    if rhs in ("Event::Tick", "Option::<Event>::None"):
        return ("tick",) if rhs == "Event::Tick" else ("none",)
    for field, ref in ((1, "Core"), (2, "Local"), (3, "Ingress")):
        borrow = "&" if field == 1 else "&mut "
        if rhs == f"{borrow}((*_1).{field}: {ref})":
            return ("ref", ref)
    if m := re.fullmatch(rf"&mut ({REG})", rhs):
        if value(m[1]) == ("guard",):
            return ("ref", "Guard")
    if m := re.fullmatch(rf"(Le|Lt)\((?:move|copy) ({REG}), (?:move|copy) ({REG})\)", rhs):
        left, right = value(m[2]), value(m[3])
        if left[0] == right[0] == "word":
            return ("compare", m[1].lower(), left[1], right[1])
    if m := re.fullmatch(rf"discriminant\(({REG})\)", rhs):
        tag = value(m[1])[0]
        if tag in ("none", "some", "continue", "break"):
            return ("index", int(tag in ("some", "break")))
    if m := re.fullmatch(rf"Option::<Event>::Some\((?:move|copy) ({REG})\)", rhs):
        return ("some", value(m[1]))
    if m := re.fullmatch(rf"(?:move|copy) \(\(({REG}) as (Some|Continue)\)\.0: (?:Event|\(u64, u64\))\)", rhs):
        tagged = value(m[1])
        if tagged[0] == m[2].lower():
            return tagged[1]
    if m := re.fullmatch(rf"(?:move|copy) \(({REG})\.([01]): u64\)", rhs):
        pair = value(m[1])
        if pair[0] == "pair":
            return pair[1 + int(m[2])]
    if m := re.fullmatch(rf"Event::Message \{{ from: (?:move|copy) ({REG}), msg: (?:move|copy) ({REG}) \}}", rhs):
        a, b = value(m[1]), value(m[2])
        if a[0] == b[0] == "part":
            return ("message", a[1], b[1])
    raise ValueError(f"unsupported MIR value {rhs}")


def result(value: tuple) -> str:
    if value == ("none",):
        return "(.ret .absent)"
    if value[0] == "some":
        event = value[1]
        if event in (("tick",), ("local",)):
            return f"(.ret .{event[0]})"
        if event[0] == "message":
            return f"(.ret (.message .{event[1]} .{event[2]}))"
    raise ValueError(f"invalid selector return {value}")


def translate(mir: str) -> str:
    blocks = blocks_of(mir)
    reached = set()

    def visit(index: str, env: dict, prior: frozenset, locked: bool, calls: frozenset) -> str:
        if index in prior or index not in blocks:
            raise ValueError(f"cyclic or unresolved MIR edge to bb{index}")
        prior = prior | {index}
        reached.add(index)
        body = blocks[index]
        env = env.copy()
        effects = []
        for line in body[:-1]:
            if line == "((*_1).0: u64) = copy _2;":
                effects.append("sampleClock")
            elif m := re.fullmatch(rf"({REG}) = (.+);", line):
                env[m[1]] = scalar(m[2], env)
            else:
                raise ValueError(f"unsupported MIR statement {line}")

        def go(edge, state=None, guard=locked):
            return visit(edge, env if state is None else state, prior, guard, calls)

        line = body[-1]
        if line == "return;" and not locked:
            out = result(env["_0"])
        elif m := re.fullmatch(r"goto -> bb(\d+);", line):
            out = go(m[1])
        elif m := re.fullmatch(rf"drop\(({REG})\)" + EDGE, line):
            if not locked or env[m[1]] != ("guard",):
                raise ValueError("release of unheld ingress")
            out = f"(.unlock {go(m[2], guard=False)})"
        elif m := re.fullmatch(rf"switchInt\(move ({REG})\) -> \[(.+)\];", line):
            paths = {}
            for arm in m[2].split(", "):
                dest = re.fullmatch(r"(0|1|otherwise): bb(\d+)", arm)
                if not dest or dest[1] in paths:
                    raise ValueError(f"malformed MIR switch {arm}")
                paths[dest[1]] = dest[2]
            if "otherwise" not in paths:
                raise ValueError("nonexhaustive MIR switch")
            cond = env[m[1]]

            def at(i):
                return go(paths.get(str(i), paths["otherwise"]))

            if cond[0] == "compare":
                out = f"(.test .{cond[1]} .{cond[2]} .{cond[3]} {at(1)} {at(0)})"
            elif cond[0] == "index":
                out = at(cond[1])
            else:
                raise ValueError(f"bad MIR switch operand {cond}")
        elif m := re.fullmatch(rf"({REG}) = (.+)\((.*)\)" + EDGE, line):
            dest, name, argument, edge = m.groups()
            reg = re.fullmatch(rf"(?:move|copy) ({REG})", argument)
            arg = env[reg[1]] if reg else None
            # Registers keep the identity of the one item returned by each
            # producer. A second pop must never alias the earlier identity.
            if name in calls:
                raise ValueError(f"repeated call outside the selector fragment: {name}")
            calls = calls | {name}

            def bind(val, guard=locked):
                return go(edge, env | {dest: val}, guard)

            if name == "Core::next_wakeup" and arg == ("ref", "Core"):
                out = f"(.readWake {bind(('word', 'wake'))})"
            elif name == "Local::pop_front" and arg == ("ref", "Local"):
                out = f"(.pollLocal {bind(('none',))} {bind(('some', ('local',)))})"
            elif name == "Ingress::lock" and arg == ("ref", "Ingress") and not locked:
                out = f"(.lock {bind(('guard',), True)})"
            elif name == "Guard::<'_>::pop" and arg == ("ref", "Guard") and locked:
                pair = ("pair", ("part", "peer"), ("part", "payload"))
                out = f"(.pollIngress {bind(('none',))} {bind(('some', pair))})"
            elif name == "<Option<(u64, u64)> as Try>::branch" and arg and arg[0] in ("some", "none"):
                out = bind(("continue", arg[1]) if arg[0] == "some" else ("break",))
            elif name == "<Option<Event> as FromResidual<Option<Infallible>>>::from_residual" and argument == "const Option::<Infallible>::None":
                out = bind(("none",))
            else:
                raise ValueError(f"unsupported MIR call {line}")
        else:
            raise ValueError(f"unsupported MIR terminator {line}")
        for action in reversed(effects):
            out = f"(.{action} {out})"
        return out

    program = visit("0", {"_2": ("word", "sample")}, frozenset(), False, frozenset())
    for index in blocks.keys() - reached:
        if blocks[index] != ["unreachable;"]:
            raise ValueError(f"untranslated code in bb{index}")
    return program


def translate_handle(mir: str) -> str:
    """Follow both custody outcomes, retaining the admitted event and reducer result."""
    blocks = blocks_of(mir, "handle")
    reached = set()
    fields = {
        "&((*_1).4: ExecSched)": "exec",
        "&mut ((*_1).5: custody::BodyLedger)": "ledger",
        "&((*_1).1: Core)": "shared_core",
        "no_retag copy ((*_1).6: std::boxed::Box<dyn Crypto>)": "hasher_box",
        "&mut ((*_1).1: Core)": "mut_core",
    }

    def visit(index, bindings, prior, calls, pending=None):
        if index in prior or index not in blocks:
            raise ValueError(f"cyclic or unresolved handle edge to bb{index}")
        prior = prior | {index}
        reached.add(index)
        env = bindings.copy()
        body = blocks[index]
        # Test the result of admission immediately, without intervening effects.
        if pending is not None and (len(body) != 2 or not body[-1].startswith("switchInt(")):
            raise ValueError("unexpected effect before admission test")
        prefix = []
        for line in body[:-1]:
            if line == "((*_1).0: u64) = copy _2;":
                prefix.append("store")
                continue
            stmt = re.fullmatch(rf"({REG}) = (.+);", line)
            if not stmt or stmt[1] in env:
                raise ValueError(f"unsupported handle statement {line}")
            dest, rhs = stmt.groups()
            if rhs in fields:
                env[dest] = fields[rhs]
            elif (value := re.fullmatch(rf"copy \(({REG})\.0: std::ptr::Unique<dyn Crypto>\) "
                                        r"as \*const dyn Crypto \(BoxDerefTransmute\)", rhs)) and env[value[1]] == "hasher_box":
                env[dest] = "hasher_ptr"
            elif (value := re.fullmatch(rf"&\(\*({REG})\)", rhs)) and env[value[1]] == "hasher_ptr":
                env[dest] = "hasher"
            elif ((value := re.fullmatch(rf"discriminant\(({REG})\)", rhs))
                  and value[1] == pending and env[value[1]] in ("some", "none")):
                env[dest] = "present" if env[value[1]] == "some" else "absent"
            elif (value := re.fullmatch(rf"move \(\(({REG}) as Some\)\.0: Event\)", rhs)) and env[value[1]] == "some":
                env[dest] = "admitted"
            else:
                raise ValueError(f"unsupported handle value {rhs}")

        last = body[-1]
        if last == "return;":
            if "custody::admit" not in calls:
                raise ValueError("missing admission test")
            result = ".done"
        elif jump := re.fullmatch(r"goto -> bb(\d+);", last):
            result = visit(jump[1], env, prior, calls)
        elif switch := re.fullmatch(rf"switchInt\(move ({REG})\) -> \[1: bb(\d+), 0: bb(\d+), otherwise: bb(\d+)\];", last):
            tag = env[switch[1]]
            if pending is None or tag not in ("present", "absent") or blocks.get(switch[4]) != ["unreachable;"]:
                raise ValueError("invalid handle Option switch")
            if blocks.get(switch[3]) != ["return;"]:
                raise ValueError("custody refusal must return immediately")
            reached.add(switch[4])
            result = visit(switch[2] if tag == "present" else switch[3], env, prior, calls)
        else:
            invoke = re.fullmatch(rf"({REG}) = ([\w:]+)\(([^()]*)\)" + EDGE, last)
            if not invoke or invoke[1] in env:
                raise ValueError(f"unsupported handle call {last}")
            dest, name, arguments, edge = invoke.groups()
            args = []
            for argument in arguments.split(", "):
                reg = re.fullmatch(rf"(?:move|copy) ({REG})", argument)
                if not reg:
                    raise ValueError(f"unexpected handle argument {argument}")
                args.append(env[reg[1]])
            if name in calls:
                raise ValueError(f"repeated handle call {name}")

            def resume(value):
                return visit(edge, env | {dest: value}, prior, calls | {name},
                             dest if name == "custody::admit" else None)

            if name == "ExecSched::applied" and args == ["exec"]:
                result = f"(.readApplied {resume('applied')})"
            elif name == "custody::admit" and args == ["ledger", "shared_core", "hasher", "applied", "event"]:
                result = f"(.admit {resume('some')} {resume('none')})"
            elif name == "Core::handle" and args == ["mut_core", "sample", "admitted"]:
                result = f"(.reduce {resume('actions')})"
            elif name == "Kernel::route" and args == ["kernel", "actions"]:
                result = f"(.route {resume('unit')})"
            else:
                raise ValueError(f"unexpected handle operands {name} {args}")
        for op in reversed(prefix):
            result = f"(.{op} {result})"
        return result

    program = visit("0", {"_1": "kernel", "_2": "sample", "_3": "event"}, frozenset(), frozenset())
    if blocks.keys() != reached:
        raise ValueError("untranslated handle block")
    return program


def generate() -> str:
    check_admission(DRIVER.with_name("exec.rs").read_text(encoding="utf-8"),
                    DRIVER.with_name("custody.rs").read_text(encoding="utf-8"))
    mir = compile_mir(method() + "\n" + method("handle"))
    tree = translate(mir)
    handle = translate_handle(mir)
    return ("import Sumeragi.InputMachine\n\n"
            "/-! Generated from the pinned rustc MIR by scripts/formal/sumeragi_input_ir.py. -/\n"
            "namespace Sumeragi.InputMachine\n\ndef program : Code :=\n  "
            + tree + "\n\ndef handleProgram : HandleCode := " + handle + "\n\nend Sumeragi.InputMachine\n")


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__)
    modes = parser.add_mutually_exclusive_group(required=True)
    modes.add_argument("--check", action="store_true")
    modes.add_argument("--write", action="store_true")
    args = parser.parse_args()
    try:
        compiled = generate()
    except (ValueError, KeyError) as error:
        raise SystemExit(f"Unsupported Rust selector: {error}") from error
    if args.write:
        OUTPUT.write_text(compiled, encoding="utf-8")
    elif compiled != OUTPUT.read_text(encoding="utf-8"):
        raise SystemExit("Compiled driver methods differ from InputProgram.lean")
    else:
        print("Compiled Kernel::next_input and Kernel::handle match the Lean programs.")


if __name__ == "__main__":
    main()
