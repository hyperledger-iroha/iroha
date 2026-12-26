#!/usr/bin/env python3
"""Map Iroha Cargo package identities to Kamotsu library work items.

Requires Python 3.11+, the repository's Cargo toolchain and its fetched dependencies.
No environment variables are required.
Run with --write to regenerate specs/makoto_crate_inventory.tsv. The default checks
the checked-in table. Uses locked, offline metadata across all features and targets,
without compiling. Experimental lock graphs come directly from their committed locks;
standalone tracked manifests without a lock have unresolved dependency requirements.
Vendored examples are targets of their owning crate. Standalone vendored examples
and retained upstream reference crates are labeled separately. Coverage overrides are exact package identities in
specs/makoto_crate_coverage.json; every other package is pending.
"""

from __future__ import annotations

import argparse
import csv
import hashlib
import io
import json
import os
import re
import subprocess
import sys
import tomllib
from collections import Counter, defaultdict, deque
from functools import cache
from operator import itemgetter
from pathlib import Path
from urllib.parse import parse_qs, urlsplit

ROOT = Path(__file__).resolve().parents[1]
INVENTORY = Path("specs/makoto_crate_inventory.tsv")
COVERAGE = Path("specs/makoto_crate_coverage.json")
FIELDS = (
    "cargo_root", "context", "resolution", "crate", "version", "source", "source_kind", "checksum", "patch_for",
    "workspace", "scope", "cargo_target_kinds", "direct_kinds", "direct_workspace_users",
    "declared_requirements", "kamotsu_package", "evidence", "status",
)
row_identity = itemgetter("crate", "version", "source")


def cargo_metadata(root):
    # Metadata may ask rustc for target information. No compiler cache is needed.
    cmd = ["cargo", "metadata", "--locked", "--offline", "--all-features", "--format-version", "1"]
    result = subprocess.run(
        cmd, cwd=root, env={**os.environ, "RUSTC_WRAPPER": ""}, check=True,
        stdout=subprocess.PIPE,
    )
    return json.loads(result.stdout)


def path_source(directory, root):
    return "path:" + Path(os.path.relpath(Path(directory).resolve(), root)).as_posix()


def local_or_remote_source(package, root):
    return package["source"] or path_source(Path(package["manifest_path"]).parent, root)


def source_kind(source):
    if source.startswith("path:vendor/"):
        return "vendor"
    if source.startswith("path:"):
        return "path"
    return source.split("+", 1)[0]


def patch_origins(manifest, root, identity, manifest_dir=None):
    name, _, source = identity
    origins = []
    for origin, patches in manifest.get("patch", {}).items():
        for alias, spec in patches.items():
            if not isinstance(spec, dict) or spec.get("package", alias) != name:
                continue
            if "path" in spec:
                matched = source == path_source((manifest_dir or root) / spec["path"], root)
            elif "git" in spec and source.startswith("git+"):
                repo = urlsplit(source.removeprefix("git+"))
                remote = repo._replace(query="", fragment="").geturl()
                reference = {key: [spec[key]] for key in ("branch", "tag", "rev") if key in spec}
                matched = remote == spec["git"] and parse_qs(repo.query) == reference
            else:
                matched = False
            if matched:
                origins.append(origin)
    return ",".join(sorted(set(origins)))


def proposed_package(identity, workspace):
    name, version, source = identity
    # Reserve separate namespaces for local workspace packages and their dependencies.
    # The digest distinguishes punctuation, parallel releases and alternative sources.
    if workspace:
        label = "ws_" + name
        distinguishing = (name, source)
    else:
        label = "dep_" + name + "_v" + version
        distinguishing = identity
    digest = hashlib.sha256("\0".join(distinguishing).encode("utf-8")).hexdigest()[:12]
    stem = re.sub(r"[^a-z0-9_]", "_", label.lower())
    # Kamotsu limits the whole ASCII package name to 64 bytes.
    return stem[:51] + "_" + digest


