"""Regression tests for ``scripts/load_test.py``."""

from __future__ import annotations

import importlib.util
from pathlib import Path

import pytest


ROOT = Path(__file__).resolve().parents[2]
SCRIPT = ROOT / "scripts" / "load_test.py"
SPEC = importlib.util.spec_from_file_location("iroha_load_test", SCRIPT)
assert SPEC is not None and SPEC.loader is not None
LOAD_TEST = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(LOAD_TEST)


@pytest.fixture
def client_config(tmp_path: Path) -> Path:
    config = tmp_path / "custom localnet" / "client.toml"
    config.parent.mkdir()
    config.write_text('torii_url = "http://127.0.0.1:18492/"\n', encoding="utf-8")
    return config


def _install_statuses(
    monkeypatch: pytest.MonkeyPatch,
    statuses: list[dict[str, int]],
) -> None:
    iterator = iter(statuses)
    monkeypatch.setattr(LOAD_TEST, "get_status", lambda **_kwargs: next(iterator))
    monkeypatch.setattr(LOAD_TEST.time, "sleep", lambda _seconds: None)


def test_rising_block_height_does_not_hide_failed_submissions(
    monkeypatch: pytest.MonkeyPatch, client_config: Path,
) -> None:
    _install_statuses(
        monkeypatch,
        [
            {"blocks": 1, "txs_approved": 10},
            {"blocks": 100, "txs_approved": 10},
        ],
    )
    clock = [0.0]
    monkeypatch.setattr(LOAD_TEST.time, "monotonic", lambda: clock[0])

    def fail_ping(**_kwargs: object) -> bool:
        clock[0] = 1.0
        return False

    monkeypatch.setattr(LOAD_TEST, "send_ping", fail_ping)

    assert LOAD_TEST.run_load_test(config=client_config, timeout_seconds=0.5, poll_seconds=0) == 1


def test_success_requires_a_confirmed_ping_submission(
    monkeypatch: pytest.MonkeyPatch, client_config: Path,
) -> None:
    _install_statuses(
        monkeypatch,
        [
            {"blocks": 1},
            {"blocks": 100},
            {"blocks": 101},
        ],
    )
    monkeypatch.setattr(LOAD_TEST.time, "monotonic", lambda: 0.0)
    monkeypatch.setattr(LOAD_TEST, "send_ping", lambda **_kwargs: True)

    assert LOAD_TEST.run_load_test(config=client_config, timeout_seconds=1, poll_seconds=0) == 0


def test_ping_command_waits_for_confirmation(
    monkeypatch: pytest.MonkeyPatch, client_config: Path
) -> None:
    captured: list[str] = []
    captured_timeout: list[float] = []

    class Result:
        returncode = 0

    def run(command: list[str], **kwargs: object) -> Result:
        captured.extend(command)
        captured_timeout.append(float(kwargs["timeout"]))
        assert kwargs["env"]["TORII_URL"] == "http://127.0.0.1:18492/"
        assert "ACCOUNT_PRIVATE_KEY_FILE" not in kwargs["env"]
        assert kwargs["env"]["NO_PROXY"] == "*"
        return Result()

    monkeypatch.setenv("TORII_URL", "https://remote.invalid")
    monkeypatch.setenv("ACCOUNT_PRIVATE_KEY_FILE", "/nonexistent")
    monkeypatch.setenv("IROHA_BIN", "/custom build/iroha")
    monkeypatch.setattr(LOAD_TEST.time, "time", lambda: 123.0)
    monkeypatch.setattr(LOAD_TEST.subprocess, "run", run)

    assert LOAD_TEST.send_ping(
        config=client_config, api_url="http://127.0.0.1:18492", timeout_seconds=12.5
    )
    assert captured == [
        "/custom build/iroha", "--config", str(client_config), "--fee-payer", "authority",
        "tx", "ping", "--msg", "load-123000", "--count", "1",
    ]
    assert "--no-wait" not in captured
    assert captured_timeout == [12.5]


def test_ping_timeout_is_reported_as_failed_submission(
    monkeypatch: pytest.MonkeyPatch, client_config: Path,
) -> None:
    def time_out(*_args: object, **_kwargs: object) -> object:
        raise LOAD_TEST.subprocess.TimeoutExpired("iroha", 0.1)

    monkeypatch.setattr(LOAD_TEST.subprocess, "run", time_out)

    assert not LOAD_TEST.send_ping(
        config=client_config, api_url="http://127.0.0.1:18492", timeout_seconds=0.1
    )


def test_status_timeout_is_reported_as_unavailable(
    monkeypatch: pytest.MonkeyPatch,
) -> None:
    def time_out(*_args: object, **_kwargs: object) -> object:
        raise LOAD_TEST.subprocess.TimeoutExpired("curl", 0.1)

    monkeypatch.setattr(LOAD_TEST.subprocess, "run", time_out)

    assert LOAD_TEST.get_status(api_url="http://127.0.0.1:8080") is None


