"""Focused adoption custody, native-proof binding and no-mutation controls.

These tests use disposable files and mocks; they contact no Taira host, invoke
no Cargo build, and sign no owner or release input.
"""
from __future__ import annotations

import contextlib
import copy
from email.message import Message
import hashlib
import importlib.util
import json
import os
import fcntl
from pathlib import Path
import sys
import subprocess
import time
from types import SimpleNamespace

import pytest

ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT / "scripts"))
spec = importlib.util.spec_from_file_location("adoption_test_owner", ROOT / "scripts/taira_adoption.py")
owner = importlib.util.module_from_spec(spec)
spec.loader.exec_module(owner)
import taira_update as updater


def ref(path, data=b"public"):
    return {"path": path, "sha256": hashlib.sha256(data).hexdigest(), "size": len(data)}


@pytest.fixture
def plan():
    source = {"repo": "/public/runtime-source", "commit": "a" * 40, "tree": "b" * 40,
              "signer": "C" * 40, "public_key": ref("/public/source-key.gpg")}
    genesis = {"artifact": ref("/public/genesis.nrt"), "network_id": "hash:" + "D" * 64 + "#1234",
               "chain_id": "12345678-1234-1234-1234-123456789abc", "public_key": "ed0120" + "1" * 64,
               "block_hash": "d" * 64, "context_id": "e" * 64, "mode": "npos", "protocol_version": 1,
               "validators": ["ea0130" + str(index) * 96 for index in range(1, 5)]}
    rows = []
    for index, role in enumerate(owner.ROLES):
        release = "/srv/taira/" + role + "/releases/" + source["commit"]
        rows.append({"role": role, "peer_id": genesis["validators"][index], "port": 8080 + index,
                     "selector": {"path": "/srv/taira/" + role + "/current", "target": release},
                     "daemon": ref(release + "/bin/iroha3d_taira"), "cli": ref(release + "/bin/iroha"),
                     "config": ref(release + "/config/config.toml"), "beacon": ref(release + "/config/beacon.toml"),
                     "genesis": ref(release + "/genesis/genesis.json"),
                     "unit": ref("/etc/systemd/system/iroha3d-" + role + ".service"),
                     "argv": [release + "/bin/iroha3d_taira", "--config",
                              "/srv/taira/" + role + "/current/config/config.toml", "--sora"],
                     "node_fingerprint": "1" * 64, "build_fingerprint": "2" * 64,
                     "config_fingerprint": "3" * 64})
    return {"schema": owner.PLAN_SCHEMA, "operation": "adoption-" + "f" * 32,
            "provider": "macstadium-dublin", "owner_signer": "C" * 40,
            "created_at_ns": 100, "expires_at_ns": 100 + 300 * 10**9,
            "guest_boot_id": "12345678-1234-1234-1234-123456789abc",
            "runtime_root": "/srv/taira", "state_root": "/var/lib/taira", "source": source,
            "controller": copy.deepcopy(source), "controller_hashes": {name: "4" * 64 for name in owner.MODULES},
            "build": {"manifest": ref("/public/build-manifest.json"), "build_record": ref("/public/build.json"),
                      "target": "aarch64-unknown-linux-gnu", "version": "2.0.0-rc.2.0", "wire_schema_hash": "5" * 64},
            "helper": {"binary": ref("/public/taira_finality_verify"), "source": copy.deepcopy(source),
                       "source_path": "src/bin/taira_finality_verify.rs", "source_sha256": "6" * 64,
                       "build_record": ref("/public/helper-build.json")},
            "genesis": genesis, "anchor": {"height": 8, "context_id": "7" * 64}, "checkpoint": None, "reset_owner": None,
            "roles": rows, "release_classification": {"profile": "dev", "native_release_qualified": False,
                                                       "runtime_update_complete": False, "application_ready": False}}


def test_closed_plan_keeps_dev_and_exact_role_layout(plan):
    assert owner.validate_plan(plan, now_ns=101) is plan
    assert owner.decode(owner.canonical(plan)) == plan


