"""Split the default test build before linking, using the selected nightly Cargo graph."""

import json
import subprocess
import sys


def selectors(graph, index, count):
    """Reserve shard zero for unit targets. Keep same-named integration tests together."""
    if not 0 <= index < count or count < 2:
        raise ValueError("invalid coverage shard")
    if graph["version"] != 1:
        raise ValueError("unsupported Cargo unit graph")
    # Unlike metadata, the roots omit tests whose required features are disabled.
    # Package order spreads the larger node and Torii binaries across runners.
    roots = [graph["units"][i] for i in graph["roots"]]
    tests = []
    examples = set()
    for unit in roots:
        if unit["mode"] != "test":
            continue
        target = unit["target"]
        if target["kind"] == ["test"]:
            tests.append((unit["pkg_id"], target["name"]))
        elif target["kind"] == ["example"]:
            examples.add(target["name"])
        elif target["kind"] not in (["bin"], ["lib"], ["proc-macro"]):
            raise ValueError(f"unexpected test target {target['name']}")
    names = list(dict.fromkeys(name for _, name in sorted(tests)))
    if len(names) < count - 1:
        raise ValueError("empty integration shard")
    if index == 0:
        # --examples turns every compile-only example into a test harness.
        args = ["--lib", "--bins"]
        for name in sorted(examples):
            args.extend(["--example", name])
        return args
    # Cargo selects every default member with the given target name.
    return [arg for name in names[index - 1 :: count - 1] for arg in ("--test", name)]


def main():
    """Pass the selectors to Cargo, before nextest discovers any tests."""
    graph = subprocess.check_output(
        ["cargo", "test", "--locked", "--no-run", "-Zunstable-options", "--unit-graph"]
    )
    args = selectors(json.loads(graph), int(sys.argv[1]), int(sys.argv[2]))
    subprocess.run(
        ["mold", "--run", "cargo", "llvm-cov", "nextest", "--locked", "--branch", "--no-report", *args],
        check=True,
    )


if __name__ == "__main__":
    main()
