#!/usr/bin/env python3
"""Prepare and replay the exact Cargo launches for the three candidate performance benches."""

from contextlib import ExitStack
import hashlib
import json
import os
from pathlib import Path
import re
import shutil
import subprocess
import sys
import tempfile

SPECS = {
    "ivm": ("ivm", "bench_kotodama", (), ()),
    "core": ("iroha_core", "kotodama_runtime_cache", (), ()),
    "queries": ("iroha_core", "queries", ("bench", "iroha-core-tests"), ("typed_core_query_",)),
}
CARGO_ENV = {"CARGO", "CARGO_MANIFEST_DIR", "CARGO_MANIFEST_PATH", "OUT_DIR", "LD_LIBRARY_PATH"}
SHA = re.compile(r"[0-9a-f]{64}")
SCRIPT = Path(__file__).resolve()


def check(condition, message):
    if not condition:
        raise ValueError(message)


def sha(path):
    check(path.is_file() and not path.is_symlink(), f"expected regular file: {path}")
    with path.open("rb") as stream:
        return hashlib.file_digest(stream, "sha256").hexdigest()


def unique(items):
    result = {}
    for key, value in items:
        check(key not in result, f"duplicate key: {key}")
        result[key] = value
    return result


def load(path):
    return json.loads(path.read_bytes(), object_pairs_hook=unique)


def save(path, data):
    with path.open("x") as stream:
        json.dump(data, stream, sort_keys=True)
        stream.write("\n")


def output(*args):
    return subprocess.check_output(args, text=True).strip()


def source_identity(root, expected):
    check(root == Path(output("git", "rev-parse", "--show-toplevel")), "wrong candidate checkout")
    head = output("git", "rev-parse", "HEAD")
    check(head == expected and not output("git", "status", "--porcelain=v1", "--untracked-files=all"),
          "candidate revision differs or checkout is dirty")
    return {"commit": head, "tree": output("git", "rev-parse", "HEAD^{tree}"),
            "lock_sha256": sha(root / "Cargo.lock"), "root": str(root),
            "rustc": output("rustc", "-vV"), "cargo": output("cargo", "-vV"),
            "runner_os": os.environ["RUNNER_OS"], "runner_arch": os.environ["RUNNER_ARCH"],
            "image_os": os.environ["ImageOS"], "image_version": os.environ["ImageVersion"],
            "run": os.environ["GITHUB_RUN_ID"]}


def capture(path, argv):
    # Cargo's generated package variables and its loader paths are part of the launch.
    # Its ambient runner environment is supplied afresh by the single measuring worker.
    extra = load(path.with_suffix(".env.json"))
    environment = {key: value for key, value in os.environ.items() if key in CARGO_ENV or key in extra
                   or key.startswith(("CARGO_PKG_", "CARGO_BIN_EXE_"))}
    check(all(environment.get(k) == v for k, v in extra.items()), "build-script environment changed")
    save(path, {"cwd": os.getcwd(), "argv": argv, "env": environment})