def coverage_index(overrides):
    result = {}
    for row in overrides:
        required = {"crate", "version", "source", "package", "status", "evidence"}
        if not isinstance(row, dict) or set(row) != required:
            raise ValueError(f"coverage entry must have fields {sorted(required)}: {row}")
        if any(not isinstance(v, str) or not v.strip() or any(c in v for c in "\t\r\n") for v in row.values()):
            raise ValueError(f"invalid coverage entry: {row}")
        if row["status"] not in {"partial", "implemented"}:
            raise ValueError(f"unknown coverage status: {row['status']}")
        if not re.fullmatch(r"[A-Za-z][A-Za-z0-9_-]{0,63}", row["package"]):
            raise ValueError(f"invalid Kamotsu package: {row['package']}")
        key = row_identity(row)
        if key in result:
            raise ValueError(f"duplicate coverage for {key}")
        result[key] = row
    return result


def package_rows(root, directory, context, resolution, metadata, lock, manifest):
    packages = {p["id"]: p for p in metadata["packages"]}
    workspace = set(metadata["workspace_members"])
    nodes = {node["id"]: node for node in metadata["resolve"]["nodes"]}
    # dep_kinds includes dev/build, optional edges enabled by all features, and cfg targets.
    # Package IDs resolve renamed dependencies and local overrides unambiguously.
    users = defaultdict(lambda: defaultdict(set))
    for member_id in workspace:
        for edge in nodes[member_id]["deps"]:
            uses = users[edge["pkg"]][packages[member_id]["name"]]
            uses.update(kind["kind"] or "normal" for kind in edge["dep_kinds"])

    # The lock omits paths; Cargo itself supplies their manifest locations. For an
    # external locked-only package the lock already holds its exact source identity.
    by_lock = {}
    for pkg in packages.values():
        key = (pkg["name"], pkg["version"], pkg["source"])
        if key in by_lock:
            raise ValueError(f"ambiguous Cargo.lock identity {key}")
        by_lock[key] = pkg
    rows = []
    seen = set()
    for entry in lock["package"]:
        name, version, lock_source = entry["name"], entry["version"], entry.get("source")
        lock_key = (name, version, lock_source)
        pkg = by_lock.pop(lock_key, None)
        if pkg is None and lock_source is None:
            raise ValueError(f"Cargo metadata must resolve the path of {lock_key}")
        source = local_or_remote_source(pkg, root) if pkg else lock_source
        identity = (name, version, source)
        if identity in seen:
            raise ValueError(f"duplicate lock package: {identity}")
        seen.add(identity)
        package_id = pkg["id"] if pkg else None
        member = package_id in workspace
        direct = users.get(package_id, {})
        kinds = sorted({kind for member_kinds in direct.values() for kind in member_kinds})
        scope = "transitive-locked"
        if member:
            scope = "workspace"
        elif direct:
            scope = "workspace-direct"
        targets = sorted({kind for t in pkg["targets"] for kind in t["kind"]}) if pkg else []
        rows.append(dict(
            cargo_root=directory.relative_to(root).as_posix(), context=context, resolution=resolution,
            crate=name, version=version, source=source, source_kind=source_kind(source),
            checksum=entry.get("checksum", ""), patch_for=patch_origins(manifest, root, identity, directory),
            workspace="yes" if member else "no", scope=scope, cargo_target_kinds=",".join(targets),
            direct_kinds=",".join(kinds), declared_requirements="",
            direct_workspace_users=",".join(
                f"{user}={'+'.join(sorted(k))}" for user, k in sorted(direct.items())
            ),
        ))
    if by_lock:
        raise ValueError(f"resolved packages missing from Cargo.lock: {sorted(map(str, by_lock))}")
    return rows


def render_rows(rows, overrides):
    coverage = coverage_index(overrides)
    seen = set()
    claimed = {}
    for row in rows:
        identity = row_identity(row)
        seen.add(identity)
        if row["scope"] == "excluded":
            reason = ("Retained upstream Vega sources and fixtures used for conformance"
                      if row["context"] == "vendored-reference" else "Upstream example outside the locked graph")
            if identity in coverage:
                raise ValueError(f"coverage refers to an excluded reference: {identity}")
            row.update(kamotsu_package="", evidence=reason, status="excluded")
            continue
        override = coverage.get(identity)
        # A first-party component can be a member in one workspace and a dependency
        # in another. Its stable target belongs to the identity across all contexts.
        target = override["package"] if override else proposed_package(identity, row["source_kind"] == "path")
        previous = claimed.get(target)
        if previous and previous != identity and not (override and previous in coverage):
            raise ValueError(f"colliding proposed Kamotsu name {target} for {identity}")
        claimed[target] = identity
        row.update(kamotsu_package=target, evidence=override["evidence"] if override else "",
                   status=override["status"] if override else "pending")
    if unknown := coverage.keys() - seen:
        raise ValueError(f"coverage references missing package identities: {sorted(unknown)}")
    output = io.StringIO()
    writer = csv.DictWriter(output, FIELDS, delimiter="\t", lineterminator="\n")
    writer.writeheader()
    writer.writerows(sorted(rows, key=lambda r: (r["cargo_root"], row_identity(r))))
    return output.getvalue()


