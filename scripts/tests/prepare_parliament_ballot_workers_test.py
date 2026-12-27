"""Exercise worker orchestration with synthetic Cargo events and no native commands."""

import json
from pathlib import Path
import struct
import subprocess
from types import SimpleNamespace

import pytest

import prepare_parliament_ballot_workers as driver
from check_parliament_ballot_cold_test import arguments


def test_wait_for_idle_does_not_retry_unknown_process_state(monkeypatch):
    monkeypatch.setattr(subprocess, "check_output", lambda *a, **kw: "")
    monkeypatch.setattr(driver, "time", SimpleNamespace(sleep=lambda seconds: pytest.fail("unexpected retry")))
    with pytest.raises(ValueError, match="empty process listing"):
        driver.wait_for_idle()


def packages(repo):
    return {repo / "crates" / name for name in (driver.BALLOT, driver.PROOF, "iroha_zkp_vole",
            "iroha_data_model", "norito")} | {repo / "vendor/aes"}


def cargo_events(repo, root, mode):
    examples = (driver.WORKER, driver.GENERATOR, driver.REGISTRATION)
    for name in (*examples, driver.BALLOT, driver.PROOF, "iroha_zkp_vole", "aes"):
        example = name in examples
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


@pytest.mark.parametrize("tool", [
    "build-script-main", "build-script-build", "build_script_build-17a5", "rustdoc", "rust-lld", "ld",
    "clang++-19", "gcc-15.1", "ninja", "leanc", "leanexport", "xcrun", "swift-build", "swift-test", "javac", "kotlinc-jvm",
    driver.WORKER, driver.GENERATOR, driver.REGISTRATION, "site_counter_test", "release-portable-resource_contract",
    "deploy-accel-parliament_ballot_qualify",
])
def test_driver_also_refuses_isolated_build_children_and_measurement_workers(tmp_path, monkeypatch, tool):
    def listing(command, *, text):
        assert command == ["/bin/ps", "-axww", "-o", "comm="] and text
        return f"/bin/ps\n/unused/private build/{tool}\n"

    monkeypatch.setattr(subprocess, "check_output", listing)
    monkeypatch.setattr(subprocess, "run", lambda *a, **kw: pytest.fail("unexpected worker launch"))
    with pytest.raises(ValueError, match="build in progress") as error:
        driver.run(tmp_path / "test", ["example"])
    assert tool in str(error.value) and "private build" not in str(error.value)
    assert list(tmp_path.iterdir()) == []


def test_idle_checks_a_fresh_listing_and_requires_exact_tool_names(monkeypatch):
    listings = iter(["/bin/ps\n/clang/bin/clangd\n/Users/test/rustc-notes\n", "/usr/bin/ld\n", "  \n"])
    monkeypatch.setattr(subprocess, "check_output", lambda *a, **kw: next(listings))
    driver.idle()
    with pytest.raises(ValueError, match="build in progress .*ld"):
        driver.idle()
    with pytest.raises(ValueError, match="empty process listing"):
        driver.idle()


@pytest.mark.parametrize("comm", ["(rustc)", "(ld)", "(clang)", "(build-script-main)", "(canonical_registration)"])
def test_idle_also_refuses_parenthesized_darwin_names(monkeypatch, comm):
    monkeypatch.setattr(subprocess, "check_output", lambda *a, **kw: f"/bin/ps\n{comm}\n")
    with pytest.raises(ValueError, match="build in progress") as failure:
        driver.idle()
    assert comm[1:-1] in str(failure.value)


