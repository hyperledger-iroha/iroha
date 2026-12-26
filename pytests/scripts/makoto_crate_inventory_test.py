"""Check deterministic locked-package identity, dependency role, coverage and drift."""

import csv
import importlib.util
import io
import json
from pathlib import Path

import pytest


ROOT = Path(__file__).resolve().parents[2]
SPEC = importlib.util.spec_from_file_location("makoto_crate_inventory", ROOT / "scripts/makoto_crate_inventory.py")
inventory = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(inventory)
REGISTRY = "registry+https://github.com/rust-lang/crates.io-index"
GIT = "git+https://example.org/crypto?branch=checked#c0ffee"


def scenario(root):
    def pkg(identifier, name, version, source, directory=""):
        return {
            "id": identifier, "name": name, "version": version, "source": source,
            "manifest_path": str(root / directory / "Cargo.toml"),
            "targets": [{"kind": ["bin" if identifier == "owner" else "lib"]}],
        }

    packages = [
        pkg("owner", "Host", "2.0.0", None, "apps/host"),
        pkg("lib", "my-lib", "2.0.0", None, "crates/my-lib"),
        pkg("patched", "crypto-core", "1.0.0", None, "vendor/crypto-core"),
        pkg("older", "crypto-core", "0.9.0", REGISTRY),
        pkg("remote", "crypto-core", "1.0.0", GIT),
    ]
    deps = [
        {"name": "renamed", "pkg": "patched", "dep_kinds": [{"kind": None, "target": "cfg(unix)"}]},
        {"name": "crypto_older", "pkg": "older", "dep_kinds": [{"kind": "dev", "target": None}]},
        {"name": "my_lib", "pkg": "lib", "dep_kinds": [{"kind": "build", "target": None}]},
    ]
    metadata = {
        "packages": packages, "workspace_members": ["lib", "owner"],
        "resolve": {"nodes": [{"id": p["id"], "deps": deps if p["id"] == "owner" else []} for p in packages]},
    }
    lock = {"package": [
        {k: p[k] for k in ("name", "version", "source") if p[k] is not None} for p in packages
    ] + [{"name": "crypto-core", "version": "1.0.0", "source": REGISTRY, "checksum": "cafe"}]}
    manifest = {"patch": {"crates-io": {
        "crypto-patch": {"package": "crypto-core", "path": "vendor/crypto-core"},
        "crypto-git": {"package": "crypto-core", "git": "https://example.org/crypto", "branch": "checked"},
    }}}
    return metadata, lock, manifest


def render(root, overrides=()):
    return inventory.render_inventory(root, *scenario(root), overrides)


def test_exact_ids_kinds_paths_patches_and_locked_only(tmp_path):
    rows = list(csv.DictReader(io.StringIO(render(tmp_path)), delimiter="\t"))
    assert len(rows) == 6
    by_source = {(r["crate"], r["version"], r["source"]): r for r in rows}
    assert by_source["Host", "2.0.0", "path:apps/host"]["cargo_target_kinds"] == "bin"
    patched = by_source["crypto-core", "1.0.0", "path:vendor/crypto-core"]
    assert (patched["scope"], patched["direct_workspace_users"], patched["source_kind"], patched["patch_for"]) == (
        "workspace-direct", "Host=normal", "vendor", "crates-io",
    )
    local = by_source["my-lib", "2.0.0", "path:crates/my-lib"]
    assert (local["workspace"], local["scope"], local["direct_kinds"]) == ("yes", "workspace", "build")
    assert by_source["crypto-core", "0.9.0", REGISTRY]["direct_kinds"] == "dev"
    assert by_source["crypto-core", "1.0.0", GIT]["patch_for"] == "crates-io"
    different_git = GIT.replace("branch=checked", "branch=other")
    assert inventory.patch_origins(scenario(tmp_path)[2], tmp_path, ("crypto-core", "1.0.0", different_git)) == ""
    locked_only = by_source["crypto-core", "1.0.0", REGISTRY]
    assert (locked_only["checksum"], locked_only["scope"], locked_only["patch_for"]) == ("cafe", "transitive-locked", "")
    assert {r["status"] for r in rows} == {"pending"}
    assert len({r["kamotsu_package"] for r in rows}) == len(rows)
    assert render(tmp_path) == render(tmp_path / "another-checkout")
    long_name = "windows-" + "x" * 90
    assert len(inventory.proposed_package((long_name, "99.0.0", REGISTRY), False)) <= 64


