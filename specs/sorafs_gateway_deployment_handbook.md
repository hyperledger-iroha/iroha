---
title: SoraFS Gateway Deployment & Operations Handbook
summary: End-to-end rollout, monitoring, and incident response guidance for production Torii gateway operators.
---

# SoraFS Gateway Deployment & Operations Handbook

This handbook gives infra teams a single playbook for shipping and running Torii’s SoraFS gateway service. It covers blue/green deployment strategy, required observability hooks, and the incident runbooks/ compliance artefacts that operators must maintain.

## 1. Scope & Audience

- **Audience:** platform/Ops teams onboarding new gateways, SREs responsible for day-two operations, and governance reviewers validating evidence of compliance.
- **Out of scope:** SoraFS provider economics, PoR sampling design, or Torii core upgrade procedures. See `specs/sorafs_*.md` for complementary design notes.

## 2. Prerequisites

| Requirement | Notes |
|-------------|-------|
| Torii build ≥ `2026-02-18` | Must include stream-token enforcement and the `sorafs.gateway` config surface. |
| GAR admission artefacts | Gateway admission envelope + manifest signed via governance tooling. |
| Stream token signer custody | Complete signer/attester/observer public pins, an authorized signing key, separate runtime clients and independently approved finalized custody state. See the [source contract](sorafs/stream_token_signer_custody.md); public pins and simulated receipts do not qualify a deployment. |
| Observability stack | Prometheus + Grafana dashboards (`grafana_sorafs_gateway_*`) shipped in `specs/`. |
| Smoke tooling | The `sorafs_fetch` binary (`cargo run -p sorafs_car --features cli --bin sorafs_fetch -- --help`) with the gateway options described below. |

## 3. Configuration Checklist

1. Populate `sorafs.gateway` in the node config:
   ```toml
   [sorafs.gateway]
   require_manifest_envelope = true
   enforce_admission = true
   enforce_capabilities = true

   ```
   Merge the complete [stream-token public-pin template](sorafs/snippets/stream_token_signer_binding.toml)
   into the same configuration, replacing its deliberately invalid placeholders and
   zero trust generations/intervals with independently reviewed values.
2. Configure distinct proof-outcome, repair, reserve, and orderbook entries under
   `sorafs.storage.native_transaction_signers`. For each role, select an explicit
   owner-only `software_credential` or inject its matching external provider. The storage-enabled durable-drain requirement does not
   depend on the new-work generation flags. When storage and a reserve or
   orderbook generation flag are both disabled, that role starts no worker and
   leaves its durable state unchanged until a later startup where either
   control is re-enabled.
3. Ensure TLS automation controller is active (`tls_automation` section) so the `X-Sora-TLS-State` header is populated.
4. Configure observability exporters (Prometheus scrape of `torii_metrics` endpoint). Dashboards referenced in §4 expect metric names `torii_sorafs_chunk_range_requests_total`, `torii_sorafs_stream_token_denials_total{reason=…}`, etc.

The TOML `enabled` value is the only production activation control. The nested
`signer` group contains every signer, attester and observer pin; the sole key
generation is `signer.key_revision`. Provider identity comes from storage,
and the runtime supplies the exact chain/network context. All three authority
keys and six service/administrator identities are independent. Credentials,
sessions and PINs remain runtime-only.

The launcher injects the signer client, independent signed-observer client and
approved full custody anchor. Torii rejects missing or unexpected dependencies;
startup cannot bootstrap trust from either client's output. Every operation has
fresh phase-bound state reads and exactly one Sign, with bounded read-only recovery
on ambiguity. The four-signature receipt and independent final completed-state
evidence must pass local Core finality and expiry checks before token publication.
See the [signer custody contract](sorafs/stream_token_signer_custody.md) for
precise bindings, ceilings and the unfinished native/signer/state qualification
requirements. Positive defaults remain bounded: TTL is at most one hour and
request overrides may only reduce configured ceilings.

### 3.1 CID cache hydration and origin isolation