def artifact(records, root, target, package, name, features, fresh):
    package_dir = root / "crates" / package
    src = package_dir / "benches" / f"{name}.rs"
    candidates = [r for r in records if r["reason"] == "compiler-artifact"
                  and r["target"]["kind"] == ["bench"] and r["target"]["name"] == name]
    check(len(candidates) == 1 and records[-1] == {"reason": "build-finished", "success": True},
          f"missing unique successful Cargo artifact for {name}")
    r, = candidates
    path = Path(r["executable"])
    check(r["fresh"] is fresh and r["manifest_path"] == str(package_dir / "Cargo.toml")
          and r["target"]["src_path"] == str(src) and r["target"]["crate_types"] == ["bin"]
          and r["filenames"] == [str(path)] and path.parent == target / "release/deps"
          and path.resolve(strict=True) == path and re.fullmatch(re.escape(name) + r"-[0-9a-f]{16}", path.name)
          and set(features).issubset(r["features"]), f"wrong Cargo artifact for {name}")
    generated = [x.get("env", []) for x in records if x["reason"] == "build-script-executed"
                 and x["package_id"] == r["package_id"]]
    check(len(generated) <= 1, "ambiguous package build-script outputs")
    d = path.with_suffix(".d")
    rules = [line for line in d.read_text().splitlines() if line.startswith(f"{path}: ")]
    # Cargo starts rustc at the workspace root and can use relative or absolute prerequisites.
    check(len(rules) == 1 and any(p in rules[0][len(str(path)) + 2:].split()
          for p in (str(src), str(src.relative_to(root)))), "bench dep-info lacks its source")
    helpers = unique((row["target"]["name"], row["executable"]) for row in records
                     if row["reason"] == "compiler-artifact" and row["package_id"] == r["package_id"]
                     and row["target"]["kind"] == ["bin"])
    return {"executable": str(path), "executable_sha256": sha(path), "dep_info_sha256": sha(d),
            "helper_executables": helpers,
            "source_sha256": sha(src), "package_id": r["package_id"], "features": r["features"],
            "profile": r["profile"], "build_env": dict(generated[0] if generated else [])}


def linked_files(executable, environment):
    completed = subprocess.run(["ldd", str(executable)], capture_output=True, text=True,
                               check=True, env=environment)
    result = {}
    for line in completed.stdout.splitlines():
        line = line.strip()
        if line.startswith("linux-vdso.") and " => " not in line:
            continue
        matched = re.fullmatch(r"(?:(\S+) => )?(/[^\n]+?) \(0x[0-9a-fA-F]+\)", line)
        check(matched, f"unresolved or unidentified runtime library: {line}")
        name, absolute = matched.groups()
        key = name or Path(absolute).name
        check(key not in result, f"duplicate runtime library {key}")
        result[key] = {"path": absolute, "sha256": sha(Path(absolute).resolve(strict=True))}
    check(result, "no runtime loader identity")
    return result


def cargo_records(command):
    lines = subprocess.check_output(command).splitlines()
    return [json.loads(line, object_pairs_hook=unique) for line in lines]


def needed_files(record, target):
    # External system/toolchain libraries stay on the host and are re-resolved and rehashed.
    objects = [record["libraries"], *record["helper_libraries"].values()]
    files = {row["path"]: row["sha256"] for libraries in objects for row in libraries.values()
             if Path(row["path"]).is_relative_to(target)}
    files.update(record["helpers"])
    return files


def active_helpers(target, artifact, environment):
    # Cargo exposes CARGO_BIN_EXE paths even for targets whose required features are off.
    # Authenticate the complete variable inventory and distinguish an unbuilt target from
    # a missing compiler artifact using Cargo's source declarations and resolved features.
    metadata = json.loads(output("cargo", "metadata", "--locked", "--no-deps", "--format-version", "1"))
    packages = [p for p in metadata["packages"] if p["id"] == artifact["package_id"]]
    check(len(packages) == 1, "missing candidate package in Cargo metadata")
    declared = {t["name"]: set(t.get("required-features", [])).issubset(artifact["features"])
                for t in packages[0]["targets"] if t["kind"] == ["bin"]}
    paths = {name: str(target / "release" / name) for name in declared}
    advertised = {k.removeprefix("CARGO_BIN_EXE_"): v for k, v in environment.items()
                  if k.startswith("CARGO_BIN_EXE_")}
    check(advertised == paths, "wrong advertised Cargo helper inventory")
    built = {name: path for name, path in paths.items() if declared[name]}
    check(artifact["helper_executables"] == built, "wrong Cargo helper compilation inventory")
    for name, path in paths.items():
        if not declared[name]:
            check(not os.path.lexists(path), f"inactive Cargo helper exists: {path}")
    return set(built.values())


