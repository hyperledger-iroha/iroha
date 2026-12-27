<!--
  SPDX-License-Identifier: Apache-2.0
-->

# Python SDK Support Playbook (PY6-P3)

Roadmap item **PY6-P3 — CI/type-check automation & support policy** requires a
documented support model before the Python SDK can ship reproducible releases.
This playbook captures ownership, SLAs, escalation paths, and release evidence
so Release Engineering, Support, and governance reviewers share a single source
of truth when triaging incidents or approving PyPI drops.

## 1. Purpose & Scope

- Define who owns the SDK during pilots, GA, and LTS windows (Q1–Q2 2026).
- Describe the severity matrix, response timers, and required evidence bundles.
- Tie the CI/lint/type/test gates (`make python-checks`) and release smoke
  workflow (`make python-release-smoke`) to partner-facing commitments.
- Enumerate the artefacts that must accompany pilot, GA, hotfix, and LTS
  releases so audit/compliance reviews can proceed without ad hoc requests.

## 2. Ownership & Communications

| Role | Responsibilities | Notes |
|------|------------------|-------|
| Python SDK Maintainer | Approves roadmap gates, curates this playbook, records decisions in `status.md`. | Coordinates with Android/JS parity maintainers on fixture cadence. |
| Support Engineering Lead | Runs the support rota, triages Sev 1/2 incidents, maintains partner distro lists. | Publishes digest entries via the shared SDK status exporter. |
| Release Engineering | Operates CI (`.github/workflows/python-checks.yml`), provenance, and PyPI promotion. | Executes `python/iroha_python/scripts/release_smoke.sh`, archives manifests. |
| Observability/SRE | Maintains telemetry dashboards (`dashboards/mobile_parity.python.json` once live) and alert routing. | Tracks `python_checks_success_total`, fixture rotation SLA, queue depth telemetry. |
| Docs & Enablement | Keeps README/status entries fresh and publishes partner notices. | Coordinates public documentation changes in `iroha-docs`. |

### 2.1 On-call Signals

1. Primary PagerDuty service: `python-sdk-primary` (mirrored to
   `python-sdk-secondary` for redundancy).
2. Announce Sev 1 in `#sdk-parity` within **15 minutes**; Sev 2 within **1 hour**.
3. Invite Release, Observability, and Compliance to Sev 1 bridges. Sev 2 bridges
   always include Release; add Compliance as needed.
4. File the after-action report using the shared SDK incident template within
   **5 business days**.

## 3. Support Phases & SLAs

| Phase | Window | Support Scope | Exit Criteria |
|-------|--------|---------------|---------------|
| Pilot | Q1 2026 partners | 9×5 coverage, manual telemetry reviews, direct Slack bridges | Pilot validation report + parity dashboard snapshot filed in `status.md`. |
| General Availability | Target Q2 2026 | 24×5 SLA, PagerDuty rotation, automated dashboards + exporter snapshots | GA packet (support playbook, release manifest, parity digest) archived under `artifacts/python_release/<tag>/`. |
| Hotfix | Any time | Sev 1 regression/security fix, dedicated bridge | Hotfix advisory in README/status, provenance + smoke evidence refreshed. |

### 3.1 Severity Matrix

| Severity | Examples | Detection | Acknowledge | Updates |
|----------|----------|-----------|-------------|---------|
| **Sev 1** | Cannot submit transactions, Norito parity failure, reproducibility gap, telemetry override stuck | `make python-checks`, dashboards, partner tickets | ≤15 min | Every 30 min until mitigation, incident logged in `status.md`. |
| **Sev 2** | Telemetry drift, doc/SLA mistakes, degraded Connect retries | Dashboards, `scripts/check_python_fixtures.py`, support queue | ≤1 hour | Hourly updates, summary posted within 24 h. |
| **Sev 3** | Documentation clarifications, sample bugs | Support queue | ≤1 business day | Track in backlog, mention in weekly digest. |

