"""Exercise worker orchestration with synthetic Cargo events and no native commands."""

import json
from pathlib import Path
import struct
import subprocess
from types import SimpleNamespace

import pytest

import prepare_parliament_ballot_workers as driver
from check_parliament_ballot_cold_test import arguments


def packages(repo):
    return {repo / "crates" / name for name in (driver.BALLOT, driver.PROOF, "iroha_zkp_vole",
            "iroha_data_model", "norito")} | {repo / "vendor/aes"}


def cargo_events(repo, root, mode):
    for name in (driver.WORKER, driver.GENERATOR, driver.BALLOT, driver.PROOF, "iroha_zkp_vole", "aes"):
        example = name in (driver.WORKER, driver.GENERATOR)
        directory = repo / "crates" / (driver.BALLOT if example else name)
        features = ["accel"] if mode == "accel" else []
        if name == "aes":
            directory = repo / "vendor/aes"
            features = ["hardware", "zeroize"] if mode == "accel" else ["zeroize"]
        yield {"reason": "compiler-artifact", "package_id": "path+" + directory.as_uri() + "#1.2.3",
               "manifest_path": str(directory / "Cargo.toml"), "features": features,
               "profile": {"opt_level": "3", "debug_assertions": False, "overflow_checks": False, "test": False},
               "target": {"name": name, "kind": ["example" if example else "lib"],
                          "src_path": str(directory / "examples" / (name + ".rs")) if example else str(directory / "src/lib.rs")},
               "executable": str(root / "target/release/examples" / name) if example else None, "fresh": False}
    yield {"reason": "build-finished", "success": True}


def test_busy_host_stops_before_launch_and_command_is_private(tmp_path, monkeypatch):
    for busy in ("cargo", "rustc", "leanchecker"):
        monkeypatch.setattr(subprocess, "check_output", lambda *a, name=busy, **kw: f"/path/to/{name}\n")
        with pytest.raises(ValueError, match=f"build in progress .*{busy}"):
            driver.run(tmp_path / "test", ["example"])
    assert list(tmp_path.iterdir()) == []
    monkeypatch.setattr(subprocess, "check_output", lambda *a, **kw: "/bin/ps\n")
    monkeypatch.setenv("TEST_SECRET", "never-record-this")
    monkeypatch.setenv("RUSTFLAGS", "-C target-cpu=native")
    calls = []

    def fake_run(argv, *, cwd, stdout, stderr, check, env):
        assert cwd == driver.ROOT and not check
        assert env["CARGO_BUILD_JOBS"] == "1" and env["CARGO_NET_OFFLINE"] == "true"
        assert "TEST_SECRET" not in env and "RUSTFLAGS" not in env
        calls.append(argv)
        stdout.write(b"raw output")
        stderr.write(b"raw error")
        return subprocess.CompletedProcess(argv, 23)

    monkeypatch.setattr(subprocess, "run", fake_run)
    with pytest.raises(subprocess.CalledProcessError):
        driver.run(tmp_path / "test", ["example", 1])
    assert (tmp_path / "test.exit").read_text() == "23\n"
    assert (tmp_path / "test.out").read_bytes() == b"raw output"
    assert (tmp_path / "test.err").read_bytes() == b"raw error"
    assert "never-record-this" not in (tmp_path / "test.command.json").read_text()
    with pytest.raises(FileExistsError):
        driver.run(tmp_path / "test", ["example", 1])
    (tmp_path / "partial.exit").write_text("previous\n")
    with pytest.raises(FileExistsError):
        driver.run(tmp_path / "partial", ["example", 1])
    assert (tmp_path / "partial.exit").read_text() == "previous\n"
    assert not (tmp_path / "partial.command.json").exists()
    assert calls == [["example", "1"]]


@pytest.mark.parametrize("problem", ["wrong_mode", "extra_features", "unrecorded", "duplicate", "stale",
                                    "unfinished", "after_finish", "external", "failed"])
def test_cargo_feature_and_artifact_refusals(tmp_path, problem):
    rows = list(cargo_events(driver.ROOT, tmp_path, "accel"))
    if problem == "wrong_mode":
        rows[-2]["features"] = ["zeroize"]
    elif problem == "extra_features":
        rows[3]["features"].append("diagnostics")
    elif problem == "unrecorded":
        rows[0]["manifest_path"] = str(driver.ROOT / "crates/other/Cargo.toml")
    elif problem == "duplicate":
        rows.insert(0, rows[0])
    elif problem == "stale":
        rows[0]["fresh"] = True
    elif problem == "unfinished":
        rows.pop()
    elif problem == "after_finish":
        rows.append(rows[0])
    elif problem == "external":
        rows[2]["manifest_path"] = str(tmp_path / "Cargo.toml")
    else:
        rows[-1]["success"] = False
    stream = tmp_path / "cargo"
    stream.write_text("".join(json.dumps(event) + "\n" for event in rows))
    with pytest.raises(ValueError):
        driver.artifacts(stream, "accel", packages(driver.ROOT))


