<!--
  SPDX-License-Identifier: Apache-2.0
-->

# Sora Address Security Review (ADDR-7)

This note records the implemented address security and collision-monitoring
controls:

- quantify the collision probability for the Local digest selectors and
  document why Local‑12 (12-byte digest) is acceptable while Local‑8 is not;
- surface the telemetry/alerting hooks that prove Local‑8 usage has dropped to
  zero before Local-8 enforcement is activated;
- call out the checksum, kana/IME safeguards, and manifest immutability
  guarantees that prevent spoofing; and
- provide an operator checklist that ties the above controls into the existing
  toolchain.

## 1. Local digest resilience

### 1.1 Derivation summary

- The Local selector is derived by computing a keyed Blake2s MAC over the
  canonical domain string using the static key
  `SORA-LOCAL-K:v1` (`crates/iroha_data_model/src/account/address.rs:102`).
- `compute_local_digest` truncates the Blake2s output to 12 bytes (96 bits) and
  embeds it into the Local selector (`AccountAddress::compute_local_digest`,
  `crates/iroha_data_model/src/account/address.rs:885`).
- The result is referred to as “Local‑12”. Older Local‑8 payloads truncated the
  digest to 8 bytes (64 bits) and are now rejected with
  `AccountAddressError::LocalDigestTooShort`
  (`crates/iroha_data_model/src/account/address.rs:1071`).

### 1.2 Collision budget

| Estimated addresses | Expected Local‑12 collisions | Expected Local‑8 collisions |
|---------------------|------------------------------|-----------------------------|
| 10⁶ (large testnet) | ~6.3 × 10⁻¹⁸ | ~2.7 × 10⁻⁸ |
| 10⁷ (regional rollout) | ~6.3 × 10⁻¹⁶ | ~2.7 × 10⁻⁶ |
| 10⁸ (global retail) | ~6.3 × 10⁻¹⁴ | ~2.7 × 10⁻⁴ |
| 10⁹ (multi-network aggregate) | ~6.3 × 10⁻¹² | ~2.7 × 10⁻² |

The values use the birthday approximation `n(n-1)/(2·2ᵇ)` with `b = 96` or `64`.
At global scale the Local‑12 digest still yields a <10⁻¹¹ collision expectation,
while Local‑8 would have produced a measurable ~2.7 % collision probability.

### 1.3 Regression artefacts

- `fixtures/account/address_vectors.json` publishes canonical Local selectors
  (Local‑12), i105, and i105 encodings. Regenerate via
  `cargo xtask address-vectors` to prove encoder determinism.
- `scripts/address_local_toolkit.sh` + `specs/sns/local_to_global_toolkit.md`

## 2. Telemetry & alerting

- Every Torii surface feeds `torii_address_invalid_total{context,reason}`,
  `torii_address_domain_total{context,domain_kind}`,
  `torii_address_collision_total{context,kind="local12_digest"}`, and
  `torii_address_collision_domain_total{context,domain}` by incrementing
  the metrics inside `parse_account_literal`
  (`crates/iroha_torii/src/routing.rs:10105`,
  `crates/iroha_telemetry/src/metrics.rs:9352`).
- `dashboards/grafana/address_ingest.json` is the canonical operator view for
  Local-12 traffic, collisions, domain mix, and the invalid-address ratio.
- `dashboards/alerts/address_ingest_rules.yml` pages on production Local-12
  traffic or collisions and warns when invalid submissions exceed the 0.1%
  SLO. Local-8-specific counters and the former standalone range-query gate
  are retired; attach dashboard or Prometheus captures from these live metrics
  to governance packets.
- `ci/check_address_normalize.sh` validates canonical fixture conversion and
  rejects residual Local-12 rows before release evidence is accepted.

## 3. Checksum, kana, and parser hardening

- I105 literals use the I105 alphabet and Bech32m checksum described in
  the Account Structure RFC (§2.2, `specs/account_structure.md`).
- The canonical I105 representation appends the half-width Iroha poem to
  the same alphabet (`specs/account_structure.md`) so IME/Kana inputs can be
  rendered deterministically across locales.
- All domain labels (for both Local selectors and Global registry entries) run
  through Norm v1 (NFC + strict UTS‑46 + ASCII policy)
  (`specs/references/address_norm_v1.md:1`), preventing spoofing via
  confusables and mixed-normalization inputs.
- Wallet/explorer UX requirements in
  `specs/sns/address_display_guidelines.md:1` mandate a single public
  account-id format (canonical I105) plus explicitly labeled on-chain
  aliases so operators can reconcile what users see with what Torii enforces.

## 4. Registry immutability & tombstones

- `NameRecordV1` stores both the `name_hash` selector and the
  `last_tx_hash` pointer (`specs/sns/registry_schema.md:47`), providing a
  deterministic audit trail across upgrades.
- Lifecycle state is tracked via `NameStatus`, including the explicit
  `Tombstoned(NameTombstoneStateV1)` variant that carries the governance reason
  (`specs/sns/registry_schema.md:71`).
- Every mutation emits a structured `RegistryEventV1`
  (`specs/sns/registry_schema.md:129`), so gateway caches and the DNS
  publishing pipeline can prove that sealed tombstones are never re-allocated.
- `specs/sns/governance_playbook.md` now lists this review as required
  evidence before activating Local-12 enforcement or onboarding new suffixes.

## 5. Operator checklist

1. **Run the toolkit:** execute `scripts/address_local_toolkit.sh` (or the JS
   `audit.json`/`normalized.txt` pair referenced in the Local→Global runbook.
2. **Collect the gate window:** export 30 days of
   `torii_address_domain_total{domain_kind="local12"}` and
   `torii_address_collision_total{kind="local12_digest"}` from Prometheus, or
   capture the equivalent panels from `address_ingest.json`. Attach the
   evidence and alert state to the readiness ticket; both counters must remain
   flat before Local-12 enforcement is activated in production.
3. **Attach telemetry:** capture the `address_ingest` dashboard panels for
   `torii_address_domain_total{context!~"/tests/.*",domain_kind="local12"}`,
   `torii_address_collision_total{context!~"/tests/.*",kind="local12_digest"}`,
   and `torii_address_collision_domain_total{context!~"/tests/.*",domain=~"<target-domain>"}`
   plus the alert snapshot, proving 30 consecutive days of zero Local-12
   traffic and collisions scoped to production/staging domains.
4. **Document inputs:** include copies of the i105 checksum fixtures
   (`fixtures/account/address_vectors.json`) with the readiness ticket so IME
   behaviour can be reproduced during support escalations.
5. **Confirm registry guarantees:** export the name registry state (selected
   suffixes) via the registrar API and verify that tombstoned entries remain
   immutable in both storage and replay events.
6. **Record governance approval:** link this document and the captured artefacts
   in the SNS governance tracker so auditors can trace the Local-12 cutover and
   how address spoofing risks are mitigated.
