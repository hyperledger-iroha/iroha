---
title: SoraNet Constant-Rate Profiles
description: SNNet-17B1 preset catalogue for core/home production nodes plus the SNNet-17A2 null dogfood profile, alongside tick→bandwidth tables and operational guardrails.
---

# SoraNet Constant-Rate Profiles (SNNet-17B1)

SNNet-17B defines constant-rate transport lanes in which every SoraFS fetch hops across fixed-size
cells independent of payload size. The preset catalogue ships with:

- **core** – datacentre or professionally hosted relays that can dedicate ≥30 Mbps of uplink to
  constant-rate cover traffic.
- **home** – residential or lower-bandwidth operators that still need anonymous fetches for the
  most sensitive circuits without exhausting the access link.
- **null** – a SNNet-17A2 dogfood preset that keeps the exact same envelope/TLVs but stretches the
  tick and ceiling so operators can test capability negotiation without paying the full bandwidth
  cost. This preset should remain on staging or tightly scoped pilots.

All presets share an exact 1,024 B wire cell containing an authenticated mux record plus canonical
zero fill, and the hybrid Noise+QUIC envelope defined in SNNet-17A. This document records the
normative parameters mandated by SNNet-17B1, the
tick→bandwidth conversion table used by SDKs, and the CLI interface that operators can call when
generating configs or status reports.

> **Current relay status:** all relay QUIC endpoint creation is deliberately unreachable in production
> pending complete qualification of locked quinn-proto 0.11.19. Strict mode is implemented but remains
> independently gated. The patched receive queue charges payload plus fixed overhead per DATAGRAM entry,
> including zero-length entries. Configuration and live handshake preflight independently
> reject strict mode until scheduling, resource bounds and the complete end-to-end path are
> requalified. The dormant mux carries application/exit, measurement, and VPN bytes with cover in
> exact 1,024-byte cells and fails closed on transport or scheduling errors; its presence is not an
> activation claim. Best-effort cover and the authenticated VPN stream remain dormant with the
> broader QUIC runtime.

## Preset summary

| Profile | Tick (ms) | Cell (B) | Lanes | Dummy floor | Per-lane wire rate (Mb/s) | Ceiling wire rate (Mb/s) | Ceiling % of uplink | Recommended uplink (Mb/s) | Neighbor cap | Auto-disable trigger (%) |
|---------|-----------|----------|-------|-------------|-------------------------|------------------------|---------------------|----------------------------|--------------|--------------------------|
| core    | 5.0       | 1024     | 12    | 4           | 1.64                    | 19.50                  | 65                  | 30.0                       | 8            | 85                       |
| home    | 10.0      | 1024     | 4     | 2           | 0.82                    | 4.00                   | 40                  | 10.0                       | 2            | 70                       |
| null    | 20.0      | 1024     | 2     | 1           | 0.41                    | 0.75                   | 15                  | 5.0                        | 1            | 55                       |

**Definitions**

- **Lanes** – concurrent constant-rate channels the relay may run. Operators MUST cap the number
  of constant-rate neighbors to the listed value to prevent residential uplinks from starving
  their priority peers.
- **Dummy floor** – minimum number of lanes that always transmit dummy traffic to maintain cover.
  When measured SoraNet demand is lower than this floor, relays still send dummy data at the
  advertised tick so circuit guards cannot infer usage.
- **Ceiling wire rate (Mb/s)** – uplink budget dedicated to constant-rate cells after applying the
  uplink ceiling percentage. Operators should never schedule constant-rate payloads above this
  budget even if spare bandwidth exists.
- **Auto-disable trigger** – dequeue-based saturation percentage (averaged over a 60 s window for
  `core`, 180 s for `home`). When telemetry observes a sustained value at or above the trigger,
  the relay automatically drops the neighbor cap to the preset dummy floor. Capacity is restored only
  once saturation falls below the profile’s recovery threshold (75 % for `core`, 60 % for `home`,
  45 % for `null`), guaranteeing that residential operators cannot oversubscribe their access links
  indefinitely.

