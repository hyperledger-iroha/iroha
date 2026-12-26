<!--
  SPDX-License-Identifier: Apache-2.0
-->

# Nexus SDK Quickstarts

Use the SDK references below to configure a Torii client and check its response
handling locally. For public integration guides, see the
[Iroha documentation](https://docs.iroha.tech/).

## Connection and identity

Use the selected deployment's Torii base URL. The clients construct request
paths under that URL. For signed operations, bind the exact genesis-derived
`NetworkId` and use the deployment's chain discriminant when handling I105
account text. A display prefix alone cannot authenticate a network.

A data space defines the environment for institutional data, policy and
applications. Where routing matters, each lane references one data space and
several lanes may reference the same one. A catalog entry alone does not give
a data space independent finality. See [routing and certification](sumeragi_lanes.md)
and [independent data spaces](sumeragi.md).

## Status reads

The Rust [client construction](../crates/iroha/README.md#client-construction)
and [node diagnostics](../crates/iroha/README.md#node-diagnostics) sections
cover public reads. `client.status().get().await?` reads the node status,
while `client.status().latest_ledger_height().await?` reads the most recent
ledger header's height. Treat that height as an untrusted scan bound.

The separate `GET /v1/sumeragi/status` route requires operator authentication.
Use a runtime operator key authorized by the node. These observations cannot
establish transaction finality.

| Client | Operator status entry point |
| --- | --- |
| [Rust](../crates/iroha/src/client.rs) | `Client::get_sumeragi_status_json` |
| [JavaScript and TypeScript](../javascript/iroha_js/README.md#sumeragi-status) | `ToriiClient.getSumeragiStatusTyped()` |
| [Swift](../IrohaSwift/Sources/IrohaSwift/ToriiClient.swift) | `try await client.getSumeragiStatus()` |
| [Kotlin and Java](../kotlin/README.md#native-sumeragi-status) | `HttpClientTransport.getSumeragiStatus()` |
| [Python Torii client](../python/iroha_torii_client/client.py) | `get_sumeragi_status()` |
| [CLI](../crates/iroha_cli/README.md#sumeragi-consensus-helpers) | `iroha ops sumeragi status` with the documented operator key option |

## Local checks

These checks exercise client behavior and fixtures without a staging network.
Run from the repository root. JavaScript key admission tests need the current
[verified JavaScript binding](../javascript/iroha_js/README.md#quickstart).
Use a Python 3.12
environment with pytest and the [Torii client dependencies](../python/iroha_torii_client/pyproject.toml).
Prepare the [Kotlin host test inputs](../kotlin/README.md#build-instructions)
before invoking Gradle. The Swift script builds the matching native bridge
and runs the package suite on macOS.

```sh
cargo test -p iroha --lib status_http_tests
cargo test -p iroha_cli_lib --lib summarize_status_reports_the_round_and_heights
node --test javascript/iroha_js/test/nativeSumeragiStatus.test.js
PYTHONPATH=python python3.12 -m pytest python/iroha_torii_client/tests/test_native_sumeragi.py
(cd kotlin && ./gradlew :core-jvm:test --tests '*SumeragiHttpTransportContractTest' --console=plain)
python3.12 scripts/test_swift_local.py
```

For the Rust DA manifest and Explorer QR helpers, see the
[storage tests](../crates/iroha_storage_client/src/client/da_tests.rs)
and [client tests](../crates/iroha/src/client.rs). Run them locally with

```sh
cargo test -p iroha_storage_client --lib fetch_manifest_to_dir_persists_the_validated_artifact_and_projections
cargo test -p iroha --lib get_explorer_account_qr
```
