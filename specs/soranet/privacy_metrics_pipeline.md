---
title: SoraNet privacy metrics pipeline (SNNet-8)
---

# SoraNet privacy metrics pipeline

The relay and the downstream collector apply different release rules. A
handshake count does not establish how many clients participated. The system
does not guarantee unlinkability or differential privacy. The
[calibration report](reports/privacy_metrics_dp.md) separates the synthetic
scenarios from implemented behavior. The relay QUIC startup gate remains in
place.

## Relay configuration

[`PrivacyTelemetryConfig`](../../tools/soranet-relay/src/config.rs) accepts
the following `privacy` section. These are the relay defaults.

```json
{
  "privacy": {
    "bucket_secs": 60,
    "min_handshakes": 12,
    "flush_delay_buckets": 1,
    "force_flush_buckets": 6,
    "max_completed_buckets": 60,
    "expected_shares": 2,
    "event_buffer_capacity": 4096
  }
}
```

Bucket width, threshold, forced flush interval, completed history and share
count must be positive. Delay may be zero but cannot exceed the forced
interval. Both intervals and the completed history are capped at 256. The
share count is capped at 16. The two admin queues each hold up to 16,384
events, with zero selecting the default capacity. The relay validates
`expected_shares` but does not generate or combine collector shares.

## Relay exports

[`PrivacyAggregator`](../../tools/soranet-relay/src/privacy.rs) uses wall-clock
buckets. Even a zero delay requires the bucket to close. Only successfully
accepted handshakes count toward `min_handshakes`. Each closed bucket that
meets the threshold can contribute once after the delay. At the forced
interval an underfilled bucket records suppression and discards its values.
Finalized buckets cannot reopen.

- **Prometheus** rounds each event, throttle and GAR count down to a multiple
  of the threshold. GAR category names and hashes are discarded. Active
  counts, RTT, bandwidth and cooldowns each require enough samples. RTT uses
  accepted handshakes only. Active averages and peaks round down to multiples
  of four, verified volume to whole MiB and cooldown sums to whole seconds.
  Cooldown sample counts remain exact. Counters accumulate over the process
  lifetime. Latest-bucket gauges report missing active and RTT values as zero.
- **`GET /privacy/events`** returns live `SoranetPrivacyEventV1` NDJSON. The
  release policy is fixed independently of the Prometheus settings. Each
  included relay mode needs at least 12 fresh successes in the current UTC
  minute. The relay sorts redacted observations by mode, kind and value and
  emits whole groups of 12 identical records. This includes separate groups
  for failure subtypes and throttle scopes. A previously released success
  cannot qualify later groups. The timestamp is the minute start. Handshake
  RTT, post-handshake active counts and GAR categories are omitted. Standalone
  active samples round down to multiples of four and verified observations to
  whole MiB. Sub-MiB observations are discarded.
- **`GET /policy/proxy-toggle`** releases individual downgrade alerts immediately
  with minute-resolution timestamps. The orchestrator's `DowngradeRemediator`
  uses local arrival time and event multiplicity. Keep this endpoint confined
  to the remediation service. Poll timing can reveal individual events.

Both NDJSON endpoints cap each response at 4,096 lines and 1 MiB, matching
the orchestrator's admission limits. Unreleased entries may remain queued.
The privacy feed discards its backlog at minute rollover and rejects older
observations. A queue smaller than 12 cannot produce a group. Poll cadence,
overflow and read failures can lose observations. An empty body conveys no
suppression count.

The relay admin listener is loopback-only and requires its configured bearer
token on every route. The production orchestrator polls public HTTPS provider
URLs and does not supply the relay's admin token. A separately secured service
must mediate that boundary if these paths are connected. Do not expose the
admin listener or include tokens in provider URLs.

## Collector admission

The [orchestrator poller](../../crates/sorafs_orchestrator/src/lib.rs) accepts
NDJSON observations or `SoranetPrivacyPrioShareV1` from configured providers.
It passes these to the local
[`SoranetSecureAggregator`](../../crates/iroha_telemetry/src/privacy.rs).
Polling neither creates secret shares nor forwards records to Torii. The
share format alone establishes no cryptographic proof of privacy.

