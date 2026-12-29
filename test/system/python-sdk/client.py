# SPDX-License-Identifier: Apache-2.0
import itertools
import unittest
from importlib.metadata import version
from pathlib import Path

from iroha import Iroha, IrohaCrypto, IrohaGrpc


def tx_hash(tx):
    return IrohaCrypto.hash(tx).hex()


class ToriiTest(unittest.TestCase):
    def setUp(self):
        self.admin = Iroha("admin@test")
        self.key = Path("admin@test.priv").read_text().strip()
        self.net = IrohaGrpc("node:50051", timeout=30)
        self.counters = itertools.count(1)

    def commit(self, tx):
        IrohaCrypto.sign_transaction(tx, self.key)
        self.net.send_tx(tx)
        statuses = [s[0] for s in self.net.tx_status_stream(tx)]
        self.assertEqual(statuses[-1:], ["COMMITTED"], statuses)
        return tx_hash(tx)

    def signed_query(self, name, **fields):
        query = self.admin.query(name, counter=next(self.counters), **fields)
        return IrohaCrypto.sign_query(query, self.key)

    def check_query(self, query, expected_type):
        response = self.net.send_query(query)
        self.assertEqual(response.WhichOneof("response"), expected_type, response)
        return getattr(response, expected_type)

    def test_get_transactions(self):
        hashes = [
            self.commit(self.admin.transaction([self.admin.command(
                "AddAssetQuantity", asset_id="coin#test", amount=amount)]))
            for amount in ("1.00", "2.00", "3.00")
        ]
        self.assertEqual(len(set(hashes)), 3)
        # Don't let ledger order accidentally satisfy a request-order assertion.
        requested = [hashes[2], hashes[0], hashes[1]]
        query = self.signed_query("GetTransactions", tx_hashes=requested)
        sent = list(query.payload.get_transactions.tx_hashes)
        self.assertEqual(sent, requested)
        response = self.check_query(query, "transactions_response")
        returned = [tx_hash(tx) for tx in response.transactions]
        print(f"GetTransactions: requested={sent}, returned={returned}", flush=True)
        self.assertEqual(returned, requested)


if __name__ == "__main__":
    print(f"Python SDK iroha=={version('iroha')}", flush=True)
    unittest.main()
