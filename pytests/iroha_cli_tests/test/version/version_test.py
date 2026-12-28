"""Compare CLI version output with the workspace and the peer it queried."""

import json
import tomllib
from pathlib import Path
from urllib.request import urlopen

from ...common.settings import ROOT_DIR
from ...src.iroha_cli import iroha_cli


def test_tools_version_reports_client_and_peer_versions():
    result = iroha_cli.version()
    assert result.stdout, result.stderr
    versions = json.loads(result.stdout)
    with (Path(ROOT_DIR) / "Cargo.toml").open("rb") as manifest:
        package = tomllib.load(manifest)["workspace"]["package"]
    assert versions["client_version"] == package["version"]
    endpoint = result.config.torii_url.rstrip("/") + "/api_version"
    with urlopen(endpoint, timeout=10) as response:
        server_version = response.read().decode().strip()
    assert server_version
    assert versions["server_version"] == server_version