def render_inventory(root, metadata, lock, manifest, overrides):
    return render_rows(package_rows(root, root, "root", "cargo-metadata", metadata, lock, manifest), overrides)


def read_toml(path):
    with path.open("rb") as stream:
        return tomllib.load(stream)


def tracked_cargo_files(root):
    result = subprocess.check_output(
        ["git", "ls-files", "-z", "--", "Cargo.toml", "*/Cargo.toml", "Cargo.lock", "*/Cargo.lock"], cwd=root,
    )
    return {root / os.fsdecode(item) for item in result.split(b"\0") if item}


def lock_dependency(text, packages_by_name):
    # Cargo.lock v3/v4 references are name, name + version, or name + version + (source).
    match = re.fullmatch(r"(\S+)(?: (\S+))?(?: \(([^)]+)\))?", text)
    if not match:
        raise ValueError(f"invalid Cargo.lock dependency {text!r}")
    name, version, source = match.groups()
    matches = [
        p for p in packages_by_name[name]
        if (version is None or p["version"] == version)
        and (source is None or (p["source"] or "").split("#")[0] == source.split("#")[0])
    ]
    if source and "#" in source:
        matches = [p for p in matches if p["source"] == source]
    if len(matches) != 1:
        raise ValueError(f"ambiguous or missing locked dependency {text!r}")
    return matches[0]["id"]


def local_package(path, manifest, workspace_version):
    p = manifest["package"]
    version = p["version"]
    if version == {"workspace": True}:
        version = workspace_version
    targets = set()
    if "lib" in manifest or (path.parent / "src/lib.rs").is_file():
        lib = manifest.get("lib", {})
        targets.update(lib.get("crate-type", ["proc-macro" if lib.get("proc-macro") else "lib"]))
    if manifest.get("bin") or (path.parent / "src/main.rs").is_file():
        targets.add("bin")
    return dict(name=p["name"], version=version, source=None, manifest_path=str(path),
                targets=[{"kind": sorted(targets)}])


def historical_metadata(directory, lock, locals_by_key, read_manifest=read_toml):
    # Experimental locks can name a graph older than today's manifests. The lock
    # gives exact direct edges but does not distinguish dev, build or target kinds.
    manifest = read_manifest(directory / "Cargo.toml")
    if manifest.get("workspace", {}).get("members") or "package" not in manifest:
        raise ValueError(f"experimental workspace membership must be mapped explicitly: {directory}")
    packages = []
    by_name = defaultdict(list)
    members = []
    for record in lock["package"]:
        name, version, source = record["name"], record["version"], record.get("source")
        if source is None:
            candidates = locals_by_key[(name, version)]
            if len(candidates) != 1:
                raise ValueError(f"cannot identify locked local {name} {version} in {directory}: {list(candidates)}")
            p = dict(next(iter(candidates.values())))
        else:
            p = dict(name=name, version=version, source=source, targets=[])
        p["id"] = (name, version, source)
        if source is None and Path(p["manifest_path"]).parent == directory:
            members.append((p["id"], record))
        packages.append(p)
        by_name[name].append(p)
    if len(members) != 1:
        raise ValueError(f"experimental lock must contain its package at {directory}")
    member_id, member_record = members[0]
    edges = [dict(pkg=lock_dependency(dep, by_name), dep_kinds=[dict(kind="locked-unspecified")])
             for dep in member_record.get("dependencies", [])]
    return dict(packages=packages, workspace_members=[member_id], resolve={"nodes": [dict(id=member_id, deps=edges)]})


def manifest_requirements(manifest):
    tables = [(None, manifest), *manifest.get("target", {}).items()]
    result = {}
    for target, table in tables:
        for kind in ("dependencies", "dev-dependencies", "build-dependencies"):
            for alias, requirement in table.get(kind, {}).items():
                key = "/".join(filter(None, (target, kind, alias)))
                result[key] = requirement
    return json.dumps(result, sort_keys=True, separators=(",", ":"))