**Null preset usage:** after the Quinn upgrade, operators may use `null` when validating SNNet-17A2 capability negotiation,
mixed hops, downgrade policies, and the best-effort cover loop without consuming the bandwidth that
the production profiles require. It does not exercise scheduler-bound application payload, and its
low lane cap and ceiling make it unsuitable for production privacy guarantees. Limit the preset to
staging clusters or constrained pilots. While the dependency gate is active, the preset remains
configuration and requalification material only; relay startup fails before binding a QUIC endpoint.

Relays now enforce the `neighbor_cap` directly during the handshake: once the number of
constant-rate circuits reaches the preset limit, additional `snnet.constant_rate` sessions are
rejected with a `constant-rate capacity exceeded` close reason and the rejection is tracked in
`soranet_handshake_capacity_reject_total`. Operators can monitor the live count via the
`soranet_constant_rate_active_neighbors` Prometheus gauge, which carries the constant-rate profile
labels so audits can prove that the cap is being applied correctly.

## Tick → bandwidth cheat sheet

The transport uses fixed 1,024 B cells. Table values follow:

| Tick (ms) | Cells/sec | Cell KiB/sec | Wire Mb/s |
|-----------|-----------|-----------------|--------------|
| 5.0       | 200.00    | 200.00          | 1.64         |
| 7.5       | 133.33    | 133.33          | 1.09         |
| 10.0      | 100.00    | 100.00          | 0.82         |
| 15.0      | 66.67     | 66.67           | 0.55         |
| 20.0      | 50.00     | 50.00           | 0.41         |

**Formula:** `wire_mbps = (cell_bytes × 8 / 1_000_000) × (1000 / tick_ms)` with `cell_bytes = 1024`.
Because the wire cell equals 1 KiB, the KiB/sec column matches `cells/sec`.

Operators can extend this table with the CLI helper and emit Markdown directly for documentation:

```bash
cargo xtask soranet-constant-rate-profile \
  --tick-table \
  --tick-values 5,7.5,12,18 \
  --format markdown
```

## CLI and automation support

The new helper command surfaces the presets in both human-readable and JSON form so automation
can stay in sync with the roadmap parameters. Use `--json-out <path|->` to persist the rendered
report even when you request table output, making it easy to attach the preset catalogue to
change-control tickets:

```bash
# Markdown table output for all presets plus the default tick table + JSON artefact on disk
cargo xtask soranet-constant-rate-profile \
  --tick-table \
  --format markdown \
  --json-out artifacts/soranet/constant_rate/report.json

# JSON summary for the core profile only (stdout)
cargo xtask soranet-constant-rate-profile --profile core --format json

# Quick report for the null dogfood preset
cargo xtask soranet-constant-rate-profile --profile null
```

When `--format markdown` is supplied the command emits GitHub-flavoured
Markdown tables for both the preset summary and the optional tick cheat sheet,
making it easy to update this source-adjacent document or coordinate current
public guidance in `iroha-docs`.

Passing `--json-out -` writes the prettified JSON to stdout so scripts can capture the same
structure without re-running the command. The JSON payload mirrors the preset table fields and
includes the optional `tick_bandwidth` section when `--tick-table` (or `--tick-values`) is supplied,
allowing SDKs or ops tooling to load the canonical parameters without scraping documentation.

The relay daemon retains the same presets through configuration and runtime overrides for post-upgrade
requalification:

```bash
# Persisted in the relay JSON config
"constant_rate_profile": "home"

# One-off override during rollout or maintenance
soranet-relay --config relay.json --constant-rate-profile core
```

The `constant_rate_profile` key accepts `core`, `home`, or `null`. The default remains `core` so
data-centre deployments stay on the higher-duty-cycle plan unless explicitly reconfigured. `null`
is a staging/dogfood preset; stage it only when exercising the SNNet‑17A capability rollout plan after
the Quinn dependency gate has been cleared.

The V1 capability TLV does not carry a tick duration, and the V1 VPN helper's
strict scheduler is fixed at the `core` profile's 5 ms tick. Relay validation
therefore rejects `strict=true` with `home` or `null`; those combinations must
not be activated until a future version binds the timing profile on the wire.