@pytest.mark.parametrize("mutation,reason", [
    (lambda v: v.update(expires_at_ns=101), "not fresh"),
    (lambda v: v.update(created_at_ns=102), "not fresh"),
    (lambda v: v.update(expires_at_ns=100 + 301 * 10**9), "interval"),
    (lambda v: v.update(runtime_update_complete=True), "fields"),
    (lambda v: v["release_classification"].update(native_release_qualified=True), "promote"),
    (lambda v: v["roles"][1].update(peer_id=v["roles"][0]["peer_id"]), "roster"),
    (lambda v: v["roles"][0].update(port=9999), "loopback"),
    (lambda v: v["roles"][0]["genesis"].update(sha256="a" * 64), "genesis"),
    (lambda v: v["roles"][0]["selector"].update(target="/srv/taira/foreign"), "selector"),
    (lambda v: v["roles"][0]["argv"].extend(["--private-key", "forbidden"]), "arguments"),
    (lambda v: v["genesis"].update(protocol_version=True), "native expectations"),
    (lambda v: v["anchor"].update(height=130), "prefix bound"),
    (lambda v: v.update(reset_owner=ref("/public/foreign-owner.json")), "reset owner path"),
])
def test_invalid_authority_or_identity_is_refused(plan, mutation, reason):
    mutation(plan)
    with pytest.raises(RuntimeError, match=reason):
        owner.validate_plan(plan, now_ns=101)


def test_duplicate_json_and_nonfinite_values_are_refused():
    for raw in (b'{"schema":1,"schema":2}', b'{"height":NaN}'):
        with pytest.raises(RuntimeError):
            owner.decode(raw)


def test_private_config_uses_native_descriptor_only(tmp_path, monkeypatch):
    path = tmp_path / "config.toml"
    raw = b"private_test_input = 'must-never-be-read-by-python'\n"
    path.write_bytes(raw)
    path.chmod(0o600)
    monkeypatch.setattr(owner.observation, "_open_direct", lambda path: os.open(path, os.O_RDONLY | os.O_NOFOLLOW))
    monkeypatch.setattr(owner, "public_bytes", lambda *_: pytest.fail("private reader entered"))
    original_read = Path.read_bytes
    monkeypatch.setattr(Path, "read_bytes", lambda value: pytest.fail("private path reader entered")
                        if value == path else original_read(value))
    with owner.held(ref(str(path), raw), private=True) as fd:
        assert os.fstat(fd).st_size == len(raw)


def test_native_digest_mismatch_and_inplace_change_are_refused(tmp_path, monkeypatch):
    path = tmp_path / "public.bin"
    path.write_bytes(b"old")
    path.chmod(0o600)
    monkeypatch.setattr(owner.observation, "_open_direct", lambda path: os.open(path, os.O_RDONLY | os.O_NOFOLLOW))
    with pytest.raises(RuntimeError, match="digest"):
        with owner.held(ref(str(path), b"bad")):
            pass
    with pytest.raises(RuntimeError, match="held original changed"):
        with owner.held(ref(str(path), b"old")):
            path.write_bytes(b"new")


def test_source_only_loader_pins_actual_executed_bytes():
    for name in owner.MODULES:
        assert owner.LOADED_SOURCE[name] == (ROOT / "scripts" / name).read_bytes()
    assert not getattr(owner.source, "__cached__", None)


@pytest.mark.parametrize("returncode", [0, 1])
def test_process_arguments_use_pipe_input_and_exact_native_comparison(monkeypatch, returncode):
    calls = []
    def native(args, **kwargs):
        calls.append((args, kwargs))
        return SimpleNamespace(returncode=returncode)
    monkeypatch.setattr(owner.subprocess, "run", native)
    argv = ["/public/daemon", "--config", "/private/current/config.toml", "--sora"]
    if returncode:
        with pytest.raises(RuntimeError, match="process arguments differ"):
            owner.native_process_argv("123", argv)
    else:
        owner.native_process_argv("123", argv)
    args, kwargs = calls[0]
    assert args == ["/usr/bin/cmp", "-s", "-", "/proc/123/cmdline"]
    assert kwargs["input"] == b"/public/daemon\0--config\0/private/current/config.toml\0--sora\0"
    assert "stdin" not in kwargs and kwargs["stdout"] == kwargs["stderr"] == subprocess.DEVNULL