Torii treats every provider-advertised hydration route as untrusted input. A
provider Torii endpoint must resolve to a clean HTTPS origin: credentials,
queries, fragments, non-root base paths, redirects, and HTTP endpoints are
rejected. Torii resolves the hostname once, rejects the entire answer when any
address is loopback, private, link-local, multicast, documentation, transition,
or otherwise reserved, and pins the validated addresses into the request client.
This prevents a later DNS answer from rebinding the request to an internal
service. Rustls certificate-chain and hostname verification remain mandatory;
there is no insecure-certificate override or plaintext fallback. Operators must
therefore publish public, directly reachable Torii
origins in provider adverts; split-horizon or RFC 1918 routes are intentionally
not supported by public CID hydration.

Remote manifest and payload responses are streamed into bounded buffers. Torii
caps provider attempts, DNS answers, response headers, metadata, file entries,
payload bytes, and concurrent distinct CID hydrations. Declared lengths are
checked before allocation and streamed lengths are checked again. Canonical
base64/Norito, manifest policy and digest bindings, exact fetch ranges, payload
and chunk-plan digests, file layout, local free capacity, and the promoted
governed compliance catalog must all pass before anything is persisted.
Redirects are never followed. A
`429` with `Retry-After` means the bounded hydration single-flight table is full;
a `502` means every approved route failed transport or integrity checks.

The `/sorafs/cid/<cid>/…` path gateway is not an execution origin. HTML, CSS,
JavaScript, SVG, XML, PDF, WebAssembly, and other explicitly active formats are
redirected to the configured `<cid>.sorafs…` isolated origin, even for
non-navigation requests. If Torii cannot derive an approved CID origin it
returns `421` instead of serving the bytes on the API origin. Passive assets may
remain on the path gateway, always with `X-Content-Type-Options: nosniff`; unknown
media types are forced to download with `Content-Disposition: attachment`.
Individual responses are limited to 8 MiB; larger objects require one HTTP byte
range of at most 8 MiB and receive `206` plus `Content-Range`.

## 4. Blue/Green Rollout Procedure

### 4.1 Pre-flight Validation

1. Generate a stream token for the new gateway (stage) host:
   ```bash
   iroha --config "${RUNTIME_ONLY_CLIENT_CONFIG}" app sorafs storage token issue \
     --manifest-id "${MANIFEST_ID}" \
     --provider-id "${PROVIDER_ID}" \
     --client-id stage-orchestrator \
     | jq .
   ```
2. Write the issued base64 token as one line to a file that only its owner can
   access (mode 0600) and set `STREAM_TOKEN_FILE` to its absolute path; the
   token is never passed as an argument. Set `GATEWAY_KEY_HEX` to
   the independently verified Ed25519 public key in hex. Set `MANIFEST_ID`
   to the final manifest digest in lowercase hex. Fetch the staged payload.
   ```bash
   mkdir -p artifacts/gateway
   sorafs_fetch \
     --plan=plan.json --manifest=manifest.to \
     --gateway-provider="name=stage-gw,provider-id=$PROVIDER_ID,gateway-key=$GATEWAY_KEY_HEX,base-url=https://stage-gw.example/,stream-token-file=$STREAM_TOKEN_FILE" \
     --gateway-manifest-id="$MANIFEST_ID" \
     --gateway-chunker-handle=sorafs.sf1@1.0.0 \
     --gateway-client-id=stage-orchestrator \
     --output=artifacts/gateway/stage.bin \
     --json-out=artifacts/gateway/stage_report.json
   ```
   The report should show zero retries and `provider_reports[].metadata.capabilities` must include `chunk_range_fetch`.
3. Capture a trustless verification summary for the staged CAR:
   ```bash
   cargo run -p sorafs_car --features cli,dev-tools --bin soranet_trustless_verifier --locked -- \
     --manifest fixtures/sorafs_gateway/1.0.0/manifest_v1.to \
     --car fixtures/sorafs_gateway/1.0.0/gateway.car \
     --json-out=artifacts/gateway/stage_trustless_summary.json --quiet
   ```
   Attach the JSON to the blue/green evidence packet; it records the manifest/payload digests, chunk plan SHA3-256 digest, and PoR root using the shared verifier config (`configs/soranet/gateway_m0/gateway_trustless_verifier.toml`).