def verify_launch(root, target, lane, record):
    pkg, name, features, filters = SPECS[lane]
    package_dir = root / "crates" / pkg
    executable = Path(record["artifact"]["executable"])
    launch = record["launch"]
    check(executable.parent == target / "release/deps"
          and re.fullmatch(re.escape(name) + r"-[0-9a-f]{16}", executable.name)
          and launch["argv"] == [str(executable), *filters, "--save-baseline", "candidate", "--bench"]
          and launch["cwd"] == str(package_dir) and launch["env"]["CARGO_PKG_NAME"] == pkg
          and launch["env"]["CARGO_MANIFEST_DIR"] == str(package_dir)
          and record["artifact"]["source_sha256"] == sha(package_dir / "benches" / f"{name}.rs")
          and set(features).issubset(record["artifact"]["features"]), "wrong candidate Cargo launch")
    env = launch["env"]
    generated = record["artifact"]["build_env"]
    check(all(k in CARGO_ENV or k in generated or k.startswith(("CARGO_PKG_", "CARGO_BIN_EXE_")) for k in env)
          and all(env.get(k) == v for k, v in generated.items()), "invalid Cargo environment")
    check(set(record["helpers"]) == set(record["helper_libraries"])
          == active_helpers(target, record["artifact"], env),
          "wrong transferred helper inventory")
    return executable


def prepare(lane, directory, expected):
    root, target = Path.cwd(), Path(os.environ["CARGO_TARGET_DIR"]).resolve()
    source = source_identity(root, expected)
    package, name, features, filters = SPECS[lane]
    command = ["cargo", "bench", "--locked", "--jobs", "1", "--message-format=json-render-diagnostics", "-p", package]
    if features:
        command += ["--features", ",".join(features)]
    command += ["--bench", name]
    directory.mkdir(parents=True)
    with tempfile.TemporaryDirectory() as tmp:
        capture_path = Path(tmp).resolve() / "launch.json"
        built = artifact(cargo_records([*command, "--no-run"]), root, target, package, name, features, False)
        save(capture_path.with_suffix(".env.json"), built["build_env"])
        host = next(line[6:] for line in source["rustc"].splitlines() if line.startswith("host: "))
        runner = json.dumps([sys.executable, "-I", "-S", str(SCRIPT), "capture", str(capture_path)])
        commands = [*command, "--config", f"target.{host}.runner={runner}", "--", *filters, "--save-baseline", "candidate"]
        fresh = artifact(cargo_records(commands), root, target, package, name, features, True)
        check(fresh == built, "captured launch uses a different compiled artifact")
        launch = load(capture_path)
    exe = Path(built["executable"])
    environment = {**os.environ, **launch["env"]}
    libraries = linked_files(exe, environment)
    helpers = {path: sha(Path(path)) for path in active_helpers(target, built, launch["env"])}
    helper_libraries = {path: linked_files(Path(path), environment) for path in helpers}
    record = {"source": source, "build_attempt": int(os.environ["GITHUB_RUN_ATTEMPT"]), "lane": lane, "artifact": built, "launch": launch,
              "libraries": libraries, "helpers": helpers, "helper_libraries": helper_libraries}
    verify_launch(root, target, lane, record)
    shutil.copyfile(exe, directory / "executable")
    shutil.copyfile(exe.with_suffix(".d"), directory / "dep-info")
    for path, digest in needed_files(record, target).items():
        shutil.copyfile(path, directory / ("dep-" + digest))
    check(source_identity(root, expected) == source, "candidate changed during compilation")
    save(directory / "manifest.json", record)
    print(f"Prepared candidate {lane}: {sha(exe)}", flush=True)
    return sha(directory / "manifest.json")


def install(path, source, digest, target):
    check(path.is_relative_to(target) and path.resolve() == path
          and SHA.fullmatch(digest) and sha(source) == digest, f"wrong transferred file: {source.name}")
    path.parent.mkdir(exist_ok=True, parents=True)
    # A graph shared by two Cargo launches can have the same dynamic library or helper.
    if path.exists():
        check(sha(path) == digest, f"conflicting candidate runtime file: {path}")
        return
    with source.open("rb") as input_file, path.open("xb") as output_file:
        shutil.copyfileobj(input_file, output_file)
    path.chmod(0o700)
    check(sha(path) == digest, "installed bytes changed")