def test_counter_observer_cannot_override_the_serial_build_environment(tmp_path, monkeypatch):
    monkeypatch.setattr(driver, "idle", lambda: None)
    monkeypatch.setenv("RUSTC_WRAPPER", "/unapproved")
    command, observer, status = driver.ledger.counter_commands(tmp_path, driver.ROOT)["counter-test"]

    def execute(argv, *, env, **kwargs):
        assert argv == [str(tmp_path / "site_counter_test")]
        assert env["CARGO_BUILD_JOBS"] == "1" and "RUSTC_WRAPPER" not in env
        assert {key: env[key] for key in observer} == observer
        return subprocess.CompletedProcess(argv, status)

    monkeypatch.setattr(subprocess, "run", execute)
    log = tmp_path / "counter-test"
    with pytest.raises(ValueError, match="observer environment"):
        driver.run(log, command, observer={**observer, "CARGO_BUILD_JOBS": "2"})
    with pytest.raises(ValueError, match="observer environment"):
        driver.run(log, ["cargo", "build"], observer=observer)
    assert list(tmp_path.iterdir()) == []
    driver.run(log, command, observer=observer)
    assert log.with_suffix(".exit").read_text() == "0\n"


@pytest.mark.parametrize("expected", [0, 41])
def test_queued_launch_waits_before_receipts_and_keeps_the_first_exit(tmp_path, monkeypatch, expected):
    listings = iter(["/bin/rustc\n", "(ld)\n", "/bin/ps\n"])
    calls = []

    def pause(seconds):
        assert not list(tmp_path.iterdir())
        calls.append(seconds)

    def launch(argv, **kwargs):
        calls.append(argv)
        return subprocess.CompletedProcess(argv, 41)

    monkeypatch.setattr(subprocess, "check_output", lambda *a, **kw: next(listings))
    monkeypatch.setattr(driver.time, "sleep", pause)
    monkeypatch.setattr(subprocess, "run", launch)
    log = tmp_path / "test"
    if expected:
        assert driver.run_when_idle(log, ["example"], expected=expected) == tmp_path / "test.out"
    else:
        with pytest.raises(subprocess.CalledProcessError) as failure:
            driver.run_when_idle(log, ["example"])
        assert failure.value.returncode == 41
    assert calls == [5, 5, ["example"]]
    assert (tmp_path / "test.exit").read_text() == "41\n"


def test_queue_refuses_an_unknown_process_state(tmp_path, monkeypatch):
    monkeypatch.setattr(subprocess, "check_output", lambda *a, **kw: " ")
    monkeypatch.setattr(driver.time, "sleep", lambda _: pytest.fail("unexpected retry"))
    with pytest.raises(ValueError, match="empty process listing"):
        driver.run_when_idle(tmp_path / "test", ["example"])
    assert not list(tmp_path.iterdir())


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
        next(row for row in rows if row["target"]["name"] == driver.PROOF)["features"].append("diagnostics")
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
        row = next(row for row in rows if row["target"]["name"] == driver.BALLOT)
        row["manifest_path"] = str(tmp_path / "Cargo.toml")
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
                     "crates/iroha_parliament_ballot/examples/canonical_registration.rs",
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
            for name in (driver.WORKER, driver.GENERATOR, driver.REGISTRATION):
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


@pytest.mark.parametrize("change", [None, "during", "source", "binary", "generator", "registration", "log"])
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
    assert driver.compile_command("portable")[8:] == [
        "--example", "canonical_resource_probe", "--example", "canonical_resource_fixtures",
        "--example", "canonical_registration", "--message-format", "json"]
    recorded = driver.bound_inputs(root)
    assert source in recorded and repo / driver.ledger.WORKER / "site_counter.c" in recorded
    registration = repo / "crates/iroha_parliament_ballot/examples/canonical_registration.rs"
    assert recorded[registration] == driver.probe.digest(registration.read_bytes())
    for mode in driver.ledger.MODES:
        for name in (driver.WORKER, driver.GENERATOR, driver.REGISTRATION):
            retained = root / mode / name
            assert retained.read_text() == mode + " " + name
            assert retained.stat().st_nlink == 1 and retained.stat().st_mode & 0o777 == 0o500
            assert not retained.samefile(root / "target/release/examples" / name)
    if change:
        file = {"source": source, "binary": root / "accel" / driver.WORKER,
                "generator": root / "portable" / driver.GENERATOR,
                "registration": root / "portable" / driver.REGISTRATION, "log": root / "build-accel.out"}[change]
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