@pytest.mark.skipif(sys.platform != "linux", reason="real procfs comparison requires Linux")
def test_native_pipe_comparison_against_owned_linux_process():
    argv = [sys.executable, "-I", "-c",
            "import sys; print('ready', flush=True); sys.stdin.buffer.read()"]
    child = subprocess.Popen(argv, stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.DEVNULL)
    try:
        assert child.stdout.readline() == b"ready\n"
        owner.native_process_argv(str(child.pid), argv)
        with pytest.raises(RuntimeError, match="process arguments differ"):
            owner.native_process_argv(str(child.pid), [*argv, "different"])
    finally:
        child.stdin.close()
        child.wait(timeout=5)
        child.stdout.close()


def test_source_signature_and_exact_tree_are_native_checked(plan, monkeypatch):
    calls = []
    monkeypatch.setattr(owner, "public_bytes", lambda *_: b"public-key")
    monkeypatch.setattr(owner.source, "_verify_signature", lambda *args: calls.append(args))
    monkeypatch.setattr(owner.source, "_git", lambda *_: ("b" * 40 + "\n").encode())
    assert owner.verify_source(plan["source"])["signature_verified"] is True
    assert calls == [(Path("/public/runtime-source"), "a" * 40, "C" * 40, b"public-key")]
    monkeypatch.setattr(owner.source, "_git", lambda *_: ("e" * 40).encode())
    with pytest.raises(RuntimeError, match="tree"):
        owner.verify_source(plan["source"])


def test_owner_signature_requires_external_exact_signer(monkeypatch):
    monkeypatch.setattr(owner.source, "_public_key_packet_check", lambda _: None)
    monkeypatch.setattr(owner.source, "_tool", lambda _: "/usr/bin/gpg")
    calls = []
    def native(args, **kwargs):
        calls.append((args, kwargs))
        return b"[GNUPG:] VALIDSIG " + b"A" * 40 + b" 2026-10-01 1 0 4 0 1 10 00\n" if "--verify" in args else b""
    monkeypatch.setattr(owner.source, "_run", native)
    checked = owner.owner_authorization(b"exact-plan", b"original-signature", b"public-key", "A" * 40)
    assert checked["plan_sha256"] == owner.digest(b"exact-plan")
    assert "--no-auto-key-retrieve" in calls[-1][0]
    with pytest.raises(RuntimeError, match="owner"):
        owner.owner_authorization(b"exact-plan", b"original-signature", b"public-key", "B" * 40)


def receipt_fixture(plan):
    expected = owner.helper_expectations(plan, plan["roles"][0], "8" * 64, 8)
    refs = {key: ref("/original/" + key) for key in ("expectationsSha256", "attestationSha256",
                                                     "proofChainSha256", "signedGenesisSha256")}
    receipt = {key: value["sha256"] for key, value in refs.items()}
    receipt.update(schema="bpng.taira-finality-verification.v3", nodeSignatureVerified=True,
                   genesisProofVerified=True, tipProofVerified=True, tipCertificateVerified=True,
                   anchorToTipChainVerified=True, selectedRootToTipChainVerified=True,
                   expectationsAuthorityAuthenticated=False, sourceCommitBinaryMappingAuthenticated=False,
                   mutationAuthorized=False, expectedSourceCommit=expected["expectedSourceCommit"],
                   networkId=expected["expectedNetworkId"], challenge=expected["challenge"],
                   nodePeerId=expected["nodePeerId"], nodeFingerprint=expected["nodeFingerprint"],
                   buildFingerprint=expected["buildFingerprint"], configFingerprint=expected["configFingerprint"],
                   anchorHeight=expected["anchorHeight"], anchorContextId=expected["anchorContextId"],
                   checkpointSha256=None, checkpointHeight=None, checkpointContextId=None,
                   statusCommittedHeight=8, statusAppliedHeight=8, statusUnanchored=False,
                   statusAbstaining=False, statusHalted=None,
                   tip={"height": 8, "validators": expected["tipValidators"], "blockHash": "9" * 64})
    return receipt, expected, refs