def test_status_poll_cannot_consume_deadline_then_launch_ping(
    monkeypatch: pytest.MonkeyPatch, client_config: Path,
) -> None:
    clock = [0.0]
    status_calls = 0

    def get_status(**_kwargs: object) -> dict[str, int]:
        nonlocal status_calls
        status_calls += 1
        if status_calls == 2:
            clock[0] = 1.0
        return {"blocks": 100}

    monkeypatch.setattr(LOAD_TEST, "get_status", get_status)
    monkeypatch.setattr(LOAD_TEST.time, "monotonic", lambda: clock[0])
    monkeypatch.setattr(LOAD_TEST.time, "sleep", lambda _seconds: None)

    def unexpected_ping(**_kwargs: object) -> bool:
        raise AssertionError("ping must not launch after the deadline")

    monkeypatch.setattr(LOAD_TEST, "send_ping", unexpected_ping)

    assert LOAD_TEST.run_load_test(config=client_config, timeout_seconds=1, poll_seconds=10) == 1


def test_poll_sleep_is_capped_to_remaining_deadline(
    monkeypatch: pytest.MonkeyPatch, client_config: Path,
) -> None:
    clock = [0.0]
    sleeps: list[float] = []
    monkeypatch.setattr(LOAD_TEST, "get_status", lambda **_kwargs: {"blocks": 100})
    monkeypatch.setattr(LOAD_TEST.time, "monotonic", lambda: clock[0])

    def fail_ping(**_kwargs: object) -> bool:
        clock[0] = 0.75
        return False

    def sleep(seconds: float) -> None:
        sleeps.append(seconds)
        clock[0] += seconds

    monkeypatch.setattr(LOAD_TEST, "send_ping", fail_ping)
    monkeypatch.setattr(LOAD_TEST.time, "sleep", sleep)

    assert LOAD_TEST.run_load_test(config=client_config, timeout_seconds=1, poll_seconds=10) == 1
    assert sleeps == [0.25]


def test_cli_binary_matches_localnet_builder(
    monkeypatch: pytest.MonkeyPatch, tmp_path: Path
) -> None:
    monkeypatch.chdir(tmp_path)
    monkeypatch.delenv("IROHA_BIN", raising=False)
    monkeypatch.delenv("CARGO_TARGET_DIR", raising=False)
    assert LOAD_TEST.cli_binary() == ROOT / "target/debug/iroha"
    monkeypatch.setenv("CARGO_TARGET_DIR", "alternate")
    assert LOAD_TEST.cli_binary() == ROOT / "alternate/debug/iroha"
    monkeypatch.setenv("CARGO_TARGET_DIR", str(tmp_path))
    assert LOAD_TEST.cli_binary() == tmp_path / "debug/iroha"
    monkeypatch.setenv("IROHA_BIN", "out/iroha")
    assert LOAD_TEST.cli_binary() == tmp_path / "out/iroha"


@pytest.mark.parametrize(
    "url",
    [
        "http://remote.invalid:8080/", "http://127.0.0.1@remote.invalid:8080/",
        "http://0.0.0.0:8080/", "http://127.0.0.1:8080/?token=example", "http://127.0.0.1:0/",
    ],
)
def test_non_local_config_is_rejected_before_requests(
    monkeypatch: pytest.MonkeyPatch, client_config: Path, url: str,
) -> None:
    client_config.write_text(f'torii_url = "{url}"\n', encoding="utf-8")
    monkeypatch.setattr(LOAD_TEST.subprocess, "run", lambda *_a, **_kw: pytest.fail("unexpected request"))
    with pytest.raises(ValueError, match="loopback"):
        LOAD_TEST.run_load_test(config=client_config)


def test_selected_config_controls_the_status_port_and_ping(
    monkeypatch: pytest.MonkeyPatch, client_config: Path,
) -> None:
    calls = []

    def run(command, **kwargs):
        calls.append(command)
        return LOAD_TEST.subprocess.CompletedProcess(command, 0, stdout='{"blocks": 100}')

    monkeypatch.setenv("IROHA_BIN", LOAD_TEST.sys.executable)
    monkeypatch.setattr(LOAD_TEST.subprocess, "run", run)
    monkeypatch.setattr(LOAD_TEST.time, "sleep", lambda _: None)
    assert LOAD_TEST.main(["--config", str(client_config)]) == 0
    assert len(calls) == 4
    assert calls[2][1:3] == ["--config", str(client_config)]
    for command in (calls[0], calls[1], calls[3]):
        assert command[-1] == "http://127.0.0.1:18492/status"
        assert command[command.index("--noproxy") + 1] == "*"


def test_changed_localnet_config_stops_before_submitting(
    monkeypatch: pytest.MonkeyPatch, client_config: Path
) -> None:
    api_url = LOAD_TEST.localnet_url(client_config)
    client_config.write_text('torii_url = "http://[::1]:18493/"\n', encoding="utf-8")
    monkeypatch.setattr(LOAD_TEST.subprocess, "run", lambda *_a, **_kw: pytest.fail("unexpected ping"))
    with pytest.raises(ValueError, match="torii_url changed"):
        LOAD_TEST.send_ping(config=client_config, api_url=api_url, timeout_seconds=1)


def test_load_requires_the_generated_client_path(
    monkeypatch: pytest.MonkeyPatch, capsys: pytest.CaptureFixture[str]
) -> None:
    monkeypatch.setenv("IROHA_BIN", LOAD_TEST.sys.executable)
    monkeypatch.setattr(LOAD_TEST.subprocess, "run", lambda *_a, **_kw: pytest.fail("unexpected request"))
    with pytest.raises(SystemExit) as error:
        LOAD_TEST.main([])
    assert error.value.code == 2
    assert "--config" in capsys.readouterr().err