### 4.2 Blue/Green Cutover

| Step | Description | Acceptance criteria |
|------|-------------|---------------------|
| 1 | Deploy new gateway instances (green) alongside existing blue pool. | healthz + `/v1/sorafs/storage/status` pass. |
| 2 | Register green hosts via admission registry update; publish governance envelope. | `iroha app sorafs gateway direct-mode plan` dry-run shows the expected vanity mapping. |
| 3 | Shift a small traffic slice (5%) using orchestration tokens targeted at `stage-gw`. | Dashboard `grafana_sorafs_gateway_load_tests.json` shows ≤1% refusal. |
| 4 | Expand to 50% once telemetry remains within SLOs for 30 minutes. | `torii_sorafs_stream_token_denials_total` slope near zero; `scripts/sorafs_direct_mode_smoke.sh` passes against staging gateway endpoints. |
| 5 | Drain blue instances, revoke their stream tokens, and remove from admission registry. | `sorafs_gateway_token_revocations_total` increments and old hosts stop serving traffic. |

Reuse `scripts/sorafs_direct_mode_smoke.sh` for the direct-mode gate. Supply provider adverts via
CLI or point the script to `fixtures/documentation/sorafs_direct_mode_smoke.conf` (update the manifest hash
and `stream-token-file` entries before running):

```bash
./scripts/sorafs_direct_mode_smoke.sh \
  --config fixtures/documentation/sorafs_direct_mode_smoke.conf \
  --provider name=green-1,provider-id=<hex>,gateway-key=<ed25519-public-key-hex>,base-url=https://gw-green.example/,stream-token-file=<absolute-path-of-owner-only-token-file>
```

The wrapper persists the scoreboard declared in
`fixtures/documentation/sorafs_direct_mode_policy.json`, records the fetch summary, and
leverages the new `sorafs_cli fetch --orchestrator-config=…` flag so operators
can reference the same policy JSON used during planning.

### 4.3 Post-Deployment Tasks

- Archive rollout evidence: CLI commands, Grafana snapshots, token logs.
- Update `status.md` with completion notes if required by governance.

## 5. Operations & Incident Response

### 5.1 Monitoring Deck

Pin the checked-in dashboards under `dashboards/grafana/`:
- `sorafs_gateway_observability.json` – latency, refusal rate, throughput, and proofs.
- `sorafs_gateway_conformance.json` – fixture and replay conformance.
- `sorafs_gateway_compliance.json` – governed control outcomes, serving
  decisions, bounded failure classes, catalog sequence/expiry, and readiness.

Recommended alerts:
- `torii_sorafs_chunk_range_requests_total{status=~"5.."}` over 1% for 5 minutes.
- `torii_sorafs_stream_token_denials_total{reason="rate_limited"}` > 10/min.
- `torii_sorafs_gateway_compliance_ready < 1` for 5 minutes.
- any increase in
  `torii_sorafs_gateway_compliance_failures_total{surface="serving"}`.
- less than 15 minutes remaining in
  `torii_sorafs_gateway_compliance_serving_catalog_valid_until_seconds`.

### 5.2 Common Incidents & Playbooks

| Incident | Detection | Immediate Action | Follow-up |
|----------|-----------|------------------|-----------|
| Stream token exhaustion | Alert: `rate_limited` denials | Issue a token with `max_streams` no greater than the configured ceiling; adjust orchestrator concurrency. | Review client budget; update `sorafs.storage.stream_tokens.default_max_streams` through the controlled configuration rollout if the ceiling is too low. |
| GAR mismatch / provider not admitted | Refusal metric spikes | Verify admission registry sync; run `iroha_cli app sorafs direct-mode status`. | Re-sign manifest/envelope; document in governance log. |
| TLS automation failure | `X-Sora-TLS-State` transitions to `degraded`, the active chain approaches expiry, or the public handshake fails | Withdraw the affected gateway from admission and traffic; do not continue on a stored-certificate fallback. Recover only through the deployment's audited runtime ACME adapter and controller boundary. | Re-admit only after a CA-valid chain, controller success state, external handshake probe, and self-cert evidence all pass; file the certificate timeline in the incident report. |
| Governed compliance denial | `torii_sorafs_gateway_compliance_serving_decisions_total{disposition="deny"}` | Inspect only the bounded `subject_kind` and `source` dimensions, confirm catalog sequence/expiry, and notify governance. | Reconcile the signed catalog or accepted appeal; retain payload-free audit evidence. |

