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

> **Current relay status:** no production relay opens a QUIC endpoint, and strict mode has a
> separate gate. [Transport qualification](transport_qualification.md) states why each gate exists
> and which evidence opens it.

## Preset summary

| Profile | Tick (ms) | Cell (B) | Lanes | Per-circuit wire rate (Mb/s) | Ceiling wire rate (Mb/s) | Ceiling % of uplink | Recommended uplink (Mb/s) | Neighbor cap |
|---------|-----------|----------|-------|------------------------------|--------------------------|---------------------|---------------------------|--------------|
| core    | 5.0       | 1024     | 12    | 1.64                         | 19.50                    | 65                  | 30.0                      | 8            |
| home    | 10.0      | 1024     | 4     | 0.82                         | 4.00                     | 40                  | 10.0                      | 2            |
| null    | 20.0      | 1024     | 2     | 0.41                         | 0.75                     | 15                  | 5.0                       | 1            |

**Definitions**

- **Lanes** – logical streams that one strict circuit may carry at once. Lanes share the cells of
  their circuit, so more lanes do not raise its rate.
- **Neighbor cap** – constant-rate circuits that the relay serves at once. A circuit costs the same
  whether it carries payload or cover, so this cap alone bounds the uplink. All three presets stay
  below their ceiling with every place taken.
- **Ceiling wire rate** – share of the recommended uplink reserved for constant-rate cells. It is
  guidance for sizing a host. The relay does not measure its uplink.

**Null preset usage:** `null` serves staging tests of capability negotiation, mixed hops, downgrade
policy and best-effort cover at little bandwidth. Strict mode requires `core`, so `null` never
carries strict cells and offers no privacy guarantee.

The relay applies the neighbor cap during the handshake. Once it serves that many constant-rate
circuits, it closes a further one with `constant-rate capacity exceeded` and counts it in
`soranet_handshake_capacity_reject_total`. The cap does not change while the relay runs.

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

Each tick has one slot, and one slot sends at most one 1,024-byte QUIC DATAGRAM
in each direction. Only the clock wakes the sender. A slot that the host or the
path misses is skipped and counted. It is never made up, because a burst would
mark the moment. Payload therefore changes neither when a cell leaves nor how
large it is.

**Records.** The client-initiated record context with index `u64::MAX` is
reserved for these cells. Every transmission, including cover and repair, takes
the next SNR1 sequence number and nonce of its direction. The sole cell encoding
is `type=1:u8 || class:u8 || record_len:u16be || SNR1_record || zero_fill`. The
record authenticates this plaintext, with no trailing bytes, and the outer class
must match the authenticated one:

```text
"SNF1" || channel:u8 || class:u8 || flags:u8 || reserved=0:u8 ||
lane_id:u64be || payload_len:u16be || delivery:u64be ||
frontier:u64be || seen:u64be || released:u64be || payload
```

The header takes 50 bytes and leaves 938 bytes for payload. A replayed record is
ignored. It uses receive pacing capacity but does not extend the silence
deadline.

**Feedback.** Every cell, cover included, reports what its sender has received.
`frontier` is the number after the newest record, and zero before the first one.
Bit `n` of `seen` marks record `frontier - 1 - n`. `released` is the number of
deliveries that the local consumers have released. Losing one report is
harmless, since the next one repeats it. A record counts as lost once the peer
reports one that is at least six numbers newer. A record that at most five newer
ones overtake costs no repair.

**Repair.** A lost transition is sent again in an ordinary slot, with a fresh
record number and ahead of new payload. Cover is never repaired. A transition
that stays unacknowledged for 728 ticks ends the circuit.

**Credit.** Delivery numbers start at one and increase over all payload channels.
Cover uses zero. A sender may be 128 deliveries ahead of the peer's consumers.
When a consumer stalls, its credit is not returned and the sender emits cover, so
backpressure does not show in the schedule. RESET may exceed the window by up to
16 deliveries. Otherwise a stalled consumer that held the whole window could
never be cancelled.

