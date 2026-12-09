"""Translate the pinned MIR of Core::handle, finish_call and halt on normal returns.

Specialize the acyclic CFG by event discriminant and observed halt predicates.
Retain the observations in the trace so moving a read across a handler changes
the program. Owned Rust payloads and the called handlers form the boundary.
"""

import re
from pathlib import Path

from rust_text import mask_rust_comments
from sumeragi_reducer_mir import blocks, fields, method

ROOT = Path(__file__).resolve().parents[2]
OWNER = "crates/iroha_sumeragi/src/machine/mod.rs"
OUTPUT = ROOT / "formal/lean/Sumeragi/CompiledDispatchProgram.lean"
# Only these call boundaries have an interpretation. Every other call fails closed.
CALLS = {
    "timers::<impl Core>::on_tick": "tick",
    "intake::<impl Core>::on_message": "message",
    "propose::<impl Core>::on_payload_built": "payloadBuilt",
    "propose::<impl Core>::on_payload_authored": "payloadAuthored",
    "propose::<impl Core>::on_proposal_admission_recovered": "proposalAdmissionRecovered",
    "propose::<impl Core>::on_control_witness_built": "controlWitnessBuilt",
    "control::<impl Core>::on_application_control_built": "applicationControlBuilt",
    "propose::<impl Core>::on_payload_ready": "payloadReady",
    "proposal::<impl Core>::on_executed": "executed",
    "machine::sync::<impl Core>::on_body": "bodyAvailable",
    "machine::sync::<impl Core>::on_manifest_rejected": "manifestRejected",
    "round::<impl Core>::on_block_applied": "blockApplied",
}
FINISH = {
    "machine::sync::<impl Core>::process_sync_buffer": "processSync",
    "machine::sync::<impl Core>::maybe_request_sync": "requestSync",
    "intake::<impl Core>::request_proposal": "requestProposal",
    "control::<impl Core>::drive_application_control": "driveControl",
}
FIELD_NAMES = {
    "Tick": "", "Message": "from msg", "PayloadBuilt": "req payload",
    "PayloadAuthored": "req body", "ProposalAdmissionRecovered": "req admission",
    "SigningFailed": "kind height view error", "ControlWitnessBuilt": "req context witness",
    "ApplicationControlBuilt": "message", "PayloadReady": "req", "Executed": "block_hash req outcome",
    "BodyAvailable": "block", "ManifestRejected": "manifest", "BlockApplied": "height block_hash header config",
    "PublicationRecoveryRequired": "height", "ApplyDiverged": "height block_hash local_result",
    "Work": "pending",
}
REG = r"_\d+"
CALL = re.compile(r"(_\d+) = (.+?)\((.*)\) -> \[return: (bb\d+), unwind(?:: bb\d+| continue)\];")
BRANCH = re.compile(r"switchInt\((?:move|copy) (_\d+)\) -> \[(.+)\];")


def require(ok, detail):
    if not ok:
        raise ValueError(f"unsupported reducer MIR: {detail}")


def tags(source):
    """Only implicit discriminants and ordinary unconditional named fields are supported."""
    code = mask_rust_comments(source)
    match = re.search(r"\bpub enum Event\s*\{([^#]*?)\n\}", code)
    require(match, "expected unconditional Event variants")
    body = match[1].strip()
    result = []
    while body:
        row = re.match(r"(\w+)\s*(?:\{([^{}]+)\})?\s*,", body)
        require(row, body[:80])
        name, members = row.groups()
        rest = (members or "").strip()
        names = []
        while rest:
            field = re.match(r"(\w+)\s*:\s*[\w:<>\s]+\s*,", rest)
            require(field, rest)
            names.append(field[1])
            rest = rest[field.end():].strip()
        require(name in FIELD_NAMES and FIELD_NAMES[name].split() == names, (name, names))
        result.append(name)
        body = body[row.end():].strip()
    require(len(result) == len(set(result)) and set(result) == set(FIELD_NAMES), result)
    return result