@pytest.mark.parametrize("member", ["counter-test.bin", "counter-branch.bin", "counter.json", driver.COUNTER])
def test_counter_never_clobbers_a_partial_run(tmp_path, monkeypatch, member):
    monkeypatch.setattr(driver, "run", lambda *a, **kw: pytest.fail("unexpected helper launch"))
    path = tmp_path / member
    if member == driver.COUNTER:
        path.symlink_to(tmp_path / "missing")
    else:
        path.write_text("original")
    with pytest.raises(FileExistsError):
        driver.counter(tmp_path)
    assert path.is_symlink() if member == driver.COUNTER else path.read_text() == "original"


def simulate_mining(tmp_path, monkeypatch, change=None, *, built=False):
    """Exercise the actual transcript writer with inert files and a fake generator."""
    arguments(tmp_path, names=driver.cold.FULL)
    generator = tmp_path / "accel" / driver.GENERATOR
    if not built:
        for mode in driver.ledger.MODES:
            (tmp_path / mode).mkdir()
            driver.probe.save_json(tmp_path / mode / "build-record.json", {
                "mode": mode, "generator_sha256": driver.probe.digest(b"inert example")})
            (tmp_path / mode / driver.WORKER).write_bytes(b"inert worker")
    generator.write_text("inert example")

    def synthetic_stamp(manifest, envelope, context, authorization):
        # The command double uses opaque bytes. Exercise the independent
        # wire and stamp checker separately with framed inputs.
        if authorization != b"authorization" + envelope[443:] or any(context):
            raise ValueError("changed synthetic mining inputs")

    monkeypatch.setattr(driver.mining, "check_stamp", synthetic_stamp)

    def inputs(root):
        members = [root / "accel" / driver.GENERATOR,
                   *(root / mode / name for mode in driver.ledger.MODES
                     for name in ("build-record.json", "source.sha256") if (root / mode / name).exists())]
        return {p: driver.probe.digest(p.read_bytes()) for p in members}

    monkeypatch.setattr(driver, "bound_inputs", inputs)
    monkeypatch.setattr(driver, "retained_inputs", lambda root: (inputs(root), set()))
    monkeypatch.setattr(driver, "idle", lambda: None)
    calls = []

    def generate(command, *, cwd, stdout, stderr, env, check):
        calls.append(command)
        executable, path, count, threads, variant, *flags = command
        folder = Path(path)
        assert executable == str(generator) and folder.name == f"s{count}-{variant}" and threads == "1"
        assert flags == (["--max-context"] if count == "1000" else [])
        (tmp_path / folder.name).rename(folder)
        envelope = (folder / "envelope.norito").read_bytes()
        authorization = b"authorization" + envelope[443:]
        (folder / "authorization.norito").write_bytes(authorization)
        manifest = json.loads((folder / "manifest.json").read_text())
        manifest.update(schema="parliament-canonical-resource-fixture-v1", threads=1, stamp_attempts=12,
                        proof_bytes=233_012, stamp_nonce_hex=envelope[408:440].hex(), authorization_bytes=len(authorization),
                        authenticated_chain_evidence=False, native_execution_qualified=False,
                        current_candidate_qualified=False, complete_64_mib_certificate=False, full_profile_proved=False,
                        independent_external_cryptographic_review=False, production_qualified=False)
        (folder / "manifest.json").write_text(json.dumps(manifest))
        stdout.write((f"{folder}: seats={count}, proof=233012 bytes, envelope=233455 bytes, stamp=29 bits/"
                      f"12 attempts, verifier={manifest['typed_verifier_result']}\n").encode())
        stderr.write(b"test mining progress\n")
        if change:
            change(generator, folder)
        return subprocess.CompletedProcess(command, 0)

    with monkeypatch.context() as recording:
        recording.setattr(driver.subprocess, "run", generate)
        driver.fixtures(tmp_path, 1)
    assert len(calls) == 6


