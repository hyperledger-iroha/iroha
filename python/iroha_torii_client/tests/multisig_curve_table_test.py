"""The multisig authority archive's curve table covers every account curve identifier.

``client._multisig_account_id_archive`` re-encodes an account controller's keys as
``PublicKey`` archives, translating each account curve identifier into the
``Algorithm`` wire tag. Read statically: importing ``client`` pulls in the HTTP stack.
"""

from __future__ import annotations

import ast
import json
from pathlib import Path

CLIENT_PATH = Path(__file__).resolve().parents[1] / "client.py"
FIXTURE_PATH = Path(__file__).resolve().parents[3] / "fixtures/account/id_commitment_vectors.json"


def _curve_algorithm_tags():
    tree = ast.parse(CLIENT_PATH.read_text(encoding="utf-8"))
    for node in tree.body:
        if isinstance(node, ast.Assign) and any(
            isinstance(target, ast.Name) and target.id == "_MULTISIG_CURVE_ALGORITHM_TAG"
            for target in node.targets
        ):
            return ast.literal_eval(node.value)
    raise AssertionError("client.py no longer defines _MULTISIG_CURVE_ALGORITHM_TAG")


def test_multisig_curve_table_maps_every_account_curve_to_its_wire_tag():
    algorithms = json.loads(FIXTURE_PATH.read_text(encoding="utf-8"))["algorithms"]
    expected = {entry["curve_id"]: entry["public_key_wire_tag"] for entry in algorithms}
    assert len(expected) == 13
    assert _curve_algorithm_tags() == expected


def test_multisig_curve_table_includes_ml_dsa_87_and_aigis_sig2_sm3():
    table = _curve_algorithm_tags()
    assert table.get(0x10) == 11  # ML-DSA-87
    assert table.get(0x11) == 12  # AIGIS-sig2-SM3