## Strict V1 delivery and repair

One tick sends exactly one 1,024-byte QUIC DATAGRAM in each direction. The
reserved bidirectional client-initiated record context has index `u64::MAX`.
Each transmission, including cover and repair, consumes the next SNR1 record
sequence and nonce in its direction. Ordinary stream records still require
contiguous sequences. Only this dedicated DATAGRAM context uses a 64-bit
replay bitmap. A new authenticated slot may advance the window by at most 64.
Delayed slots within the window are accepted once. Spent and older slots
consume receive pacing capacity but never extend the eight-tick silence
deadline. The relay measures both limits on one monotonic clock. It rejects
a DATAGRAM dequeued at or beyond the deadline even if the socket read is
already ready. With the core profile, the first fresh cell and each subsequent
fresh cell must arrive within 40 ms. This includes delays in local scheduling.

The first arrival sets the receive clock. The receiver initially permits
the current cell and two early cells. Unused capacity expires after seven
preceding ticks, so even a long sequence of sparse arrivals allows at most
ten cells together. After exhausting that allowance the next cell requires
one full tick, including when the burst arrived between tick boundaries.
Replays count toward the same limit.

The sole strict V1 cell encoding is
`type=1:u8 || class:u8 || record_len:u16be || SNR1_record || zero_fill`.
The record authenticates the following mux plaintext, with no trailing bytes.
The receiver checks the outer class against the authenticated class.

```text
"SNF1" || channel:u8 || class:u8 || flags:u8 || reserved=0:u8 ||
lane_id:u64be || payload_len:u16be || delivery:u64be || ack:u64be || payload
```

- Delivery numbers start at one and increase across all payload channels in
  the order selected by the scheduler. Cover uses zero and consumes no delivery
  number. A receiver buffers up to 63 later transitions and releases only the
  contiguous prefix, at most 64 transitions at once. Duplicate delivery of a
  repaired transition cannot re-open a lane or repeat payload. Before releasing
  a batch to the relay's consumer queue, the receiver validates all directional
  lane transitions and reserves space for the whole batch. A lifecycle error
  or insufficient queue space closes the transport without forwarding a prefix.
- Each tick acknowledges the highest contiguous delivery accepted by the
  opposite-direction mux, initially zero. This is a transport acknowledgement.
  Application processing and settlement each require their own confirmation.
  Stale acknowledgements cannot roll back progress. Acknowledging unsent
  data, conflicting buffered transitions and out-of-window delivery fail closed.
- The sender retains up to 64 unacknowledged transitions. At 48 ticks since
  the oldest outstanding transition's last transmission, the next slot repeats
  that transition with a fresh record sequence and current acknowledgement.
  Pending repairs take precedence over dequeuing new data. A full window
  emits cover between repairs. The sender closes after four repairs and one
  further 48-tick wait without acknowledgement. A receiver with a known gap
  closes after 304 fresh arrivals without delivery progress.
- There are no extra transmissions, unscheduled stream retries or automatic
  downgrades. The relay checks the send deadline before sealing and again
  before handing the cell to Quinn. A full tick of lateness at either check
  closes the connection. After sealing, the nonce stays spent even when the
  cell is discarded. Queue exhaustion, invalid authentication and sustained
  silence also close the connection. A gap can delay all mux
  channels. Transport qualification must measure this delay, timer jitter
  and throughput under burst loss and reordering before enabling strict mode.

The relay reserves one worker per open mux lane through completion of
the handler and both directions of its byte stream. Each lane queues up
to 64 input frames, enough for one full repair window, and uses a 1,024-byte
duplex buffer in each direction. Dispatch never waits for a slow reader.
Exhausting a queue closes the circuit. FIN drains the request and allows
the handler to finish its response. An empty response uses OPEN and FIN
in a single frame. RESET cancels the worker even with a full input queue.
The relay sends a reverse RESET only if it already opened the response.
A reset or handler error never generates a success FIN. The relay reaps
workers even during cover-only traffic. A lane identifier remains reserved
until its worker has been reaped.

