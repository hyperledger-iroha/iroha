# Settlement router

Core's [`SettlementEngine`](../crates/iroha_core/src/settlement/mod.rs) quotes a
local-token amount in XOR and classifies a supplied buffer level. Both operations
leave balances and reserves unchanged. A quote proves neither transaction
admission nor payment.

## Configuration and inputs

A root uses the protocol defaults until its selection activates the
[`settlement_router_policy_v1` parameter](../crates/iroha_data_model/src/settlement_router_policy.rs).
[Core](../crates/iroha_core/src/runtime/committed_policy.rs) installs the default
on activation. While the definition is active and enabled, an authorized
`SetParameter` committed in block N takes effect in block N + 1. Node operators
cannot override this policy in TOML.

The defaults include a 60-second time-weighted average price (TWAP) window,
a 25 basis point (bps) base margin and a 72-hour buffer horizon. The engine
retains the window and horizon. Callers supply the TWAP, remaining buffer and
capacity. The engine neither checks the age of price observations nor sizes
the buffer.

## Shadow-price calculation

The caller supplies a positive TWAP in local tokens per XOR. The
[volatility bucket](../crates/settlement_router/src/volatility.rs) adds 0, 25
or 50 bps for `Stable`, `Elevated` or `Dislocated`. The effective margin is
capped at 75 bps. The engine uses the [liquidity profile](../crates/settlement_router/src/haircut.rs)
haircut of 0, 25 or 75 bps for `Tier1`, `Tier2` or `Tier3`, respectively.

The [calculator](../crates/settlement_router/src/price.rs) rounds toward positive
infinity at nine decimal places (`ceil9`) twice. The second step uses the
already rounded result of the first.

```text
xor_due          = ceil9(local_amount * (10000 + margin_bps) / (10000 * twap))
xor_with_haircut = ceil9(xor_due * (10000 - haircut_bps) / 10000)
```

For example, 1,000,000 local tokens at 50 local tokens per XOR with the default
margin, stable volatility and Tier 2 liquidity give 20,050 XOR before the
haircut and 19,999.875 XOR after it. The calculator rejects non-positive prices,
haircuts above 10,000 bps and unrepresentable results.

The [receipt](../crates/settlement_router/src/receipt.rs) records the caller's
32-byte source identifier, local amount, both XOR amounts and Unix timestamp
in milliseconds. The quote also returns the effective margin. Replaying the
calculation requires retaining the policy, TWAP, liquidity profile and volatility
bucket separately. Core uses `new_with_timestamp_ms`, which preserves the
supplied milliseconds or rejects an out-of-range time. The convenience
constructor `new` reads the UTC clock and truncates to whole seconds.

## Buffer policy

Committed thresholds must satisfy `100 >= alert > throttle > xor_only > halt`.
The standalone [buffer policy](../crates/settlement_router/src/policy.rs) also
accepts equal adjacent thresholds. After validation, zero capacity yields
`Halt`. A threshold that cannot be represented exactly in XOR returns an error.

| Remaining share of positive capacity with defaults | Status |
| --- | --- |
| At least 75% | `Normal` |
| At least 25% and below 75% | `Alert` |
| At least 10% and below 25% | `Throttle` |
| At least 2% and below 10% | `XorOnly` |
| Below 2% | `Halt` |

Every status except `Normal` counts as a soft breach. `XorOnly` and `Halt` also
count as hard breaches.

The separate [swap-line checks](../crates/settlement_router/src/swapline.rs)
require a positive limit. A healthy exposure stays within that limit and
covers at least `ceil9(outstanding_xor * (10000 + collateral_haircut_bps) / 10000)`
in collateral.

## Telemetry and metrics

The [metric catalog](../crates/iroha_telemetry/src/metrics/catalog_v2.tsv) and
[metric definitions](../crates/iroha_telemetry/src/metrics.rs) distinguish
settlement lifecycle observations from lane snapshots. Lifecycle metrics include
`iroha_settlement_events_total{kind,outcome,reason}`,
`iroha_settlement_finality_events_total{kind,outcome,final_state}` and
`iroha_settlement_fx_window_ms{kind,order,atomicity}`.

`Metrics::record_lane_settlement_snapshot` updates
`iroha_settlement_buffer_xor`, `iroha_settlement_buffer_capacity_xor`,
`iroha_settlement_buffer_status`, `iroha_settlement_pnl_xor` and
`iroha_settlement_haircut_bp` by `lane_id` and `dataspace_id`. An optional
swap-line sample updates `iroha_settlement_swapline_utilisation` with an
additional `profile` label. Quoting and buffer evaluation do not publish
snapshots. The snapshot helper currently has only test callers.
