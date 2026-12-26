<!--
  SPDX-License-Identifier: Apache-2.0
-->

# Iroha JS SDK Guides

```{toctree}
:maxdepth: 1

quickstart
torii_retry_policy
connect
offline
governance_iso_examples
publishing
publishing_ci_plan
release_playbook
fixture_cadence
support_playbook
validation
```

## SoraFS gateway helpers

The `sorafsGatewayFetch()` helper (see `javascript/iroha_js/src/sorafs.js`) now
raises a structured `SorafsGatewayFetchError` whenever the Rust orchestrator
returns a `MultiSourceError`. The error exposes the canonical code, retryable
flag, last provider failure, and capability mismatches so SDK consumers can
surface actionable diagnostics without parsing CLI output. Example:

```ts
import { sorafsGatewayFetch, SorafsGatewayFetchError } from "iroha-js";

try {
  await sorafsGatewayFetch(manifestHex, chunker, planJson, providers, opts);
} catch (error) {
  if (error instanceof SorafsGatewayFetchError) {
    console.warn("fetch failed", error.code, {
      chunk: error.chunkIndex,
      lastError: error.lastError,
      providers: error.providers,
    });
    if (!error.retryable) {
      throw error;
    }
  }
  throw error;
}
```

The native binding encodes the error payload as JSON, which the wrapper turns
into `SorafsGatewayFetchError`. Non-gateway failures continue to raise the
original exception.

## Torii retry telemetry

`ToriiClient` accepts an optional `retryTelemetryHook` callback that fires
every time the built-in HTTP client schedules a retry. The hook receives the
HTTP method, URL, attempt counters, retry cause, and the delay that will be
applied before the next request. The payload also exposes the selected retry
`profile` (`default`, `pipeline`, `streaming`, or any custom entry) so you can
distinguish between safe pipeline status reads and long-lived stream
reconnections. Signed transaction submission is deliberately absent from this
telemetry because it is dispatched exactly once. This allows callers to feed retry events into
custom loggers or metrics pipelines without reimplementing the HTTP client:

```ts
const client = new ToriiClient(baseUrl, {
  fetchImpl,
  maxRetries: 3,
  retryTelemetryHook: (event) => {
    console.info("retrying Torii request", event);
  },
});
```

The hook runs inside a try/catch block so exceptions never interfere with the
retry loop.

Pipeline status reads use the `pipeline` profile (250 ms base backoff, 5 attempts), while SSE
endpoints use the `streaming` profile (longer retry window, 6 attempts). The canonical
`POST /v1/pipeline/transactions` path validates exact V1 bytes, dispatches once, follows no
redirect, and accepts only HTTP `202`; retry-profile overrides cannot make that POST replayable.
Override profiles only when safe reads need different budgets.
If `/v1/pipeline/transactions/status` returns `404`, the JS client treats it as "pending" and
returns `null` so polling can continue after Torii restarts or cache eviction.
The only other valid response is `200` with the exact closed status payload and a canonical
marked transaction hash (64 lowercase hexadecimal characters with an odd final nibble). Empty
`200`, `202`, `204`, and every other HTTP status fail closed.
Before a single or batch transaction POST, the Node.js `ToriiClient` checks
`/v1/node/capabilities`. A different `data_model_version` raises
`ToriiDataModelMismatchError`. The advertised `signed_transaction_schema_hash_hex`
must exactly match the 32 lowercase hexadecimal characters of Rust's
[`SignedTransaction` schema hash](../../../fixtures/norito_rpc/schema_hashes.json).
A missing, malformed or different hash stops submission. Only a successful
check is cached, so a later submission retries a failed probe.
See {doc}`torii_retry_policy` for the full table of defaults, override knobs,
and error-handling expectations that governance audits during JS4/JS7 reviews.
