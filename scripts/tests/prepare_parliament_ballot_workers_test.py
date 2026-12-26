"""Exercise worker orchestration with synthetic Cargo events and no native commands."""

import json
from pathlib import Path
import struct
import subprocess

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
        yield {"reason": "compiler-artifact", "package_id": "path+" + directory.as_uri(),
               "manifest_path": str(directory / "Cargo.toml"), "features": features,
               "target": {"name": name, "kind": ["example" if example else "lib"]},
               "executable": str(root / "target/release/examples" / name) if example else None, "fresh": False}
    yield {"reason": "build-finished", "success": True}


def test_busy_host_stops_before_launch_and_command_is_private(tmp_path, monkeypatch):
    monkeypatch.setattr(subprocess, "check_output", lambda *a, **kw: "/path/to/cargo\n/path/to/rustc\n")
    with pytest.raises(ValueError, match="build in progress"):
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
                     driver.ledger.WORKER + "/site_counter.c"}:
        source = repo / relative
        source.parent.mkdir(parents=True, exist_ok=True)
        source.write_text("source")
    for package in packages(repo):
        package.mkdir(parents=True, exist_ok=True)
        (package / "Cargo.toml").write_text("manifest")
    (repo / "rust-toolchain.toml").write_text('[toolchain]\nchannel = "1.99.1"\n')
    return repo, root


@pytest.mark.parametrize("change", [None, "during", "source", "binary", "generator", "log"])
def test_mode_order_and_source_correspondence(tmp_path, monkeypatch, change):
    repo, root = fake_checkout(tmp_path, monkeypatch)
    example = root / "target/release/examples"
    example.mkdir(parents=True)
    source = repo / "crates/iroha_data_model/Cargo.toml"
    calls = []

    def run(log, command):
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
            data = f"host: aarch64-apple-darwin\nrelease: 1.99.1\ncommit-hash: {driver.ledger.model.RUST_REVISION}\n"
        output = log.with_suffix(".out")
        output.write_text(data)
        return output

    monkeypatch.setattr(driver, "run", run)
    if change == "during":
        with pytest.raises(ValueError, match="during build"):
            driver.build(root)
        assert not (root / "accel/build-record.json").exists()
        return
    driver.build(root)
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


@pytest.mark.parametrize("wrong", [True, False])
def test_counter_requires_both_threads_and_rejects_stale_page(tmp_path, monkeypatch, wrong):
    calls = []

    def run(log, command, *, observer=None, expected=0):
        calls.append(log.name)
        if log.name.startswith("compile-"):
            command[-1].write_bytes(b"test")
        elif log.name == "test-address":
            log.write_text("100004000\n")
            return log
        elif log.name == "counter-test":
            page = Path(observer["SITE_COUNTER_FILE"])
            data = bytearray(page.read_bytes())
            for i in range(6):
                struct.pack_into("<Q", data, 24 + i * 16, 2 if wrong and i == 5 else 9)
            struct.pack_into("<Q", data, 112, 1)
            page.write_bytes(data)
        elif log.name == "reject-stale":
            assert observer and expected == 75

    monkeypatch.setattr(driver, "run", run)
    if wrong:
        with pytest.raises(ValueError, match="self-test"):
            driver.counter(tmp_path)
        assert not (tmp_path / "counter.json").exists()
    else:
        driver.counter(tmp_path)
        assert calls[-1] == "reject-stale"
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
    source = driver.ROOT / driver.ledger.WORKER / "site_counter.c"
    driver.probe.save_json(tmp_path / "counter.json", {"counter_sha256": driver.probe.digest(b"test"),
                           "source_sha256": driver.probe.digest(source.read_bytes())})
    assert driver.collect(tmp_path, None) == 1
    assert len(calls) == 6
    assert [cmd.count("--fixture") for cmd in calls] == [6, 1, 6] * 2
    assert all("--samples" not in cmd for cmd in calls)
    assert all(calls[i][calls[i].index("--fixture") + 1].name == "s3-valid" for i in (1, 4))
    (tmp_path / "fixtures/s3-valid/manifest.json").write_text("{}")
    with pytest.raises(ValueError):
        driver.collect(tmp_path, 1)
    assert len(calls) == 6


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
