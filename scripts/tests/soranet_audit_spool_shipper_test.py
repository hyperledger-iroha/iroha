"""Security regressions for the SoraNet audit spool shipper."""

import importlib.util
import json
import os
import shlex
import signal
import stat
import subprocess
import sys
from pathlib import Path

import pytest


MODULE_PATH = Path(__file__).parents[1] / "soranet_audit_spool_shipper.py"
SPEC = importlib.util.spec_from_file_location("soranet_audit_spool_shipper", MODULE_PATH)
assert SPEC is not None and SPEC.loader is not None
SHIPPER = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(SHIPPER)


def private_dir(path: Path) -> Path:
    path.mkdir(mode=0o700)
    path.chmod(0o700)
    return path


def event(path: Path, payload: object) -> Path:
    path.write_text(json.dumps(payload), encoding="utf-8")
    path.chmod(0o600)
    return path


def scan(spool: Path) -> list:
    return SHIPPER.capture_events(SHIPPER.oldest_events(spool)[0])


class Site:
    """The directories of one shipper, a collector's inbox and shipping programs."""

    def __init__(self, root: Path) -> None:
        root.chmod(0o700)
        self.root = root
        self.spool = private_dir(root / "spool")
        self.archives = private_dir(root / "archives")
        self.processed = private_dir(root / "processed")
        self.inbox = private_dir(root / "inbox")

    def record(self, number: int) -> Path:
        return event(self.spool / f"compliance-{number}.json", {"record": number})

    def program(self, name: str, body: str) -> str:
        path = self.root / name
        path.write_text(f"#!/bin/sh\n{body}\n", encoding="utf-8")
        path.chmod(0o700)
        return str(path)

    def deliver(self) -> str:
        return self.program("deliver", f'cp "$1" {shlex.quote(str(self.inbox))}')

    def arguments(self, program: str, *options: str) -> list:
        return [
            f"--spool-dir={self.spool}",
            f"--archive-dir={self.archives}",
            f"--processed-dir={self.processed}",
            *options,
            "--ship-command",
            program,
            "{archive}",
        ]

    def run(self, program: str, *options: str) -> subprocess.CompletedProcess:
        return subprocess.run(
            [sys.executable, str(MODULE_PATH), *self.arguments(program, *options)],
            capture_output=True,
            text=True,
            check=False,
        )

    def delivered(self) -> list:
        lines = []
        for archive in sorted(self.inbox.iterdir()):
            lines += archive.read_text(encoding="utf-8").splitlines()
        return [json.loads(line)["record"] for line in lines]

    def waiting(self) -> list:
        return sorted(path.name for path in self.spool.glob("*.json"))

    def moved(self) -> list:
        paths = sorted(self.processed.iterdir())
        assert all(path.stat().st_nlink == 1 for path in paths)
        return [json.loads(path.read_text(encoding="utf-8"))["record"] for path in paths]


@pytest.mark.skipif(not hasattr(os, "geteuid"), reason="Unix custody test")
@pytest.mark.parametrize("removed", [0, 1])
def test_a_move_interrupted_after_the_links_is_finished_by_the_next_run(
    monkeypatch: pytest.MonkeyPatch, tmp_path: Path, removed: int
) -> None:
    site = Site(tmp_path)
    for number in (1, 2):
        site.record(number)
    unlink = os.unlink
    count = 0

    def interrupted(path, *args, **kwargs):
        nonlocal count
        if Path(path).parent == site.spool:
            if count == removed:
                raise KeyboardInterrupt
            count += 1
        unlink(path, *args, **kwargs)

    with monkeypatch.context() as patch:
        patch.setattr(SHIPPER.os, "unlink", interrupted)
        patch.setattr(sys, "argv", ["shipper", *site.arguments(site.deliver())])
        with pytest.raises(KeyboardInterrupt):
            SHIPPER.main()
    assert len(site.waiting()) == 2 - removed
    assert site.delivered() == [1, 2]

    site.record(3)
    waiting = site.waiting()
    dry = site.run(site.deliver(), "--dry-run")
    assert dry.returncode == 0, dry.stderr
    assert site.waiting() == waiting
    result = site.run(site.deliver())
    assert result.returncode == 0, result.stderr
    assert site.waiting() == []
    assert site.moved() == [1, 2, 3]
    assert site.delivered() == [1, 2, 3], "a finished move ships nothing again"


