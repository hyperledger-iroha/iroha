# Outline of an economic analysis

This outline uses the synthetic report `fixtures/documentation/soranet_incentive_shadow_run.json`.
**The numbers illustrate the format and support no conclusion about real relays.** They do not
even agree with each other, as the
[shadow-run report](../../../specs/soranet/reports/incentive_shadow_run.md#illustrative-fixture)
explains. A real analysis uses a verified 60-day shadow run.

## Distribution

| Value | Synthetic report |
|---|---|
| Total payout | 5,160 XOR over 360 relay epochs |
| Gini coefficient | 0.121 |
| Largest relay's share | 23.26 % |
| Warning epochs | 9 |

A real analysis takes these values from `total_payout_nanos`, `gini_per_mille`,
`top_relay_share_per_mille` and the `relays` and `epochs` rows of the report.

## Questions to answer

1. Is the payout distribution acceptable, and does it depend on a few relays or operators?
2. Which epochs paid zero, and is each `skip_reason` justified?
3. How many scheduled measurements were missed, and do missed measurements concentrate on certain
   verifiers or relays?
4. How do warning and suspended epochs compare with the auditor's evidence?
5. Did latency or availability change during the window?
6. How would the result change with other weights, penalties, targets or floors?

Repeat the analysis when any of the approved parameters changes.
