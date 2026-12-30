---
title: SoraFS Gateway Trustless Profile
summary: Normative profile for trustless HTTP delivery of SoraFS objects.
---

# SoraFS Gateway Trustless Profile

This document specifies the **trustless delivery profile** required for
SoraFS gateways and clients that participate in the SF-5 rollout. It captures
the HTTP request/response matrix, proof formats, and verification rules needed
to stream CAR objects deterministically over untrusted transport. The
conformance replay harness, gateway load tests, and self-certification tooling
now validate this profile as the SF-5a baseline.

> **Status:** Implemented baseline profile. Local conformance, load, and
> self-certification checks are wired; hosted rollout evidence remains the
> tracked follow-up before public onboarding.

## 1. Scope

The profile applies to HTTP/1.1 and HTTP/2 HTTPS endpoints broadcasting SoraFS
chunks encoded as CARv2. Gateways MAY offer other APIs, but **every** endpoint
covered here MUST adhere to the normative behaviour so clients can safely
interleave multiple providers without out-of-band trust.

## 2. Request Matrix

| Method | Path Pattern                    | Description                                | Required Headers                            |
|--------|---------------------------------|--------------------------------------------|---------------------------------------------|
| `GET`  | `/car/{manifest_cid}`           | Full-object retrieval                      | `Accept: application/vnd.ipld.car; dag-scope=full` |
| `GET`  | `/car/{manifest_cid}`           | Range retrieval (byte ranges)              | `Accept: application/vnd.ipld.car; dag-scope=block`, `Range` |
| `HEAD` | `/car/{manifest_cid}`           | Metadata probe                             | `Accept: application/vnd.ipld.car`           |
| `GET`  | `/chunk/{chunk_digest}`         | Single chunk retrieval                     | `Accept: application/octet-stream`, `X-SoraFS-Chunk-Index` |

Proof retrieval is not part of the standalone CAR router. Clients submit the
canonical authenticated `POST /v1/sorafs/proof/stream` request to Torii after
reading the approved native pin record and its finalized cursor from
`GET /v1/sorafs/pin/{digest_hex}`.

The public local-content gateway is a separate surface:
`GET /v1/sorafs/cid/{cid}`, `GET /.well-known/sorafs/manifest`, and
`GET /sorafs/cid/{cid}[/{path}]`. These routes are available on every
SoraFS-enabled Torii node even when the optional application API is omitted.
They are anonymous and never consume a client storage token or a
client-supplied manifest envelope. Instead, the canonical manifest in the
node's authoritative local store is the envelope. Before any payload read,
Torii validates that manifest and its indexed identity, binds the configured
local provider, applies governed compliance/takedown policy, applies the
trusted-proxy-aware rate/ban policy, retains a bounded concurrency permit, and
enforces the response/range byte ceiling. The token-bearing `/car` and
`/chunk` transport below remains a distinct provider protocol.

### 2.1. Required Request Headers

* `X-SoraFS-Version`: `sf1` for the initial rollout, bump on future profiles.
* `X-SoraFS-Client`: opaque identifier (useful for telemetry). OPTIONAL but
  **RECOMMENDED**.
* `X-SoraFS-Nonce`: 32-byte hex nonce echoed on CAR responses for request
  correlation. It is not a proof challenge. The proof-stream request uses its
  own 16-byte nonce, which is included in the authenticated request digest and
  deterministic PoR sampling schedule.

Torii authenticates the stored manifest before serving CAR ranges and chunks.
To present a council approval, attach the exact approved Norito JSON bytes
(`manifest_signatures.json`) as canonical base64 in one
`X-SoraFS-Manifest-Envelope` header. The decoded limit is 48 KiB. The active
pin must retain the digest of those bytes. An automatically approved pin
without a council commitment cannot authenticate this header.

V1 has one production gateway implementation: Torii backed by finalized ledger
state. The former standalone `sorafs_gateway` process and its
`--approved-manifest-envelope` file trust path were removed because a local file
cannot prove current approval, retirement, signer revocation, or a finalized
cursor.