def read_bundle(lane, directory, manifest_hash, root, target):
    check(SHA.fullmatch(manifest_hash) and sha(directory / "manifest.json") == manifest_hash,
          "wrong build job manifest digest")
    record = load(directory / "manifest.json")
    check(record["lane"] == lane and 1 <= record["build_attempt"] <= int(os.environ["GITHUB_RUN_ATTEMPT"]),
          "wrong benchmark lane or build attempt")
    verify_launch(root, target, lane, record)
    artifact = record["artifact"]
    blobs = {"executable": artifact["executable_sha256"], "dep-info": artifact["dep_info_sha256"]}
    for digest in needed_files(record, target).values():
        blobs["dep-" + digest] = digest
    check({p.name for p in directory.iterdir()} == {"manifest.json", *blobs},
          "unexpected or missing candidate artifact files")
    for name, digest in blobs.items():
        check(SHA.fullmatch(digest) and sha(directory / name) == digest,
              f"wrong transferred file: {name}")
    return record


def same_source(lane, digest, recorded, measuring):
    if recorded == measuring:
        return True
    # The producer and measuring run IDs are deliberately different. Both
    # identities survive in the receipts, and only the three signed inputs
    # authenticated by GitHub and the downloaded ZIP are eligible here.
    pins = load(Path(__file__).with_name("pins.json"))
    if not (digest == pins[lane]["manifest"] and recorded.get("run") == "46786801772"
            and measuring.get("run") == os.environ["GITHUB_RUN_ID"] != "46786801772"):
        return False
    return {k: v for k, v in recorded.items() if k != "run"} == {
        k: v for k, v in measuring.items() if k != "run"}


def select_builds(imported, selected, expected, manifests):
    """Authenticate all producer bundles, building locally only across a hosted image rollover."""
    root, target = Path.cwd(), Path(os.environ["CARGO_TARGET_DIR"]).resolve()
    source = source_identity(root, expected)
    check(set(manifests) == set(SPECS), "missing candidate build graph")
    release = target / "release"
    check(not os.path.lexists(release), "candidate build target is not empty")
    rebuild = set()
    originals = {}
    for lane in SPECS:
        record = read_bundle(lane, imported / lane, manifests[lane], root, target)
        originals[lane] = record
        if not same_source(lane, manifests[lane], record["source"], source):
            original_image = record["source"].get("image_version")
            current_image = source["image_version"]
            check(all(isinstance(v, str) and re.fullmatch(r"[0-9]{8}\.[0-9]+\.[0-9]+", v)
                      for v in (original_image, current_image))
                  and original_image != current_image
                  and same_source(lane, manifests[lane], dict(record["source"], image_version=current_image), source),
                  "wrong revision or build identity")
            rebuild.add(lane)

    selected.mkdir()
    result = {}
    for lane in SPECS:
        original = originals[lane]
        directory = selected / lane
        if lane in rebuild:
            print(f"Rebuilding {lane} for hosted image {source['image_version']} "
                  f"(producer {original['source']['image_version']})", flush=True)
            digest = prepare(lane, directory, expected)
            local = read_bundle(lane, directory, digest, root, target)
            check(local["source"] == source and local["launch"] == original["launch"]
                  and all(local["artifact"][key] == original["artifact"][key]
                          for key in ("package_id", "features", "profile", "source_sha256", "build_env")),
                  f"local {lane} build differs from the authenticated Cargo launch")
            # Unhashed helper paths are shared across feature graphs. Leave Cargo's
            # reusable dependency artifacts in place while retiring this graph's
            # captured helper aliases before it builds the next graph.
            for path, helper_sha in local["helpers"].items():
                helper = Path(path)
                check(sha(helper) == helper_sha, f"local helper changed before cleanup: {helper}")
                helper.unlink()
        else:
            shutil.copytree(imported / lane, directory)
            digest = manifests[lane]
        shutil.copyfile(imported / lane / "manifest.json", selected / f"{lane}-producer.json")
        save(selected / f"{lane}-selection.json", {
            "producer_manifest_sha256": manifests[lane], "producer_image": original["source"]["image_version"],
            "measured_manifest_sha256": digest, "measuring_image": source["image_version"],
            "built_on_measuring_vm": lane in rebuild,
        })
        result[lane] = digest
    if rebuild:
        # Only this call created release/. Retain its sealed bundles; remove build-tree
        # helpers so each subsequent replay can install exactly its own captured graph.
        shutil.rmtree(release)
    return result