@pytest.mark.parametrize("mutation,reason", [
    (lambda v: v.update(expectationsAuthorityAuthenticated=True), "relabeled"),
    (lambda v: v.update(sourceCommitBinaryMappingAuthenticated=True), "relabeled"),
    (lambda v: v.update(mutationAuthorized=True), "relabeled"),
    (lambda v: v.update(challenge="a" * 64), "expectations"),
    (lambda v: v.update(statusAppliedHeight=7), "status"),
    (lambda v: v.update(anchorToTipChainVerified=False), "incomplete"),
    (lambda v: v.update(attestationSha256="a" * 64), "binding"),
])
def test_native_helper_cannot_authorize_or_rebind_adoption(plan, mutation, reason):
    receipt, expected, refs = receipt_fixture(plan)
    assert owner.validate_native_receipt(receipt, expected, refs) is receipt
    mutation(receipt)
    with pytest.raises(RuntimeError, match=reason):
        owner.validate_native_receipt(receipt, expected, refs)


def test_cohort_invariance_rejects_changed_store_or_tip():
    before = [{"role": role, "store": [1]} for role in owner.ROLES]
    peers = [{"role": role, "height": 8, "tip_hash": "a" * 64, "context_id": "b" * 64} for role in owner.ROLES]
    owner.validate_invariance(before, copy.deepcopy(before), peers)
    changed = copy.deepcopy(before)
    changed[2]["store"].append(2)
    with pytest.raises(RuntimeError, match="invariance"):
        owner.validate_invariance(before, changed, peers)
    peers[3]["height"] = 7
    with pytest.raises(RuntimeError, match="tips"):
        owner.validate_invariance(before, before, peers)


def test_both_adoption_types_have_explicit_updater_adapter_refusal():
    for schema in (owner.PLAN_SCHEMA, owner.BASELINE_SCHEMA):
        with pytest.raises(RuntimeError, match="first-stop checkpoint adapter"):
            owner.guest.reject_unadapted_adoption(schema)
        with pytest.raises(RuntimeError, match="first-stop checkpoint adapter"):
            updater.make_plan({}, {}, {"schema": schema}, owner.guest, "unused")
    owner.guest.reject_unadapted_adoption("taira.daemon-update.plan.v1")


def fake_http(monkeypatch, raw):
    headers = Message()
    headers["Content-Type"] = "application/json"
    headers["Content-Length"] = str(len(raw))
    class Response:
        status = 200
        def __init__(self):
            self.headers, self.closed = headers, False
            self.fp = SimpleNamespace(raw=SimpleNamespace(_sock=SimpleNamespace(settimeout=lambda _: None)))
        def isclosed(self):
            return self.closed
        def read1(self, bound):
            self.closed = True
            return raw
        def close(self):
            self.closed = True
    class Connection:
        def __init__(self, host, port, **kwargs):
            assert host == "127.0.0.1" and port == 8080
            self.sock = SimpleNamespace(shutdown=lambda _: None, close=lambda: None)
        def connect(self):
            pass
        def request(self, method, path, **kwargs):
            assert method == "GET" and path == "/status"
        def getresponse(self):
            return Response()
        def close(self):
            pass
    monkeypatch.setattr(owner.observation.http.client, "HTTPConnection", Connection)
    monkeypatch.setattr(owner.observation.threading, "Timer", lambda *_: SimpleNamespace(start=lambda: None, cancel=lambda: None, join=lambda: None))
    return SimpleNamespace(port=8080, assert_identity=lambda: None)


def test_same_http_stack_retains_exact_original_whitespace(monkeypatch):
    raw = b'{\n  "node_signature": "ORIGINAL", "body": {"height": 8}\n}\n'
    node = fake_http(monkeypatch, raw)
    parsed, original = owner.observation.get_public_original(node, "/status", {}, time.monotonic() + 20)
    assert parsed["body"]["height"] == 8
    assert original == raw and owner.canonical(parsed) != raw


def test_same_http_stack_rejects_duplicate_fields_and_oversize(monkeypatch):
    for raw, maximum in ((b'{"height":8,"height":7}', 100), (b'{"height":8}', 4)):
        node = fake_http(monkeypatch, raw)
        with pytest.raises(owner.observation.SeedObservationError):
            owner.observation.get_public_original(node, "/status", {}, time.monotonic() + 20, maximum=maximum)


def test_readiness_disables_proxy_and_curl_config(monkeypatch):
    calls = []
    monkeypatch.setattr(owner.guest, "ROLES", tuple(owner.ROLES), raising=False)
    monkeypatch.setattr(owner.guest, "PORTS", (8080, 8081, 8082, 8083), raising=False)
    monkeypatch.setattr(owner.guest, "command", lambda args, **kwargs: calls.append(args) or b"Ready\n200")
    assert owner.guest.public_probe(0, "/readyz") == b"Ready"
    assert calls[0][1:6] == ["-q", "--noproxy", "*", "--proto", "=http"]