def manifest_context(relative, manifest):
    if relative == Path("vendor/vega-prover"):
        return "vendored-reference"
    if relative.parts[0] == "vendor" and "examples" in relative.parts:
        return "vendored-example"
    if relative.parts[0] == "vendor":
        return "standalone-vendor"
    if "fuzz" in relative.parts or "cargo-fuzz" in manifest["package"].get("metadata", {}):
        return "fuzz-harness"
    if relative.parts[0] == "docs":
        return "validation-template"
    if relative.parts[0] in {"tools", "scripts"}:
        return "standalone-tool"
    return "standalone-package"


def repository_rows(root, tracked, root_meta=None):
    # Reuse manifests while resolving locks, but never across inventory runs.
    read_manifest = cache(read_toml)
    root_manifest = read_manifest(root / "Cargo.toml")
    workspace_version = root_manifest.get("workspace", {}).get("package", {}).get("version")
    if root_meta is None:
        root_meta = cargo_metadata(root)
    local_index = defaultdict(dict)
    manifests = {}
    for path in sorted(tracked):
        if path.name != "Cargo.toml":
            continue
        manifest = read_manifest(path)
        if "package" not in manifest:
            continue
        pkg = local_package(path, manifest, workspace_version)
        manifests[path] = manifest, pkg
        local_index[pkg["name"], pkg["version"]][path] = pkg
    for pkg in root_meta["packages"]:
        if pkg["source"] is None:
            local_index[pkg["name"], pkg["version"]][Path(pkg["manifest_path"])] = pkg

    rows = []
    for lock_path in sorted({root / "Cargo.lock"} | {p for p in tracked if p.name == "Cargo.lock"}):
        directory = lock_path.parent
        relative = directory.relative_to(root)
        lock = read_toml(lock_path)
        manifest_path = directory / "Cargo.toml"
        if directory == root:
            context, resolution, metadata = "root", "cargo-metadata", root_meta
        elif relative.parts[0] == "experiments":
            context, resolution = "experiment", "committed-lock"
            metadata = historical_metadata(directory, lock, local_index, read_manifest)
        else:
            context = "standalone-tool" if relative.parts[0] in {"scripts", "tools"} else "standalone-workspace"
            resolution = "cargo-metadata"
            metadata = cargo_metadata(directory)
        if metadata.get("workspace_root") and Path(metadata["workspace_root"]) != directory:
            raise ValueError(f"Cargo resolved {directory} to another workspace")
        rows.extend(package_rows(root, directory, context, resolution, metadata, lock,
                                 read_manifest(manifest_path)))
    covered_paths = {root / r["source"].removeprefix("path:") / "Cargo.toml"
                     for r in rows if r["source"].startswith("path:")}
    for path, (manifest, package) in manifests.items():
        if path in covered_paths:
            continue
        directory = path.parent
        relative = directory.relative_to(root)
        context = manifest_context(relative, manifest)
        source = path_source(directory, root)
        excluded = context in {"vendored-example", "vendored-reference"}
        rows.append(dict(
            cargo_root=relative.as_posix(), context=context, resolution="manifest-only",
            crate=package["name"], version=package["version"], source=source, source_kind=source_kind(source),
            checksum="", patch_for="", workspace="", scope="excluded" if excluded else "manifest-only",
            cargo_target_kinds=",".join(package["targets"][0]["kind"]), direct_kinds="", direct_workspace_users="",
            declared_requirements=manifest_requirements(manifest),
        ))
    return rows


def check_library_sources(makoto_root, overrides):
    for name in sorted({row["package"] for row in coverage_index(overrides).values()}):
        directory = makoto_root / "libraries" / name
        manifest = read_toml(directory / "Kamotsu.toml")
        modules = manifest.get("library", {}).get("modules")
        if manifest.get("package", {}).get("name") != name or not isinstance(modules, list) or not modules:
            raise ValueError(f"{directory}: expected a source library named {name} with exported modules")
        if all(isinstance(module, str) for module in modules) and len(modules) != len(set(modules)):
            raise ValueError(f"{directory}: duplicate library module")
        for module in modules:
            if not isinstance(module, str) or not re.fullmatch(r"[A-Za-z_][A-Za-z0-9_]*", module) or module == "_":
                raise ValueError(f"{directory}: invalid module {module!r}")
            if not (directory / "src" / f"{module}.mkt").is_file():
                raise ValueError(f"{directory}: missing source for module {module}")


