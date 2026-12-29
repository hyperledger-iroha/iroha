# SPDX-License-Identifier: Apache-2.0
"""Public SDK operations not covered by upgrade_probe."""
import sys
from pathlib import Path

from iroha import Iroha, IrohaCrypto, IrohaGrpc, primitive_pb2


action, host = sys.argv[1:3]
net = IrohaGrpc(f"{host}:50051", timeout=5)
iroha = Iroha("admin@test")
key = Path("admin@test.priv").read_text().strip()

if action == "asset":
    query = iroha.query("GetAssetInfo", asset_id="joined#test")
    response = net.send_query(IrohaCrypto.sign_query(query, key))
    asset = response.asset_response.asset
    if (asset.asset_id, asset.domain_id, asset.precision) != ("joined#test", "test", 2):
        sys.exit(f"{host}: unexpected asset response: {response}")
    print(f"{host}: {asset.asset_id}, precision {asset.precision}")
else:
    if action == "add":
        peer = primitive_pb2.Peer(address="peer1:10001",
                                  peer_key=Path("node1.pub").read_text().strip())
        command = iroha.command("AddPeer", peer=peer)
    elif action == "create":
        command = iroha.command("CreateAsset", asset_name="joined", domain_id="test",
                                precision=2)
    else:
        sys.exit(f"unknown action: {action}")
    tx = IrohaCrypto.sign_transaction(iroha.transaction([command]), key)
    net.send_tx(tx)
    print(IrohaCrypto.hash(tx).hex())