Gateway policy inputs have the same authority rule. Client-supplied policy-tag
or moderation-slug headers are never authoritative and cannot satisfy a
governed rule. When no finalized source supplies a required tag or slug, the
rule fails closed. A deployment may consume `X-SoraFS-Region` only when the
immediate transport peer belongs to its configured trusted-proxy networks; the
value must be exactly two ASCII letters and is canonicalized to uppercase.
Direct-client region headers are ignored, and a configured allow/deny
geofence fails closed when no trusted region is available.

### 2.2. Stream Tokens

Range clients obtain Torii's `sorafs_manifest::StreamTokenV1` from
`POST /v1/sorafs/storage/token`. It is used by `sorafs-fetch`,
`sorafs_cli fetch`, Musubi, and the gateway SDK clients. The token is
canonical Norito binary encoded with standard base64 and its Ed25519 signature
covers exactly `b"sorafs.stream-token.signature.v1\0"` followed by the canonical
Norito body bytes, with no length prefix. Every provider descriptor must include
`gateway-key=<64-hex>` from an authenticated deployment inventory. Clients
reject body-only legacy signatures, a key supplied only alongside the token,
and all key/token binding or lifetime failures before sending a request. Token
TTL, concurrency, byte, issuance, live-record, and per-client quotas are bounded
and fail closed on exhaustion.

Issuance itself requires one fresh operator signature over the exact
genesis-derived `NetworkId`, HTTP method, canonical target, body, timestamp,
and nonce. Torii admits no API-token, operator-session, or diagnostic-client
header fallback; the bounded issuance quota is keyed by the authenticated
operator public key.

Torii client base URLs are HTTPS-only port-443 origins at `/`. Credentials,
queries, fragments, redirects, non-root paths, and non-public addresses are
forbidden; hostname resolution must return only globally routable addresses,
which are pinned into the HTTP client. The optional privacy endpoint uses the
same policy and the exact `/privacy/events` path.

## 3. Response Requirements

### 3.1. Common Headers

All successful responses (2xx) MUST include:

* `Content-Type`: `application/vnd.ipld.car` for CAR streams and
  `application/octet-stream` for raw chunks.
* `X-SoraFS-Nonce`: echo of the request nonce.
* `X-SoraFS-Chunker`: canonical chunker handle (`sorafs.sf1@1.0.0`).
* `X-SoraFS-PoR-Root`: advisory hex digest of the manifest PoR root. Clients
  MUST compare it with the approved finalized native pin record; this header is
  not an independent trust anchor.

Torii rejects duplicate, malformed or unapproved council envelopes on token-bearing
requests with `428 Precondition Required`. Omitting the header relies on the
validated local manifest and makes no council approval claim.

### 3.2. Range Support

* Implement byte ranges (`Range: bytes=start-end`). The response MUST include
  `Content-Range` and align chunks to the CAR block boundaries advertised in the
  manifest’s chunk plan.
* Enforce the deterministic `dag-scope` semantics:
  * `full`: entire DAG rooted at `manifest_cid`.
  * `block`: subset containing the requested byte range, plus parent blocks
    required for validation.
* Status codes: full CAR responses return `200 OK`; aligned range responses
  return `206 Partial Content` with `Content-Range`, while invalid ranges
  surface `416 Range Not Satisfiable`.

### 3.3. Conditional Requests

* Support `If-None-Match` with the manifest digest.
* Respond with `304 Not Modified` when the provided digest matches the current
  manifest to allow clients to skip redundant downloads.

## 4. Proof Formats

### 4.1. CAR Integrity

* Each CAR response MUST contain a Norito-encoded proof envelope with:
  * `manifest_digest`: BLAKE3-256 of `ManifestV1`.
  * `chunk_plan_digest`: SHA3-256 of the ordered chunk metadata.
  * `range_proof`: optional list of chunk indices covered by the response.

Clients MUST verify:

1. BLAKE3 digest of streamed bytes equals `manifest_digest`.
2. The BLAKE3 proof decompresses to the chunk plan recorded in the manifest.
3. CAR sections align with the chunk plan offsets.

### 4.2. Proof-of-Retrievability (PoR)

Torii is the sole V1 HTTP proof surface. A PoR request to
`POST /v1/sorafs/proof/stream` binds the manifest digest, provider, requested
sample count, optional client seed, nonce, tier, approved finalized height and
block hash, and the trusted PoR root into one canonical request digest. The
provider derives the exact unique sample schedule from that digest.

Each NDJSON row carries the same request digest and finalized cursor plus a
logarithmic Merkle proof. Clients MUST reject a missing, duplicate, reordered,
out-of-schedule, wrong-root, wrong-cursor, or wrong-request row, and MUST receive
exactly `min(sample_count, committed_leaf_count)` rows before publishing events
or evidence. The retired standalone `GET /proof/{manifest_cid}` response is not
part of V1.

### 4.3. Streaming Receipts

When chunk streaming completes successfully, gateways SHOULD emit a signed receipt:

```json
{
  "version": 1,
  "provider_id": "hex",
  "manifest_digest": "hex",
  "range_start": 0,
  "range_end": 1048575,
  "duration_ms": 1200,
  "bytes_sent": 1048576,
  "por_root": "hex",
  "nonce": "hex",
  "signature": "hex"
}
```

Receipts enable PoTR-Lite deadline proofs (SF-14). The v1 shape above is the
self-certification archive shape; future SF-14 fields should extend it
compatibly rather than changing existing keys.

## 5. Negative Behaviour

Gateways MUST return deterministic error codes for refusal paths:

| Condition                                            | Status | Body                                                     |
|------------------------------------------------------|--------|----------------------------------------------------------|
| Unsupported chunker profile                          | 406    | `{ "error": "unsupported_chunker", "handle": "..." }`    |
| Manifest envelope missing/invalid                    | 428    | `{ "code": "manifest_envelope_required", "message": "..." }` |
| Manifest not admitted / admission registry unavailable | 412  | `{ "code": "provider_not_admitted" \| "admission_unavailable", "message": "..." }`; an unadmitted provider also carries `details.field="provider_id_hex"` and its hex ID in `details.actual` |
| Missing provider identifier for admission/capability | 428    | `{ "code": "provider_id_missing", "message": "..." }` |
| Downgrade attempt (missing headers)                  | 428    | `{ "error": "required_headers_missing" }`                |
| Rate limit / temporary ban                            | 429    | `{ "code": "rate_limited" \| "temporarily_banned", "message": "...", "details": { "retry_after_seconds": 1 } }`; delay matches `Retry-After` |
| Governed-compliance denial (provider/manifest/CID/URL) | 451  | `{ "code": "gateway_compliance_denied", "message": "...", "details": { "layer": "gateway_compliance", "reject_code": "baseline" \| "legal_safety_hold", "field": "catalog_digest_hex", "actual": "<64-lower-hex>" } }` |
| Governed-compliance state unavailable, invalid, or stale | 503 | `{ "code": "gateway_compliance_unavailable", "message": "...", "details": { "retry_after_seconds": 1 } }` |
| Local payload quarantined pending verified repair    | 503    | `{ "code": "sorafs_payload_quarantined", "message": "manifest payload is quarantined pending verified repair", "details": { "retry_after_seconds": 1 } }` |
| Internal errors                                      | 500    | `{ "error": "internal", "request_id": "..." }`           |

Clients MUST treat any non-2xx response as a refusal of that request. A `429`
applies the bounded `Retry-After` cooldown without counting as a provider-health
failure. The retrieval scheduler applies its configured retry and failure limits
to other failures and retains validated `451` policy evidence.

Policy refusals disclose only the stable refusal category; they do not echo
required policy labels or moderation slugs. The CDN-wide ceiling is charged to
one global bucket rather than the request `Host`, and both that host and any
trusted forwarding authority are normalized and length-bounded before use.
Per-client throttling is keyed by the effective transport address, never by
the opaque `X-SoraFS-Client` telemetry label, and its inactive-subject table is
hard-bounded.

