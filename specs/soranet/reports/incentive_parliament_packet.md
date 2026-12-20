---
title: SoraNet Relay Incentive Parliament Packet
summary: Artefact bundle and verification flow required for Sora Parliament to approve automatic relay payouts.
---

# Overview

Automatic relay payouts (SNNet-7) must be explicitly authorised by Sora
Parliament. This document inventories the artefacts attached to the approval
packet, explains how to verify their integrity, and records the rollback steps
agreed with Treasury and Operations. The packet ships alongside the 60-day
shadow simulation so Parliament can reason about fairness, latency impact, and
abuse resistance before enabling automation.

## Artefact Inventory

- `fixtures/documentation/soranet_incentive_parliament_packet/reward_config.json` -
  retained scoring inputs for the published shadow run. This fixture predates
  [closed epoch acceptance](../relay_incentive_plan.md#closed-epoch-acceptance).
  Obtain an approved configuration covering the network, auditor and verifier roster
  before issuing or processing signed reports. The historical packet alone cannot initialize the service.
- `fixtures/documentation/soranet_incentive_parliament_packet/shadow_daemon.json` -
  beneficiary + bond mapping consumed by both the replay harness and the
  production payout daemon.
- `fixtures/documentation/soranet_incentive_parliament_packet/economic_analysis.md` -
  fair-distribution analysis for the 2025-10 -> 2025-11 shadow simulation.
- `fixtures/documentation/soranet_incentive_parliament_packet/rollback_plan.md` -
  operational rollback playbook for suspending automatic payouts.
- `fixtures/documentation/soranet_incentive_parliament_packet/README.md` -
  quick-start guide for auditors, including checksum instructions.
- Signed shadow-run report:
  `fixtures/documentation/soranet_incentive_shadow_run.{json,pub,sig}` (detailed in
  `specs/soranet/reports/incentive_shadow_run.md`).
- Observability assets:
  `dashboards/grafana/soranet_incentives.json` and
  `dashboards/alerts/soranet_incentives_rules.yml`.

## Verification Workflow

1. **Integrity hashes** - run `shasum -a 256` on every artefact listed above and
   compare with the checks recorded in the Parliament minutes.
2. **Signature validation** - verify the detached signature of the shadow-run
   JSON as described in the shadow-run report. Confirm the embedded
   `report_metadata.git_revision` matches the commit under review.
3. **Config sanity** - run
   `iroha app sorafs incentives service init --approved-budget <trusted-hex> --state <operator-dir>/incentives-test.json --config <approved-reward-config.json> --treasury-account <i105-account-id>`
   (then delete the temporary file) to ensure the reward configuration parses
   and passes calculator invariants.
4. **Replay confirmation** - execute
   `iroha app sorafs incentives service shadow-run --approved-budget <trusted-hex> --state <state.json> --config shadow_daemon.json --metrics-dir <closed-epochs> --report-out /tmp/run.json`
   and confirm the generated summary equals the signed artefact. Any divergence
   invalidates the packet.

## Submission Checklist

- Treasury reconciliation shows no missing or duplicate payouts for the shadow
  window.
- Alert suites (`soranet_incentives_rules.yml`) are deployed to Observatory and
  screenshots are attached to the governance minutes.
- Parliament minutes include:
  - the approval hash for this configuration and epoch policy,
  - SHA-256 sums of the artefact bundle,
  - confirmation that the rollback playbook was reviewed.
- The rollout owner has acknowledged the rollback plan and the criteria for
  re-enabling automation.

## Change Management

- Update this packet whenever the reward configuration, approval hash, or fleet
  composition changes materially.
- Ship a fresh 60-day replay and update the economic analysis before requesting
  renewed approval.
- Archive superseded packets under `fixtures/documentation/soranet_incentive_parliament_packet/`
  with commit hashes to maintain a full governance trail.