@pytest.fixture
def apply_environment(plan, tmp_path, monkeypatch):
    plan["runtime_root"] = str(tmp_path)
    originals = {"plan": owner.canonical(plan), "signature": b"public-signature", "key": b"public-key"}
    authorization = {"plan_sha256": owner.digest(originals["plan"]), "signature_sha256": owner.digest(originals["signature"]),
                     "owner_key_sha256": owner.digest(originals["key"]), "owner_signer": plan["owner_signer"]}
    inspection = {"authorization": authorization, "public_inputs_verified": True}
    monkeypatch.setattr(owner, "validate_plan", lambda value: value)
    monkeypatch.setattr(owner.os, "geteuid", lambda: 0)
    monkeypatch.setattr(owner.sys, "platform", "linux")
    monkeypatch.setattr(owner.platform, "machine", lambda: "aarch64")
    read_text = Path.read_text
    monkeypatch.setattr(Path, "read_text", lambda path, *a, **kw: plan["guest_boot_id"]
                        if str(path) == "/proc/sys/kernel/random/boot_id" else read_text(path, *a, **kw))
    events = []
    @contextlib.contextmanager
    def locks(_, **kwargs):
        assert kwargs == {'read_only_observation': True, 'observation_owner': plan['reset_owner']}
        events.append("locked")
        yield {'read_only_observation': True, 'reset_owner_reference': None, 'reset_owner_stamp': None}
        events.append("unlocked")
    monkeypatch.setattr(owner.guest, "deployment_locks", locks)
    fd = os.open(tmp_path / "held-input", os.O_RDWR | os.O_CREAT, 0o600)
    @contextlib.contextmanager
    def sealed(*args, **kwargs):
        yield fd
    monkeypatch.setattr(owner, "held", sealed)
    monkeypatch.setattr(owner.guest, "write_new", lambda path, raw: Path(path).open("xb").write(raw))
    monkeypatch.setattr(owner.guest, "sync", lambda _: None)
    monkeypatch.setattr(owner.guest, "DEPLOYMENT_STATE_ROOT", tmp_path, raising=False)
    monkeypatch.setattr(owner, "capture_role", lambda _, row, **kw: {"role": row["role"], "store": [1]})
    monkeypatch.setattr(owner.guest, "native_private_command", lambda *a, **kw: events.append("check-config"))
    monkeypatch.setattr(owner.guest, "public_probe", lambda *a, **kw: events.append("ready"))
    def native_peer(_, row, captured, directory, challenge, deadline):
        events.append("native-proof")
        return {"role": row["role"], "height": 8, "tip_hash": "a" * 64, "context_id": "b" * 64}
    monkeypatch.setattr(owner, "verify_peer", native_peer)
    monkeypatch.setattr(owner.secrets, "token_hex", lambda _: str(events.count("native-proof") + 1) * 64)
    yield plan, authorization, inspection, originals, events
    os.close(fd)


def test_apply_publishes_new_unqualified_baseline_with_real_authorization_originals(apply_environment):
    plan, authorization, inspection, originals, events = apply_environment
    result = owner.apply(plan, authorization, inspection, originals)
    baseline = json.loads(Path(result["path"]).read_bytes())
    assert events[0] == "locked" and events[-1] == "unlocked" and events.count("native-proof") == 4
    assert baseline["runtime_update_complete"] is False and baseline["native_release_qualified"] is False
    assert baseline["historical_stop_or_restore_claimed"] is False
    for name, field in (("plan", "plan"), ("signature", "signature"), ("key", "owner_public_key")):
        assert Path(baseline["authorization_originals"][field]["path"]).read_bytes() == originals[name]
    operation = Path(result["path"]).parent
    assert not any((operation / name).exists() for name in ("checkpoint-stopped.json", "checkpoint-restored.json", "result.json"))
    with pytest.raises(RuntimeError, match="never replay"):
        owner.apply(plan, authorization, inspection, originals)


