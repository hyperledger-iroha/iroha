<!--
  SPDX-License-Identifier: Apache-2.0
-->

# Swift Telemetry Lab 01 — Chaos & Readiness Scenarios

This lab guide complements `specs/sdk/swift/telemetry_chaos_checklist.md`
and enumerates the exact Swift tooling, staging assets, and evidence capture
steps required before the IOS7/IOS8 readiness review. Each scenario should take
≤10 minutes and must be recorded in the readiness archive.

## Scenario Matrix

| Scenario | Objective | Tooling & Commands | Evidence |
|----------|-----------|--------------------|----------|
| A — Salt Drift Injection | Check salt alerts and recovery. | Set `SALT_COPY` to a scratch copy of `dashboards/data/swift_salt_status.sample.json`. Set `last_rotation` to 72 hours ago and run `python3 scripts/swift_collect_redaction_status.py --salt-config "$SALT_COPY"`. Repeat with the current timestamp. Follow [scenario S2](../../telemetry_chaos_checklist.md#scenarios) to check the dashboard. | Alert screenshot, `salt_rotation_age_hours` before and after, entry in `archive/2026-03/salt_drift.log`. |
| B — Override Ledger Workflow | Exercise local JSON override creation and revocation. | Run `python3 scripts/swift_status_export.py telemetry-override create …`, refresh the feed, then `revoke` and refresh again as in [scenario S1](../../telemetry_chaos_checklist.md#scenarios). | CLI output, ledger diff, support ticket reference, `overrides_open` before and after. |
| C — Exporter Outage Drill | Validate buffered telemetry and alerting. | Pause the lab OpenTelemetry collector, generate events from the test app, and inspect the exporter queue. Resume collection and verify recovery. For each feed snapshot run `python3 scripts/swift_status_export.py --parity "$PARITY_FEED" --ci "$CI_FEED" --format json`. | Exporter alert screenshot, buffered queue log, parity and CI summaries before and after. |
| D — One-shot Ambiguity | Confirm a failed signed submission emits `swift.torii.http.ambiguous`, sends no second POST, and resolves by transaction hash. | Run the one-shot pipeline transport tests, induce an airplane-mode failure, then query pipeline status for the original envelope hash. | Request-count trace, ambiguity event, and hash/status reconciliation capture. |
| E — Connect Session Fault Injection | Ensure Connect telemetry surfaces latency regressions. | Inject artificial delay in the lab's mock dApp and compare Connect frame latency with the baseline. | Histogram capture, log snippet, note in `archive/2026-03/connect_fault.md`. |

## Execution Checklist

1. Reserve Torii staging hosts + Connect mock service (`torii-staging-ios7`).
2. Export `IROHA_CONFIG_PATH` pointing to the redaction-ready manifest.
3. Run the scenario commands above; leave terminals open for screenshot capture.
4. Store logs under `specs/sdk/swift/readiness/archive/YYYY-MM/`.
5. Upload screenshots to `specs/sdk/swift/readiness/screenshots/<date>/`
   and note filenames inside the archive README.
6. Update `status.md` telemetry notes if any scenario uncovers new action items.

## Reporting Template

```
Scenario: <A-E>
Date: 2026-02-28
Participants: Mei Nakamura, LLM
Commands executed:
  - python3 scripts/swift_collect_redaction_status.py --salt-config "$SALT_COPY"
Findings:
  - Alert fired within 45s, auto-cleared after salt reset.
Evidence:
  - screenshots/2026-02-28/salt-drift.png
  - archive/2026-03/salt_drift.log
Follow-ups:
  - None
```

Store completed templates in `specs/sdk/swift/readiness/archive/2026-03/`.