### 5.3 Log & Audit Requirements

- Retain payload-free stream-token issuance outcomes and stable reason codes for
  the governed retention period; never retain token bodies, authorization
  headers, holder material, or signing material.
- Forward policy violations to SIEM using bounded subject-kind, disposition,
  decision-source, and status fields. Manifest IDs, provider IDs, CIDs, URLs,
  rule/feed identities, and request/response bodies must not enter logs or
  metric labels.
- Store Grafana snapshots for go/no-go decisions in the release ticket.

### 5.4 Key Rotation

Use the [signer custody cutover](sorafs/stream_token_signer_custody.md#cutover-and-qualification):
generate a new key with the operator-selected signer, obtain independent
authorization and governed activation, then atomically update public pins, approved custody anchor
and authenticated provider inventory. Require fresh signed startup and complete
release evidence; signature validity alone does not establish current authorized state.

Switch each descriptor's pinned `gateway-key` and token together. Finalize the old
custody's terminal audit/revocation before revocation takes effect, and never retry
an in-flight operation under a replacement record. Retain public fingerprints,
generations, approval and negative old-key/cross-key/wrong-binding evidence only.

### 5.5 WAF Policy Pack

Gateway rollouts must include the shared WAF/rate pack emitted under `configs/soranet/gateway_m0/gateway_waf_policy.yaml` (version `2`). The pack sets a 300 s shadow window, bakes in the FP harness (`ci/check_sorafs_gateway_conformance.sh`), and links to this handbook as the rollback playbook. Attach the pack alongside the trustless summary and TLS evidence in every governance submission.

## 6. Compliance & Governance Checklist

- **Evidence pack**: admission envelopes, token rotation logs, change tickets.
- **Self-cert validation**: run `specs/sorafs_gateway_self_cert.md` workflows before onboarding operators.
- **Regulatory alignment**: ensure storage providers sign the gateway operations SLA covering stream-token retention, TLS rotation cadence, and governed compliance response time.

## 7. Appendix: CLI Reference

### 7.1 `sorafs_fetch` gateway usage

Use each provider's own hex ID, trusted gateway public key and the absolute
path of the owner-only file (mode 0600) holding its base64 stream token in the
`A_` and `B_` variables. Both tokens must cover the same manifest digest,
chunker and client ID.

```bash
sorafs_fetch \
  --plan=chunk_fetch_plan.json --manifest=manifest.to \
  --gateway-provider="name=gw-a,provider-id=$A_PROVIDER_ID,gateway-key=$A_GATEWAY_KEY_HEX,base-url=https://gw-a.example/,stream-token-file=$A_STREAM_TOKEN_FILE" \
  --gateway-provider="name=gw-b,provider-id=$B_PROVIDER_ID,gateway-key=$B_GATEWAY_KEY_HEX,base-url=https://gw-b.example/,stream-token-file=$B_STREAM_TOKEN_FILE" \
  --gateway-manifest-id="$MANIFEST_ID" \
  --gateway-chunker-handle=sorafs.sf1@1.0.0 \
  --gateway-client-id=stage-orchestrator \
  --json-out=gateway_report.json
```

Outputs include provider metadata (`metadata.capabilities`, `metadata.range_capability`) so operators can archive conformance evidence alongside the rollout record.

---

**Change control:** Update this handbook whenever gateway configs, telemetry labels, or stream-token policies change. Reference this document in future roadmap entries for SF-5d/SF-7 tasks.