def test_override_requires_exact_id_and_allows_explicit_shared_library(tmp_path):
    override = {
        "crate": "crypto-core", "version": "1.0.0", "source": GIT,
        "package": "crypto", "status": "partial", "evidence": "vectors/sha256",
    }
    other = dict(override, source=REGISTRY)
    rows = list(csv.DictReader(io.StringIO(render(tmp_path, [override, other])), delimiter="\t"))
    covered = [row for row in rows if row["kamotsu_package"] == "crypto"]
    assert len(covered) == 2
    assert all(row["evidence"] == "vectors/sha256" and row["status"] == "partial" for row in covered)
    with pytest.raises(ValueError, match="missing package"):
        render(tmp_path, [dict(override, version="99.0.0")])
    with pytest.raises(ValueError, match="duplicate coverage"):
        render(tmp_path, [override, override])
    with pytest.raises(ValueError, match="invalid Kamotsu package"):
        render(tmp_path, [dict(override, package="not a name")])
    with pytest.raises(ValueError, match="invalid coverage entry"):
        render(tmp_path, [dict(override, evidence="")])


def test_checkout_drift_and_ambiguous_identity_fail(tmp_path):
    metadata, lock, manifest = scenario(tmp_path)
    lock["package"].pop(0)
    with pytest.raises(ValueError, match="missing from Cargo.lock"):
        inventory.render_inventory(tmp_path, metadata, lock, manifest, [])
    metadata, lock, manifest = scenario(tmp_path)
    metadata["packages"].append(dict(metadata["packages"][0], id="substituted"))
    with pytest.raises(ValueError, match="ambiguous Cargo.lock"):
        inventory.render_inventory(tmp_path, metadata, lock, manifest, [])
    metadata, lock, manifest = scenario(tmp_path)
    lock["package"].append(dict(lock["package"][-1]))
    with pytest.raises(ValueError, match="duplicate lock package"):
        inventory.render_inventory(tmp_path, metadata, lock, manifest, [])
    metadata, lock, manifest = scenario(tmp_path)
    lock["package"].append({"name": "unknown-local", "version": "1.0.0"})
    with pytest.raises(ValueError, match="must resolve the path"):
        inventory.render_inventory(tmp_path, metadata, lock, manifest, [])


def test_cli_write_and_check_detect_changed_coverage(tmp_path, monkeypatch):
    monkeypatch.setattr(inventory, "ROOT", tmp_path)
    metadata = {
        "packages": [{"id": "x", "name": "x", "version": "1", "source": None,
                      "manifest_path": str(tmp_path / "Cargo.toml"), "targets": [{"kind": ["proc-macro"]}]}],
        "workspace_members": ["x"], "resolve": {"nodes": [{"id": "x", "deps": []}]},
    }
    monkeypatch.setattr(inventory, "cargo_metadata", lambda root: metadata)
    monkeypatch.setattr(inventory, "tracked_cargo_files", lambda root: set())
    (tmp_path / "specs").mkdir()
    (tmp_path / "Cargo.toml").write_text("[workspace]\n")
    (tmp_path / "Cargo.lock").write_text('[[package]]\nname = "x"\nversion = "1"\n')
    assert inventory.main(["--write"]) == 1  # Missing coverage must never erase existing progress.
    (tmp_path / inventory.COVERAGE).write_text("[]")
    assert inventory.main(["--check"]) == 1
    assert inventory.main(["--write"]) == inventory.main([]) == 0
    (tmp_path / inventory.COVERAGE).write_text(json.dumps([dict(
        crate="x", version="1", source="path:.", package="x", status="partial", evidence="tests/x",
    )]))
    assert inventory.main(["--check"]) == 1
    assert inventory.main(["--write"]) == inventory.main(["--check"]) == 0