@pytest.mark.skipif(not hasattr(os, "geteuid"), reason="Unix custody test")
def test_a_second_link_outside_the_processed_directory_is_refused(tmp_path: Path) -> None:
    site = Site(tmp_path)
    source = site.record(1)
    os.link(source, tmp_path / "elsewhere")
    event(site.processed / source.name, {"record": 0})
    result = site.run(site.deliver())
    assert result.returncode != 0
    assert "single-link regular file" in result.stderr
    assert source.exists()
    assert site.delivered() == []


@pytest.mark.skipif(not hasattr(os, "geteuid"), reason="Unix custody test")
def test_a_run_takes_the_oldest_records_and_reports_the_rest(
    monkeypatch: pytest.MonkeyPatch, tmp_path: Path, capsys: pytest.CaptureFixture
) -> None:
    site = Site(tmp_path)
    for number in (4, 2, 5, 1, 3):
        site.record(number)
    # A killed relay leaves its temporary files. They are not records.
    for number in range(10):
        event(site.spool / f".compliance-spool-{number}", {"torn": number})
    monkeypatch.setattr(SHIPPER, "MAX_EVENTS_PER_RUN", 3)
    monkeypatch.setattr(sys, "argv", ["shipper", *site.arguments(site.deliver())])
    assert SHIPPER.main() == 0
    assert "More records are waiting" in capsys.readouterr().out
    assert site.moved() == [1, 2, 3]
    assert SHIPPER.main() == 0
    assert "More records are waiting" not in capsys.readouterr().out
    assert site.moved() == [1, 2, 3, 4, 5]
    assert site.delivered() == [1, 2, 3, 4, 5]


@pytest.mark.skipif(not hasattr(os, "geteuid"), reason="Unix custody test")
def test_repeated_attempts_share_one_archive(tmp_path: Path) -> None:
    site = Site(tmp_path)
    for number in (1, 2):
        site.record(number)
    failing = site.program("fail", "exit 1")
    for _ in range(3):
        assert site.run(failing).returncode != 0
        assert len(list(site.archives.iterdir())) == 1
    assert len(site.waiting()) == 2

    # Killed after the collector has the archive, and before the records move.
    killing = site.program("kill", f'cp "$1" {shlex.quote(str(site.inbox))}; kill -9 $PPID')
    assert site.run(killing).returncode == -signal.SIGKILL
    assert len(site.waiting()) == 2
    result = site.run(site.deliver())
    assert result.returncode == 0, result.stderr
    assert site.delivered() == [1, 2], "the collector sees the same archive name"
    assert len(list(site.archives.iterdir())) == 1
    assert site.moved() == [1, 2]


@pytest.mark.skipif(not hasattr(os, "geteuid"), reason="Unix custody test")
def test_archive_is_private_complete_and_sources_move_without_clobber(tmp_path: Path) -> None:
    tmp_path.chmod(0o700)
    spool = private_dir(tmp_path / "spool")
    archives = private_dir(tmp_path / "archives")
    processed = private_dir(tmp_path / "processed")
    source = event(spool / "event.json", {"z": 1, "a": "event"})
    captured = scan(spool)

    archive = SHIPPER.write_archive(captured, archives, False)
    assert archive.read_text(encoding="utf-8") == '{"a":"event","z":1}\n'
    metadata = archive.stat()
    assert stat.S_IMODE(metadata.st_mode) == 0o600
    assert metadata.st_nlink == 1
    assert not list(archives.glob(".compliance-archive-*"))

    SHIPPER.cleanup_batch(captured, processed, False)
    assert not source.exists()
    assert (processed / source.name).read_text(encoding="utf-8")


