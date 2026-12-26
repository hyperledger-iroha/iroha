## Norito-RPC Protocol Specification (NRPC-1)

Status: Accepted — 2026-03-21  
Owners: Torii Platform TL, SDK Program Lead  
Source of truth: This document + `specs/torii/norito_rpc.md`  
Related roadmap items: NRPC-1 (spec), NRPC-2 (rollout), NRPC-3 (SDK adoption)

### 0. Normative References
- [`specs/torii/norito_rpc.md`](norito_rpc.md) — background RFC and design rationale.  
- [`specs/torii/norito_rpc_rollout_plan.md`](norito_rpc_rollout_plan.md) — deployment/runbook guardrails.  
- [`specs/torii/norito_rpc_telemetry.md`](norito_rpc_telemetry.md) — observability contract.  
- [`specs/torii/norito_rpc_tracker.md`](norito_rpc_tracker.md) — action tracker.  
- `crates/norito/src/core.rs`, `crates/iroha_torii/src/utils.rs`, `crates/iroha_torii/src/lib.rs` — authoritative implementation.

### 1. Transport Overview
| Property | Requirement |
|----------|-------------|
| Endpoint | Same host/port as `/v1/pipeline`; HTTPS/TLS mandatory. |
| HTTP versions | 1.1 and 2.0 supported; ALPN `h2` preferred when available. |
| Media type | For binary request bodies, use `Content-Type: application/x-norito` exactly once, without parameters. Select the response with `Accept` where supported. |
| Authentication | Use the route's required credentials. The canary stage additionally checks `X-API-Token`. |
| Connection tagging | Torii accounts for Norito requests under `ConnScheme::NoritoRpc`. |
| Routes | Support depends on the request extractor and the response type. See the [route catalogue](norito_rpc.md#7-message-catalogue). |

### 2. Envelope & Framing
Each ordinary Norito frame begins with the [canonical header](../../norito.md#header).
Versioned types additionally require their version prefix before the frame.
Use the route's encoder for the entire message.

| Offset | Field        | Type      | Notes |
|--------|-------------|-----------|-------|
| 0      | Magic       | `[u8;4]`  | ASCII `NRT0`; rejects malformed payloads. |
| 4      | Major       | `u8`      | Current value `0`; mismatches return HTTP 400. |
| 5      | Minor       | `u8`      | Fixed `0`; any other value is rejected. |
| 6      | Schema hash | `[u8;16]` | Deterministic hash of the DTO (see Section 3). |
| 22     | Compression | `u8`      | `0 = none`, `1 = zstd`. |
| 23     | Length      | `u64`     | Uncompressed payload length in bytes. |
| 31     | CRC64       | `u64`     | CRC64-XZ (ECMA polynomial, reflected, init/xor all ones) over the uncompressed bytes. |
| 39     | Flags       | `u8`      | Layout bits: `0x00` (fixed-width per-value prefixes) or `0x02` (`COMPACT_LEN`); every other bit is rejected. |

Validate the magic, version, schema, compression, flags, uncompressed length
and checksum. The codec reports decode failures to the route extractor.

### 3. Message Taxonomy

| Operation | Route | Wire contract |
| --- | --- | --- |
| Submit | `POST /v1/pipeline/transactions` | Versioned V1 signed transaction. HTTP `202` acknowledges admission. |
| Track | `GET /v1/pipeline/transactions/status` | Query by transaction hash without a request body. |
| Signed query | `POST /v1/query` | Versioned signed query with a fresh nonce. Use the signed bytes once. |
| Control | `/rpc/capabilities` and `/rpc/ping` | Both report `norito_rpc`. Ping also reports `ok` and `unix_time_ms`. |

The fixture schema hashes are catalogued in `fixtures/norito_rpc/schema_hashes.json`
(`type_name`, `alias`, and the 16-byte `schema_hash` hex). Render two complete
publications at independent absent absolute external roots with `cargo run --locked -p
xtask --features dev-tools --bin xtask -- norito-rpc-fixtures --output-root
<absent-absolute-external-root>`. Before any tracked update, require identical exact path sets,
entry types, modes, completion manifests, and every file byte. Apply the
reviewed identity-relative patch from either sealed root, then verify the
tracked owner and SDK copies with `cargo run --locked -p xtask --features
dev-tools --bin xtask -- norito-rpc-verify`.

### 4. Error Semantics

The [ordinary Norito extractor](../../crates/iroha_torii/src/utils.rs)
returns a typed `ErrorEnvelope`. Read its `code` and `message`. Versioned
extractors and route-specific admission can report different codes.

| Condition | HTTP status | Ordinary extractor code |
| --- | --- | --- |
| Missing or empty content type | 415 | `request_content_type_missing` |
| Duplicate or malformed content type | 400 | `request_content_type_invalid` |
| Unsupported content type or Norito parameters | 415 | `request_content_type_unsupported` |
| Invalid Norito body, including schema, checksum or layout errors | 400 | `request_norito_invalid` |
| Body or decode resource limit exceeded | 413 | `request_payload_too_large` |
| Local allocation unavailable | 503 | `request_decode_unavailable` |

Transport gate refusals have separate headers and a diagnostic body
(`11). Surface the HTTP status and available error details to the caller.

### 5. Negotiation, Compression & Streaming

- Supply `Accept: application/x-norito` to request binary responses from a
  compatible route. Typed handlers supporting both representations default to
  JSON. JSON-only handlers reject binary-only requests for a response with
  `406`. See [response negotiation](norito_rpc.md#3-media-types--negotiation)
  for quality factors, parameters and wildcard rules.
- Requests may omit compression (`Compression = 0`). If compression is enabled, the payload MUST be zstd framed with content length equal to the *uncompressed* size; Torii recomputes the checksum after decompression.  
- Clients may pipeline requests over HTTP/2; each frame is self-contained and independent.

### 6. Client Behaviour Requirements
1. Use the route’s versioned encoder, ordinary `norito::to_bytes` or Norito JSON as appropriate. Only the binary frame carries the schema hash.
2. Preserve the header when proxying responses (e.g., CLI helpers writing `.norito` files).  
3. Surface schema mismatches. Do not silently change formats or replay signed requests.
4. Record `NoritoRpcClient` metrics (`torii.request.duration`, `torii.request.bytes`) alongside the regular HTTP stats so telemetry parity can be verified.  
5. Honor the `transport.norito_rpc.stage` config flag; SDK smoke tests must refuse to flip to Norito when the server advertises `stage=disabled` via the `/rpc/capabilities` endpoint.

### 7. Connection Pooling, Pre-Auth Limits & Backpressure
- Torii applies the same pre-auth gate to every transport. Norito-RPC requests are tagged as `ConnScheme::NoritoRpc`, so they consume a dedicated bucket alongside the global/IP caps enforced by `PreAuthGate` (`crates/iroha_torii/src/lib.rs:709`, `crates/iroha_torii/src/lib.rs:760`, `crates/iroha_torii/src/limits.rs:270`). Configure `torii.preauth_max_connections`, `torii.preauth_max_connections_per_ip`, and `torii.preauth_scheme_limits[].{scheme,max_connections}` (`crates/iroha_config/src/parameters/user.rs:6173`, `crates/iroha_config/src/parameters/user.rs:6504`) so the Norito pool cannot evict JSON/WS callers.
- The default global pre-auth cap is 1024 in-flight requests and is clamped to half of the available `RLIMIT_NOFILE` budget at runtime. The per-IP cap is 256, leaving room for a solo client's next heavy-query wave to wait behind the 64 execution slots. Capacity rejections neither spend rate tokens nor impose an IP cooldown. Global and per-scheme saturation return `503`; the per-IP concurrency quota returns `429`.
- Active connections per scheme are exported via `torii_active_connections_total{scheme="norito_rpc"}` and rejections are counted in `torii_pre_auth_reject_total{reason}` (`crates/iroha_core/src/telemetry.rs:3423`, `specs/torii/norito_rpc_telemetry.md:32`). Dashboards and the canary runbook already alert on these gauges (`specs/runbooks/torii_norito_rpc_canary.md:75`); clients must never open best-effort connections beyond the configured budget.
- Client expectations:
  1. Reuse a single HTTP/2 connection (or a very small pool) per Torii host. Opening a new TLS session per request risks tripping `scheme_cap` throttles before the allowlist can be expanded.
  2. Bound in-flight Norito calls. SDKs SHOULD gate concurrency locally and surface `429/503` responses that include `Retry-After` or `X-Iroha-Error-Code: preauth_rate_limited|preauth_scheme_capacity`.
  3. Honor `Retry-After` before retrying a repeatable, idempotent request; preserve reusable connections. Rate exhaustion recovers on token refill by default. Operators may set `torii.preauth_ban_duration_ms` for an additional cooldown; responses report its remaining duration rounded up to seconds. Capacity rejection and requests during an existing cooldown never extend that cooldown.
  4. Report pool depth and rejection counters in client telemetry so operators can reconcile them with `torii_active_connections_total`.

### 8. Dual-Stack Behaviour & `/v1/pipeline` Coexistence
Check `/rpc/capabilities` before selecting a transport. The advertised gate
settings describe Norito availability for this node. Confirm the route's
supported representations separately. Keep the required authentication
and TLS settings in place.

Choose JSON only for a route that accepts it. Never reissue a dispatched
signed query using the same nonce. If a transaction submission has an
uncertain result, check the original hash before taking further action.

### 9. Rollout checks

Confirm the stage, client eligibility and mTLS policy. Exercise the selected
SDK with the [shared fixtures](../../fixtures/norito_rpc/) and check the
[telemetry contract](norito_rpc_telemetry.md) for the deployment.

### 10. Fixture & Compliance Requirements
- The shared schema catalogue and reference fixtures live under `fixtures/norito_rpc/`. Run `cargo run --locked -p xtask --features dev-tools --bin xtask -- norito-rpc-fixtures --output-root <absent-absolute-external-root>` twice with independent absent absolute external roots. Before any tracked update, require identical exact path sets, entry types, modes, completion manifests, and every file byte. Apply the reviewed identity-relative patch from either sealed root, then run `cargo run --locked -p xtask --features dev-tools --bin xtask -- norito-rpc-verify` to ensure the Android/Python/Swift copies remain bit-for-bit identical.
- QA team maintains the dual-transport smoke script (`python/iroha_python/scripts/run_norito_rpc_smoke.sh`) which must pass before releases flip `transport.norito_rpc.stage` to `canary`.  
- Operator docs (`specs/runbooks/torii_norito_rpc_canary.md`) must link back to this spec to ensure ingress teams use the correct headers and error codes.

### 11. Transport Configuration & Stage Gates
The [defaults](../../crates/iroha_config/src/parameters/defaults.rs) for
`torii.transport.norito_rpc` and the [Torii gate](../../crates/iroha_torii/src/lib.rs)
define these checks, in order.

1. `enabled` defaults to `true`. A disabled transport returns `norito_rpc_disabled`.
2. `require_mtls` defaults to `false`. When required, the forwarded client
   certificate header must come from a trusted ingress proxy. The default
   `mtls_trusted_proxy_cidrs` are `127.0.0.1/32` and `::1/128`. Missing
   trusted evidence returns `norito_rpc_mtls_required`.
3. `stage` defaults to `ga`. The `disabled` stage returns `norito_rpc_disabled`.
   The `canary` stage requires exactly one nonempty `X-API-Token` matching
   `allowed_clients`. The default empty list permits no canary callers.
   An unmatched token returns `norito_rpc_canary_denied`. The `ga` stage
   ignores this list. Route authorization still applies.

These gate refusals return HTTP `403` with the code in `X-Iroha-Error-Code`,
a diagnostic body and `Retry-After: 300`. Both control responses include
`enabled`, `require_mtls`, `stage` and `canary_allowlist_size` under `norito_rpc`.

### 12. Change Control
- Minor updates (typos, clarifications) may merge with Torii Platform approval.  
- Additive protocol changes (new layout flag, compression mode, schema hash policy) require an RFC update and a new spec version recorded in this document.  
- Any change affecting schema hashes must regenerate `fixtures/norito_rpc/schema_hashes.json` and trigger an announcement on the Torii SDK mailing list.  
- Breaking changes require simultaneous updates to `specs/torii/norito_rpc_rollout_plan.md` and `status.md`, plus a minimum of one release cycle notice.

This specification locks the Norito-RPC contract for NRPC-1 and unblocks the NRPC-2 rollout and AND4 Android networking workstreams.