def test_optional_source_library_validation(tmp_path):
    coverage = [dict(crate="x", version="1", source=REGISTRY, status="partial", package="x", evidence="vectors")]
    lib = tmp_path / "libraries/x"
    (lib / "src").mkdir(parents=True)
    manifest = lib / "Kamotsu.toml"
    manifest.write_text('[package]\nname="x"\n[library]\nmodules=["bits"]\n')
    with pytest.raises(ValueError, match="missing source"):
        inventory.check_library_sources(tmp_path, coverage)
    (lib / "src/bits.mkt").write_text("pub fn one() -> u8 { 1 }\n")
    inventory.check_library_sources(tmp_path, coverage)
    manifest.write_text('[package]\nname="different"\n[library]\nmodules=["bits"]\n')
    with pytest.raises(ValueError, match="source library named x"):
        inventory.check_library_sources(tmp_path, coverage)
    manifest.write_text('[package]\nname="x"\n[library]\nmodules=["../escape"]\n')
    with pytest.raises(ValueError, match="invalid module"):
        inventory.check_library_sources(tmp_path, coverage)


def test_experiment_lock_identities_and_source_specific_direct_edges(tmp_path):
    directory = tmp_path / "experiments/standalone"
    directory.mkdir(parents=True)
    path = directory / "Cargo.toml"
    path.write_text('[package]\nname="exp"\nversion="1"\n[workspace]\n')
    record = inventory.local_package(path, inventory.read_toml(path), None)
    lock = {"package": [
        {"name": "exp", "version": "1", "dependencies": [f"lib 2 ({REGISTRY})", "lib 3"]},
        {"name": "lib", "version": "2", "source": REGISTRY},
        {"name": "lib", "version": "2", "source": GIT},
        {"name": "lib", "version": "3", "source": GIT},
    ]}
    local = {("exp", "1"): {path: record}}
    metadata = inventory.historical_metadata(directory, lock, local)
    rows = inventory.package_rows(tmp_path, directory, "experiment", "committed-lock", metadata, lock, {})
    observed = {(r["version"], r["source"]): (r["scope"], r["direct_kinds"]) for r in rows}
    assert observed["2", REGISTRY] == ("workspace-direct", "locked-unspecified")
    assert observed["2", GIT] == ("transitive-locked", "")
    assert observed["3", GIT] == ("workspace-direct", "locked-unspecified")
    lock["package"][0]["dependencies"] = ["lib 2"]
    with pytest.raises(ValueError, match="ambiguous or missing locked dependency"):
        inventory.historical_metadata(directory, lock, local)


def test_repository_reuses_manifests_only_within_one_report(tmp_path, monkeypatch):
    root = tmp_path / "Cargo.toml"
    experiment = tmp_path / "experiments/demo/Cargo.toml"
    standalone = tmp_path / "tools/helper/Cargo.toml"
    for path in (experiment, standalone):
        path.parent.mkdir(parents=True)
    root.with_name("Cargo.lock").write_text("package=[]\n")
    experiment.write_text('[package]\nname="demo"\nversion="1"\n')
    lock = experiment.with_name("Cargo.lock")
    lock.write_text('[[package]]\nname="demo"\nversion="1"\n')
    standalone.write_text('[package]\nname="helper"\nversion.workspace=true\n[lib]\n')
    metadata = {"packages": [], "workspace_members": [], "resolve": {"nodes": []}}
    reads = []
    read_toml = inventory.read_toml

    def read(path):
        reads.append(path)
        return read_toml(path)

    monkeypatch.setattr(inventory, "read_toml", read)
    for version in ("1", "2"):
        root.write_text(f'[workspace.package]\nversion="{version}"\n')
        reads.clear()
        rows = inventory.repository_rows(tmp_path, {root, experiment, standalone, lock}, metadata)
        assert [(r["crate"], r["version"]) for r in rows] == [("demo", "1"), ("helper", version)]
        assert rows[1]["cargo_target_kinds"] == "lib"
        assert all(reads.count(path) == 1 for path in (root, experiment, standalone))