def test_duplicate_challenge_retains_failure_without_baseline(apply_environment, monkeypatch):
    plan, authorization, inspection, originals, _ = apply_environment
    monkeypatch.setattr(owner.secrets, "token_hex", lambda _: "a" * 64)
    with pytest.raises(RuntimeError, match="distinct challenge"):
        owner.apply(plan, authorization, inspection, originals)
    operation = Path(plan["runtime_root"]) / plan["operation"]
    assert (operation / "intent.sig").read_bytes() == originals["signature"]
    assert not (operation / "baseline.json").exists()


def test_store_change_prevents_baseline_publication(apply_environment, monkeypatch):
    plan, authorization, inspection, originals, events = apply_environment
    monkeypatch.setattr(owner, "capture_role", lambda _, row, **kw: {"role": row["role"],
                        "store": [2 if events.count("native-proof") == 4 else 1]})
    with pytest.raises(RuntimeError, match="invariance"):
        owner.apply(plan, authorization, inspection, originals)
    assert not (Path(plan["runtime_root"]) / plan["operation"] / "baseline.json").exists()


@pytest.fixture
def retained_owner_locks(tmp_path, monkeypatch):
    runtime, state = tmp_path / "runtime", tmp_path / "state"
    runtime.mkdir(mode=0o700)
    state.mkdir(mode=0o700)
    lock = state / ".deployment.lock"
    lock.write_bytes(b"")
    lock.chmod(0o600)
    marker = state / ".reset-owner.json"
    raw = b"disposable-secret-token-test-fixture"
    marker.write_bytes(raw)
    marker.chmod(0o600)
    reference = ref(str(marker), raw)
    native_fstat = os.fstat
    def root_info(info):
        values = {key: getattr(info, key) for key in dir(info) if key.startswith("st_")}
        values.update(st_uid=0, st_gid=0)
        return SimpleNamespace(**values)
    monkeypatch.setattr(owner.guest.os, "fstat", lambda fd: root_info(native_fstat(fd)))
    def custody(path, directory=False):
        info = root_info(Path(path).lstat())
        return [info.st_dev, info.st_ino, info.st_mode, info.st_uid, info.st_gid,
                info.st_nlink, info.st_size, info.st_mtime_ns, info.st_ctime_ns]
    monkeypatch.setattr(owner.guest, "stamp", custody)
    monkeypatch.setattr(owner.guest, "DEPLOYMENT_STATE_ROOT", state)
    monkeypatch.setattr(owner.guest, "reject_retired_epoch_worker", lambda: None)
    calls = []
    def native_hash(args, **kwargs):
        assert args == ["/usr/bin/sha256sum"] and isinstance(kwargs["stdin"], int)
        calls.append(kwargs["stdin"])
        return SimpleNamespace(returncode=0, stdout=(reference["sha256"] + "  -\n").encode())
    monkeypatch.setattr(owner.guest.subprocess, "run", native_hash)
    return {"deployment": {"runtime_root": str(runtime)}}, reference, marker, raw, lock, calls


def test_read_only_owner_lease_hashes_private_fd_and_preserves_marker(retained_owner_locks):
    plan, reference, marker, raw, _, calls = retained_owner_locks
    with owner.guest.deployment_locks(plan, read_only_observation=True, observation_owner=reference) as lease:
        assert lease["reset_owner_reference"] == reference and marker.exists()
    assert len(calls) == 2 and marker.read_bytes() == raw
    with pytest.raises(RuntimeError, match="reset owner blocks updater"):
        with owner.guest.deployment_locks(plan):
            pytest.fail("mutating updater admitted a reset owner")


def test_owner_change_and_busy_deployment_lock_fail_without_reclaim(retained_owner_locks):
    plan, reference, marker, raw, lock, _ = retained_owner_locks
    fd = os.open(lock, os.O_RDWR)
    try:
        fcntl.flock(fd, fcntl.LOCK_EX | fcntl.LOCK_NB)
        with pytest.raises(BlockingIOError):
            with owner.guest.deployment_locks(plan, read_only_observation=True, observation_owner=reference):
                pytest.fail("busy native lock admitted")
    finally:
        os.close(fd)
    assert marker.read_bytes() == raw
    with pytest.raises(RuntimeError, match="reset owner custody"):
        with owner.guest.deployment_locks(plan, read_only_observation=True, observation_owner=reference):
            marker.write_bytes(raw + b"changed")
    assert marker.exists()