def fake_checkout(tmp_path, monkeypatch):
    repo, root = tmp_path / "source", tmp_path / "workers"
    monkeypatch.setattr(driver, "ROOT", repo)
    monkeypatch.setattr(driver.cold, "ROOT", repo)
    root.mkdir()
    for relative in {*driver.cold.REQUIRED_SOURCES, "rust-toolchain.toml", ".cargo/config.toml",
                     driver.ledger.WORKER + "/site_counter.c", driver.ledger.WORKER + "/site_counter_test.c",
                     "crates/iroha_parliament_ballot/examples/canonical_resource_fixtures.rs",
                     "crates/iroha_data_model/build.rs", "crates/norito/native/example.c"}:
        source = repo / relative
        source.parent.mkdir(parents=True, exist_ok=True)
        source.write_text("source")
    for package in packages(repo):
        package.mkdir(parents=True, exist_ok=True)
        (package / "Cargo.toml").write_text("manifest")
    (repo / "rust-toolchain.toml").write_text('[toolchain]\nchannel = "1.99.1"\n')
    return repo, root


def simulated_build(tmp_path, monkeypatch, change=None):
    """Run the actual recorder against simulated tools and inspect its serialized artifacts."""
    repo, root = fake_checkout(tmp_path, monkeypatch)
    example = root / "target/release/examples"
    example.mkdir(parents=True)
    source = repo / "crates/iroha_data_model/Cargo.toml"
    calls = []

    def run(command, *, cwd, stdout, stderr, env, check):
        calls.append(command)
        if command[:2] == ["cargo", "tree"]:
            data = "".join(f"{p.name} v1.2.3 ({p}) (*)\n" for p in packages(repo))
        elif command[:2] == ["cargo", "build"]:
            mode = "accel" if "--features" in command else "portable"
            data = "".join(json.dumps(item) + "\n" for item in cargo_events(repo, root, mode))
            for name in (driver.WORKER, driver.GENERATOR):
                (example / name).write_text(f"{mode} {name}")
            if change == "during":
                source.write_text("concurrent edit")
        else:
            compiler = command[0] == "rustc"
            revision = driver.ledger.model.RUST_REVISION if compiler else "1" * 40
            version = "1.99.1" if compiler else "1.99.0"
            data = (f"{command[0]} {version} ({revision[:9]} 2026-10-13)\n"
                    f"host: {driver.TARGET}\nrelease: {version}\ncommit-hash: {revision}\n")
            if compiler:
                data += "binary: rustc\n"
        stdout.write(data.encode())
        return subprocess.CompletedProcess(command, 0)

    monkeypatch.setattr(driver, "idle", lambda: None)
    monkeypatch.setattr(driver.subprocess, "run", run)
    monkeypatch.setattr(driver.ledger.worker_image.Image, "load",
                        lambda path: SimpleNamespace(sha256=driver.probe.digest(path.read_bytes())))
    driver.build(root)
    return repo, root, calls, source


@pytest.mark.parametrize("change", [None, "during", "source", "binary", "generator", "log"])
def test_mode_order_and_source_correspondence(tmp_path, monkeypatch, change):
    if change == "during":
        with pytest.raises(ValueError, match="during build"):
            simulated_build(tmp_path, monkeypatch, change)
        assert not (tmp_path / "workers/accel/build-record.json").exists()
        return
    repo, root, calls, source = simulated_build(tmp_path, monkeypatch, change)
    assert [cmd for cmd in calls if cmd[:2] == ["cargo", "build"]] == [
        driver.compile_command("accel"), driver.compile_command("portable")]
    assert driver.compile_command("accel") == driver.compile_command("portable") + ["--features", "accel"]
    assert driver.compile_command("portable")[2:4] == ["--jobs", "1"]
    recorded = driver.bound_inputs(root)
    assert source in recorded and repo / driver.ledger.WORKER / "site_counter.c" in recorded
    for mode in driver.ledger.MODES:
        assert (root / mode / driver.WORKER).read_text() == mode + " " + driver.WORKER
    if change:
        file = {"source": source, "binary": root / "accel" / driver.WORKER,
                "generator": root / "portable" / driver.GENERATOR, "log": root / "build-accel.out"}[change]
        file.chmod(0o600)
        file.write_text("tampered")
        with pytest.raises(ValueError, match="changed"):
            driver.bound_inputs(root)