Timers start when alerts fire or partner communication lands. Every incident
must include fixture age (`scripts/check_python_fixtures.py --json-out`), parity
results, and the latest release manifest if applicable.

## 4. Release Gating & Evidence

Before distributing artefacts outside engineering:

1. **Lint/type/tests:** Run `make python-checks` (wraps `ruff`, `mypy`, `pytest`,
   and fixture parity). Archive the console output for the release bundle.
2. **Fixture parity:** `scripts/check_python_fixtures.py --json-out artifacts/python/fixture_status.json`.
   Keep the sealed create-only owner-publication identity alongside the JSON.
3. **Release smoke:** Execute `make python-release-smoke`, which delegates to
   `python/iroha_python/scripts/release_smoke.sh`. Preserve the console
   transcript and use `PYTHON_RELEASE_SMOKE_KEEP_DIST=1` when the protected
   release job must retain the exact wheel/source-distribution candidates. The
   harness performs no signing and emits no release manifest.
4. **Authentication and provenance:** Bind the reviewed package checksums into
   the canonical aggregate release manifest, authenticate it with the external
   Ed25519 `authenticated_external_signer` provider using software or optional
   hardware custody under the same reviewed public-key contract, and pass
   `scripts/release_manifest_signing.py verify` with the governed fingerprint
   and pinned native verifier. Attach OIDC/cosign provenance only after that
   boundary; it cannot replace manifest authentication. Verification makes no
   claim about key origin or exportability.
5. **Docs & status:** Update `status.md` with the release summary, fixture age,
   and support window; refresh the README and coordinate public quickstart
   changes in `iroha-docs`.

[Python SDK CI](../../../.github/workflows/python-checks.yml) runs both in-tree
pytest suites on relevant pull requests, pushes to `main` and manual runs.
It builds the native extension, daemon, CLI and Kagami from the checked-out
revision, starts four validators and checks that both clients can read the
block wire version after genesis. The remaining release checks above still
apply before distribution.

## 5. Incident Workflow

1. **Triage:** Gather logs (`python/iroha_python/tests`, `scripts/check_python_fixtures.py`),
   dashboards, and partner reports. Capture failing payloads as deterministic fixtures.
2. **Mitigation:** Apply configuration updates, regenerate fixtures, or roll
   back releases as required. Record the Git commits and scripts used.
3. **Evidence:** Store logs, fixture diffs, release manifests, and console
   output under `specs/sdk/python/readiness/incidents/<YYYY-MM-DD>/`.
4. **Communication:** Post status in partner Slack/email including impact,
   workaround, and next update ETA. Reference runbook sections for context.
5. **Closure:** Update `status.md` and this playbook (if procedures changed),
   archive Grafana screenshots, and link the AAR to the incident log.

## 6. Partner communication and public documentation

- Share release calendars ≥60 days in advance, highlighting blackout windows
  and cutover dependencies.
- Coordinate public guides and translations in the sibling `iroha-docs`
  repository, published at <https://docs.iroha.tech/>.
- Attach this playbook, the release automation guide, and current SLAs to the
  partner enablement packet referenced in roadmap AND8.

## 7. References

- `.github/workflows/python-checks.yml` — SDK and Torii client suites with a live localnet.
- `python/iroha_python/scripts/run_checks.sh` — local helper invoked by
  `make python-checks`.
- `python/iroha_python/scripts/release_smoke.sh` — reproducible release harness.
- `specs/sdk/python/release_automation.md` — detailed release checklist.
- `specs/sdk/python/connect_end_to_end.md` — Connect walkthrough cited in
  partner enablement.
- `status.md` — weekly updates referencing this playbook and the PY6 milestones.

Keep this document in sync with roadmap PY6 updates and the evidence bundles
stored under `artifacts/python_release/<tag>/`. Any change to SLAs or ownership
must be captured here and mirrored in `status.md` within one business day.
