"""Project the normal return of the pinned deploy verifier to Lean byte operations.

Use --rlib on the deploy build of e3ab3bf1dc1a, --bitcode on the archived
codegen unit or --ir on its retained excerpt. Run Lean on the emitted file.
The default projection runs from the inner return to ret void. With --pool,
project the nested allocation guard and the arguments to the Norito scope.
"""

from argparse import ArgumentParser
from hashlib import sha256
from pathlib import Path
import re
import subprocess

UNIT = "fastpq_prover-138002cb6cbbd1fe.fastpq_prover.c9dae1c9ba600e0a-cgu.06.rcgu.o"
ARCHIVE = "cdeb4c7e7e1a07f3fa72d95cc77be55abd34545e9cd8877cc4e0cb1a134939b3"
BITCODE = "564c19539db655413f07358a343c5aa7589b039eb399c19bf8324379d6f03638"
EXCERPT = "45d406f88ef62f9bc07fe99c8a670030fdd5f8330e06d4284c0a59cc016e47d4"
CALLEE = "_RNvNtNtNtNtCshkt6DMuYGDK_13fastpq_prover7backend23compact_model_statement18candidate_artifact16execution_effect6verify"
BACKEND = "crates/fastpq_prover/src/backend/offline_compact"
SOURCES = {
    "crates/iroha_core/src/fastpq/lane.rs": "fc41cf9253959c22b0fe563bf44ea6a51d5a7cce0a7f2f9a011be170ca0d767f",
    BACKEND + ".rs": "ff7d799d932adca445fe9dbaecab3a337aaff9746af68651d9b0a7003897d433",
    BACKEND + "/execution_effect.rs": "cc6a856ddf11ad21cf391db61904b28d986319ce93812af7c22dcacb3a57ef76",
}


POOL_UNIT = UNIT.replace("cgu.06.", "cgu.13.")
POOL_BITCODE = "18914ab0caf25ecdc45252dfaac02881cd6f0de375fdd6340206a6999c2dabae"
POOL_EXCERPT = "f373dc3d4c6c64389b8cfb1677a9276153cec1407a7535963bf6eecb3e452803"
POOL_SOURCES = {
    "crates/fastpq_prover/src/backend/compact_artifact/execution_effect.rs":
        "77c147a8e685821aceea3479d3aa1fc935ab84f5f2e3a8034d5f7c2ed776fe50",
    "crates/iroha_allocation/src/lib.rs":
        "c86b8cbe419dc37a2121bb0d31ea393e196cc9773bf53f0d53e3f8a9d52e8c5c",
}


def check(ok, message):
    if not ok:
        raise ValueError(message)


def disassemble(path, archive, pool=False):
    data = path.read_bytes()
    if archive:
        check(sha256(data).hexdigest() == ARCHIVE, "different deploy archive")
        data = subprocess.check_output(["llvm-ar", "p", str(path), POOL_UNIT if pool else UNIT])
    check(sha256(data).hexdigest() == (POOL_BITCODE if pool else BITCODE), "different codegen unit")
    return subprocess.run(["llvm-dis", "-o", "-", "-"], input=data,
                          stdout=subprocess.PIPE, check=True).stdout.decode()


def extract(text):
    found = re.findall(r"^define [^\n]*verify_quantity_ordinary_artifact[^\n]*\n[\s\S]*?^}", text, re.M)
    check(len(found) == 1, "expected one ordinary verifier")
    lines = [s for s in text.splitlines() if s.startswith((
        "source_filename =", "target datalayout =", "target triple =",
        "declare void @llvm.lifetime.start.p0(", "declare void @llvm.lifetime.end.p0(",
        "declare void @llvm.memcpy.p0.p0.i64(", "declare hidden void @" + CALLEE + "(",
        "attributes #1 =", "attributes #16 =", "!395 =", "!412 =", "!5371 =",
    ))]
    lines.insert(3, found[0])
    excerpt = "\n".join(lines) + "\n"
    check(sha256(excerpt.encode()).hexdigest() == EXCERPT, "different LLVM excerpt")
    return found[0]


