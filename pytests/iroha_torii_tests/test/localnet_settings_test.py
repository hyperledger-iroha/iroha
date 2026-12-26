"""Both localnet suites must follow the ports selected by the launcher."""

import runpy
from pathlib import Path


def test_relocated_peer_ports(tmp_path, monkeypatch):
    root = Path(__file__).resolve().parents[2]
    monkeypatch.setenv("TMP_DIR", str(tmp_path))
    monkeypatch.setenv("IROHA_CLI_CONFIG", "client.toml")
    monkeypatch.setenv("IROHA_CLI_BINARY", "iroha")
    monkeypatch.delenv("TORII_API_PORT_MIN", raising=False)
    monkeypatch.delenv("TORII_API_PORT_MAX", raising=False)
    (tmp_path / "client.toml").write_text(
        'torii_url = "http://127.0.0.1:9180/"\n', encoding="utf-8"
    )
    torii = runpy.run_path(str(root / "iroha_torii_tests/common/settings.py"))
    cli = runpy.run_path(str(root / "iroha_cli_tests/common/settings.py"))
    assert torii["BASE_URL"] == "http://127.0.0.1:9180"
    assert (cli["PORT_MIN"], cli["PORT_MAX"]) == (9180, 9183)