def jump(line, values):
    m = BRANCH.fullmatch(line)
    if not m:
        dest = re.fullmatch(r"goto -> (bb\d+);", line)
        return dest[1] if dest else None
    value = read_operand(m[1], values)
    require(isinstance(value, int), line)
    arms = {}
    for row in m[2].split(", "):
        key, dest = row.split(": ")
        require((key.isdecimal() or key == "otherwise") and key not in arms and
                re.fullmatch(r"bb\d+", dest), line)
        arms[key] = dest
    require("otherwise" in arms, line)
    return arms.get(str(int(value)), arms["otherwise"])


def read_operand(s, values):
    m = re.fullmatch(r"(?:copy |move |&mut |&)?(_\d+)", s)
    require(m and m[1] in values, s)
    return values[m[1]]


def check_event_switch(graph, variant_count):
    """Require the non-halted switch to cover precisely the supported discriminants."""
    switches = []
    for block in graph.values():
        for index, line in enumerate(block):
            read = re.fullmatch(r"(_\d+) = discriminant\(_3\);", line)
            if read:
                require(index + 2 == len(block), line)
                switch = BRANCH.fullmatch(block[index + 1])
                require(switch and switch[1] == read[1], line)
                switches.append(switch)
    require(len(switches) == 1, "expected one normal event switch")
    switch = switches[0]
    targets = dict(row.split(": ") for row in switch[2].split(", "))
    expected = {str(i) for i in range(variant_count)} | {"otherwise"}
    require(set(targets) == expected, "event discriminants differ from Event")
    require(graph.get(targets["otherwise"]) == ["unreachable;"], "reachable unknown event")


def list_arg(value):
    require(isinstance(value, tuple) and value[0] == "field", value)
    return str(value[1])


def header_check(line, values):
    # A Box moved out of a valid Rust event is aligned, non-null and owns its header.
    # Assertions are success edges only, like all normal call/drop edges in this projection.
    assertion = re.fullmatch(r'assert\(copy (_\d+), "(misaligned pointer dereference:[^"]+|null pointer dereference occurred)"(.*?)\) -> \[success: (bb\d+), unwind unreachable\];', line)
    if assertion:
        if assertion[2].startswith("misaligned"):
            require(assertion[2] == "misaligned pointer dereference: address must be a multiple of {} but is {}" and
                    values[assertion[1]] == "aligned" and re.fullmatch(
                        r", const <message::BlockHeader as std::mem::SizedTypeProperties>::ALIGN, copy _\d+", assertion[3]) and
                    values[assertion[3].split()[-1]] == "address", line)
        else:
            require(assertion[3] == "" and values[assertion[1]] == "validPointer", line)
        return assertion[4]
    return None


def apply_call(match, values, reads, ops, tag):
    line = match[0]
    dst, name, args, target = match.groups()
    actual = [read_operand(x, values) for x in args.split(", ")]
    values[dst] = "unit"
    if name == "<u64 as Ord>::max":
        require(sorted(actual) == ["clock", "incomingTime"], line)
        values[dst] = "maximum"
    elif name in ("std::option::Option::<HaltReason>::is_some", "std::option::Option::<HaltReason>::is_none"):
        require(actual == ["halted"], line)
        sample = next(reads, None)
        require(sample is not None, "unmodelled halt-state read")
        values[dst] = int(sample if name.endswith("is_some") else not sample)
        ops.append(".observe")
    elif name == "std::mem::take::<std::vec::Vec<Action>>":
        require(actual == ["out"], line)
        ops.append(".take")
        values[dst] = "taken"
    elif name in CALLS:
        require(actual[0] == "self", line)
        ops.append(f".invoke .{CALLS[name]} [{', '.join(map(list_arg, actual[1:]))}]")
    elif name in FINISH:
        require(actual == ["self"], line)
        ops.append("." + FINISH[name])
    elif name == "Core::halt":
        require(actual[0] == "self" and len(actual) == 2 and actual[1][0] == "haltReason", line)
        ops.append(f".reject .{actual[1][1]} {list_arg(actual[1][2])}")
    elif name == "Core::local_fault":
        require(actual[0] == "self" and len(actual) == 2 and actual[1][0] == "signingFault", line)
        ops.append(f".invoke .signingFailed [{', '.join(map(list_arg, actual[1][1:]))}]")
    elif name == "intake::<impl Core>::serve_only":
        require(actual == ["self", "event"], line)
        ops.append(".serve")
    elif name == "Core::finish_call":
        require(actual == ["self"], line)
        ops.append(".finish")
    elif name == "Core::sample_load":
        require(actual == ["self"], line)
        ops.append(".sampleLoad")
    elif name == "std::vec::Vec::<Action>::push":
        require(actual == ["out", "haltAction"], line)
        ops.append(".publishHalt")
    elif name == "<Box<BlockHeader> as Drop>::drop":
        require(tag == "BlockApplied" and actual == [("field", 2)], line)
    else:
        raise ValueError(f"unsupported reducer call {name}")
    return target


