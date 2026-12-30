---
title: SoraFS Gateway Conformance Harness
summary: Implemented replay, load, and signed-attestation harness for the SF-5 trustless delivery profile.
---

# SoraFS Gateway Conformance Harness

This note records the implemented SF-5a conformance harness and the remaining
rollout evidence hand-offs. The local regression contract is fixture-backed,
deterministic, and signed through the same attestation envelope operators use
for gateway self-certification.

## Objectives

1. **Replay validation:** Feed canonical CAR fixtures through a gateway and
   assert BLAKE3 + PoR proofs match the manifests published in SoraFS fixtures.
2. **Negative coverage:** Ensure gateways correctly refuse unsupported chunker
   handles, malformed proofs, admission mismatches, and downgrade attempts.
3. **Load testing:** Sustain ≥1,000 concurrent range streams against a seeded
   payload set and verify deterministic latency, throughput, and refusal
   behaviour. Diagnostic load qualification uses an operator-selected
   duration for a multi-provider run covering cold, warm, and mixed
   caches, exact 1% corruption, revocation, malformed-flood,
   denylist/rate-limit pressure, and failover.
4. **Attestation:** Produce structured run reports that operators can sign when
   self-certifying gateways.

## CI Integration

The deterministic replay suite now runs as part of the workspace CI helpers via
`ci/check_sorafs_gateway_conformance.sh`. The script executes
`cargo test --locked -p integration_tests --test nexus_and_streaming sorafs_gateway_conformance -- --nocapture`
to replay the canonical fixture matrix and fails fast when regressions surface.
Hosted nightly pipelines should invoke the script alongside
`ci/check_sorafs_fixtures.sh` once rollout secrets and artifact retention are
available, so conformance stays gated on the same proofs, manifests, and
refusal scenarios used for operator attestations.

The same test binary now drives the deterministic load harness
(`run_deterministic_load_test`) which spawns ≥1,000 concurrent requests across
the success/refusal mix defined by the SF-5a plan. Results, including latency
percentiles and refusal/error counters, flow into `SuiteReport::to_json_value`
so governance attestation bundles include both replay and load-test evidence.

## Architecture Sketch

```
┌────────────────────────────┐
│  Fixture Registry (Norito) │
│   - Manifests              │
│   - Proof bundles          │
│   - Negative cases         │
└────────────┬───────────────┘
             │
┌────────────▼─────────────┐      ┌──────────────────────────┐
│   Replay Controller      │      │   Load Generator          │
│ (Rust, Tokio orchestrator│◀────▶│ (Rust + configurable     │
│  + Norito validators)    │      │  workers, configurable)   │
└────────────┬─────────────┘      └──────────────────────────┘
             │
┌────────────▼─────────────┐
│ Gateway Adapter Layer    │
│  - HTTP client shim      │
│  - Header injection      │
│  - Proof extraction      │
└────────────┬─────────────┘
             │
┌────────────▼─────────────┐
│ Verification Pipeline    │
│  - Manifest digest check │
│  - Chunk plan validation │
│  - PoR proof verification│
└────────────┬─────────────┘
             │
┌────────────▼─────────────┐
│ Report & Attestation     │
│  - JSON summary          │
│  - Failure artifacts     │
│  - Signing hook (Norito  │
│    attestation envelope) │
└──────────────────────────┘
```

## Attestation Signing Hook

The conformance harness emits machine-readable results _and_ a Norito-signed
attestation so operators can present evidence to governance. The signing flow
is deterministic and cross-platform; it does not rely on bespoke tooling.

