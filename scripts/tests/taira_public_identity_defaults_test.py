"""Semantic guards for the canonical public Taira identity defaults."""

from __future__ import annotations

import binascii
import importlib.util
import json
import re
import sys
from pathlib import Path


ROOT = Path(__file__).resolve().parents[2]
CONSTANTS_PATH = ROOT / "scripts/taira_constants.py"
SPEC = importlib.util.spec_from_file_location("taira_constants", CONSTANTS_PATH)
CONSTANTS = importlib.util.module_from_spec(SPEC)
assert SPEC and SPEC.loader  # pragma: no cover - defensive
sys.modules[SPEC.name] = CONSTANTS
SPEC.loader.exec_module(CONSTANTS)

LIVE_GENESIS_HASH = (
    "4978d0bd15fc32b834672b27bbd8a03653b1df060a1eee7e9374d29af3886d91"
)
LIVE_NETWORK_ID = (
    "hash:4978D0BD15FC32B834672B27BBD8A03653B1DF060A1EEE7E9374D29AF3886D91#6774"
)
PREVIOUS_NETWORK_ID = (
    "hash:0466DA18C70CA8CBD51B8CC60B1D4A4802FC5D7F928D505806D7CD6CB61D60EF#BA85"
)
RETIRED_NETWORK_ID = (
    "hash:82531CE8EAE8BFF6BEECA4698BFD13A3BC8BEC5F0EE0D23D428C97FC17AB0F3B#3E94"
)


def _independent_network_id(genesis_hash: str) -> str:
    body = genesis_hash.upper()
    payload = f"hash:{body}".encode("ascii")
    return f"hash:{body}#{binascii.crc_hqx(payload, 0xFFFF):04X}"


def _toml_string_assignment(source: str, name: str) -> str:
    matches = re.findall(rf'^\s*{re.escape(name)}\s*=\s*"([^"]+)"\s*$', source, re.M)
    assert len(matches) == 1, f"expected exactly one TOML assignment for {name}"
    return matches[0]


def test_public_taira_network_id_is_derived_from_the_live_genesis() -> None:
    assert CONSTANTS.GENESIS_HASH == LIVE_GENESIS_HASH
    assert _independent_network_id(CONSTANTS.GENESIS_HASH) == LIVE_NETWORK_ID
    assert CONSTANTS.network_id_from_genesis_hash(CONSTANTS.GENESIS_HASH) == LIVE_NETWORK_ID
    assert CONSTANTS.NETWORK_ID == LIVE_NETWORK_ID
    assert CONSTANTS.canonical_network_id(CONSTANTS.NETWORK_ID) == LIVE_NETWORK_ID


def test_every_canonical_public_default_uses_the_same_live_identity() -> None:
    canary_source = (
        ROOT / "configs/soranexus/taira/taira-canary-client.example.toml"
    ).read_text(encoding="utf-8")
    explorer = json.loads(
        (ROOT / "configs/soranexus/taira/explorer.runtime-config.json").read_text(
            encoding="utf-8"
        )
    )

    defaults = {
        "python": CONSTANTS.NETWORK_ID,
        "canary": _toml_string_assignment(canary_source, "network_id"),
        "explorer": explorer["networkId"],
    }
    assert set(defaults.values()) == {LIVE_NETWORK_ID}, defaults

    for path in (
        CONSTANTS_PATH,
        ROOT / "configs/soranexus/taira/taira-canary-client.example.toml",
        ROOT / "configs/soranexus/taira/explorer.runtime-config.json",
    ):
        source = path.read_text(encoding="utf-8")
        assert PREVIOUS_NETWORK_ID not in source
        assert RETIRED_NETWORK_ID not in source