**Limits.** The receiver releases transitions in order and exactly once. It
checks every lane transition of a batch, and reserves room for all of it, before
it makes the first byte visible. It ends the circuit when:

- no fresh cell has arrived for 200 ticks, which is one second at the `core` tick;
- cells arrive more than two ticks ahead of the schedule, after allowing for
  delayed cells inside the silence deadline. The receiver cannot know how late
  the first cell is, so the same allowance holds from the start;
- more than 20 % of the records in a window of 2,048 ticks are lost;
- a record, a lane transition or a delivery number is invalid.

The sender ends the circuit when it could not send for 200 ticks, which is the
point at which the peer gives up. There is no unscheduled retry and no downgrade
to best effort.

**Congestion.** Strict circuits ignore congestion signals, since an adaptive
window would delay cells and mark the times of loss. They use a fixed window that
covers the longest tolerated silence. The loss limit protects the path instead:
a circuit whose path cannot carry the rate ends. Path MTU probes and segmentation
offload are disabled, because a cell fits the smallest QUIC packet and either
feature would add packets of other sizes.

**Lanes.** The relay runs one worker for each lane that the peer opens. Lane
identifiers must increase over the circuit and are never reused. Each lane gets
exactly one answer to its own direction: FIN when the handler has succeeded and
its output is queued, otherwise RESET. An answer without output carries OPEN too.
The peer may open another lane once it has seen that answer and has finished its
own direction. RESET stops the worker even when its handler has stopped reading.
There is no STOP_SENDING: a side that needs no more input discards it. A frame
queued for an abandoned lane is dropped, and its RESET leaves before all other
traffic.

The codec's [unit tests](../../crates/iroha_crypto/src/soranet/constant_rate.rs)
run both directions in logical ticks over a model link with loss, reordering,
outages and delay. The relay's
[transport tests](../../tools/soranet-relay/src/runtime/strict_transport/tests.rs)
run the slot sender and receiver over real loopback QUIC with a hybrid handshake,
and discard encrypted packets before Quinn sees them. Both use logical slots and
fixed faults. [Transport qualification](transport_qualification.md) describes the
wall-clock measurements, the acceptance criteria and what is still missing.
Production QUIC and strict negotiation remain disabled.

## MTU and padding guidance

- A constant-rate QUIC DATAGRAM carries one exact 1,024 B strict cell (up to 938 logical payload
  bytes after mux, record header, and authentication tag). With QUIC, UDP and IPv6 overhead the
  packet stays below the 1,280 B IPv6 minimum MTU.
- Operators MUST keep `cell_size + framing <= 1,280 B` when tunnels encapsulate the relay traffic
  (WireGuard, IPsec). If overhead pushes the envelope above the MTU the relay must lower its
  cellular padding or enforce per-neighbor DF-bit fragment rejection.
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

## Telemetry

Every series carries the `mode`, `constant_rate_profile` and `constant_rate_neighbors` labels, and
none identifies a circuit or a peer.

| Series | Meaning |
|--------|---------|
| `soranet_constant_rate_active_neighbors` | Constant-rate circuits now served, against the neighbor cap. |
| `soranet_constant_rate_cells_total{kind}` | Cells sent as `payload`, `repair` or `cover`. |
| `soranet_constant_rate_skipped_slots_total{cause}` | Slots without a cell because the host was `late` or an earlier cell was still `blocked` in Quinn. An observer of the link can see each one. |
| `soranet_constant_rate_closures_total{reason}` | Strict circuits that ended, by reason. `closed` is the ordinary one. |

The Grafana board `dashboards/grafana/soranet_constant_rate.json` charts them. The rules in
`dashboards/alerts/soranet_constant_rate_rules.yml` fire when more than 0.1 % of the slots are
skipped for ten minutes, which is the limit that qualification allows, and when circuits keep
failing. The split between payload and cover shows how busy the relay is, so treat its metrics
endpoint as private.