@pytest.mark.parametrize("wrong", ["hits", "branch", None])
def test_counter_requires_both_threads_and_rejects_stale_page(tmp_path, monkeypatch, wrong):
    calls = []

    def run(log, command, *, observer=None, expected=0):
        calls.append(log.name)
        env = driver.ledger.build_environment(log.parent, {"HOME": "/home/test", "PATH": "/bin"})
        driver.probe.save_json(log.with_suffix(".command.json"), {"argv": list(map(str, command)),
                               "env": {**env, **(observer or {})}, "cwd": str(driver.ROOT)})
        log.with_suffix(".exit").write_text(f"{expected}\n")
        log.with_suffix(".out").write_text("Apple clang version 17.0.0\n" if log.name == "clang" else "")
        log.with_suffix(".err").write_bytes(b"")
        if log.name.startswith("compile-"):
            command[-1].write_bytes(b"test")
        elif log.name == "test-address":
            log.with_suffix(".out").write_text("100004000\n")
            return log.with_suffix(".out")
        elif log.name == "counter-test":
            page = Path(observer["SITE_COUNTER_FILE"])
            data = bytearray(page.read_bytes())
            for i in range(6):
                struct.pack_into("<Q", data, 24 + i * 16, 2 if wrong == "hits" and i == 5 else 9)
            struct.pack_into("<Q", data, 112, 1)
            page.write_bytes(data)
        elif log.name == "reject-stale":
            assert observer and expected == 75
        elif log.name == "reject-branch":
            assert expected == 76
            page = Path(observer["SITE_COUNTER_FILE"])
            data = bytearray(page.read_bytes())
            assert data == driver.sites.page([0x100004000 + 24])
            struct.pack_into("<Q", data, 112, 1)
            struct.pack_into("<Q", data, 24, int(wrong == "branch"))
            page.write_bytes(data)

    monkeypatch.setattr(driver, "run", run)
    if wrong:
        with pytest.raises(ValueError, match="self-test" if wrong == "hits" else "non-fall-through"):
            driver.counter(tmp_path)
        assert not (tmp_path / "counter.json").exists()
    else:
        driver.counter(tmp_path)
        assert calls[-2:] == ["reject-stale", "reject-branch"]
        assert len(json.loads((tmp_path / "counter.json").read_text())["counts"]) == 6


def test_same_public_pairs_fresh_mining_and_disjoint_campaigns(tmp_path, monkeypatch):
    args = arguments(tmp_path, names=driver.cold.FULL)
    assert args
    calls = []
    monkeypatch.setattr(driver, "bound_inputs", lambda root: {})

    def run(log, command):
        calls.append(command)
        if log.name.startswith("mine-"):
            (_, destination, count, threads, variant, *flags) = command
            assert destination.name == f"s{count}-{variant}" and threads == 1
            assert flags == (["--max-context"] if count == "1000" else [])
            (tmp_path / destination.name).rename(destination)
        if log.name in ("cold-accel", "shapes-portable"):
            raise subprocess.CalledProcessError(1, command)

    monkeypatch.setattr(driver, "run", run)
    driver.fixtures(tmp_path, 1)
    assert len(calls) == 6
    calls.clear()
    assert driver.collect(tmp_path, 2) == 1
    assert len(calls) == 2 and all(cmd.count("--fixture") == 6 and "--counter" not in cmd for cmd in calls)
    assert all(cmd[2] == "scripts/check_parliament_ballot_cold.py" for cmd in calls)
    calls.clear()
    (tmp_path / driver.COUNTER).write_bytes(b"test")
    monkeypatch.setattr(driver.ledger, "checked_counter", lambda root, repo: driver.probe.digest(b"test"))
    assert driver.collect(tmp_path, None) == 1
    assert len(calls) == 8
    assert [cmd.count("--fixture") for cmd in calls] == [6, 0, 1, 6] * 2
    assert all("--samples" not in cmd for cmd in calls)
    assert all(calls[i][calls[i].index("--fixture") + 1].name == "s3-valid" for i in (2, 6))
    assert all(calls[i][2] == "scripts/parliament_ballot_worker_refusals.py" for i in (1, 5))
    (tmp_path / "fixtures/s3-valid/manifest.json").write_text("{}")
    with pytest.raises(ValueError):
        driver.collect(tmp_path, 1)
    assert len(calls) == 8


