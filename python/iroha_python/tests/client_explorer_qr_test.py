"""Account QR responses from the raw and typed Explorer clients."""

from __future__ import annotations

import json
from pathlib import Path
from unittest.mock import Mock

import pytest
import requests

from iroha_python import ExplorerAccountQrSnapshot, ToriiClient

VECTORS = json.loads(
    (Path(__file__).resolve().parents[3] / "fixtures/account/id_commitment_qr_vectors.json")
    .read_text(encoding="utf-8")
)
PREFIXES = {"sora": 753, "test": 369, "dev": 0, "n1": 1, "n65535": 65535}


def _payload(symbol: dict) -> dict:
    # Unpack the shared MSB-first rows into Torii's row-ordered unit squares.
    total = symbol["width"] + 8
    path = "".join(
        f"M{x + 4},{y + 4}h1v1h-1z"
        for y, row in enumerate(map(bytes.fromhex, symbol["modules"]))
        for x in range(symbol["width"])
        if row[x // 8] & (0x80 >> (x % 8))
    )
    return {
        "canonical_id": symbol["literal"],
        "literal": symbol["literal"],
        "network_prefix": PREFIXES[symbol["sentinel"]],
        "error_correction": "M",
        "modules": 192,
        "qr_version": symbol["version"],
        "svg": (
            '<svg xmlns="http://www.w3.org/2000/svg" width="192" height="192" '
            f'viewBox="0 0 {total} {total}" shape-rendering="crispEdges">'
            '<rect width="100%" height="100%" fill="#FFFFFF"/>'
            f'<path d="{path}" fill="#000000"/></svg>'
        ),
    }


def test_explorer_account_qr_accepts_all_i105_sentinels_and_commitments() -> None:
    for symbol in VECTORS["symbols"]:
        snapshot = ExplorerAccountQrSnapshot.from_payload(_payload(symbol))
        assert snapshot.literal == symbol["literal"]
        assert snapshot.qr_version == symbol["version"]


def test_explorer_account_qr_snapshot_rejects_noncanonical_metadata() -> None:
    symbol = next(row for row in VECTORS["symbols"] if row["sentinel"] == "dev")
    payload = _payload(symbol)
    for changes in (
        {"network_prefix": False},
        {"network_prefix": -1},
        {"network_prefix": 65536},
        {"canonical_id": "operator@bank.paynet", "literal": "operator@bank.paynet"},
        {"literal": " " + symbol["literal"]},
        {"qrVersion": payload["qr_version"]},
        {"modules": 191},
        {"error_correction": "Q"},
        {"svg": "<svg>"},
    ):
        with pytest.raises((TypeError, ValueError)):
            ExplorerAccountQrSnapshot.from_payload({**payload, **changes})


@pytest.mark.parametrize("typed", [False, True])
def test_explorer_account_qr_checks_the_pinned_chain_and_exact_request(typed: bool) -> None:
    dev = [row for row in VECTORS["symbols"] if row["sentinel"] == "dev"]
    payload = _payload(dev[0])
    response = requests.Response()
    response.status_code = 200
    response._content = json.dumps(payload).encode()
    response.headers["Content-Type"] = "application/json"
    session = requests.Session()
    session.request = Mock(return_value=response)
    client = ToriiClient("https://node.test", chain_discriminant=0, session=session)
    read = client.get_explorer_account_qr_typed if typed else client.get_explorer_account_qr
    for invalid in ("operator@bank.paynet", VECTORS["symbols"][0]["literal"]):
        with pytest.raises(ValueError):
            read(invalid)
    session.request.assert_not_called()
    result = read(dev[0]["literal"])
    assert result == (ExplorerAccountQrSnapshot(**payload) if typed else payload)
    with pytest.raises(ValueError, match="requested account"):
        read(dev[1]["literal"])
