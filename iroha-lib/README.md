# Hyperledger Iroha C++ library


**This library implements the Iroha 1.x client protocol and is developed
against the 1.6.x line of the community fork.**

The library was created to provide a convenient interface for C++ applications to communicate with [Iroha](https://github.com/hyperledger/iroha) blockchain. This includes sending transactions and queries, streaming transaction statuses and block commits.


# iroha-lib

Client library of [Iroha](https://github.com/hyperledger/iroha) written completely in modern C++.
It can be built **standalone** (only the client library, no node) or as part
of the full Iroha build.


## Installation

`iroha-lib` is a set of **static** libraries. On Linux the `iroha_lib_sdk`
Debian component provides the public headers, generated schema and a merged
`/usr/lib/libiroha_all.a`. Use third-party dependencies matching the build's
vcpkg versions and ABI; the archive includes Iroha objects, not those external
libraries. The Burrow variant also embeds the generated Go `VmCall` c-archive;
consumers do not need a separate Go build. For a minimal out-of-tree CMake
consumer that generates a keypair, signs a transfer, and verifies the signature
after a protobuf round trip, see
[`test/packaging/sdk-consumer`](../test/packaging/sdk-consumer).
Pass `-DSDK_PREFIX=/usr` when configuring this example against an installed package.
You can also build from source:

### Standalone build (recommended for client applications)

Requires the same vcpkg-based dependency set as the node
(see `vcpkg/VCPKG_DEPS_LIST`):

``` bash
git clone https://github.com/baziorek/iroha1-cpp.git
cd iroha1-cpp

# build dependencies once (same script as for the node)
./vcpkg/build_iroha_deps.sh $PWD/vcpkg-build

cmake -S iroha-lib -B build-iroha-lib \
    -DCMAKE_TOOLCHAIN_FILE=$PWD/vcpkg-build/scripts/buildsystems/vcpkg.cmake \
    -DCMAKE_BUILD_TYPE=Release
cmake --build build-iroha-lib --target iroha_lib
```

### In-tree build

When building the whole repository, `iroha-lib` is included automatically
(`add_subdirectory(iroha-lib)` in the top-level `CMakeLists.txt`) and its
artifacts land in `build/bin/`.

### Running an example

Example binaries are named `irohalib_<Name>_example` and are produced under
the build tree (`build/bin/` in-tree, `build-iroha-lib/examples/` standalone).
They need a running Iroha node — the defaults assume the
`docker run -p 50051:50051 hyperledger/iroha` development setup
(`admin@test` / `test` domain genesis):

``` bash
./build/bin/irohalib_TxExample_example
```

Check the logs to see if the scenario completed successfully.


## Examples

The `examples` directory contains ready-to-run programs that demonstrate the main features of `iroha-lib`. Each example is a single `.cpp` file; shared helpers live in the header-only `common.hpp` (environment configuration, status printing, transaction helpers) and `scenario.hpp` (a reusable domain/asset/account scenario), plus `error_codes.hpp` (human-readable mapping of Iroha error codes, ported from `iroha-python`'s `errorCodes2Hr.py`).

| Example | What it demonstrates | Python counterpart |
|---|---|---|
| `TxExample` | Full transaction workflow: `CreateDomain`, `CreateAsset`, `AddAssetQuantity`, `CreateAccount`, `TransferAsset`, `GrantPermission`, `SetAccountDetail`, and the `GetAssetInfo` / `GetAccountAssets` / `GetAccountDetail` queries | `tx-example.py` |
| `BatchExample` | Atomic exchange batch (MST batching, **not** multisig): two quorum-2 accounts swap assets atomically, including accept and decline flows via pending transactions | `batch-example.py` |
| `MstExample` | Multi-signature transaction: a `group` account with three signatories and quorum 2; transfers stay pending until a second signatory countersigns | `mst-example.py` |
| `QueryExample` | Transaction queries with time and height filters (`first_tx_time`, `last_tx_time`, `first_tx_height`, `last_tx_height`) | `query-transactions.py` |
| `TxOrderingExample` | Transaction pagination with `ordering` (ascending / descending) | `tx-ordering.py` |
| `BlocksQueryExample` | Signed `BlocksQuery` over the `FetchCommits` server stream: observe blocks as transactions are committed | `blocks-query.py` |
| `InfiniteBlocksStreamExample` | Long-running block stream; prints every new block until interrupted (Ctrl+C) | `infinite-blocks-stream.py` |
| `DomainAssetCreation` | Older standalone example (uses gflags) | — |
| `TlsExample` | TLS-encrypted transport: signed query + tx status over a TLS gRPC channel | — |

### Configuration

All ported examples read connection settings from environment variables, with defaults matching the `iroha-python` development setup:

| Variable | Default | Description |
|---|---|---|
| `IROHA_HOST_ADDR` | `127.0.0.1` | Iroha node address |
| `IROHA_PORT` | `50051` | Torii (gRPC) port |
| `ADMIN_ACCOUNT_ID` | `admin@test` | Account used to sign transactions/queries |
| `ADMIN_PRIVATE_KEY` | `b9a3c2fc…ad0e` | Admin private key as hex (no key file needed) |
| `IROHA_TLS_ROOT_CERT` | *(empty)* | Path to a PEM root certificate — when set, examples connect over TLS (see `examples/TlsExample.cpp`) |

Private keys are accepted directly as hex strings via `Utils::generateKeypairFromPrivateKey`, so no key files are required.

### TLS

`GrpcClient` uses an insecure channel by default. Pass `iroha_lib::TlsOptions` (PEM root certificate, optional client cert/key for mutual TLS) to its constructor to enable TLS — Iroha's Torii TLS endpoint uses one-way TLS, so only `pem_root_certs` is needed in practice. `TlsExample` demonstrates this; the `iroha_lib_tls_test` integration test covers it against a TLS-enabled node.

### Transaction status stream

`GrpcClient::sendStatusStream(tx_hash)` returns a `TxStatusStream` — a wrapper over the `StatusStream` server-streaming RPC. Read `ToriiResponse` statuses until the stream closes (the node closes it on a final status: committed, rejected, or stateless failure):

``` c++
auto stream = client.sendStatusStream(tx_hash);
ToriiResponse status;
while (stream->Read(&status)) {
    // STATELESS_VALIDATION_SUCCESS -> ENOUGH_SIGNATURES_COLLECTED ->
    // MST_PENDING? -> STATEFUL_VALIDATION_SUCCESS -> COMMITTED
}
```

### Blocks stream

`GrpcClient::sendBlocksStreamQuery(blocks_query)` returns a `BlocksStream` over the `FetchCommits` RPC. Build the query with `iroha_lib::BlocksQuery(account_id, keypair).signAndAddSignature()`:

``` c++
auto stream = client.sendBlocksStreamQuery(blocks_query);
BlockQueryResponse response;
while (stream->Read(&response)) {
    // response.block_response().block() or block_error_response()
}
stream->Cancel();  // stop the stream
```

### Pending transactions and MST

`Query::getPendingTransactions(account_id)` fetches transactions waiting for more signatures (requires `mst_support` in the node config). To countersign, fetch the pending transaction, clear its signatures (`tx.mutable_signatures()->Clear()`), sign it with another signatory's key via `Utils::addSignature`, and send it again — see `BatchExample.cpp` and `MstExample.cpp`.

`TxBatch::batch(transactions, atomic)` attaches `BatchMeta` (type and ordered SHA3-256 reduced hashes) **in place** to every transaction in a mutable vector and returns a `TxList` with the same metadata. Existing callers may ignore the return value, then sign and submit the input transactions. To leave the input unchanged, use `batchCopy()` and sign its result. Both APIs reject already-signed input before modifying any input transaction: the metadata is part of the signed payload.

### Key files

`model/utils/key_files.hpp` wraps `KeysManagerImpl` so applications don't need the legacy key manager directly:

- `createKeyFiles(name, pass_phrase, keys_directory, log)` — generate a keypair and store it as `<keys_directory>/<name>.pub` / `<name>.priv` (existing files are overwritten, like `createKeys`)
- `loadKeyFiles(name, pass_phrase, keys_directory, log)` — load an existing keypair from those files

An empty `pass_phrase` means unencrypted keys; an empty `keys_directory` means the current directory.

### Genesis block generation

`model/utils/genesis.hpp` replicates `iroha-cli --genesis_block` / `--peers_address`:

- `readPeersAddresses(path)` — read whitespace-separated `ip:port` peer addresses from a file
- `generateGenesisBlock(config, log)` — build a signed genesis block (height 1) registering each peer, creating `admin`/`user`/`money_creator` roles, the `test` domain, the `coin` asset and the `admin@test`/`test@test` accounts. Fresh key files for peers (`node0..nodeN`) and accounts are generated in `config.keys_directory`
- `generateGenesisBlockFromTransactions(transactions)` — wrap already-signed transactions into a genesis block (the `--genesis_transaction` equivalent)

`iroha-cli` uses both helpers for its `--genesis_block`, `--peers_address`, `--new_account` and `--key_path` modes.

### Integration tests

The examples are covered by `test/integration/iroha_lib_examples` (`iroha_lib_examples_test`), which spins up a real single-node Iroha instance via `IntegrationTestFramework` (PostgreSQL backend, `mst_support` enabled, genesis replicating the `admin@test` / `test` domain environment) and runs each example binary against it. Run it with:

``` bash
cd build
ctest -R iroha_lib_examples_test --output-on-failure
```


## GrpcClient class

With GrpcClient you can create a connection with Iroha. Use one of the `send()` methods to do this.


### Create transaction

To create a transaction, you can call a command from a list of commands or create your own from scratch.

``` c++
iroha_lib::Tx(
	account_name,
	keypair)
	.createDomain(
		domain_id,
		user_default_role)
	.createAsset(
		asset_name,
		domain_id,
	    0)
.signAndAddSignature();
```


### Create batch

By default the batch is atomic: if one transaction fails validation, the whole batch is rejected. Pass `atomic = false` for an ordered batch.

For a const vector or a temporary list, pass unsigned transactions to `batchCopy()`
and sign the returned copies:

``` c++
auto batch = iroha_lib::TxBatch{}.batchCopy({tx_a, tx_b});
addSignature(*batch.mutable_transactions(0), keypair_a);
addSignature(*batch.mutable_transactions(1), keypair_b);
iroha_lib::GrpcClient(peer_ip, torii_port).send(batch);
```


## Commands

- [x] [addAssetQuantity](https://iroha.readthedocs.io/en/main/develop/api/commands.html#add-asset-quantity)
- [x] [addPeer](https://iroha.readthedocs.io/en/main/develop/api/commands.html#add-peer)
- [x] [addSignatory](https://iroha.readthedocs.io/en/main/develop/api/commands.html#add-signatory)
- [x] [appendRole](https://iroha.readthedocs.io/en/main/develop/api/commands.html#append-role)
- [x] [createAccount](https://iroha.readthedocs.io/en/main/develop/api/commands.html#create-account)
- [x] [createAsset](https://iroha.readthedocs.io/en/main/develop/api/commands.html#create-asset)
- [x] [createDomain](https://iroha.readthedocs.io/en/main/develop/api/commands.html#create-domain)
- [x] [createRole](https://iroha.readthedocs.io/en/main/develop/api/commands.html#create-role)
- [x] [detachRole](https://iroha.readthedocs.io/en/main/develop/api/commands.html#detach-role)
- [x] [grantPermission](https://iroha.readthedocs.io/en/main/develop/api/commands.html#grant-permission)
- [x] [removeSignatory](https://iroha.readthedocs.io/en/main/develop/api/commands.html#remove-signatory)
- [x] [revokePermission](https://iroha.readthedocs.io/en/main/develop/api/commands.html#revoke-permission)
- [x] [setAccountDetail](https://iroha.readthedocs.io/en/main/develop/api/commands.html#set-account-detail)
- [x] [setAccountQuorum](https://iroha.readthedocs.io/en/main/develop/api/commands.html#set-account-quorum)
- [x] [subtractAssetQuantity](https://iroha.readthedocs.io/en/main/develop/api/commands.html#subtract-asset-quantity)
- [x] [transferAsset](https://iroha.readthedocs.io/en/main/develop/api/commands.html#transfer-asset)
- [x] [сompareAndSetAccountDetail](https://iroha.readthedocs.io/en/main/develop/api/commands.html#compare-and-set-account-detail)
- [x] [removePeer](https://iroha.readthedocs.io/en/main/develop/api/commands.html#remove-peer)


## Queries

- [x] [getAccount](https://iroha.readthedocs.io/en/main/develop/api/queries.html#get-account)
- [x] [getAccountAssetTransactions](https://iroha.readthedocs.io/en/main/develop/api/queries.html#get-account-asset-transactions)
- [x] [getAccountAssets](https://iroha.readthedocs.io/en/main/develop/api/queries.html#get-account-assets)
- [x] [getAccountDetail](https://iroha.readthedocs.io/en/main/develop/api/queries.html#get-account-detail)
- [x] [getAccountTransactions](https://iroha.readthedocs.io/en/main/develop/api/queries.html#get-account-transactions)
- [x] [getPendingTransactions](https://iroha.readthedocs.io/en/main/develop/api/queries.html#get-pending-transactions)
- [x] [getTransactions](https://iroha.readthedocs.io/en/main/develop/api/queries.html#get-transactions)
- [x] [getSignatories](https://iroha.readthedocs.io/en/main/develop/api/queries.html#get-signatories)
- [x] [getAssetInfo](https://iroha.readthedocs.io/en/main/develop/api/queries.html#get-asset-info)
- [x] [getRoles](https://iroha.readthedocs.io/en/main/develop/api/queries.html#get-roles)
- [x] [getRolePermissions](https://iroha.readthedocs.io/en/main/develop/api/queries.html#get-role-permissions)
- [x] [getPeers](https://iroha.readthedocs.io/en/main/develop/api/queries.html#get-peers)


## Compatibility and release policy

The library speaks the Iroha 1.x Torii protocol and is versioned together
with this repository (see the root `CHANGELOG.md`). It is part of a
**community-maintained fork** — see the disclaimer in the repository README
for the support/warranty policy.