def translate(body):
    """Resolve constant GEPs and recover the SSA branch graph and byte moves."""
    head, *lines = [s.split(";")[0].strip() for s in body.splitlines() if s.strip()]
    check("sret([472 x i8])" in head and re.findall(r"%\d+", head) == list("%" + str(i) for i in range(7)),
          "outer result or argument list")
    check(lines[:4] == [
        "%8 = alloca [102 x i8], align 2", "%9 = alloca [102 x i8], align 2",
        "%10 = alloca [472 x i8], align 8", "call void @llvm.lifetime.start.p0(ptr nonnull %10)",
    ], "entry allocations")
    call = lines[4]
    check(call.startswith("call void @" + CALLEE + "(") and "sret([472 x i8])" in call
          and re.findall(r"%\d+", call) == ["%10", "%1", "%2", "%3", "%4", "%5", "%6"],
          "inner call operands")
    check(lines[-1] == "}", "unterminated function")
    pointers = {slot: (slot, 0) for slot in (0, 8, 9, 10)}
    limits = {0: 472, 8: 102, 9: 102, 10: 472}
    tests, edges, paths = {}, {}, {7: []}
    block = 7

    def address(p, n):
        check(p in pointers, f"unknown pointer %{p}")
        slot, off = pointers[p]
        check(0 <= off and off + n <= limits[slot], f"range outside %{slot}")
        return f"{slot} {off}"

    for line in lines[5:-1]:
        if m := re.fullmatch(r"(\d+):", line):
            check(block in edges, "unterminated block")
            block = int(m[1])
            check(block not in paths, "duplicate block")
            paths[block] = []
            continue
        check(block not in edges, "instruction after terminator")
        ops = paths[block]
        if m := re.fullmatch(r"%(\d+) = getelementptr inbounds nuw i8, ptr %(\d+), i64 (\d+)", line):
            to, base, delta = map(int, m.groups())
            address(base, delta)
            slot, start = pointers[base]
            pointers[to] = slot, start + delta
        elif m := re.fullmatch(r"%(\d+) = load i(16|64), ptr %(\d+), align 8(?:, !range !412, !noundef !395)?", line):
            reg, bits, src = map(int, m.groups())
            size = bits // 8
            ops.append(f".move {reg} 0 {address(src, size)} {size}")
            limits[reg] = size
        elif m := re.fullmatch(r"store i(16|64) (-1|%\d+), ptr %(\d+), align 8", line):
            size = int(m[1]) // 8
            dst = address(int(m[3]), size)
            if m[2] == "-1":
                ops.append(f".minus {dst} {size}")
            else:
                reg = int(m[2][1:])
                check(limits.get(reg) == size, "wrong store width")
                ops.append(f".move {dst} {reg} 0 {size}")
        elif m := re.fullmatch(r"call void @llvm\.memcpy\.p0\.p0\.i64\(ptr noundef nonnull align [28] dereferenceable\((\d+)\) %(\d+), ptr noundef nonnull align [28] dereferenceable\((\d+)\) %(\d+), i64 (\d+), i1 false\)", line):
            dlen, to, slen, src, size = map(int, m.groups())
            check(size == dlen == slen, "copy length mismatch")
            ops.append(f".move {address(to, size)} {address(src, size)} {size}")
        elif m := re.fullmatch(r"call void @llvm\.lifetime\.(start|end)\.p0\(ptr nonnull %(\d+)\)", line):
            ops.append(f".clear {m[2]}")
        elif m := re.fullmatch(r"%(\d+) = icmp eq i(16|64) %(\d+), -1", line):
            reg, bits, src = map(int, m.groups())
            check(limits.get(src) == bits // 8, "wrong comparison width")
            tests[reg] = src, bits // 8
        elif m := re.fullmatch(r"br i1 %(\d+), label %(\d+), label %(\d+)", line):
            reg, yes, no = map(int, m.groups())
            check(reg in tests, "unknown branch condition")
            edges[block] = (*tests[reg], yes, no)
        elif m := re.fullmatch(r"br label %(\d+)", line):
            edges[block] = (int(m[1]),)
        elif line == "ret void":
            edges[block] = ()
        else:
            raise ValueError(f"unsupported instruction {line}")
    check(set(paths) == set(edges) and not paths[33], "incomplete control flow")
    return paths, edges


def lean(paths, edges):
    """Emit the complete branch tree. Lean must agree by definitional equality."""
    visited = set()

    def tree(b, trace):
        check(b not in trace and b in paths, "loop or missing successor")
        trace = [*trace, b]
        visited.add(b)
        ops = ", ".join(paths[b])
        edge = edges[b]
        if not edge:
            check(b == 33 and not ops, "unexpected return")
            return f"({trace}, m)"
        statement = f"let m := exec m [{ops}]; "
        if len(edge) == 1:
            return statement + tree(edge[0], trace)
        src, width, yes, no = edge
        return (statement + f"if ones (m {src}) 0 {width} then ({tree(yes, trace)}) "
                + f"else ({tree(no, trace)})")

    term = tree(7, [])
    check(visited == set(paths), "unreachable block")
    return ("import FastpqDeployResult\nopen Fastpq.Security.DeployResult\n"
            "set_option maxRecDepth 8192\n"
            "theorem deploy_return_projection (old inner : Image) :\n"
            "    run old inner = (let m := initial old inner; " + term + ") := by rfl\n"
            "#print axioms deploy_return_projection\n")


def extract_pool(text):
    """Match the inner definition to the actual target called by the outer unit."""
    found = re.findall(r"^define hidden void @" + CALLEE + r"\([^\n]*\n[\s\S]*?^}", text, re.M)
    check(len(found) == 1, "expected one inner verifier")
    calls = re.findall(r"call void @(_R\w+)\(", found[0])
    check(len(calls) == 1 and "with_decode_limits_scope" in calls[0], "unexpected nested call")
    lines = [s for s in text.splitlines() if s.startswith((
        "source_filename =", "target datalayout =", "target triple =",
        "declare void @llvm.lifetime.start.p0(", "declare void @llvm.lifetime.end.p0(",
        "declare void @llvm.memcpy.p0.p0.i64(", "declare hidden void @" + calls[0] + "(",
        "attributes #3 =", "attributes #16 =", "!439 =", "!849 =", "!3817 =",
    ))]
    lines.insert(3, found[0])
    check(sha256(("\n".join(lines) + "\n").encode()).hexdigest() == POOL_EXCERPT,
          "different pool excerpt")
    return found[0]


def pool_projection(body):
    """Read the pointer walk, branch, local copies and seven capture stores."""
    lines = [line.strip() for line in body.splitlines() if line.strip()]
    check(len(lines) == 43, "unexpected pool control flow")
    ops, setup, stores = [], [], []
    offsets = {8: 0}
    for line in lines:
        if m := re.fullmatch(r"%(\d+) = load ptr, ptr %(\d+), align 8, .*", line):
            op = f".read {m[1]} {m[2]}"
            (ops if int(m[1]) < 16 else setup).append(op)
        if m := re.fullmatch(r"%(\d+) = getelementptr inbounds nuw i8, ptr %(\d+), i64 (\d+)", line):
            dst, src, offset = map(int, m.groups())
            if src == 8:
                offsets[dst] = offset
            elif src != 0:
                op = f".offset {dst} {src} {offset}"
                (ops if dst < 16 else setup).append(op)
        if m := re.fullmatch(r"store (?:ptr|i64) %(\d+), ptr %(\d+), align 8", line):
            stores.append(f"({offsets[int(m[2])]}, {m[1]})")
    check(len(ops) == 6 and len(setup) == 3 and len(stores) == 7, "incomplete pool access")
    check(lines[9:11] == ["%16 = icmp eq ptr %14, %15", "br i1 %16, label %19, label %17"],
          "pool identity branch")
    check(lines[12:16] == ["%18 = getelementptr inbounds nuw i8, ptr %0, i64 8",
                           "store i16 8, ptr %18, align 8", "store i64 -1, ptr %0, align 8",
                           "br label %29"], "wrong foreign-pool return")
    check("dereferenceable(40) %20, i64 40, i1 false)" in body and
          "dereferenceable(40) %9, ptr" in body and "dereferenceable(56) %8)" in body,
          "wrong scope arguments")
    return ("import FastpqDeployPool\nopen Fastpq.Security.DeployPool\n"
            "theorem deploy_pool_projection :\n"
            f"    reads = [{', '.join(ops)}] ∧\n"
            f"    setup = [{', '.join(setup)}] ∧\n"
            f"    stores = [{', '.join(stores)}] ∧\n"
            "    (∀ m a, same m a ↔ regs m a 14 = regs m a 15) ∧\n"
            "    (∀ i, denied i = if i < 8 then some 255 else if i = 8 then some 8 else "
            "if i = 9 then some 0 else none) := by\n"
            "  exact ⟨rfl,rfl,rfl,fun _ _ => Iff.rfl,fun _ => rfl⟩\n"
            "#print axioms deploy_pool_projection\n")


def main():
    p = ArgumentParser(description=__doc__)
    source = p.add_mutually_exclusive_group(required=True)
    for name in ("rlib", "bitcode", "ir"):
        source.add_argument("--" + name, type=Path)
    p.add_argument("--pool", action="store_true")
    p.add_argument("--source-root", type=Path)
    p.add_argument("--lean", type=Path, required=True)
    args = p.parse_args()
    if args.source_root:
        for f, digest in (POOL_SOURCES if args.pool else SOURCES).items():
            check(sha256((args.source_root / f).read_bytes()).hexdigest() == digest, f)
    text = args.ir.read_text() if args.ir else disassemble(args.rlib or args.bitcode, bool(args.rlib), args.pool)
    if args.pool:
        args.lean.write_text(pool_projection(extract_pool(text)))
        print("Matched the nested pool comparison, refusal stores and seven capture fields.")
        return
    paths, edges = translate(extract(text))
    args.lean.write_text(lean(paths, edges))
    print(f"Matched {len(paths)} LLVM blocks, {sum(map(len, paths.values()))} byte operations and "
          f"{sum(len(x) == 4 for x in edges.values())} conditional branches.")
    print("The projected normal return starts after the nested verifier call.")


if __name__ == "__main__":
    main()