def assign(line, values, ops, now, halted, out, tag, discriminant, work):
    lhs, delimiter, rhs = line.removesuffix(";").partition(" = ")
    require(delimiter and line.endswith(";"), line)
    if lhs in (now, halted):
        arg = read_operand(rhs, values)
        require((lhs, arg) in [(now, "maximum"), (halted, "someReason")], line)
        ops.append(".clock" if lhs == now else ".saveReason")
        return
    if lhs == work:
        # `Event::Work { pending } => self.work = pending`: the only write of the work report.
        arg = read_operand(rhs, values)
        require(tag == "Work" and arg == ("field", 0), line)
        ops.append(".setWork 0")
        return
    require(re.fullmatch(REG, lhs), line)
    if rhs in ("const true", "const false"):
        result = int(rhs == "const true")
    elif rhs in ("copy "+now, "&"+halted, "&mut "+out):
        result = {("copy "+now): "clock", ("&"+halted): "halted", ("&mut "+out): "out"}[rhs]
    elif rhs == "discriminant(_3)":
        require(values.get("_3") == "event", line)
        result = discriminant
    elif m := re.fullmatch(r"(?:copy|move) \(\(_3 as (\w+)\)\.(\d+): .+\)", rhs):
        index = int(m[2])
        require(values.get("_3") == "event" and m[1] == tag and index < len(FIELD_NAMES[tag].split()), line)
        result = ("field", index)
    elif m := re.fullmatch(r"HaltReason::(ApplyDiverged|PublicationRecoveryRequired) \{ height: (.+) \}", rhs):
        result = ("haltReason", "diverged" if m[1] == "ApplyDiverged" else "recovery", read_operand(m[2], values))
    elif m := re.fullmatch(r"LocalFault::SigningFailed \{ kind: (.+), height: (.+), view: (.+), error: (.+) \}", rhs):
        result = ("signingFault", *(read_operand(x, values) for x in m.groups()))
    elif m := re.fullmatch(r"(std::option::Option::<HaltReason>::Some|Action::Halt)\((.+)\)", rhs):
        require(read_operand(m[2], values) == "reason", line)
        result = "someReason" if m[1].endswith("::Some") else "haltAction"
    elif m := re.fullmatch(r"copy \((_\d+)\.0: std::ptr::Unique<message::BlockHeader>\) as \*const message::BlockHeader \(BoxDerefTransmute\)", rhs):
        require(tag == "BlockApplied" and values[m[1]] == ("field", 2), line)
        result = "headerPtr"
    elif m := re.fullmatch(r"move \(\*(_\d+)\)", rhs):
        require(values[m[1]] == "headerPtr", line)
        result = ("field", 2)
    elif m := re.fullmatch(r"copy (_\d+) as (\*const \(\) \(PtrToPtr\)|usize \(Transmute\))", rhs):
        prev, new = ("headerPtr", "erasedPtr") if m[2].startswith("*") else ("erasedPtr", "address")
        require(values[m[1]] == prev, line)
        result = new
    elif m := re.fullmatch(r"(Sub|BitAnd|Ne|Eq|Not)\((.+)\)", rhs):
        constants = {"const <message::BlockHeader as std::mem::SizedTypeProperties>::ALIGN": "alignment",
                     "const <message::BlockHeader as std::mem::SizedTypeProperties>::SIZE": "size",
                     "const 0_usize": "zero", "const 1_usize": "one"}
        args = [constants[x] if x in constants else read_operand(x, values) for x in m[2].split(", ")]
        rules = {("Sub", "alignment", "one"): "mask", ("BitAnd", "address", "mask"): "misalignment",
                 ("Eq", "misalignment", "zero"): "aligned", ("Ne", "size", "zero"): "nonempty",
                 ("Eq", "address", "zero"): "null", ("BitAnd", "null", "nonempty"): "invalidPointer",
                 ("Not", "invalidPointer"): "validPointer"}
        key = (m[1], *args)
        require(tag == "BlockApplied" and key in rules, line)
        result = rules[key]
    else:
        result = read_operand(rhs, values)
    values[lhs] = result