@pytest.mark.parametrize("change", ["generator", "exit", "index", "receipt", "build"])
def test_direct_ledger_binds_mining_without_the_driver(tmp_path, monkeypatch, change):
    simulate_mining(tmp_path, monkeypatch)
    mode = driver.ledger.Mode(tmp_path, "portable")
    assert set(mode.checked_pairs()) == set(driver.cold.FULL)
    if change in ("index", "receipt"):
        member = tmp_path / ("fixtures.json" if change == "index" else "mining.json")
        member.symlink_to(member.rename(tmp_path / "same-bytes"))
    elif change == "exit":
        (tmp_path / "mine-s3-valid.exit").write_text("1\n")
    elif change == "build":
        (tmp_path / "portable/build-record.json").write_text('{"mode": "accel"}')
    else:
        (tmp_path / "accel" / driver.GENERATOR).write_bytes(b"different generator")
    with pytest.raises(ValueError, match="mining"):
        mode.checked_pairs()


@pytest.mark.parametrize("change", ["generator", "transcript", "manifest", "authorization"])
def test_mining_detects_drift_before_next_launch(tmp_path, monkeypatch, change):
    def edit(generator, folder):
        assert folder.name == driver.cold.FULL[0]
        if change == "manifest":
            path = folder / "manifest.json"
            path.write_text(json.dumps({**json.loads(path.read_text()), "production_qualified": True}))
        elif change == "authorization":
            path = folder / "authorization.norito"
            path.write_bytes(path.read_bytes()[:-1] + b"!")
        else:
            {"generator": generator, "transcript": tmp_path / "mine-s3-valid.command.json"}[change].write_text("{}")

    with pytest.raises(ValueError, match="changed|invocation|manifest"):
        simulate_mining(tmp_path, monkeypatch, edit)
    assert not (tmp_path / "mining.json").exists()


@pytest.mark.parametrize("change", ["generator", "portable_build", "exit", "err", "argv", "env", "output",
                                    "threads", "nonce", "authorization", "link", "receipt"])
def test_mining_replay_refuses_wrong_build_or_transcripts_before_launch(tmp_path, monkeypatch, change):
    simulate_mining(tmp_path, monkeypatch)
    monkeypatch.setattr(driver, "run", lambda *a, **kw: pytest.fail("unexpected campaign"))
    folder = tmp_path / "fixtures/s3-valid"
    if change in ("argv", "env"):
        path = tmp_path / "mine-s3-valid.command.json"
        command = json.loads(path.read_text())
        if change == "argv":
            command["argv"][0] = str(tmp_path / "portable" / driver.GENERATOR)
        else:
            command["env"]["RUSTFLAGS"] = "-C target-cpu=native"
        path.write_text(json.dumps(command))
    elif change in ("threads", "nonce"):
        path = folder / "manifest.json"
        manifest = json.loads(path.read_text())
        manifest.update({"threads": True} if change == "threads" else {"stamp_nonce_hex": "00" * 32})
        path.write_text(json.dumps(manifest))
    elif change == "link":
        path = folder / "context.norito"
        path.symlink_to(path.rename(folder / "moved"))
    elif change == "receipt":
        path = tmp_path / "mining.json"
        receipt = json.loads(path.read_text())
        receipt["threads"] = True
        path.write_text(json.dumps(receipt))
    else:
        path = {"generator": tmp_path / "accel" / driver.GENERATOR,
                "portable_build": tmp_path / "portable/build-record.json",
                "exit": tmp_path / "mine-s3-valid.exit", "err": tmp_path / "mine-s3-valid.err",
                "output": tmp_path / "mine-s3-valid.out", "authorization": folder / "authorization.norito"}[change]
        path.write_text("1\n" if change == "exit" else "substituted!!")
    with pytest.raises(ValueError, match="mining|generator"):
        driver.collect(tmp_path, 2)