1. **Canonicalise the report payload.** Serialize the run report structure with
   `norito::json::to_vec(&report)` to obtain the canonical byte sequence (store
   it as `payload_bytes`). Norito's writer already enforces deterministic key ordering. The report structure must match the schema described in
   [Reporting Format](#reporting-format) and should already contain the
   `fixtures_commit`, `run_id`, and `scenarios` array.
2. **Hash for auditability.** Compute `let digest = blake3::hash(&payload_bytes);`
   and store the 32-byte output in both hexadecimal and multibase encodings.
   This digest becomes the `attestation.payload_hash` field.
3. **Sign through the external software service.** Send the exact canonical
   `payload_bytes` to the independently administered Ed25519 signer and accept
   only its raw 64-byte signature plus verified software-backend provenance.
   Local key-path signing is fixture-only and produces no qualification evidence.
4. **Wrap in a Norito envelope.** Construct a `SignedGatewayReport` structure:

   Example harness snippet:

   ```rust
   use blake3;
   use hex;
   use multibase::{encode, Base};
   use iroha_crypto::{Algorithm, KeyPair, Signature};
   use norito::json::{json, Value};

   let key_pair: KeyPair = load_key_pair_from_disk(&config.gateway_attestor)?;
   let payload_bytes = norito::json::to_vec(&report)?;
   let report_json_value: Value = norito::json::from_slice(&payload_bytes)?;
   let digest = blake3::hash(&payload_bytes);
   let signature = Signature::try_new(key_pair.private_key(), &payload_bytes)?;
   let (pk_alg, pk_bytes) = key_pair.public_key().try_to_bytes()?;
   let envelope = json!({
       "attestation": {
           "payload_hash": {
               "blake3_hex": format!("{digest:x}"),
               "blake3_multibase": format!("z{}", encode(Base::Z, digest.as_bytes())),
           },
           "signer": {
               "account_id": config.operator_account.as_ref(),
               "public_key_hex": hex::encode(pk_bytes),
               "algorithm": pk_alg.as_static_str(),
           },
           "signature_hex": hex::encode(signature.payload()),
           "signed_at_unix": std::time::SystemTime::now()
               .duration_since(std::time::UNIX_EPOCH)
               .expect("system clock before UNIX_EPOCH")
               .as_secs(),
       },
       "report": report_json_value, // identical to reporting payload
   });
   ```

   Encode the envelope via `norito::json::to_vec(&envelope)` for archival.
   This code sample is restricted to isolated fixture generation. Production
   qualification replaces `load_key_pair_from_disk` with the authenticated
   external software-signer request/receipt flow and never loads a private key.
5. **Persist artifacts.** Write three files per run:
   - `sorafs_gateway_report.json` — the unsigned JSON report (canonical formatting).
   - `sorafs_gateway_attestation.to` — Norito-encoded attestation envelope.
   - `sorafs_gateway_attestation.txt` — human-readable summary (hash + signer).

6. **Verification CLI.** Use
   `cargo xtask sorafs-gateway-attest --verify <attestation.to>` to perform the
   inverse operation:
   - Parse the Norito attestation.
   - Recompute BLAKE3 over the embedded report.
   - Verify the signature with `iroha_crypto::Signature::verify`.
   - Emit success/failure with a non-zero exit code on mismatch.

You can generate the report/attestation bundle locally via `cargo xtask sorafs-gateway-attest`.
For isolated fixture generation only, the command accepts `--signing-key <path>` (hex-encoded private key),
`--signer-account <<i105-account-id>>` (domainless encoded AccountId; `@domain` suffix rejected), and optional `--gateway <url>` plus `--out <dir>`.
Artifacts default to `artifacts/sorafs_gateway_attest/`. Verify a generated or
operator-supplied envelope with
`cargo xtask sorafs-gateway-attest --verify <attestation.to>`; verification
recomputes the embedded report BLAKE3 digest and checks the Ed25519 signature
against the declared signer key.

Fixture-only CI may exercise the local hook, but promotion evidence must use
the independently administered external software signer. Iroha exposes no
hardware-specific signer mode.

## Test Matrix

| ID | Scenario | Expected Result |
|----|----------|-----------------|
| A1 | Full CAR replay (sf1 profile) | 200 OK, chunk/PoR verification pass |
| A2 | Byte range (aligned to chunk boundaries) | 206 Partial Content, proofs limited to requested range |
| A3 | Byte range (misaligned request) | 416 Range Not Satisfiable |
| A4 | Multi-range byte replay (partial + full chunk) | 206 Partial Content with ordered multipart segments |
| B1 | Unsupported chunker handle | 406 with `unsupported_chunker` body |
| B2 | Missing manifest envelope | 428 admission failure |
| B3 | Corrupted PoR proof | 422 proof failure |
| B4 | Corrupted CAR payload (digest mismatch) | 422 refusal (payload digest mismatch) |
| B5 | Provider not admitted | 412 precondition failure with `provider_not_admitted` |
| B6 | Client exceeds rate limit window | 429 `rate_limited` with `Retry-After` header |
| C1 | 1k concurrent range streaming across cold, warm, and mixed caches | P95 latency < target, no proof failures |
| C2 | 1k concurrent streaming with injected 1% corruption | All corrupted responses rejected, gateway returns 422 |
| C3 | Operator-selected multi-provider diagnostic stream run with revocation, malformed flood, denylist/rate-limit pressure, and failover | Every pressure path exercised; service recovers without state divergence |
| D1 | Load with governed compliance-catalog trigger | 451 Unavailable For Legal Reasons |

The Rust harness already exercises scenarios A1, A2, A3, A4, B1, B2, B3, B4, B5, and B6 against deterministic fixtures, asserting canonical digests, byte-range alignment, refusal semantics, and policy enforcement.

## Governed Compliance Catalog

Scenario D1 must exercise the same governed controller used by deployed
gateways; a local file, sample pack, or unsigned bootstrap is not a valid
conformance shortcut.

1. Read the approved source through
   `GET /v1/sorafs/gateway/compliance/feeds/{feed_id}` and confirm the current
   head through `GET /v1/sorafs/gateway/compliance/status`.
2. Have the external governed producer normalize a bounded candidate into
   canonical Norito, bind it to the promoted predecessor and monotonic
   sequence, and collect the required signatures from distinct active,
   non-revoked Ed25519 signers.
3. Submit the exact signed bytes through authenticated
   `POST /v1/sorafs/gateway/compliance/stage`. After both independently
   administered regional gateways verify the digest, sequence, predecessor,
   signer threshold, scope, and validity window, record their distinct
   acknowledgements through
   `POST /v1/sorafs/gateway/compliance/acknowledge`.
4. Promote through authenticated
   `POST /v1/sorafs/gateway/compliance/promote`, wait until the status response
   reports the same promoted digest and sequence on both gateways, and then run
   D1 against the catalog-blocked fixture subject.
5. Exercise authenticated
   `POST /v1/sorafs/gateway/compliance/rollback` separately and verify that it
   restores the durable last-known-good catalog without rewriting the signed
   predecessor chain.

Conformance artifacts record only payload-free feed, policy, catalog,
predecessor, and signer-set digests plus bounded sequence, acknowledgement, and
outcome fields. Feed payloads, matched subjects, credentials, tokens, and
signing material must not enter reports or logs.

## Reporting Format

The harness emits a signed JSON document:

```json
{
  "profile_version": "sf1",
  "gateway_target": "https://gateway.example.com",
  "fixtures_commit": "abc123",
  "scenarios": [
    { "id": "A1", "status": "pass", "duration_ms": 420 },
    { "id": "B3", "status": "pass" },
    { "id": "C1", "status": "pass", "p95_latency_ms": 84 }
  ],
  "failures": [],
  "timestamp": "2025-02-14T12:34:56Z",
  "run_id": "uuid"
}
```

Operators archive the Norito-signed envelope for self-certification and
governance review.

## Manual Gateway Smoke Test (`sorafs-fetch`)

For lightweight validation outside the full harness, operators can point the multi-source CLI directly at a Torii gateway using the new `--gateway-provider` flag:

```
sorafs-fetch \
  --plan=fixtures/chunk_fetch_plan.json \
  --gateway-provider=name=gw-a,provider-id=<hex>,gateway-key=<ed25519-public-key-hex>,base-url=https://gw-a.example/,stream-token-file=<absolute-path-of-owner-only-token-file> \
  --gateway-manifest-id=<manifest_id_hex> \
  --gateway-chunker-handle=sorafs.sf1@1.0.0 \
  --gateway-client-id=ops-orchestrator \
  --json-out=reports/gateway_smoke.json
```

The gateway key is a mandatory pin, not metadata learned from the supplied
token. The production client accepts only HTTPS on port 443 at the origin root,
does not follow redirects, rejects credentials/queries/fragments and non-public
literal addresses, and requires every DNS answer to be globally routable before
pinning those addresses for the request client.

The resulting report mirrors the conformance output (including `provider_reports[].metadata`) and can be attached to change tickets during blue/green rollouts.

## Rollout Follow-ups

- Archive signed local conformance reports from
  `ci/check_sorafs_gateway_conformance.sh` for each release candidate.
- Run the same fixture bundle against live staging hardware for an
  operator-selected diagnostic duration and record gateway version, hardware profile, exact cold/warm/mixed
  coverage, peak concurrent range streams, at least two distinct providers,
  exact 1% corruption, revocation, malformed-flood, denylist/rate-limit
  pressure, and failover alongside the signed report.
- Add a live-target adapter only if operators need the integration test to
  exercise deployed gateways directly instead of the deterministic fixture
  adapter.
- Keep HTTP/3 outside the V1 qualification contract; a later committed endpoint
  and configuration surface require a separately scoped transport plan.

Downgrade/missing-header refusal and HEAD probe coverage now live in the
integration harness (`integration_tests/tests/sorafs_gateway_conformance.rs:295`
and `integration_tests/tests/sorafs_gateway_conformance.rs:442`).

Track rollout evidence under the SF-5a entries in `roadmap.md` and `status.md`.
