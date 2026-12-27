---
title: SoraNet relay telemetry and synthetic privacy calibration
summary: The relay reduces detail and suppresses sparse observations. Differential privacy remains unverified.
---

# Relay telemetry and synthetic privacy calibration

The relay provides **no differential privacy guarantee**. Its release decisions
are deterministic. It does not distinguish repeated successful handshakes by
one party from handshakes by different parties. A relay can therefore meet its
threshold with a single client. Observing which groups appear, suppression
markers, or changes between polls can still reveal activity.

## What the relay releases

The following rules apply to
[`tools/soranet-relay/src/privacy.rs`](../../../tools/soranet-relay/src/privacy.rs).
They do not cover ordinary operational counters, incentive accounting, logs,
or independent collectors. The relay QUIC startup gate remains in place.

- **Prometheus privacy series** use closed time buckets. Defaults are 60 seconds,
  12 successful handshakes, a one-bucket delay and forced suppression at age
  six buckets. Rejections, timeouts, capacity failures and throttles cannot
  qualify a bucket. Forced suppression discards the measurements and retains
  a marker. A zero threshold supplied programmatically resets to the default.
- Within eligible buckets, handshake, capacity, throttle and GAR report counts
  round down to multiples of the configured threshold. GAR reports retain no
  category identifier. RTT percentiles use accepted handshakes only. Each
  measurement series needs its own minimum sample count. Active circuit averages
  and maxima round down to multiples of four, verified volume to whole MiB,
  and cooldown sums to whole seconds. The paired cooldown sample count remains
  exact. Missing active and RTT measurements render as zero.
- **`/privacy/events`** is a lossy, authenticated live feed. Its independent
  release policy uses a fixed wall-clock minute and groups of 12. Each drain
  needs a fresh group of accepted handshakes for each included relay mode.
  It emits only whole groups of identical redacted observations, including
  separate groups for each failure reason, PoW subtype or throttle scope.
  The relay groups records by mode and value, omits handshake RTT and active
  counts, and timestamps the observations at the minute boundary. Standalone
  active samples round down to multiples of four and byte measurements to whole
  MiB. Sub-MiB proofs and GAR categories are omitted. Incomplete groups expire
  at minute rollover. A full queue can lose observations and a capacity below
  12 cannot produce a group. Collector and scrape times affect sampling.
  Raising the local Prometheus threshold does not change this feed.
- When the wall clock is set back by more than one window, both surfaces drop
  what is still open and start again at the new time. A window start can then
  appear twice. Each observation still counts in at most one release, and each
  release still needs its own threshold.
- **`/policy/proxy-toggle`** is a separate operational feed for immediate
  downgrade remediation. It preserves individual events with observation
  times rounded down to minute boundaries. This and other admin endpoints
  require restricted access. Do not publish or join these records with relay
  selection traces.

The [downstream collector](../privacy_metrics_pipeline.md#collector-admission)
also excludes failed attempts from its threshold for events and combined
shares. It evaluates a delayed response as one batch. Independent producers
can supply greater precision than these relay feeds.

Counts from either filtered surface can understate traffic. Use the underlying
authorized accounting records for settlement. The thresholds provide no
assurance about independent contributors, colluding relays or inference from
the timing of requests.

## What the calibration script computes

[`scripts/telemetry/run_privacy_dp.py`](../../../scripts/telemetry/run_privacy_dp.py)
evaluates three fixed synthetic scenarios. It assumes sensitivity one, computes
the hypothetical Laplace scale as sensitivity divided by ε and the standard
deviation as √2 times that scale, then compares the supplied count with 12.
The supplied δ is copied into the output. The script does not sample noise,
inspect relay output or measure an achieved privacy budget.

| Scenario | Assumed count | ε input | δ input | Scale | Suppressed |
| --- | ---: | ---: | ---: | ---: | --- |
| entry-baseline | 18 | 1.20 | 0.000005 | 0.8333 | No |
| middle-congested | 12 | 0.95 | 0.00001 | 1.0526 | No |
| exit-low-sample | 9 | 0.85 | 0.00001 | 1.1765 | Yes |

Running `python3 scripts/telemetry/run_privacy_dp.py` writes `summary.json` and
`suppression_matrix.csv` into `artifacts/soranet_privacy_dp/` by default. The
CSV has one row per scenario. Reproducing these numbers checks the arithmetic.

## Evidence required for a privacy claim

Define the protected unit and neighboring inputs, enforce bounded contributions
across metrics and windows, and evaluate the sensitivity of the full release.
Account for threshold decisions, missing groups, timing and repeated releases.
An independently reviewed mechanism must cover noise generation and cumulative
privacy accounting. Test it against the deployed collector and every observable
export, including collusion assumptions and replay. The synthetic scenarios
alone cannot establish any of those properties.