def test_all_tracked_cargo_contexts_match_committed_locks_and_gaps():
    rows = list(csv.DictReader((ROOT / inventory.INVENTORY).open(), delimiter="\t"))
    tracked = inventory.tracked_cargo_files(ROOT)
    tracked_locks = {p for p in tracked if p.name == "Cargo.lock"}
    contexts = {r["cargo_root"] for r in rows if r["resolution"] != "manifest-only"}
    assert contexts == {p.parent.relative_to(ROOT).as_posix() for p in tracked_locks}
    for lock in tracked_locks:
        context = lock.parent.relative_to(ROOT).as_posix()
        scoped = [r for r in rows if r["cargo_root"] == context]
        locked = inventory.read_toml(lock)["package"]
        assert len(scoped) == len(locked)
        assert {(r["crate"], r["version"], None if r["source"].startswith("path:") else r["source"]) for r in scoped} == {
            (p["name"], p["version"], p.get("source")) for p in locked
        }

    by_path = {}
    targets = {}
    for r in rows:
        if r["source"].startswith("path:"):
            by_path.setdefault(r["source"][5:], []).append(r)
        if r["status"] != "excluded":
            key = (r["crate"], r["version"], r["source"])
            assert targets.setdefault(key, r["kamotsu_package"]) == r["kamotsu_package"]
    for path in tracked:
        if path.name == "Cargo.toml" and "package" in inventory.read_toml(path):
            assert path.parent.relative_to(ROOT).as_posix() in by_path
    fuzz = by_path["fuzz"][0]
    assert (fuzz["scope"], fuzz["resolution"], fuzz["context"]) == ("manifest-only", "manifest-only", "fuzz-harness")
    assert "dependencies/libfuzzer-sys" in json.loads(fuzz["declared_requirements"])
    vega = by_path["vendor/vega-prover"][0]
    assert (vega["scope"], vega["status"], vega["kamotsu_package"]) == ("excluded", "excluded", "")


def test_summary_distinguishes_versions_from_packages_and_contexts():
    first = dict(crate="a", version="1", source="registry", status="partial", kamotsu_package="a")
    rows = [
        first, dict(first, cargo_root="tool"), dict(first, version="2", status="implemented"),
        dict(first, source="path:vendor/a", status="pending", kamotsu_package="proposed"),
        dict(first, crate="reference", status="excluded", kamotsu_package=""),
    ]
    assert inventory.coverage_summary(rows) == (
        "Kamotsu libraries = 1, distinct Rust identities = 4 "
        "(1 implemented, 1 partial, 1 pending, 1 excluded)"
    )


def test_consumer_report_follows_renames_build_and_target_edges_without_dev(tmp_path):
    metadata, _, _ = scenario(tmp_path)
    rows = list(csv.DictReader(io.StringIO(render(tmp_path)), delimiter="\t"))
    nodes = {n["id"]: n for n in metadata["resolve"]["nodes"]}
    # Reach the git source through two parents. Keep only the shortest path.
    for parent in ("patched", "lib"):
        nodes[parent]["deps"].append({"pkg": "remote", "dep_kinds": [{"kind": None}]})
    next(r for r in rows if r["source"] == GIT)["status"] = "implemented"
    text = inventory.consumer_report(tmp_path, metadata, rows, "Host")
    report = list(csv.DictReader(io.StringIO(text), delimiter="\t"))
    assert len(report) == 4
    assert [row["unfinished_direct"] for row in report] == ["0", "0", "0", "2"]
    assert {row["source"] for row in report} == {
        "path:apps/host", "path:crates/my-lib", "path:vendor/crypto-core", GIT,
    }
    path = next(row["path"] for row in report if row["source"] == GIT)
    assert path == (
        "Host@2.0.0 (path:apps/host) -> crypto-core@1.0.0 (path:vendor/crypto-core)"
        f" -> crypto-core@1.0.0 ({GIT})"
    )
    nodes["owner"]["deps"].reverse()
    assert inventory.consumer_report(tmp_path, metadata, rows, "Host") == text
    with pytest.raises(ValueError, match="workspace member"):
        inventory.consumer_report(tmp_path, metadata, rows, "unknown")
