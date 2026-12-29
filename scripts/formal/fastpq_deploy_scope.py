"""Check the pinned deploy decode scope at e3ab3bf1dc1a with LLVM 23.1.8.

Use --fastpq FILE --norito FILE for the two deploy rlibs, or --units DIR
for scope.bc, layers.bc, slow.bc and norito{00,06,09,15}.bc. The directory
may also contain the ordinary verifier's ordinary.bc (FASTPQ unit 06).
Without that unit only the Shared destructor declaration is available.
This checks the IR excerpts and symbol references before link-time optimization.
"""

from argparse import ArgumentParser
from hashlib import sha256
from pathlib import Path
import re
import subprocess

TOOLS = Path(__file__).resolve().parents[2] / "formal/lean/tools"
ARCHIVES = {
    "fastpq": ("fastpq_prover-138002cb6cbbd1fe.fastpq_prover.c9dae1c9ba600e0a",
               "cdeb4c7e7e1a07f3fa72d95cc77be55abd34545e9cd8877cc4e0cb1a134939b3"),
    "norito": ("norito-72944fe65e07e047.norito.ce2a269a81efc7f8",
               "755b4aa4d6451a62538c73cde10f5506f2c2becbdea7b181e72de7fc3340d1ac"),
}
UNITS = {
    "scope": ("fastpq", "00", "2da49ec706833dcc191d1fd5d93a504007c1934c3647365b2b2c21997050a03b"),
    "layers": ("fastpq", "07", "7c15e7ec124d04202e2118ae8a87fcef75545bfcc6d0be8e925b750d6dbafff1"),
    "slow": ("norito", "04", "846aa2ece749a34c7c7cc018117ca64a5b5c0ec1602a26fab0b0773cb390480d"),
    "norito00": ("norito", "00", "854fe488c5d5e72b688bf701824ca1a8b98ff87077a0e0677cff2e371c2dad9c"),
    "norito06": ("norito", "06", "0f82d722e8e5a0157b2e2c08d42dfac317a0bedc2c37711ad34ec166051ae1d8"),
    "norito09": ("norito", "09", "5e7a365557b5973d29b7770410ff939b6a888bd40c379cb3af2d317db021a4a4"),
    "norito15": ("norito", "15", "74668533fde5b21da33e4c83984c9670d6066c04b78e6907caa3151a3e7ad541"),
    "ordinary": ("fastpq", "06", "564c19539db655413f07358a343c5aa7589b039eb399c19bf8324379d6f03638"),
}
EXCERPTS = {
    "Pool": "f373dc3d4c6c64389b8cfb1677a9276153cec1407a7535963bf6eecb3e452803",
    "Scope": "60dbfa1e596d7a863096fa1cf75f6f237f6399d4105fe15326aaff1dab165b62",
    "Context": "39f6fe97cbaf4e125bdbb0ed451d1eb46373d5e9d1cbd8f430b1589c784bcd0f",
    "Release": "ffa13548924a729d82ad7c5a9b5c81024769e201fb24d54ad285783eb5e78e25",
}
SOURCES = {
    "crates/norito/src/core.rs":
        "ecb64321adfee4c3ff1fe88d9dd564ac195545fe4ba7b8289856e9c71b622709",
    "crates/norito/src/core/budget_scope.rs":
        "e45eae078352932939a099151f0fc4f290463deecb8a7c44b0aa082a6999460a",
    "crates/norito/src/core/decode_attempt.rs":
        "f2361e8ffec9f0b62c705e24ec90608d9d71e408adc7d50be10b67ff37f5709d",
}
METADATA = "4b9b66fada031d28b46a2c7c39f34380db58bd02ed6678c3ed45510293a1e016"
LAYERS = "a78fa5070655f09376f26a9189647e8c39ab2d12ec32486f47ce4c0c362cf96c"
SHARED = "afc20dc963dcd1e69b49b16c92455b6bcfda85e6d38be5e0a8df99c8433008ad"
FUNCTION = re.compile(r"^define [^\n]*?@(\w+)\([^\n]*\n[\s\S]*?^}\n", re.M)


def check(ok, message):
    if not ok:
        raise ValueError(message)


def pinned(data, expected, label):
    check(sha256(data).hexdigest() == expected, f"different {label}")
    return data


def disassemble(directory, archives):
    """Authenticate the byte inputs before passing them to LLVM."""
    if directory is None:
        for owner, (_, digest) in ARCHIVES.items():
            pinned(archives[owner].read_bytes(), digest, owner + " archive")
    modules = {}
    for name, (owner, index, digest) in UNITS.items():
        if directory is None:
            member = f"{ARCHIVES[owner][0]}-cgu.{index}.rcgu.o"
            data = subprocess.check_output(["llvm-ar", "p", str(archives[owner]), member])
        else:
            path = directory / (name + ".bc")
            if name == "ordinary" and not path.exists():
                continue
            data = path.read_bytes()
        pinned(data, digest, name + " unit")
        modules[name] = subprocess.check_output(["llvm-dis", "-o", "-", "-"], input=data).decode()
    return modules


def scope_metadata(ir, body):
    """Follow all numbered attributes and metadata references, including cycles."""
    refs = re.compile(r"[!#]\d+")
    records = {}
    for match in re.finditer(r"^(?:attributes )?([!#]\d+) = .*$", ir, re.M):
        key = match[1]
        check(key not in records, "duplicate metadata " + key)
        records[key] = match[0]
    todo = set(refs.findall(body))
    seen = set()
    while todo:
        key = todo.pop()
        check(key in records, "missing metadata " + key)
        seen.add(key)
        todo.update(set(refs.findall(records[key])) - seen)
    return "".join(records[key] + "\n" for key in sorted(seen))