The [duplex regressions](../../tools/soranet-relay/src/runtime/strict_datagram_tests.rs)
use logical 5 ms slots and the relay's receiver. Each side schedules 144
maximum-size transitions across three traffic classes. The link reverses
the initial pair, drops bursts of one to six cells and each first repair,
substitutes both recent and stale replays for cover, and loses ACKs carried
by both cover and payload. Separate cases lose an original and every repair
in either direction. The unaffected side can finish sending, the stalled side
retains at most 64 transitions, and sealing fails at slot 240 after repairs
at slots 48, 96, 144 and 192. Other cases check deadline expiry and batch
rejection with an invalid lane transition or insufficient queue capacity.

The [duplex Quinn tests](../../tools/soranet-relay/src/runtime/strict_datagram_tests/quic.rs)
use address-validated loopback QUIC with TLS 1.3, a fixture trust root, SNI
and the SoraNet ALPN. A local hybrid handshake binds the fixture's signed
relay certificate, TLS leaf pin, suite and strict capabilities. It supplies
record keys independently of the live admission path. The tests assert that
production preflight still rejects the matching strict offer.

Both directions run the relay's slot sender and receiver with logical 5 ms
timestamps. Each DATAGRAM crosses the socket before the test applies loss,
delay or replay at the receiving side. A 320-slot case checks reordering,
unequal bursts, lost repairs, asymmetric ACK loss and exact ordered delivery
across all three traffic classes. Separate cases check that the transport
supervisor closes the peer with the strict error code at repair exhaustion
and when sealing overruns its slot. They check the DATAGRAM counts and
absence of QUIC stream frames.

The [UDP loss regression](../../tools/soranet-relay/src/runtime/strict_datagram_tests/quic/loss.rs)
discards encrypted loopback packets at the receiving socket before Quinn
sees them. It loses three consecutive data packets and the first repair.
It checks the sender's loss counter, exact DATAGRAM counts in both directions
and ordered, duplicate-free delivery. Path MTU probing and segmentation
offload are disabled for this fixture to isolate one cell per packet.

The [mux regression](../../tools/soranet-relay/src/runtime/strict_datagram_tests/quic/mux.rs)
feeds authenticated DATAGRAMs to the relay's circuit monitor. A measurement
request stops halfway through its length prefix. The test drops its RESET
after QUIC receipt and verifies that repair releases a second request and
allows reuse of the original lane. Only the two complete requests receive
responses.

A [wall-clock loopback regression](../../tools/soranet-relay/src/runtime/tests.rs)
uses the normal timer loop at a 150 ms test tick. These local checks leave
real 5 ms pacing, path MTU changes, field loss and jitter, sustained
throughput, vendor interoperability and production admission unqualified.
Production QUIC and strict negotiation remain disabled.

## MTU and padding guidance

- A constant-rate QUIC DATAGRAM carries one exact 1,024 B strict cell (up to 954 logical payload
  bytes after mux, record header, and authentication tag). With QUIC/UDP/IPv6 overhead the packet
  stays below the IPv6 minimum MTU,
  comfortably under the 1,280 B IPv6 minimum MTU and the 1,350 B QUIC handshake recommendation.
- Operators MUST keep `cell_size + framing <= 1,280 B` when tunnels encapsulate the relay traffic
  (WireGuard, IPsec). If overhead pushes the envelope above the MTU the relay must lower its
  cellular padding or enforce per-neighbor DF-bit fragment rejection.
- `core` profiles SHOULD pin at least four neighbors to constant-rate circuits even when the dummy
  floor covers idle traffic. `home` profiles MAY limit constant-rate neighbors to regulated or
  privacy-critical circuits (wallets, aggregator nodes), and MUST assert back-pressure on new
  neighbors when uplink saturation sits above 70 % for three consecutive telemetry windows.
- The relay validator now enforces `padding.cell_size <= 1,136 B`
  (1,280 B IPv6 MTU − 48 B UDP/IPv6 headers − 96 B Norito+Noise framing). Any larger value
  triggers a `ConfigError::Padding` during startup so operators cannot accidentally fragment
  constant-rate cells when editing configs by hand.

