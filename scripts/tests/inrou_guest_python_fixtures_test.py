"""Tests of the canary server that runs inside Inrou guests."""

from __future__ import annotations

import http.client
import importlib.util
import json
import os
from pathlib import Path
import threading
import types

import pytest


REPO_ROOT = Path(__file__).resolve().parents[2]
SERVER = REPO_ROOT / "crates/iroha_cli/src/soracloud/taira_inrou_canary_server_v1.py"
MARKER = "inrou-guest-hardening-v1\n"


def load():
    spec = importlib.util.spec_from_file_location("taira_inrou_canary_server_v1", SERVER)
    assert spec is not None and spec.loader is not None
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module


@pytest.fixture
def guest(tmp_path: Path, monkeypatch: pytest.MonkeyPatch):
    """The server module inside a guest whose kernel files are fixtures."""

    module = load()
    process = tmp_path / "proc/self"
    (process / "net").mkdir(parents=True)
    (process / "cgroup").write_text("0::/system.slice/app.service\n")
    (process / "status").write_text(
        "CapEff:\t0000000000000000\nCapBnd:\t0000000000000000\nNoNewPrivs:\t1\n"
    )
    service = tmp_path / "service dir"
    service.mkdir(mode=0o700)
    device = os.stat(service).st_dev
    name = str(service).replace(" ", "\\040")
    identity = f"{os.major(device)}:{os.minor(device)}"
    (process / "mountinfo").write_text(
        f"20 1 {identity} / {name} rw,nosuid,nodev - ext4 old rw\n"
        f"30 1 {identity} / {name} rw,nosuid,nodev,noexec,relatime - tmpfs tmpfs rw,size=1\n"
        "31 1 0:99 / /other rw - tmpfs tmpfs rw\n"
    )
    header = "sl local_address rem_address st\n"
    (process / "net/tcp").write_text(
        f"{header}0: 00000000:2253 00000000:0000 0A\n1: 0100007F:0016 0100007F:9999 01\n"
    )
    cgroup = tmp_path / "cgroup/system.slice/app.service"
    cgroup.mkdir(parents=True)
    for control, value in (
        ("cpu.max", "50000 100000"), ("memory.max", "1024"),
        ("memory.swap.max", "0"), ("pids.max", "64"),
    ):
        (cgroup / control).write_text(f"{value}\n")
    marker = tmp_path / "marker"
    marker.write_text(MARKER)
    marker.chmod(0o444)
    units = tmp_path / "units"
    units.mkdir()
    (units / "ssh.service").symlink_to("/dev/null")
    (units / "ssh.socket").symlink_to("/etc/passwd")
    monkeypatch.setattr(module, "PROC_ROOT", tmp_path / "proc")
    monkeypatch.setattr(module, "CGROUP_ROOT", tmp_path / "cgroup")
    monkeypatch.setattr(module, "SYSTEMD_UNIT_ROOT", units)
    monkeypatch.setattr(module, "SERVICE_ROOT_V1", str(service))
    monkeypatch.setattr(module, "HARDENING_MARKER_V1", marker)
    monkeypatch.setenv("SORACLOUD_LAUNCH_ID", "ab" * 16)
    monkeypatch.setattr(
        module.pwd, "getpwnam", lambda name: types.SimpleNamespace(pw_shell=f"/shell/{name}")
    )
    return module


def test_attestation_reports_what_the_kernel_applies(guest) -> None:
    observed = guest.guest_attestation(3)
    assert observed["replica_slot"] == 3
    assert observed["launch_id"] == "ab" * 16
    assert observed["process"]["uid"] == os.geteuid()
    assert observed["process"]["no_new_privileges"] is True
    assert observed["process"]["bounding_capabilities"] == "0" * 16
    assert observed["cgroup"] == {
        "cpu_max": "50000 100000", "memory_max": "1024", "memory_swap_max": "0", "pids_max": "64",
    }
    # The latest mount at the path is the one in effect.
    assert observed["service_mount"]["filesystem"] == "tmpfs"
    assert observed["service_mount"]["options"] == ["nodev", "noexec", "nosuid", "rw"]
    assert observed["service_mount"]["mode"] == "0700"
    assert observed["hardening"]["marker"] == MARKER
    assert observed["hardening"]["marker_mode"] == "0444"
    assert observed["hardening"]["root_shell"] == "/shell/root"
    assert observed["hardening"]["masked_units"] == ["ssh.service"]
    # Only listening sockets count: 0x2253 listens, port 22 is an ordinary connection.
    assert observed["listening_tcp_ports"] == [0x2253]


def test_a_guest_without_the_identity_of_its_launch_attests_nothing(
    guest, monkeypatch: pytest.MonkeyPatch
) -> None:
    monkeypatch.delenv("SORACLOUD_LAUNCH_ID")
    with pytest.raises(ValueError, match="SORACLOUD_LAUNCH_ID"):
        guest.guest_attestation(3)


def test_only_the_two_read_only_routes_answer(guest) -> None:
    guest.HealthHandler.payload = {"replica_slot": 3}
    with guest.HTTPServer(("127.0.0.1", 0), guest.HealthHandler) as server:
        threading.Thread(target=server.serve_forever, daemon=True).start()

        def get(path: str, method: str = "GET") -> tuple[int, bytes]:
            connection = http.client.HTTPConnection("127.0.0.1", server.server_port, timeout=5)
            connection.request(method, path)
            response = connection.getresponse()
            result = response.status, response.read()
            connection.close()
            return result

        assert get("/health?probe=1") == (200, b'{"replica_slot":3}')
        status, body = get("/attestation-v1")
        assert status == 200 and json.loads(body)["schema_version"] == 1
        assert get("/attestation-v1/x")[0] == 404
        assert get("/attestation-v1", "POST")[0] == 501
        guest.HARDENING_MARKER_V1.unlink()
        status, body = get("/attestation-v1")
        assert status == 500 and str(guest.HARDENING_MARKER_V1).encode() not in body
        assert get("/health")[0] == 200
        server.shutdown()