def test_same_public_pairs_fresh_mining_and_disjoint_campaigns(tmp_path, monkeypatch):
    simulate_mining(tmp_path, monkeypatch)
    calls = []

    def run(log, command):
        calls.append(command)
        if log.name in ("cold-accel", "shapes-portable"):
            raise subprocess.CalledProcessError(1, command)

    monkeypatch.setattr(driver, "run", run)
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


def test_bad_counter_keeps_independent_jobs_running(tmp_path, monkeypatch):
    simulate_mining(tmp_path, monkeypatch)
    calls = []

    def reject(*args):
        raise ValueError("missing counter evidence")

    monkeypatch.setattr(driver.ledger, "checked_counter", reject)
    monkeypatch.setattr(driver, "run", lambda log, command: calls.append(log.name))
    assert driver.collect(tmp_path, None) == 1
    assert calls == [f"{job}-{mode}" for mode in driver.ledger.MODES for job in ("campaign", "refusals", "shapes")]


def test_mining_manifest_cannot_be_changed_between_modes(tmp_path, monkeypatch):
    simulate_mining(tmp_path, monkeypatch)

    def drift(log, command):
        assert log.name == "cold-accel"
        (tmp_path / "fixtures.json").write_text("{}")

    monkeypatch.setattr(driver, "run", drift)
    with pytest.raises(ValueError, match="drift before cold-portable"):
        driver.collect(tmp_path, 2)


def test_gate_coverage_private_output_and_independent_failures(tmp_path, monkeypatch):
    calls = []
    monkeypatch.setattr(driver, "idle", lambda: None)
    monkeypatch.setattr(driver.platform, "system", lambda: "Darwin")
    monkeypatch.setattr(driver.platform, "machine", lambda: "arm64")

    def run(log, command):
        calls.append(command)
        if len(calls) == 1:
            raise subprocess.CalledProcessError(2, command)
        if len(calls) == 2:
            raise FileExistsError(log)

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
        registration = mode.directory / "canonical_registration"
        assert facts[mode.name]["registration_sha256"] == record["registration_sha256"] == originals[registration]
        assert originals[registration] == driver.probe.digest(registration.read_bytes())
        commands = driver.ledger.build_commands(mode.name)
        assert set(commands) == {"cargo", "rustc", "tree-" + mode.name, "build-" + mode.name}
        expected = {f"{stage}.{suffix}" for stage in commands for suffix in ("command.json", "exit", "out", "err")}
        assert record["build_inputs_sha256"] == {name: originals[evidence.root / name] for name in expected}


def test_replaying_prior_build_never_authorizes_current_launch(evidence):
    source = evidence.repo / "crates/iroha_data_model/Cargo.toml"
    source.write_text("concurrent change")
    retained, dependencies = driver.retained_inputs(evidence.root)
    assert source.parent in dependencies and source not in retained
    assert evidence.root / "accel" / driver.GENERATOR in retained
    with pytest.raises(ValueError, match="changed build inputs"):
        driver.bound_inputs(evidence.root)
    (evidence.root / "build-portable.exit").write_text("1\n")
    with pytest.raises(ValueError, match="unsuccessful"):
        driver.retained_inputs(evidence.root)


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


@pytest.mark.parametrize("change,error", [
    ("missing", "canonical_registration provider"), ("duplicate", "stale or mismatched example"),
    ("unrequested", "unrequested example"),
    ("features", "canonical_registration provider"), ("fresh", "stale or mismatched example"),
    ("source", "stale or mismatched example"), ("output", "stale or mismatched example"),
    ("kind", "stale or mismatched example"), ("debug", "unexpected example release profile"),
])
def test_registration_requires_its_own_fresh_example_event(evidence, change, error):
    member = "build-accel.out"
    events = [json.loads(line) for line in (evidence.root / member).read_text().splitlines()]
    event, = [row for row in events[:-1] if row["target"]["name"] == driver.REGISTRATION]
    if change == "missing":
        events.remove(event)
    elif change == "duplicate":
        events.insert(0, event)
    elif change == "unrequested":
        events.insert(0, {**event, "target": {**event["target"], "name": "unrequested"}})
    elif change == "features":
        event["features"] = []
    elif change == "fresh":
        event["fresh"] = True
    elif change == "source":
        event["target"]["src_path"] = events[0]["target"]["src_path"]
    elif change == "output":
        event["executable"] = events[0]["executable"]
    elif change == "kind":
        event["target"]["kind"] = ["bin"]
    else:
        event["profile"]["debug_assertions"] = True
    rewrite_transcript(evidence, member, "".join(json.dumps(row) + "\n" for row in events).encode())
    with pytest.raises(ValueError, match=error):
        driver.ledger.current_executables(evidence)
    with pytest.raises(ValueError, match=error):
        driver.bound_inputs(evidence.root)