def test_gate_coverage_private_output_and_independent_failures(tmp_path, monkeypatch):
    calls = []
    monkeypatch.setattr(driver, "idle", lambda: None)
    monkeypatch.setattr(driver.platform, "system", lambda: "Darwin")
    monkeypatch.setattr(driver.platform, "machine", lambda: "arm64")

    def run(log, command):
        calls.append(command)
        if len(calls) == 1:
            raise subprocess.CalledProcessError(2, command)

    monkeypatch.setattr(driver, "run", run)
    root = tmp_path / "workers"
    root.mkdir(mode=0o700)
    args = ["--workers", str(root)]
    assert driver.main(args + ["--stage", "build"]) == 1 and not calls
    with pytest.raises(SystemExit):
        driver.main(args + ["--stage", "cold"])
    assert driver.main(args + ["--stage", "check"]) == 1
    assert [Path(cmd[2]).stem for cmd in calls] == list(driver.GATES)
    assert all(cmd[-3:] == ["--workers", root.resolve(), "--require-complete"] for cmd in calls)
    root.chmod(0o755)
    assert driver.main(args + ["--stage", "check"]) == 1 and len(calls) == 4


@pytest.fixture
def evidence(tmp_path, monkeypatch):
    repo, root, _, _ = simulated_build(tmp_path, monkeypatch)
    return driver.ledger.Evidence(root, repo)


def test_real_build_obligation_replays_both_modes_and_all_raw_logs(evidence):
    facts = driver.ledger.current_executables(evidence)
    assert set(facts) == {"accel", "portable"}
    originals = driver.bound_inputs(evidence.root)
    for mode in evidence.modes:
        record = mode.json("build-record.json")
        assert facts[mode.name]["worker_sha256"] == driver.probe.digest(mode.worker)
        commands = driver.ledger.build_commands(mode.name)
        assert set(commands) == {"cargo", "rustc", "tree-" + mode.name, "build-" + mode.name}
        expected = {f"{stage}.{suffix}" for stage in commands for suffix in ("command.json", "exit", "out", "err")}
        assert record["build_inputs_sha256"] == {name: originals[evidence.root / name] for name in expected}


def rewrite_transcript(evidence, file, content):
    """Update hashes too, so the ledger must reject the changed semantics independently."""
    path = evidence.root / file
    path.write_bytes(content)
    for mode in evidence.modes:
        record = mode.json("build-record.json")
        if file in record["build_inputs_sha256"]:
            digest = driver.probe.digest(content)
            record["build_inputs_sha256"][file] = digest
            if file == "rustc.out":
                record["compiler"] = content.decode()
            if file == f"build-{mode.name}.out":
                record["cargo_output_sha256"] = digest
            (mode.directory / "build-record.json").write_text(json.dumps(record))


@pytest.mark.parametrize("stage,change", [
    ("cargo", "cwd"), ("rustc", "wrapper"), ("tree-accel", "offline"),
    ("tree-portable", "path"), ("build-portable", "features"), ("build-accel", "jobs"),
    ("build-accel", "flags"), ("build-portable", "target"), ("build-portable", "unlock"),
    ("build-accel", "jobs_env"), ("cargo", "extra"), ("rustc", "auto_install"),
])
def test_rehashed_build_invocation_or_environment_is_refused(evidence, stage, change):
    member = stage + ".command.json"
    data = json.loads((evidence.root / member).read_bytes())
    if change == "cwd":
        data["cwd"] = str(evidence.root)
    elif change == "features":
        data["argv"].extend(["--features", "accel"])
    elif change == "jobs":
        data["argv"][3] = "2"
    elif change == "unlock":
        data["argv"].remove("--locked")
    elif change == "extra":
        data["extra"] = "unrequested"
    else:
        key, value = {
            "wrapper": ("RUSTC_WRAPPER", "/other"), "offline": ("CARGO_NET_OFFLINE", "false"),
            "path": ("PATH", "/another"), "flags": ("RUSTFLAGS", "-C target-cpu=native"),
            "target": ("CARGO_TARGET_DIR", "/different"), "jobs_env": ("CARGO_BUILD_JOBS", "8"),
            "auto_install": ("RUSTUP_AUTO_INSTALL", "1"),
        }[change]
        data["env"][key] = value
    rewrite_transcript(evidence, member, json.dumps(data).encode())
    with pytest.raises(ValueError, match="command, working directory or environment"):
        driver.ledger.current_executables(evidence)
    with pytest.raises(ValueError, match="command, working directory or environment"):
        driver.bound_inputs(evidence.root)