def consumer_report(root, metadata, rows, consumer):
    """Show one shortest dependency path per identity in the workspace feature union."""
    identities = {
        p["id"]: (p["name"], p["version"], local_or_remote_source(p, root))
        for p in metadata["packages"]
    }
    records = {row_identity(row): row for row in rows if row["cargo_root"] == "."}
    roots = [i for i in metadata["workspace_members"] if identities[i][0] == consumer]
    if len(roots) != 1:
        raise ValueError(f"expected one root workspace member named {consumer!r}")
    edges = {
        node["id"]: sorted({
            edge["pkg"] for edge in node["deps"]
            if any(kind["kind"] != "dev" for kind in edge["dep_kinds"])
        }, key=identities.get)
        for node in metadata["resolve"]["nodes"]
    }

    def label(package_id):
        name, version, source = identities[package_id]
        return f"{name}@{version} ({source})"

    # Breadth-first discovery fixes the shortest path. Reuse its rendered prefix
    # for each child instead of rebuilding every ancestor's label.
    paths = {roots[0]: label(roots[0])}
    queue = deque(roots)
    report = []
    while queue:
        current = queue.popleft()
        identity = identities[current]
        row = records[identity]
        unfinished = 0
        for child in edges[current]:
            unfinished += records[identities[child]]["status"] != "implemented"
            if child not in paths:
                paths[child] = f"{paths[current]} -> {label(child)}"
                queue.append(child)
        report.append((unfinished, *identity, row["status"], row["kamotsu_package"], paths[current]))
    output = io.StringIO()
    writer = csv.writer(output, delimiter="\t", lineterminator="\n")
    writer.writerow(("unfinished_direct", "crate", "version", "source", "status", "kamotsu_package", "path"))
    writer.writerows(sorted(report))
    return output.getvalue()


def coverage_summary(rows):
    """Count each crate/version/source once even when several lockfiles use it."""
    identities = {row_identity(row): row["status"] for row in rows}
    counts = Counter(identities.values())
    packages = {r["kamotsu_package"] for r in rows if r["status"] in {"partial", "implemented"}}
    return (
        f"Kamotsu libraries = {len(packages)}, distinct Rust identities = {len(identities)} "
        f"({counts['implemented']} implemented, {counts['partial']} partial, "
        f"{counts['pending']} pending, {counts['excluded']} excluded)"
    )


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__)
    mode = parser.add_mutually_exclusive_group()
    mode.add_argument("--check", action="store_true", help="check the existing table (default)")
    mode.add_argument("--write", action="store_true", help="write the generated table")
    mode.add_argument("--needed-by", metavar="MEMBER",
                      help="check drift and print the member's normal and build dependencies as TSV")
    parser.add_argument("--makoto-root", type=Path, help="also verify covered source-library manifests and modules")
    args = parser.parse_args(argv)
    coverage_path = ROOT / COVERAGE
    inventory_path = ROOT / INVENTORY
    try:
        overrides = json.loads(coverage_path.read_text(encoding="utf-8"))
        if not isinstance(overrides, list):
            raise ValueError("coverage file must contain an array")
        if args.makoto_root:
            check_library_sources(args.makoto_root, overrides)
        metadata = cargo_metadata(ROOT)
        rows = repository_rows(ROOT, tracked_cargo_files(ROOT), metadata)
        result = render_rows(rows, overrides).encode("utf-8")
        if args.write:
            inventory_path.write_bytes(result)
        elif not inventory_path.exists() or inventory_path.read_bytes() != result:
            raise ValueError(f"{INVENTORY} is stale; run {Path(__file__).name} --write")
        if args.needed_by:
            sys.stdout.write(consumer_report(ROOT, metadata, rows, args.needed_by))
            return 0
        counts = Counter(row["cargo_root"] for row in rows)
        locked = {row["cargo_root"] for row in rows if row["resolution"] != "manifest-only"}
        for directory in sorted(locked):
            print(f"{directory}/Cargo.lock: {counts[directory]} packages")
        print(f"{INVENTORY}: {len(rows)} package/context records")
        print(coverage_summary(rows))
        return 0
    except (OSError, ValueError, KeyError, subprocess.CalledProcessError) as exc:
        print(exc, file=sys.stderr)
        return 1


if __name__ == "__main__":
    sys.exit(main())