@pytest.mark.skipif(not hasattr(os, "geteuid"), reason="Unix custody test")
def test_scanned_event_rejects_in_place_mutation_before_archive(tmp_path: Path) -> None:
    tmp_path.chmod(0o700)
    spool = private_dir(tmp_path / "spool")
    archives = private_dir(tmp_path / "archives")
    source = event(spool / "event.json", {"event": "first"})
    captured = scan(spool)
    source.write_text(json.dumps({"event": "other"}), encoding="utf-8")
    source.chmod(0o600)

    with pytest.raises(ValueError, match="changed after spool scanning"):
        SHIPPER.write_archive(captured, archives, False)


@pytest.mark.skipif(not hasattr(os, "geteuid"), reason="Unix custody test")
def test_processed_publication_rejects_replacement_and_never_clobbers(
    tmp_path: Path,
) -> None:
    tmp_path.chmod(0o700)
    spool = private_dir(tmp_path / "spool")
    processed = private_dir(tmp_path / "processed")
    source = event(spool / "event.json", {"event": "first"})
    captured = scan(spool)
    source.unlink()
    event(source, {"event": "replacement"})
    with pytest.raises(ValueError, match="changed before processed publication"):
        SHIPPER.cleanup_batch(captured, processed, False)

    source.unlink()
    source = event(spool / "event.json", {"event": "fresh"})
    captured = scan(spool)
    existing = event(processed / source.name, {"event": "existing"})
    with pytest.raises(FileExistsError):
        SHIPPER.cleanup_batch(captured, processed, False)
    assert json.loads(existing.read_text(encoding="utf-8")) == {"event": "existing"}
    assert source.exists()


@pytest.mark.skipif(not hasattr(os, "geteuid"), reason="Unix custody test")
def test_processed_batch_rolls_back_all_links_before_any_source_is_removed(
    tmp_path: Path,
) -> None:
    tmp_path.chmod(0o700)
    spool = private_dir(tmp_path / "spool")
    processed = private_dir(tmp_path / "processed")
    first = event(spool / "a.json", {"event": "first"})
    second = event(spool / "b.json", {"event": "second"})
    captured = scan(spool)
    existing = event(processed / second.name, {"event": "preexisting"})

    with pytest.raises(FileExistsError):
        SHIPPER.cleanup_batch(captured, processed, False)

    assert first.exists()
    assert second.exists()
    assert not (processed / first.name).exists()
    assert json.loads(existing.read_text(encoding="utf-8")) == {"event": "preexisting"}


@pytest.mark.skipif(not hasattr(os, "symlink"), reason="symlink test")
def test_spool_rejects_symlink_and_hardlink_events(tmp_path: Path) -> None:
    tmp_path.chmod(0o700)
    spool = private_dir(tmp_path / "spool")
    target = event(tmp_path / "target", {"event": "target"})
    (spool / "linked.json").symlink_to(target)
    with pytest.raises(ValueError, match="single-link regular file"):
        scan(spool)

    (spool / "linked.json").unlink()
    os.link(target, spool / "hardlinked.json")
    with pytest.raises(ValueError, match="single-link regular file"):
        scan(spool)


def test_ship_command_is_literal_and_requires_absolute_trusted_program(tmp_path: Path) -> None:
    tmp_path.chmod(0o700)
    archive = event(tmp_path / "archive.jsonl", {"event": "test"})
    with pytest.raises(ValueError, match="absolute"):
        SHIPPER.ship_archive(
            archive, ["echo", "{archive}", "$(touch /tmp/not-run)"], False
        )


