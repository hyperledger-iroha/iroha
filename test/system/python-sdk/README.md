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
