---
title: SoraFS Chunk-Range Smoketest Plan
summary: Quick validation workflow for chunk-range endpoints and orchestrator integration.
---

# SoraFS Chunk-Range Smoketest Plan

## Purpose

- Provide fast validation for gateway chunk-range support post-deployment.
- Ensure orchestrator + stream tokens + proofs behave correctly in a small scenario.

## Workflow Outline

1. Generate a stream token via the built-in CLI (`iroha app sorafs storage token issue`) and run `iroha app sorafs toolkit pack ./payload.bin --pin-retention-epoch "$SORAFS_RETENTION_EPOCH" --pin-min-replicas 3 --manifest-out manifest.to --json-out manifest_report.json`. The versioned report embeds `chunk_fetch_specs` together with its required whole-payload digest.
2. Obtain the gateway's authenticated 32-byte Ed25519 token-verification key, then run `iroha app sorafs fetch --manifest manifest.to --manifest-report manifest_report.json --manifest-id <manifest_digest_hex> --gateway-provider "name=primary,provider-id=<hex32>,gateway-key=<ed25519-public-key-hex>,base-url=https://gateway.example/,stream-token-file=<absolute-path>" --max-peers 4 --retry-budget 3`. Use `--plan chunk_fetch_plan.json` only with the separately emitted strict `sorafs.chunk_fetch_plan.v1` object; a bare array or the whole report is not a plan.
3. CLI verifies chunks + proofs, records summary metrics and (optionally) writes the assembled payload (`--output`) / JSON report (`--json-out`).
4. Compare results with expected digest/metrics thresholds.

### Issuing stream tokens

Use the manifest report from `iroha app sorafs toolkit pack` and the provider id from the
gateway registry/admission record to mint a scoped token for the gateway under test.
The CLI wraps Torii’s `/v1/sorafs/storage/token` endpoint and takes care of the
`X-SoraFS-Client`/`X-SoraFS-Nonce` headers for you:

```bash
MANIFEST_REPORT_JSON="manifest_report.json"
MANIFEST_ID_HEX="$(jq -r '.manifest_digest_hex' "${MANIFEST_REPORT_JSON}")"
PROVIDER_ID_HEX="<provider-id-hex>"

iroha app sorafs storage token issue \
  --manifest-id "${MANIFEST_ID_HEX}" \
  --provider-id "${PROVIDER_ID_HEX}" \
  --client-id smoke-ci \
  --ttl-secs 900 \
  --max-streams 4 \
  --rate-limit-bytes 134217728 \
  --requests-per-minute 12
```

When `--nonce` is omitted the command prints the generated nonce (for audit logs) and emits a
JSON document describing the token body, signature, and encoded payload:

```jsonc
{
  "token": {
    "body": {
      "token_id": "4f9f1c7d2e5e4a86c4d5ae9919cf0da2",
      "manifest_cid_hex": "b41600aac9ff0d3d0fc9f48e3a5659c7c7a9",
      "provider_id_hex": "00112233445566778899aabbccddeeff",
      "profile_handle": "chunk_profile:ldx4",
      "max_streams": 4,
      "ttl_epoch": 1739210400,
      "rate_limit_bytes": 134217728,
      "issued_at": 1739209500,
      "requests_per_minute": 12,
      "token_pk_version": 1
    },
    "signature_hex": "29f71a5d3f4b56c77d44cba2c5ff5c8181ae",
    "encoded": "AABbZGF0YURyb3BTYW1wbGVQYXlsb2FkCg=="
  },
  "token_base64": "AABbZGF0YURyb3BTYW1wbGVQYXlsb2FkCg=="
}
nonce: 4c1f8e9d97c84d61b9d3c8c5
```

Write either `token.encoded` or `token_base64` as one line to a file that only its owner can
access (mode 0600) and name its absolute path in the `stream-token-file=<path>` component of
`--gateway-provider` when invoking `iroha app sorafs fetch`; the token itself is never an
argument. The provider hex identifier in
that flag must match the `provider_id_hex` you passed to the token issuer or the gateway
will reject the request. Supply the separately authenticated `X-SoraFS-Verifying-Key` value
as `gateway-key=<64-hex>` only after comparing it with the provider's approved deployment
inventory; the token response is not its own trust anchor.

## Expected Output

```json
{
  "manifest_id": "d1d6c1b12ba2cd505c6c738bcb12de9dcda6658fcfaa739bf482ba4bf664f7f3",
  "manifest_cid": "6c4347...c7a9",
  "chunk_count": 128,
  "fetched_bytes": 33554432,
  "provider_count": 1,
  "providers": ["primary"],
  "provider_reports": [
    { "provider_id": "primary", "alias": "primary", "successes": 128, "failures": 0, "disabled": false }
  ],
  "chunk_receipts": [
    { "chunk_index": 0, "provider_id": "primary", "alias": "primary", "attempts": 1 }
    // ...
  ]
}
```

## Metrics Thresholds

- Success chunk percentage >= 99%
- Average latency < 50 ms (hot-cache expectation; adjust per environment)
- Proof failures = 0

## Current Focused Validation

- Run `cargo test -p sorafs_node --lib node_handle_storage_ingest_and_fetch_range` to check local storage ingestion and range reads. The HTTP gateway needs separate conformance checks.
- Run `cargo test -p integration_tests --test nexus_and_streaming sorafs_gateway_conformance -- --nocapture` for the fixture-backed gateway conformance path, including aligned ranges, misaligned-range refusal, and multi-range response parsing.
- For orchestrator or provider-advert changes, run `cargo test -p sorafs_car --features cli --bin sorafs_fetch` or the narrower `cargo test -p sorafs_car --features cli --bin sorafs_fetch ensure_range_capability` lane so `chunk_range_fetch` capability validation stays covered.
- Archive the `iroha app sorafs fetch --json-out <path>` report as deployment evidence. A committed Buildkite merge gate is not present in this checkout; use `specs/sorafs_ci_templates.md` as the template when wiring one.

## Cold-Cache Thresholds

- For cold-cache validation (first-run or cache flush scenarios) relax the latency guard to
  `avg_latency_ms < 150` and `p95_latency_ms < 250`. Proof failure tolerance remains zero.
- Pass `--profile=cold` so the report includes `cache_profile` and
  `cache_state` labels and the CI job can choose the appropriate threshold set.
- Confirm the JSON artifact records the cache state (`"cache_state": "cold"`).

## Multi-Gateway Scenario

- For multi-gateway validation, pass one provider entry per advertised gateway
  (`manifest.providers[]`). The orchestrator fetch path already schedules across
  repeated provider entries and reports per-gateway latency/failure metrics.
- Aggregate results into a consolidated JSON report with per-gateway entries and a merged
  success summary. When wiring a deployment CI job, fail if any gateway falls below the success
  threshold while still highlighting individual latency regressions.
