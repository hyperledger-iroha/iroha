---
title: SoraNet Relay Incentive Parliament Packet
summary: Contents and verification of the packet for automatic relay payouts.
---

# Overview

Sora Parliament must approve automatic relay payouts explicitly. This document lists
what the approval packet contains and how to verify it.

**No packet has been approved.** The files under
`fixtures/documentation/soranet_incentive_parliament_packet/` are illustrative. They
hold no valid approval, and the current tools reject the configuration because it has no
treasury, payout routes or epoch policy.

## Contents of a packet

| Item | Source |
|---|---|
| Reward configuration | Complete `reward_config.json` with treasury, payout routes, bonds and [epoch policy](../relay_incentive_plan.md#closed-epoch-acceptance) |
| Budget digest and parameter | Output of `iroha app sorafs incentives budget-digest --config reward_config.json` |
| Bond evidence | Proof that the funds of every bond in the routes are locked, obtained outside this pipeline |
| Shadow run | Clean [60-day report](incentive_shadow_run.md), its signature and the signer's public key |
| Reconciliation | Clean `service reconcile` report of the staging ledger with its signature |
| Economic analysis | Assessment of the distribution in the shadow run |
| Rollback plan | [Rollback playbook](../../../fixtures/documentation/soranet_incentive_parliament_packet/rollback_plan.md), reviewed by Treasury and Operations |
| Observability | Published dashboard and the record of an alert drill with `dashboards/alerts/soranet_incentives_rules.yml` |

## Verification

1. Compare the SHA-256 digest of every item with the Parliament minutes.
2. Run `budget-digest` on the configuration and compare the result with the digest under
   review.
3. Repeat the shadow run with `--verify-report`, `--signature` and `--public-key` as
   described in the [shadow-run report](incentive_shadow_run.md#signing-and-verification).
   Obtain the public key outside the packet.
4. Repeat `service reconcile` with the same three options, an independently retained
   checkpoint and the `last_height` of the report as `--through-height`. Check that
   `first_height` is not after the first payment.
5. Check the bond evidence and the economic analysis.

Any difference invalidates the packet.

## After approval

- Publish the approved digest as `soranet_reward_budget_v1` and archive the packet with the
  minutes.
- Record the digest as `budget_approval_id` in the configuration. Then run `service init` for
  a new ledger or `service adopt-budget` for an existing one.
- A change to the configuration, routes or bonds changes the digest and needs a new
  approval.