def test_shipping_process_isolated_and_descendants_are_swept(
    monkeypatch: pytest.MonkeyPatch, tmp_path: Path
) -> None:
    archive = tmp_path / "archive.jsonl"
    observed = {}
    signals = []

    class CompletedProcess:
        pid = 4242

        def wait(self, timeout=None):
            observed["timeout"] = timeout
            return 0

        def poll(self):
            return 0

    def popen(arguments, **kwargs):
        observed["arguments"] = arguments
        observed["kwargs"] = kwargs
        return CompletedProcess()

    monkeypatch.setattr(SHIPPER, "_validate_ship_program", lambda _program: "/bin/ship")
    monkeypatch.setattr(SHIPPER.subprocess, "Popen", popen)
    monkeypatch.setattr(SHIPPER.os, "killpg", lambda group, sig: signals.append((group, sig)))
    SHIPPER.ship_archive(archive, ["/bin/ship", "{archive}"], False)

    assert observed["arguments"] == ["/bin/ship", str(archive)]
    assert observed["kwargs"]["start_new_session"] is True
    assert observed["kwargs"]["stdin"] is subprocess.DEVNULL
    assert observed["timeout"] == SHIPPER.SHIP_TIMEOUT_SECONDS
    assert signals == [(4242, signal.SIGKILL)]


def test_shipping_timeout_terminates_the_complete_process_group(
    monkeypatch: pytest.MonkeyPatch, tmp_path: Path
) -> None:
    archive = tmp_path / "archive.jsonl"
    signals = []

    class TimedOutProcess:
        pid = 4343
        waits = 0

        def wait(self, timeout=None):
            self.waits += 1
            if self.waits == 1:
                raise subprocess.TimeoutExpired("ship", timeout)
            return -signal.SIGTERM

        def poll(self):
            return -signal.SIGTERM

    monkeypatch.setattr(SHIPPER, "_validate_ship_program", lambda _program: "/bin/ship")
    monkeypatch.setattr(
        SHIPPER.subprocess,
        "Popen",
        lambda *_args, **_kwargs: TimedOutProcess(),
    )
    monkeypatch.setattr(SHIPPER.os, "killpg", lambda group, sig: signals.append((group, sig)))

    with pytest.raises(subprocess.TimeoutExpired):
        SHIPPER.ship_archive(archive, ["/bin/ship", "{archive}"], False)
    assert signals == [(4343, signal.SIGTERM), (4343, signal.SIGKILL)]


@pytest.mark.skipif(not hasattr(os, "killpg"), reason="Unix process-group test")
def test_an_exited_shipping_program_that_nobody_waited_for_is_no_error() -> None:
    process = subprocess.Popen(["/bin/sh", "-c", "exit 0"], start_new_session=True)
    state = ""
    while not state.startswith("Z"):
        state = subprocess.run(
            ["ps", "-o", "stat=", "-p", str(process.pid)],
            capture_output=True,
            text=True,
            check=True,
        ).stdout.strip()
    # macOS answers EPERM for this group, Linux delivers the signal.
    SHIPPER._terminate_shipping_process_group(process)
    assert process.returncode == 0


@pytest.mark.parametrize("still_exiting", [0, 3])
def test_a_process_group_may_take_a_moment_to_end(
    monkeypatch: pytest.MonkeyPatch, still_exiting: int
) -> None:
    calls = 0

    class ExitedProcess:
        pid = 4444

        def poll(self):
            return 0

    def killpg(_group, _signal):
        nonlocal calls
        calls += 1
        raise PermissionError if calls <= still_exiting else ProcessLookupError

    monkeypatch.setattr(SHIPPER.os, "killpg", killpg)
    SHIPPER._signal_shipping_process_group(ExitedProcess(), signal.SIGKILL)
    assert calls == still_exiting + 1

    # A process of another user does not go away and must be reported.
    calls, still_exiting = 0, sys.maxsize
    monkeypatch.setattr(SHIPPER, "GROUP_EXIT_SECONDS", 0.05)
    with pytest.raises(PermissionError):
        SHIPPER._signal_shipping_process_group(ExitedProcess(), signal.SIGKILL)