def trace(graph, layout, mode, tag, discriminant, guards):
    """Symbolically follow one normal path. Only known local moves, calls and drop glue are erased."""
    now = f"((*_1).{layout['now']}: u64)"
    halted = f"((*_1).{layout['halted']}: std::option::Option<api::HaltReason>)"
    out = f"((*_1).{layout['out']}: std::vec::Vec<api::Action>)"
    work = f"((*_1).{layout['work']}: bool)"
    values = {"_1": "self"}
    if mode == "handle":
        values.update({"_2": "incomingTime", "_3": "event"})
    elif mode == "halt":
        values["_2"] = "reason"
    reads = iter(guards)
    pc = "bb0"
    visited = set()
    ops = []
    while True:
        require(pc in graph and pc not in visited, pc)
        visited.add(pc)
        insns = graph[pc]
        target = None
        for position, line in enumerate(insns):
            require(target is None, line)
            if line == "return;":
                require(position == len(insns) - 1, line)
                if mode == "handle":
                    require(values.get("_0") == "taken", "wrong return value")
                return ops
            target = jump(line, values)
            if target:
                continue
            target = header_check(line, values)
            if target:
                continue
            drop = re.fullmatch(r"drop\((_\d+)\) -> \[return: (bb\d+), unwind: bb\d+\];", line)
            if drop:
                list_arg(values[drop[1]])
                target = drop[2]
                continue
            call = CALL.fullmatch(line)
            if call:
                target = apply_call(call, values, reads, ops, tag)
                continue
            assign(line, values, ops, now, halted, out, tag, discriminant, work)
        require(target, f"unterminated {pc}")
        pc = target


def table(name, arms):
    return f"def {name} " + "\n".join(arms) + "\n"


def generate(mir):
    layout = fields(mir, "Core")
    variants = tags((ROOT / "crates/iroha_sumeragi/src/api.rs").read_text())

    def graph(name, sig):
        return blocks(method(mir, OWNER, name, sig))

    handle = graph("handle", "(_1: &mut Core, _2: u64, _3: Event) -> std::vec::Vec<Action>")
    check_event_switch(handle, len(variants))
    finish = graph("finish_call", "(_1: &mut Core) -> ()")
    halt = graph("halt", "(_1: &mut Core, _2: HaltReason) -> ()")

    def show(ops):
        return "[" + ", ".join(ops) + "]"

    def name(tag):
        return tag[0].lower() + tag[1:]

    def boolean(b):
        return str(b).lower()

    rows = [": EventTag → Bool → List Op"]
    for stopped in (False, True):
        cases = [trace(handle, layout, "handle", t, i, [stopped]) for i, t in enumerate(variants)]
        if all(xs == cases[0] for xs in cases):
            rows.append(f"  | _, {boolean(stopped)} => {show(cases[0])}")
        else:
            rows.extend(f"  | .{name(t)}, {boolean(stopped)} => {show(xs)}" for t, xs in zip(variants, cases))
    post = [": Bool → Bool → List Maintenance"]
    for h in (False, True):
        for after_sync in (False, True):
            post.append(f"  | {boolean(h)}, {boolean(after_sync)} => "+
                        show(trace(finish, layout, "finish", "", 0, [h, after_sync])))
    stopped = [": Bool → List HaltOp"]
    for h in (False, True):
        stopped.append(f"  | {boolean(h)} => "+show(trace(halt, layout, "halt", "", 0, [h])))
    header = ("import Sumeragi.DispatchSemantics\n\n"
              "/-! Normal control paths from the pinned production Core MIR. -/\n"
              "namespace Sumeragi.CompiledDispatch\n")
    return "\n".join([header, table("handle", rows), table("finish", post),
                      table("halt", stopped), "end Sumeragi.CompiledDispatch\n"])
