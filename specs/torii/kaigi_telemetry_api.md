## Kaigi Relay Telemetry API (TORII-APP-6)

Status: Current first-release implementation; deployment qualification is separate.

Owners: Kaigi Team, Torii Platform, Observability  
Roadmap reference: TORII-APP-6 — Kaigi relay telemetry API

This document describes the Kaigi relay telemetry implementation in
`crates/iroha_torii`, with the per-route `app_api` and `telemetry` requirements
listed below. Responses are Norito-backed and mirror
the Prometheus metrics emitted by `iroha_telemetry::metrics::Metrics`.

### Endpoints

| Route | Method | Feature Gate | Description | Response |
|-------|--------|--------------|-------------|----------|
| `/v1/kaigi/relays` | GET | `app_api` + `telemetry` | Operator-signed expensive read listing registered relays with their domain, bandwidth class, HPKE fingerprint, and latest health sample. Emits canonical I105 relay identifiers. | `KaigiRelaySummaryListDto` |
| `/v1/kaigi/relays/{relay_id}` | GET | `app_api` + `telemetry` | Operator-signed bounded lookup for one relay, including base64 HPKE key material, latest health report metadata, and per-domain counters. `reported_by` always uses canonical I105 output, matching the Torii hard-cut account-literal contract. | `KaigiRelayDetailDto` |
| `/v1/kaigi/relays/health` | GET | `app_api` + `telemetry` | Operator-signed expensive aggregation of relay health totals and per-domain metrics. | `KaigiRelayHealthSnapshotDto` |
| `/v1/kaigi/relays/events` | GET (SSE) | `app_api` | Server-Sent Events stream emitting relay registration and health update notifications. | SSE events with JSON payloads (see below) |

> **Account literals (`ADDR-5`):** The list and single-relay endpoints always return canonical I105 in `relay_id` and `reported_by`, matching the Torii hard-cut account-literal contract and its invalid-input telemetry.

### Response Schemas

```rust
/// Summary response used by `/v1/kaigi/relays`.
pub struct KaigiRelaySummaryDto {
    pub relay_id: String,
    pub domain: String,
    pub bandwidth_class: u8,
    pub hpke_fingerprint_hex: String,
    pub lease_expires_at_ms: u64,
    pub status: Option<String>, // lowercase `healthy`, `degraded`, or `unavailable`
    pub reported_at_ms: Option<u64>,
}

pub struct KaigiRelaySummaryListDto {
    pub total: u64,
    pub items: Vec<KaigiRelaySummaryDto>,
}

/// Detailed relay view returned by `/v1/kaigi/relays/{relay_id}`.
pub struct KaigiRelayDetailDto {
    pub relay: KaigiRelaySummaryDto,
    pub hpke_public_key_b64: String, // the whole suite-tagged key descriptor
    pub reported_call: Option<KaigiId>,
    pub reported_by: Option<String>,
    pub notes: Option<String>,
    pub metrics: Option<KaigiRelayDomainMetricsDto>,
}

pub struct KaigiRelayDomainMetricsDto {
    pub domain: String,
    pub registrations_total: u64,
    pub manifest_updates_total: u64,
    pub failovers_total: u64,
    pub health_reports_total: u64,
}

/// Health snapshot returned by `/v1/kaigi/relays/health`.
pub struct KaigiRelayHealthSnapshotDto {
    pub healthy_total: u64,
    pub degraded_total: u64,
    pub unavailable_total: u64,
    pub reports_total: u64,
    pub registrations_total: u64,
    pub failovers_total: u64,
    pub domains: Vec<KaigiRelayDomainMetricsDto>,
}
```

All DTOs derive Norito and JSON traits (`norito::derive`, `crate::json_macros`)
so responses stay canonical across transports.

The HPKE fingerprint is the lowercase hexadecimal form of
`iroha_crypto::Hash::new(hpke_public_key)`: a 32-byte Blake2b digest with
Iroha's least-significant-bit marker applied. It is not a raw BLAKE3 digest.
On every successful list response, `total == items.len()` and both values are
bounded by `KAIGI_RELAY_DIAGNOSTIC_MAX_RELAYS` (500). A summary's `status` and
`reported_at_ms` are either both absent or both present. In a detail response,
`reported_call` and `reported_by` follow the same feedback presence, `notes`
can appear only with that feedback, and any `metrics` entry uses the relay's
owning domain.

### SSE Payload Shape

`/v1/kaigi/relays/events` reuses Torii's broadcast channel and emits JSON
objects with the following structure (one per SSE event):

- **Registration events** (`kind == "registration"`):
  ```json
  {
    "kind": "registration",
    "domain": "<domain-name>",
    "relay_id": "<account-id>",
    "bandwidth_class": 5,
    "hpke_fingerprint_hex": "<64 hex chars>"
  }
  ```
- **Health events** (`kind == "health"`):
  ```json
  {
    "kind": "health",
    "domain": "<domain-name>",
    "relay_id": "<account-id>",
    "status": "healthy" | "degraded" | "unavailable",
    "reported_at_ms": 1702560000000,
    "call": { "domain": "<domain>", "name": "<call-name>" }
  }
  ```

Query parameters allow optional filtering by `domain`, `relay`, and `kind`
(`registration` or `health`). Unsupported events are dropped with an SSE
comment (`"ignored"`), and filter mismatches yield `"filtered"` comments.
For health events, the top-level `domain` is the relay registration's owning
domain; `call.domain` remains the domain of the call that submitted the report.