The collector's `PrivacyBucketConfig` defaults to 60-second windows,
`min_contributors = 12`, a one-bucket delay, forced flush at six buckets,
120 retained buckets per queue, two expected shares and 12 buckets of share
lag. The collector groups by mode and time window across providers.

Both direct events and combined shares use only accepted handshakes for
`min_contributors`. Rejections can still appear in the failure counters of
an eligible window. The structured bucket's `contributor_count` counts
successful handshakes, saturated at `u32::MAX`. The `handshake_events_total()`
helper includes all attempts. Independent producers can still supply exact
measurements and category hashes. The relay redaction policy applies only
to its own feed.

- `ingest_live_ndjson` checks the complete envelope before decoding. The
  limits are 1 MiB, 4,096 lines including blanks and 16 KiB per line. An
  oversized envelope admits nothing. Invalid individual lines count as
  polling errors while other valid observations remain eligible.
- Each response uses one clock sample and one state lock. Direct events
  must fall within the live force-flush window. The collector reclaims
  unrelated ready buckets, admits observations in input order and evaluates
  release for the affected event windows after the final line. This includes
  an open window whose delay elapsed during transit. Interleaved shares
  cannot trigger early publication of a direct-event window. A finalized
  window stays closed and late data outside the admission window is rejected.
- Repeated identical lines each count as an observation. The response
  boundary prevents a concurrent drain from splitting a delayed group.
  Separate responses do not share that boundary. Direct events have no
  per-observation deduplication identifiers.
- Shares require aligned windows, matching histogram shape and bounded
  category vectors. The configured number of distinct collector IDs completes
  the bucket. Exact retries from the same collector are idempotent before
  completion. Conflicting replacements and finalized-window retries fail.
  Stale pending windows produce a suppression marker.
- The first accepted input form owns its mode and window. Both sets of
  finalized keys are retained for the longer of the event and share admission
  windows, preventing a delayed response from switching forms after the shorter
  window expires. Historical replay uses explicit APIs and requires new windows to
  advance beyond the highest finalized window for each mode. An already open
  window may finish.

## Torii ingestion endpoints

[`soranet_privacy_ingress.rs`](../../crates/iroha_torii/src/soranet_privacy_ingress.rs)
requires a signed operator request, enabled ingestion, an allowed CIDR and
the applicable rate budget before DTO extraction. The request body limit is
128 KiB. Retired token headers are rejected. The telemetry profile must permit
ingestion. Both routes return HTTP 202 on successful admission.

| Route | Payload and checks |
| --- | --- |
| `POST /v1/soranet/privacy/event` | `RecordSoranetPrivacyEventDto` carries one live event and optional `source`. |
| `POST /v1/soranet/privacy/share` | `RecordSoranetPrivacyShareDto` carries one share and optional `forwarded_by`. The share's `collector_id` must match the authenticated operator key. |

Both DTOs reject unknown fields. Optional labels require 1–128 bytes without
control characters. Torii derives the collector ID as the full 256-bit BLAKE3
digest of
`iroha.soranet.privacy.collector-id.v1\0 || algorithm_id || public_key_bytes`.
Norito JSON represents it as 64 lowercase hexadecimal characters. These
routes accept individual requests independently of the relay polling path.

## Reading the metrics

The relay's `soranet_privacy_*` series use mode and fixed classifications.
The collector also exposes per-provider poll errors, share backlog, poll
timestamps and snapshot suppression ratios. Ordinary operational counters,
incentive metrics, provider names and logs remain sensitive. Restrict
access and avoid joining these signals with relay selection records.

A suppression ratio needs a denominator of completed buckets. The collector
snapshot ratio describes only that drain. A replay through
[`cargo xtask soranet-privacy-report`](../../xtask/src/soranet_privacy.rs)
describes only the captured inputs. Neither measure includes observations
withheld or lost before collection. Synthetic calibration, a passing alert
test or a low suppression ratio cannot establish a privacy guarantee.