The `451` response is derived only from the currently promoted, threshold-
approved compliance catalog. Its `details.reject_code` records whether the effective denial
came from the baseline catalog or a legal/safety hold, and
`details.actual` binds the response to that catalog with
`details.field="catalog_digest_hex"` and `details.layer="gateway_compliance"`.
Clients require exactly the three top-level fields and four detail fields shown
above; `message` is human-readable context, not policy authority. Accepted appeals take
precedence over baseline policy but not legal/safety holds. There is no
process-local denial-list fallback. If the controller cannot evaluate against
a fresh serving catalog—including missing controller state, an expired or
invalid catalog, persistence conflict, or failed clock evaluation—the gateway
MUST fail closed with `503 gateway_compliance_unavailable`. Both `451` and
compliance `503` responses MUST include `Cache-Control: private, no-store, max-age=0`.
The HTTP boundary supplies matching `Retry-After` and
`details.retry_after_seconds` for `429` and `503`; absent a producer delay, it
uses one second. A retry hint never establishes that quarantined bytes are safe
to serve.

### 5.1. Policy Matrix Surface (Fixtures)

The conformance fixtures under `fixtures/sorafs_gateway/1.0.0/scenarios.json`
exercise the canonical status matrix:

- Success paths: `200` (full CAR) and `206` (aligned range replay).
- Header/manifest enforcement: `428` for missing manifest envelopes or required
  headers (`B2`), `412` for admission failures (`B5`).
- Governed-compliance enforcement: `451 gateway_compliance_denied` for a
  catalog-bound refusal (`D1`). Production responses also carry the decision
  source and catalog digest in `details.reject_code` and `details.actual`.

Capability refusal fixtures (`fixtures/sorafs_gateway/capability_refusal`) mirror
the same codes and are used by SDK and gateway self-certification suites to
guard against drift.

## 6. Telemetry Expectations

Gateways SHOULD emit the following Prometheus metrics and HTTP headers:

| Metric / Header | Description |
|-----------------|-------------|
| `sorafs_gateway_responses_total{result,status,error_code}` | Completed response outcomes |
| `sorafs_gateway_ttfb_ms_bucket` | Time-to-first-byte histogram |
| `sorafs_gateway_proof_verifications_total{result,error_code}` | Request-bound proof verification outcomes |
| `sorafs_gateway_proof_duration_ms_bucket` | Proof verification duration histogram |
| `torii_sorafs_chunk_range_bytes_total` | Bytes served by the CAR and chunk routes |
| `X-SoraFS-Telemetry-Nonce` | 16-byte nonce correlated with telemetry events |

Telemetry MUST NOT leak user-identifying information. Aggregate per-client
statistics using pseudonymous identifiers derived from the request nonce.

## 7. Conformance Targets

The conformance suite validates this profile through:

1. Canonical fixture replay for full and ranged CARs, including BLAKE3 checks.
2. Negative requests for unsupported chunkers and deterministic refusal codes.
3. Seeded concurrent range streams that confirm deterministic throughput and
   authenticated proof-stream verification under load.

Gateways MUST satisfy the harness before onboarding. The local CI target is:

```bash
cargo test --locked -p integration_tests --test nexus_and_streaming sorafs_gateway_conformance -- --nocapture
```

Operators self-certify with `scripts/sorafs_gateway_self_cert.sh`, which emits
a signed attestation containing the conformance run hash, proof receipts, and
gateway build metadata.

## 8. Rollout Follow-ups

* Archive signed local conformance reports for each onboarding candidate.
* Capture live staging evidence on production-like hardware before public
  gateway onboarding.
* Add a live-target adapter once the public staging endpoint is assigned.
* Publish HTTP/3 support as a separate supplement after endpoint and config
  semantics are committed.

Profile changes are tracked via the SF-5/SF-5a entries in `roadmap.md` and
the dated completion notes in `status.md`.