def test_shipping_environment_is_allowlisted(monkeypatch: pytest.MonkeyPatch, tmp_path: Path) -> None:
    archive = tmp_path / "archive.jsonl"
    monkeypatch.setenv("SHIP_TOKEN", "runtime-only")
    monkeypatch.setenv("UNREQUESTED_SECRET", "must-not-leak")
    environment = SHIPPER._shipping_environment(archive, ["SHIP_TOKEN"])
    assert environment["SHIP_TOKEN"] == "runtime-only"
    assert "UNREQUESTED_SECRET" not in environment
    with pytest.raises(ValueError, match="unsafe"):
        SHIPPER._shipping_environment(archive, ["LD_PRELOAD"])


def test_secure_directory_rejects_relative_and_permissive_leaf(tmp_path: Path) -> None:
    tmp_path.chmod(0o700)
    with pytest.raises(ValueError, match="absolute"):
        SHIPPER.secure_directory(Path("relative"), "test")
    permissive = private_dir(tmp_path / "permissive")
    permissive.chmod(0o750)
    with pytest.raises(ValueError, match="mode 0700"):
        SHIPPER.secure_directory(permissive, "test")


@pytest.mark.skipif(
    not hasattr(os, "O_NOFOLLOW") or not hasattr(os, "O_DIRECTORY"),
    reason="Unix directory-lock custody test",
)
def test_spool_lock_rejects_concurrent_shipper(tmp_path: Path) -> None:
    tmp_path.chmod(0o700)
    spool = private_dir(tmp_path / "spool")
    with SHIPPER.exclusive_spool_lock(spool):
        with pytest.raises(RuntimeError, match="another SoraNet audit shipper"):
            with SHIPPER.exclusive_spool_lock(spool):
                pytest.fail("a second shipper must not enter the critical section")


def test_the_systemd_samples_use_the_spool_of_the_relay() -> None:
    deploy = MODULE_PATH.parents[1] / "tools/soranet-relay/deploy"
    relay = json.loads((deploy / "config/relay.entry.json").read_text(encoding="utf-8"))
    unit = (deploy / "systemd/soranet-audit-shipper.service").read_text(encoding="utf-8")
    settings = [line.partition("=") for line in unit.splitlines()]
    command = [value for key, _, value in settings if key == "ExecStart"]
    assert len(command) == 1
    program, *arguments = shlex.split(command[0])
    assert Path(program).name == MODULE_PATH.name
    options = SHIPPER._parser().parse_args(arguments)
    assert str(options.spool_dir) == relay["compliance"]["pipeline_spool_dir"]
    prepared = [value for key, _, value in settings if key == "ExecStartPre"]
    assert shlex.split(prepared[0])[-2:] == [
        str(options.archive_dir),
        str(options.processed_dir),
    ]
    assert options.ship_command[1:] == ["{archive}"]
    relay_unit = (deploy / "systemd/soranet-relay.service").read_text(encoding="utf-8")
    for account in ("User=soranet", "Group=soranet", "UMask=0077"):
        assert account in relay_unit and account in unit


def test_the_relay_unit_lets_the_relay_write_every_path_of_the_sample() -> None:
    deploy = MODULE_PATH.parents[1] / "tools/soranet-relay/deploy"
    relay = json.loads((deploy / "config/relay.entry.json").read_text(encoding="utf-8"))
    unit = (deploy / "systemd/soranet-relay.service").read_text(encoding="utf-8")
    settings = dict(
        line.split("=", 1) for line in unit.splitlines() if "=" in line and line[0] != "#"
    )
    assert settings["ProtectSystem"] == "strict"
    assert settings["CapabilityBoundingSet"] == ""
    writable = [
        Path("/var/lib") / settings["StateDirectory"],
        Path("/var/log") / settings["LogsDirectory"],
    ]
    for path in (
        relay["pow"]["revocation_store_path"],
        relay["pow"]["token"]["replay_store_path"],
        relay["compliance"]["log_path"],
        relay["compliance"]["pipeline_spool_dir"],
        relay["guard_directory"]["pinning_proof_path"],
    ):
        assert any(parent in Path(path).parents for parent in writable), path