def measure(lane, directory, expected, manifest_hash):
    root, target = Path.cwd(), Path(os.environ["CARGO_TARGET_DIR"]).resolve()
    source = source_identity(root, expected)
    r = read_bundle(lane, directory, manifest_hash, root, target)
    check(same_source(lane, manifest_hash, r["source"], source), "wrong revision or build identity")
    exe = Path(r["artifact"]["executable"])
    files = needed_files(r, target)
    for path, digest in files.items():
        if path not in r["helpers"]:
            install(Path(path), directory / ("dep-" + digest), digest, target)
    artifact = r["artifact"]
    install(exe, directory / "executable", artifact["executable_sha256"], target)
    install(exe.with_suffix(".d"), directory / "dep-info", artifact["dep_info_sha256"], target)
    environment = {**os.environ, **r["launch"]["env"]}
    # Package binaries have unhashed Cargo paths. Scope their installation to one replay
    # so the next graph can use a different build of the same helper.
    with ExitStack() as cleanup:
        for path, digest in r["helpers"].items():
            helper = Path(path)
            check(not os.path.lexists(helper), f"candidate helper path already occupied: {path}")
            install(helper, directory / ("dep-" + digest), digest, target)
            cleanup.callback(helper.unlink)
            check(linked_files(helper, environment) == r["helper_libraries"][path],
                  f"native helper libraries changed: {path}")
        check(linked_files(exe, environment) == r["libraries"], "native benchmark libraries changed")
        subprocess.run(r["launch"]["argv"], cwd=r["launch"]["cwd"], env=environment, check=True)
        check(sha(exe) == artifact["executable_sha256"], "measured executable changed")
        for path, digest in r["helpers"].items():
            check(sha(Path(path)) == digest, f"measured helper changed: {path}")
    check(same_source(lane, manifest_hash, r["source"], source_identity(root, expected)), "candidate changed during measurement")
    return {"lane": lane, "manifest_sha256": manifest_hash, "executable_sha256": artifact["executable_sha256"],
            "source": r["source"], "measuring_source": source, "measurement_attempt": int(os.environ["GITHUB_RUN_ATTEMPT"])}


if __name__ == "__main__":
    mode, *args = sys.argv[1:]
    if mode == "capture":
        capture(Path(args[0]), args[1:])
    elif mode == "prepare":
        lane, directory, expected = args
        manifest = prepare(lane, Path(directory), expected)
        with Path(os.environ["GITHUB_OUTPUT"]).open("a") as stream:
            print(f"{lane}_sha256={manifest}", file=stream)
    elif mode == "select":
        imported, selected, expected, *digests = args
        manifests = dict(zip(SPECS, digests, strict=True))
        selected_manifests = select_builds(Path(imported), Path(selected), expected, manifests)
        with Path(os.environ["GITHUB_OUTPUT"]).open("a") as stream:
            for lane, digest in selected_manifests.items():
                print(f"{lane}_sha256={digest}", file=stream)
    elif mode == "measure":
        lane, directory, expected, manifest, receipt = args
        save(Path(receipt), measure(lane, Path(directory), expected, manifest))
    else:
        raise SystemExit("unknown candidate benchmark operation")