@pytest.mark.parametrize("member,error", [
    ("rustc.exit", "unsuccessful"), ("cargo.exit", "unsuccessful"), ("tree-portable.exit", "unsuccessful"),
    ("build-accel.exit", "unsuccessful"), ("rustc.out", "ambiguous rustc"), ("cargo.out", "wrong cargo"),
    ("tree-accel.out", "incomplete local cargo tree"),
])
def test_rehashed_failures_wrong_compiler_or_partial_tree_are_refused(evidence, member, error):
    contents = (evidence.root / member).read_bytes()
    if member.endswith(".exit"):
        contents = b"1\n"
    elif member == "rustc.out":
        contents += b"release: 1.99.1\n"
    elif member == "cargo.out":
        contents = contents.replace(driver.TARGET.encode(), b"another-target")
    else:
        contents = b"no local packages\n"
    rewrite_transcript(evidence, member, contents)
    with pytest.raises(ValueError, match=error):
        driver.ledger.current_executables(evidence)


@pytest.mark.parametrize("change,error", [
    ("source", "mismatched example"), ("profile", "release profile"), ("fresh", "mismatched example"),
    ("finished", "unsuccessful"), ("path", "dependency inventory"), ("features", "provider or features"),
])
def test_rehashed_cargo_output_cannot_substitute_an_artifact(evidence, change, error):
    member = "build-portable.out"
    events = [json.loads(line) for line in (evidence.root / member).read_text().splitlines()]
    if change == "source":
        events[0]["target"]["src_path"] = events[1]["target"]["src_path"]
    elif change == "profile":
        events[0]["profile"]["opt_level"] = "0"
    elif change == "fresh":
        events[1]["fresh"] = True
    elif change == "finished":
        events[-1]["success"] = 1
    elif change == "path":
        events[0]["package_id"] = events[-2]["package_id"]
    elif change == "features":
        events[-2]["features"].insert(0, "hardware")
    rewrite_transcript(evidence, member, "".join(json.dumps(item) + "\n" for item in events).encode())
    with pytest.raises(ValueError, match=error):
        driver.ledger.current_executables(evidence)


@pytest.mark.parametrize("member", [
    "crates/norito/native/example.c", "crates/iroha_data_model/build.rs",
    driver.ledger.WORKER + "/site_counter_test.c", ".cargo/config.toml",
])
def test_rehashed_manifests_must_include_all_local_sources(evidence, member):
    for mode in evidence.modes:
        manifest = mode.directory / "source.sha256"
        lines = [line for line in manifest.read_text().splitlines() if not line.endswith("  " + member)]
        manifest.write_text("\n".join(lines) + "\n")
        record = mode.json("build-record.json")
        record["source_manifest_sha256"] = driver.probe.digest(manifest.read_bytes())
        (mode.directory / "build-record.json").write_text(json.dumps(record))
    with pytest.raises(ValueError, match="build record omits"):
        driver.ledger.current_executables(evidence)
    with pytest.raises(ValueError, match="incomplete"):
        driver.bound_inputs(evidence.root)


@pytest.mark.parametrize("change", ["missing", "linked", "stderr", "compiler", "extra", "qualify"])
def test_missing_raw_logs_and_changed_build_record_stay_open(evidence, change):
    log = evidence.root / "build-accel.err"
    if change == "missing":
        log.unlink()
    elif change == "linked":
        log.unlink()
        log.symlink_to(evidence.root / "cargo.err")
    elif change == "stderr":
        log.write_bytes(b"altered")
    else:
        mode = evidence.modes[0]
        record = mode.json("build-record.json")
        if change == "compiler":
            record["compiler"] += "release: other\n"
        elif change == "extra":
            record["rustflags"] = "-C target-cpu=native"
        elif change == "qualify":
            record["qualification"] = True
        (mode.directory / "build-record.json").write_text(json.dumps(record))
    with pytest.raises(ValueError):
        driver.ledger.current_executables(evidence)


def test_ledger_keeps_both_terms_open_on_one_bad_invocation(evidence):
    member = "tree-portable.exit"
    rewrite_transcript(evidence, member, b"1\n")
    result = driver.ledger.evaluate(evidence.root, evidence.repo)
    assert result["terms_remaining"] == list(driver.ledger.model.OPEN_TERMS)
    current = [row for row in result["obligations"] if row["obligation"] == "current_executables"]
    assert len(current) == 2 and all(not row["closed"] and "tree-portable" in row["open_because"] for row in current)