## Handshake capability TLV

- Relays advertise constant-rate support through the optional
  `constant_rate_capability` stanza:
  ```json
  "constant_rate_capability": {
    "enabled": true,
    "strict": false
  }
  ```
  When enabled, the handshake includes the `snnet.constant_rate` TLV (type `0x0203`)
  with the following payload layout:

  | Offset | Field                          | Notes |
  |--------|--------------------------------|-------|
  | 0      | `version:u8`                   | Currently `1`. |
  | 1      | `flags:u8`                     | `0x01` = strict, `0x00` = best-effort. |
  | 2–3    | `cell_bytes:u16 (little-endian)` | Always `1024` for SNNet-17A profiles. |

  The payload is exactly four bytes. Clients reject alternate lengths, versions,
  reserved flag bits, and cell sizes; a capability advertisement does not carry
  a dummy cell or allocate storage proportional to `cell_bytes`.
- At the wire-protocol level, clients that set the strict flag require every hop to expose the same
  TLV; capability negotiation rejects a strict request when a server advertises best-effort or no
  constant-rate support. The dormant handshake preflight also rejects an otherwise matching strict
  result before responding; it never accepts strict as best-effort instead. Configuration also
  requires the shared `core` 5 ms profile before strict mode can reach dependency qualification.
- Defaults keep the capability disabled. The current relay and Sora VPN helper reject all QUIC
  endpoint creation before binding pending qualification of locked Quinn 0.11.12 /
  quinn-proto 0.11.19, so neither best-effort nor strict constant-rate operation is a shipping path.
  Complete end-to-end requalification of the patched transport before activating
  either mode; `strict=true` remains an independent startup configuration error until that work is
  complete.

## Telemetry-driven lane management

Relays and orchestrators should wire the `soranet_constant_rate_queue_depth`,
`soranet_constant_rate_saturation_percent`, `soranet_constant_rate_active_neighbors`, and
`soranet.guard_selection` gauges into their alerting pipelines so the auto-disable triggers are
auditable. Recommended actions:

1. Relay metrics now include `constant_rate_profile` and `constant_rate_neighbors` labels on
   every counter/gauge, and the CLI status/export paths mirror the same metadata so audits can
   prove which preset was active during an incident.
2. When the rolling utilisation exceeds the trigger, reduce the configured lane cap in steps of
   one lane until saturation drops below 60 % (home), 75 % (core), or 45 % (null).
3. Log every automatic change with the measured utilisation and neighbor list so audits can prove
   adherence to the SNNet-17B policy.
4. Track the new cover-traffic gauges and alerts:
   - `soranet_constant_rate_queue_depth_class{class}` exposes the scheduler's internal per-class
     queues. The dormant strict implementation binds these to authenticated application queues;
     the dormant best-effort mode normally leaves them empty.
     `soranet_constant_rate_queue_depth` remains the aggregate view.
   - `soranet_constant_rate_low_dummy_events_total` increments whenever the live dummy ratio falls
     below 20 % in the scheduler loop. With no production payload producer, this ratio should stay
     at 100 %; a lower value currently indicates test or future scheduler integration.
   - `soranet_constant_rate_dummy_ratio` reflects cover cells divided by all cells emitted by the
     DATAGRAM scheduler. Once strict activation is qualified, all post-handshake payload must use
     that scheduler; current production negotiation cannot enter that mode.
   - After dependency requalification, best-effort negotiation will run the legacy cover-only
     DATAGRAM loop. Dashboards must retain the negotiated mode label when interpreting those metrics.
5. Observability assets: Grafana board `dashboards/grafana/soranet_constant_rate.json` charts
   queue depth per class, dummy ratio, live neighbor count, and degraded-state markers; the
   companion alert bundle `dashboards/alerts/soranet_constant_rate_rules.yml` fires when dummy
   share bottoms out (<20% for 5 m) or backlog exceeds 32 cells. Run these in staging first to
   validate thresholds before enabling in production.

These guardrails ensure residential operators do not destabilise their access links while still
keeping SoraNet the default transport surface for SoraFS traffic.