def definitions(ir):
    result = {}
    for match in FUNCTION.finditer(ir):
        check(match[1] not in result, "duplicate definition " + match[1])
        result[match[1]] = match[0]
    return result


def compare_excerpts(modules, context, release):
    """Check bodies in their owning modules, where metadata numbers are local."""
    parts = re.split(r"^; Norito unit (\d+)\n", context, flags=re.M)
    check(not parts[0] and parts[1::2] == ["00", "09", "06"], "context unit order")
    for index, text, count in zip(parts[1::2], parts[2::2], [4, 1, 2], strict=True):
        ir = modules["norito" + index]
        actual = definitions(ir)
        bodies = definitions(text)
        check(len(bodies) == count, "context definition count")
        for symbol, body in bodies.items():
            check(actual.get(symbol) == body, "context definition " + symbol)
        lines = set(ir.splitlines())
        for line in FUNCTION.sub("", text).splitlines():
            check(line in lines, "context global or target")
    release_bodies = definitions(release)
    check(len(release_bodies) == 2, "release definition count")
    for owner, (symbol, body) in zip(["scope", "slow"], release_bodies.items(), strict=True):
        check(definitions(modules[owner]).get(symbol) == body, owner + " release definition")
    # The attributes following the rust_eh_personality declaration are from unit 04.
    lines = set(modules["scope"].splitlines())
    for line in FUNCTION.sub("", release).splitlines()[1:]:
        if "@rust_eh_personality(" in line:
            lines = set(modules["slow"].splitlines())
        check(line in lines, "release declaration or metadata")
    return list(release_bodies)


def verify(modules, excerpts):
    caller, scope = excerpts["Pool"], excerpts["Scope"]
    targets = re.findall(r"^  (?:call|invoke) (?:fastcc )?void @(_R\w+)\(", scope, re.M)
    check(len(targets) == 6, "scope call count")
    ctor, layers, glue, slow, shared, panic = targets
    calls = re.findall(r"^  call void @(_R\w+)\(", caller, re.M)
    check(len(calls) == 1 and "24with_decode_limits_scope" in calls[0], "pool call")
    check(definitions(modules["scope"]).get(calls[0]) == scope, "pool target or scope body")
    pinned(scope_metadata(modules["scope"], scope).encode(), METADATA, "scope metadata")
    declarations = re.findall(r"^declare [^\n]*?@(_R\w+)\(", modules["scope"], re.M)
    for target in (ctor, layers, slow, shared, panic):
        check(declarations.count(target) == 1, "scope declaration " + target)
    check(panic.endswith("16panic_in_cleanup"), "cleanup panic")
    release = compare_excerpts(modules, excerpts["Context"], excerpts["Release"])
    context = definitions(excerpts["Context"])
    tls, selector, constructor, drop, note, callback, read_depth = context
    check(ctor == constructor, "constructor target")
    for source, target in ((ctor, drop), (ctor, note), (ctor, read_depth), (note, callback)):
        check(context[source].count("@" + target + "(") == 1, "constructor call target " + target)
    globals_ = dict(re.findall(r"^@(\S+) = [^\n]*?constant ptr @(\w+),", excerpts["Context"], re.M))
    read_call = next(line for line in context[ctor].splitlines() if "@" + read_depth + "(" in line)
    keys = re.findall(r"@([.\w]+)(?=, ptr |\))", read_call)
    check([globals_.get(key) for key in keys] == [tls, selector], "depth TLS selectors")
    check(release == [glue, slow], "drop targets")
    pinned(definitions(modules["layers"]).get(layers, "").encode(), LAYERS, "with_layers target")
    if "ordinary" in modules:
        pinned(definitions(modules["ordinary"]).get(shared, "").encode(), SHARED, "Shared target")


def main(argv=None):
    parser = ArgumentParser(description=__doc__)
    mode = parser.add_mutually_exclusive_group(required=True)
    mode.add_argument("--units", type=Path)
    mode.add_argument("--fastpq", type=Path)
    parser.add_argument("--norito", type=Path)
    parser.add_argument("--source-root", type=Path)
    args = parser.parse_args(argv)
    if bool(args.fastpq) != bool(args.norito):
        parser.error("supply both --fastpq and --norito, or only --units")
    if args.source_root:
        for name, digest in SOURCES.items():
            pinned((args.source_root / name).read_bytes(), digest, name)
    excerpts = {}
    for name, digest in EXCERPTS.items():
        path = TOOLS / f"FastpqDeploy{name}.ll"
        excerpts[name] = pinned(path.read_bytes(), digest, path.name).decode()
    modules = disassemble(args.units, {"fastpq": args.fastpq, "norito": args.norito})
    verify(modules, excerpts)
    print(f"Verified {len(modules)} deploy units, pool call, scope and 27 metadata records, "
          "with_layers, seven context definitions and both release definitions.")
    print("Shared destructor definition checked." if "ordinary" in modules else
          "Shared destructor declaration checked. Its definition requires ordinary.bc.")
    if args.source_root:
        print("Three Norito source files matched.")


if __name__ == "__main__":
    try:
        main()
    except (OSError, ValueError, subprocess.CalledProcessError) as error:
        raise SystemExit(f"deploy scope check failed: {error}") from error