### Session reads and signaling

The public call summary and the signed caller's own participation report
`expires_at_ms` from the same committed view as the record. The cutoff is
exclusive. At that ledger time a still-open call reports `expired`; finalizing
it records `ended`. Only active calls can report a live participation or its
commitment. The public summary omits host and billing identifiers in private
mode. Only the signed caller's own standing includes `admission_granted`.
This indicates whether the current room policy permits that caller to try
joining. Hosts, current members and callers in closed calls receive `false`.
A grant reserves no seat and does not waive any proof, signature or fee.
The admission map and other callers' decisions are never projected.

Signals and call event streams require a canonical account signature. The
signal history projects committed carriers inside the call lifetime, including
historical signals after expiry. It checks sender authority against the current
validated roster. For private calls only the active signing endpoints of the
host and owners of live commitments qualify. A pending invitation or retained
departure sequence confers no rights. Every inspected private subject counts
toward the query budget. The projection removes the sender, host and participant
identity fields in private mode. Ledger signers and caller-supplied content
remain observable to ledger readers. Clients must encrypt sensitive payloads.

### Diagnostic authentication and bounds

List and detail snapshots include the registration's exclusive
`lease_expires_at_ms` cutoff, in milliseconds since Unix epoch. Compare it with
committed ledger time. Expired registrations can still appear for diagnostics.
A healthy report does not extend the lease. A missing or malformed lease fails
the snapshot. Route selection must respect every hop's lease deadline.

- The three snapshot reads require all four fresh operator-signature headers.
  The signature binds the immutable, exact `NetworkId`, `GET`, encoded path,
  sorted query, empty body hash, timestamp, and nonce. API tokens, legacy auth
  headers, and caller-precomputed operator headers are not substitutes.
- SDK callers dispatch each signed request once with redirects and automatic
  retries disabled. A retry must be a newly signed logical request.
- Operator middleware marks every authenticated snapshot response, including
  errors, `Cache-Control: private, no-store` so shared caches cannot reuse a
  response outside the exact signed request. Outer route-timeout and panic
  recovery errors also install that policy before returning a generated
  response.
- List and health are catalogued as `ExpensiveCompute`; detail is `ReadOnly`.
  Authentication runs before any relay-world scan or response materialization.
- List and health fail closed with `422` after
  `KAIGI_RELAY_DIAGNOSTIC_MAX_RELAYS` relay records. They use a single bounded
  pass rather than collecting the full registry or every Prometheus label
  series. Detail derives the metadata key and performs direct per-domain lookup.
- Call-signal history uses the call-specific structural index, an anchored
  exclusive cursor, and per-carrier and cumulative physical-work budgets. Each
  candidate is rehydrated and authenticated against the original canonical State
  cut before projection. Strict startup reconstructs the index during its existing
  canonical-frame audit, preserving bounded pages across restart. Missing frame
  coverage and emergency Fast startup leave the index unavailable; requests never
  fall back to a history scan. Commit-marker recovery audits do not build this
  projection. The route caps retained page JSON at
  `KAIGI_CALL_SIGNALS_MAX_RETAINED_BYTES`.
- The SSE route retains its separate streaming protocol and is not converted to
  snapshot-style operator request signing by this contract. It requires a
  canonical account signature instead. It consumes the core event broadcast and
  therefore remains available when metrics telemetry is not compiled or the
  active profile disables metrics.
- The three snapshot routes reject with `TelemetryProfileRestricted` when the
  active profile disables metrics.

### Metrics Backing

The handlers consume the Kaigi counters exported by
`iroha_telemetry::metrics::Metrics`:

- `kaigi_relay_registered_total`
- `kaigi_relay_manifest_updates_total`
- `kaigi_relay_manifest_updates_by_domain_total`
- `kaigi_relay_failover_total`
- `kaigi_relay_failovers_by_domain_total`
- `kaigi_relay_health_reports_total`
- `kaigi_relay_health_reports_by_domain_total`
- `kaigi_relay_health_state`

The `*_by_domain_total` counters are updated beside their dimensioned source
counters and expose exactly one label, `domain`. Snapshot handlers read only
those aggregates for the bounded set of active relay domains; they never
collect the unbounded action, call, or status label families. Canonical
on-chain relay feedback supplies health status, avoiding an unbounded clone of
the Prometheus label registry.

### Tests & Verification

- REST coverage: `crates/iroha_torii/tests/kaigi_endpoints.rs` exercises list,
  detail, and health responses using an in-memory state fixture.
- SSE coverage: `convert_kaigi_event` filters are indirectly exercised by the
  integration test (relay events accepted, non-Kaigi events ignored).
- Router/auth coverage verifies missing, wrong-network, wrong-path, and
  wrong-query signatures fail before the handlers run. Python and JavaScript
  transport tests verify generated exact-target signatures and one-shot
  dispatch.

### Relay failover

The relay stream reports registry and health changes, which are about a relay. A
manifest change is about one call, so it is reported on the account-signed call
stream `/v1/kaigi/calls/{call_id}/events` as `relay_manifest_updated`, with the
hop count and expiry. Participants then re-read the manifest from the call view,
which is authoritative. The same stream reports `roster_updated`, `ended` and
`usage_updated`; its `kind` query parameter filters by these names.

### Follow-up

- Observability dashboards should be updated to reference the new JSON
  endpoints in addition to the Prometheus scrape targets.
