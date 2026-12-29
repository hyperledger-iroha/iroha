# Python SDK / Torii system tests

Run against a candidate `irohad` and `iroha-cli` using the Python SDK pinned
in the existing load-client image. Requires Linux, Docker, `jq`, compatible
runtime images, and a writable current directory:

```sh
docker build -t iroha-locust-test:latest test/load
bash test/system/python-sdk/run.sh rocksdb build/bin ToriiTest.test_get_transactions
bash test/system/python-sdk/run.sh postgres build/bin
```

The runner never pulls images. It creates an internal network (no published
ports), new keys and genesis, and a private RocksDB store or PostgreSQL
cluster. It removes them on exit. Set `RUNTIME_IMAGE`, `POSTGRES_IMAGE`, or
`SDK_IMAGE` to select other prebuilt images. Omitting the unittest selector
runs every case. The three-hash case waits for three commits, permutes their
hashes and checks the entire response to one signed `GetTransactions`.

`ToriiTest.test_atomic_batch_error` shows how to diagnose an atomic batch in
Python without peer logs. Open `StatusStream` for **each** signed transaction
hash before submission. Use `iroha.endpoint_pb2_grpc.CommandService_v1Stub`:
the SDK 1.6.0.2 `tx_status_stream()` convenience tuple includes the error code
but not the hash, command name or command index. Read intermediate
`STATEFUL_VALIDATION_FAILED` responses; the final `REJECTED` alone does not
identify the command. `failed_cmd_index` is zero-based *inside* the transaction.

`ToriiTest.test_mst_expiry` sets up a real two-signatory, quorum-two account.
With MST enabled and a one-minute TTL, it submits a 30-second-old transaction
with just one signature, observes it via paginated `GetPendingTransactions`
before the deadline, then checks eviction, `MST_EXPIRED` and the absence of a
committed transaction with that hash.
