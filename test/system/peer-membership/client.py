# SPDX-License-Identifier: Apache-2.0
"""Public SDK operations not covered by upgrade_probe."""
import sys
import time
from pathlib import Path

from iroha import Iroha, IrohaCrypto, IrohaGrpc, primitive_pb2


action, host = sys.argv[1:3]
net = IrohaGrpc(f"{host}:50051", timeout=5)
iroha = Iroha("admin@test")
key = Path("admin@test.priv").read_text().strip()

if action == "genesis-tip":
    def block(height):
        query = iroha.query("GetBlock", height=height, counter=height)
        return net.send_query(IrohaCrypto.sign_query(query, key))

    genesis = block(1).block_response.block.block_v1
    overflow = block(2).error_response
    if (genesis.payload.height != 1 or overflow.error_code != 3
            or "greater than the ledger" not in overflow.message):
        sys.exit(f"{host}: expected genesis tip, got {genesis.payload.height}, {overflow}")
    print(f"{host}: height 1, hash {IrohaCrypto.hash(genesis).hex()}")
elif action == "asset":
    query = iroha.query("GetAssetInfo", asset_id="joined#test")
    response = net.send_query(IrohaCrypto.sign_query(query, key))
    asset = response.asset_response.asset
    if (asset.asset_id, asset.domain_id, asset.precision) != ("joined#test", "test", 2):
        sys.exit(f"{host}: unexpected asset response: {response}")
    print(f"{host}: {asset.asset_id}, precision {asset.precision}")
else:
    if action == "add":
        peer = primitive_pb2.Peer(address=f"peer1:{sys.argv[3]}",
                                  peer_key=Path("node1.pub").read_text().strip())
        command = iroha.command("AddPeer", peer=peer)
    elif action in ("create", "pending"):
        command = iroha.command("CreateAsset", asset_name="joined", domain_id="test",
                                precision=2)
    else:
        sys.exit(f"unknown action: {action}")
    tx = IrohaCrypto.sign_transaction(iroha.transaction([command]), key)
    net.send_tx(tx)
    print(IrohaCrypto.hash(tx).hex())
    if action == "pending":
        # A dead/unreachable Torii endpoint, an unknown hash or a rejected
        # transaction is not evidence of a live but stalled voting round.
        deadline = time.monotonic() + 15
        previous = None
        while True:
            status = net.tx_status(tx)[0]
            if status != previous:
                print(f"{host}: {status}", flush=True)
                previous = status
            if status not in ("NOT_RECEIVED", "STATELESS_VALIDATION_SUCCESS",
                              "ENOUGH_SIGNATURES_COLLECTED", "STATEFUL_VALIDATION_SUCCESS"):
                sys.exit(f"unexpected transaction outcome: {status}")
            if time.monotonic() >= deadline:
                if status == "NOT_RECEIVED":
                    sys.exit("submitted transaction was not acknowledged")
                break
            time.sleep(.5)
