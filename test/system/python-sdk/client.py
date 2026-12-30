# SPDX-License-Identifier: Apache-2.0
import itertools
import time
import unittest
from importlib.metadata import version
from pathlib import Path

import grpc
from iroha import Iroha, IrohaCrypto, IrohaGrpc, endpoint_pb2, endpoint_pb2_grpc


def tx_hash(tx):
    return IrohaCrypto.hash(tx).hex()


class ToriiTest(unittest.TestCase):
    def setUp(self):
        self.admin = Iroha("admin@test")
        self.key = Path("admin@test.priv").read_text().strip()
        self.net = IrohaGrpc("node:50051", timeout=30)
        self.counters = itertools.count(1)

    def commit(self, tx, key=None):
        IrohaCrypto.sign_transaction(tx, key or self.key)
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

    def test_atomic_batch_error(self):
        def credit(amount):
            return self.admin.command("AddAssetQuantity", asset_id="coin#test", amount=amount)

        def balances():
            response = self.check_query(
                self.signed_query("GetAccountAssets", account_id="admin@test"),
                "account_assets_response")
            return {asset.asset_id: asset.balance for asset in response.account_assets}

        self.commit(self.admin.transaction([credit("0.01")]))
        before = balances()
        self.assertIn("coin#test", before)
        first = self.admin.transaction([credit("1.00")])
        second = self.admin.transaction([credit("2.00"), self.admin.command(
            "CreateDomain", domain_id="test", default_role="user")])
        txs = [first, second]
        self.admin.batch(txs, atomic=True)
        for tx in txs:
            IrohaCrypto.sign_transaction(tx, self.key)

        # The SDK convenience method drops the command name, hash and index.
        # Its public generated stub exposes the complete ToriiResponse.
        failures = []
        with grpc.insecure_channel("node:50051") as channel:
            service = endpoint_pb2_grpc.CommandService_v1Stub(channel)
            hashes = [tx_hash(tx) for tx in txs]
            streams = [
                service.StatusStream(endpoint_pb2.TxStatusRequest(tx_hash=h), timeout=30)
                for h in hashes
            ]
            for stream in streams:
                self.assertEqual(next(stream).tx_status, endpoint_pb2.NOT_RECEIVED)
            self.net.send_txs(txs)
            for h, stream in zip(hashes, streams):
                statuses = list(stream)
                self.assertTrue(statuses)
                self.assertEqual(statuses[-1].tx_status, endpoint_pb2.REJECTED, statuses)
                for status in statuses:
                    self.assertEqual(status.tx_hash, h)
                    if status.tx_status == endpoint_pb2.STATEFUL_VALIDATION_FAILED:
                        if status.err_or_cmd_name:
                            failures.append((status.tx_hash, status.err_or_cmd_name,
                                             status.error_code, status.failed_cmd_index))
                print(f"{h}: {[endpoint_pb2.TxStatus.Name(s.tx_status) for s in statuses]}")
        print(f"Named command failures: {failures}", flush=True)
        self.assertEqual(failures, [(hashes[1], "CreateDomain", 3, 1)])
        # Both transactions attempted positive credits; either surviving
        # independently would change the balance.
        self.assertEqual(balances(), before)

    def test_mst_expiry(self):
        account = "test@test"
        # can_add_signatory and can_set_quorum apply to one's own account.
        self.commit(self.admin.transaction([self.admin.command(
            "AppendRole", account_id=account, role_name="admin")]))
        self.commit(self.admin.transaction([
            self.admin.command("AddSignatory", account_id=account,
                               public_key=Path("admin@test.pub").read_text().strip()),
            self.admin.command("SetAccountQuorum", account_id=account, quorum=2),
        ], creator_account=account), Path("test@test.priv").read_text().strip())
        # The configured TTL is one minute from created_time. Leave 30s
        # to observe the positive case rather than sending an expired tx.
        created = Iroha.now() - 30_000
        expires = created + 60_000
        tx = self.admin.transaction([self.admin.command(
            "SetAccountDetail", account_id=account, key="mst", value="pending")],
            creator_account=account, created_time=created, quorum=2)
        IrohaCrypto.sign_transaction(tx, self.key)
        h = tx_hash(tx)
        self.net.send_tx(tx)

        def pending():
            page = self.check_query(self.signed_query(
                "GetPendingTransactions", creator_account=account, page_size=10),
                "pending_transactions_page_response")
            return [pending_tx for pending_tx in page.transactions if tx_hash(pending_tx) == h]

        while True:
            seen = pending()
            now = Iroha.now()
            self.assertLess(now, expires, f"{h} not visible before expiry")
            if seen:
                self.assertEqual(len(seen[0].signatures), 1)
                self.assertEqual(seen[0].payload.reduced_payload.quorum, 2)
                print(f"MST pending: {h}, {expires - now} ms until expiry", flush=True)
                break
            time.sleep(0.25)

        # Allow for the asynchronous 10s cache sweep, but fail if the
        # transaction disappears early (including an immediate eviction).
        deadline = time.monotonic() + 60
        while pending():
            self.assertLess(time.monotonic(), deadline, f"{h} still pending")
            time.sleep(0.5)
        self.assertGreaterEqual(Iroha.now(), expires)
        while (status := self.net.tx_status(tx)[0]) != "MST_EXPIRED":
            self.assertLess(time.monotonic(), deadline, f"{h}: {status}")
            time.sleep(0.25)
        response = self.check_query(self.signed_query("GetTransactions", tx_hashes=[h]),
                                    "error_response")
        self.assertEqual(response.error_code, 4, response)  # no such committed tx
        print(f"MST expired: {h}, no pending or committed transaction", flush=True)


if __name__ == "__main__":
    print(f"Python SDK iroha=={version('iroha')}", flush=True)
    unittest.main()
