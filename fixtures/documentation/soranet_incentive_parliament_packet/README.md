# Illustrative relay incentive packet

These files show the shape of a Sora Parliament packet for automatic relay payouts.
**They are examples. They hold no approval, measurement or shadow-run result, and nothing in
the repository reads them.**

- `reward_config.json`: scoring parameters without treasury, payout routes and epoch policy.
  `iroha` rejects it until those are added, and `budget_approval_id` is `null` because no
  budget has been approved.
- `shadow_daemon.json`: daemon configuration with placeholder accounts and bond files.
- `economic_analysis.md`: outline of an analysis, using the synthetic report.
- `rollback_plan.md`: playbook for stopping payouts. Its commands exist and are current.
- `../soranet_incentive_shadow_run.{json,pub,sig}`: synthetic report in a retired format. See
  the [shadow-run report](../../../specs/soranet/reports/incentive_shadow_run.md#illustrative-fixture).

The [packet description](../../../specs/soranet/reports/incentive_parliament_packet.md) lists what
a real packet needs and how to verify it.
