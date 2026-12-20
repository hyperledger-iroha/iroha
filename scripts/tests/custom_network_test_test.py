"""Offline smoke checks for the seven-validator deployment driver."""

import sys
from pathlib import Path
import pytest

from scripts import custom_network_test as driver


def test_selected_endpoint_and_paid_ping(monkeypatch, tmp_path):
    config = tmp_path / "client.toml"
    config.write_text('torii_url = "http://127.0.0.1:29654/"\n')
    states = iter([(99, 0), (100, 0)])
    calls = []

    def status(url):
        assert url == "http://127.0.0.1:29654/status"
        return next(states)

    monkeypatch.setattr(driver, "read_status", status)
    monkeypatch.setattr(driver.time, "sleep", lambda seconds: None)
    monkeypatch.setattr(driver.subprocess, "run", lambda cmd, **opts: calls.append(cmd))
    driver.monitor_network(config, Path("iroha"))
    assert calls[0][3:7] == ["--fee-payer", "authority", "tx", "ping"]


def test_unavailable_first_status_still_stops_owned_network(monkeypatch):
    calls = []

    def fail(*args):
        raise OSError("unavailable")

    monkeypatch.setattr(sys, "argv", ["custom_network_test.py"])
    monkeypatch.setattr(driver.subprocess, "run", lambda cmd, **opts: calls.append(cmd))
    monkeypatch.setattr(driver, "monitor_network", fail)
    with pytest.raises(OSError, match="unavailable"):
        driver.main()
    deploy, stop = calls
    assert "--force" not in deploy
    assert stop == ["bash", str(Path(deploy[deploy.index("--out-dir") + 1]) / "stop.sh")]