@pytest.mark.parametrize("change", ["wrong_bytes", "missing_hash", "other_mode", "probe", "generator"])
def test_registration_cannot_be_replaced_even_with_another_bound_image(evidence, change):
    mode = evidence.modes[0]
    path = mode.directory / driver.REGISTRATION
    record = mode.json("build-record.json")
    if change == "missing_hash":
        del record["registration_sha256"]
        errors = ("unexpected build", "build identity changed")
    else:
        path.chmod(0o600)
        if change == "wrong_bytes":
            path.write_bytes(b"altered")
            errors = ("registration changed", "build output changed")
        else:
            other = {"other_mode": evidence.modes[1].directory / driver.REGISTRATION,
                     "probe": mode.directory / driver.WORKER, "generator": mode.directory / driver.GENERATOR}[change]
            path.write_bytes(other.read_bytes())
            record["registration_sha256"] = driver.probe.digest(path.read_bytes())
            errors = ("repeated executable", "repeated executable")
    (mode.directory / "build-record.json").write_text(json.dumps(record))
    with pytest.raises(ValueError, match=errors[0]):
        driver.ledger.current_executables(evidence)
    with pytest.raises(ValueError, match=errors[1]):
        driver.bound_inputs(evidence.root)


@pytest.mark.parametrize("member", [
    "crates/norito/native/example.c", "crates/iroha_data_model/build.rs",
    "crates/iroha_parliament_ballot/examples/canonical_registration.rs",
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


@pytest.mark.parametrize("change", ["missing", "linked", "hardlink", "stderr", "compiler", "extra", "qualify"])
def test_missing_raw_logs_and_changed_build_record_stay_open(evidence, change):
    log = evidence.root / "build-accel.err"
    if change == "missing":
        log.unlink()
    elif change == "linked":
        log.unlink()
        log.symlink_to(evidence.root / "cargo.err")
    elif change == "hardlink":
        (evidence.root / "other.log").hardlink_to(log)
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
    with pytest.raises(ValueError):
        driver.bound_inputs(evidence.root)


@pytest.mark.parametrize("name", ["build-record.json", "features.json", "source.sha256",
                                  driver.WORKER, driver.GENERATOR, driver.REGISTRATION])
@pytest.mark.parametrize("link", ["symbolic", "hard"])
def test_equal_bytes_in_linked_build_member_rejected_before_launch(evidence, name, link):
    path = evidence.modes[1].directory / name
    alias = path.with_name("other")
    if link == "symbolic":
        path.symlink_to(path.rename(alias))
    else:
        alias.hardlink_to(path)
    with pytest.raises(ValueError, match="linked build member"):
        driver.bound_inputs(evidence.root)
    with pytest.raises(ValueError, match="linked build member"):
        driver.ledger.current_executables(evidence)


def test_ledger_keeps_both_terms_open_on_one_bad_invocation(evidence):
    member = "tree-portable.exit"
    rewrite_transcript(evidence, member, b"1\n")
    result = driver.ledger.evaluate(evidence.root, evidence.repo)
    assert result["terms_remaining"] == list(driver.ledger.model.OPEN_TERMS)
    current = [row for row in result["obligations"] if row["obligation"] == "current_executables"]
    assert len(current) == 2 and all(not row["closed"] and "tree-portable" in row["open_because"] for row in current)
