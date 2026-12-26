# SoraNet transport qualification

Production SoraNet QUIC is closed by four gates. This document says why each
gate exists, which evidence opens it and how to produce that evidence. A gate
is code: a person opens it in a reviewed change that cites the evidence. No
configuration key, environment variable or script opens one.

| Gate | Location | State |
|------|----------|-------|
| G1 relay QUIC | `QUIC_DEPENDENCY_BLOCK_REASON` in `tools/soranet-relay/src/runtime.rs` | closed |
| G2 VPN helper QUIC | `QUIC_DEPENDENCY_BLOCK_REASON` in `tools/sora-vpn-helper/src/quic.rs` | closed |
| G3 strict constant rate | `ensure_constant_rate_runtime_available` in the relay runtime, and the `strict` check in the relay configuration | closed |
| G4 private-read client QUIC | `QUIC_DEPENDENCY_BLOCK_REASON` in `crates/sorafs_orchestrator/src/soranet/circuit/quic.rs` | closed |

The relay's private-read listener also checks G1, so private reads need G1 and
G4. The Kaigi client in `crates/iroha_kaigi_route` has no gate of its own: it can
only reach a relay that listens, so opening G1 opens Kaigi circuits as well.

G3 depends on G1. The locked Quinn release charges a fixed cost for each queued
DATAGRAM, which removed the memory defect that first closed G1 and G2. That fix
says nothing about timing, resource recovery or behavior on a real network.

## Two kinds of test

*Regressions* are deterministic. They use logical time, fixed seeds and
injected faults, run with every `cargo test`, and decide whether the protocol
logic is correct.

*Measurements* use the wall clock and depend on the host. They are ignored by
default and never decide an ordinary test run. They say how one build behaved
on one host, and do not replace a regression.

## Running the measurements

The runner compiles the relay's library tests with the release profile and runs them:

```bash
python3 scripts/soranet_transport_qualification.py --tier quick --output dist/soranet-transport.json
```

The quick tier takes about a minute and only finds defects. `--tier full` takes
about four hours. Only a full run counts as evidence, and only from an
unmodified commit on a quiet host. The report records the commit, the hash of
the binary, the host, the seed and every raw summary. Its field `gate_evidence`
says whether the run is evidence for the criteria that it lists, and
`evidence_problems` why not. The path of a compiled test program can be given as
the first argument. Such a run is never evidence, because nothing proves which
commit the program comes from. `not_measured` lists the criteria, or parts of
them, that no scenario covers. They need evidence from elsewhere.

Both endpoints use the relay's transport configuration, record layer, slot
clock, repair, receive pacing and lane workers over real QUIC on loopback. A
tap records each packet as Quinn hands it to the kernel. Loss, delay,
reordering, duplication, a bottleneck and a packet size limit then apply to the
encrypted packet, so neither endpoint can see the fault directly. They act from
the first packet of the handshake on.

The `relay-*` scenarios run the shipping accept loop with a certified relay,
its production limits and an admission puzzle of production cost. Only the
puzzle's difficulty is lower. That spares the clients work and saves the relay
none, because it verifies each ticket once at any difficulty. The relay's
socket reports a chosen source address for each client, so one host can stand
for many networks.

| Scenario | What happens |
|----------|--------------|
| `relay-flood` | Honest clients join at a steady rate, first alone and then while six networks hold silent handshakes, send garbage and repeat tickets that only the full puzzle can refute. |
| `relay-crowd` | 16 and 48 clients behind one IPv4 address, or in one IPv6 /64 network, join at once beside clients from other networks. |
| `relay-churn` | Clients open circuits and leave during a record, after a reset or during an answer. |
| `relay-shutdown` | The relay stops with 16 open circuits and starts again from the same files. |

The harness does not cover: the network card and its timestamps, a real
network, a shipping client, more than one host, slow readers and partial writes
(Q2), interruptions at any point with their receipts and settlements (Q3), or a VPN
session (Q4, Q5).

## Criteria for G3, strict constant rate

A host is *quiet* when its load average is at most half its CPU count and a
bare 5 ms timer misses no slot, with a 99th percentile interval of at most
6 ms. On any other host T1 and T2 stay undecided. They are never passed.
On Linux, `net.core.rmem_max` must have the value of the deployment guide. A run in
which the system grants the relay a smaller receive buffer gives no evidence.

| Id | Criterion |
|----|-----------|
| T1 schedule | On a clear link, each side sends a cell in 99.9 % to 100.1 % of the slots, and the 99th percentile interval is at most 6 ms. |
| T2 payload independence | The largest distance between the distributions of packet intervals of an idle and a saturated circuit exceeds the distance between two idle circuits by at most 0.02. The same holds for packet sizes, and for the number of packets without a cell, which carry only acknowledgements, for each packet with one. Each distribution has at least 100,000 samples. If two idle circuits differ by more than 0.05, the host decides nothing. |
| T3 delivery under faults | Every impaired link that can carry the rate keeps its circuit, and each byte arrives once and in order. This covers 5 % loss, bursts, 15 % loss of the cells that carry the acknowledgements, reordering, duplication, 30 ms of jitter, a 300 ms round trip, a 1,280-byte path and eight circuits at once. |
| T4 overload fails closed | A path that cannot carry the rate ends the circuit with `path_overloaded` within two loss windows. |
| T5 resource release | After repeated abandoned circuits, no task is left and resident memory has grown by at most 8 MiB plus 4 KiB for each circuit. |
| T6 shipping client | A released client implements strict mode, and T1 to T5 hold with it as the peer. **No such client exists.** |
| T7 real network | T1 to T4 hold between two hosts on separate networks, measured from a capture outside both hosts. **Not yet done.** |

The cost of a missed slot is visible to an observer. A late or blocked slot is
skipped, counted in `soranet_constant_rate_skipped_slots_total` and never made
up, because a burst would mark the moment. T1 therefore limits a leak and is
not only a performance target.

## Criteria for G1, G2 and G4, ordinary QUIC

| Id | Criterion |
|----|-----------|
| Q1 admission | The real accept loop, with puzzles and tickets at production cost, admits at least 99 % of honest clients while others flood it before authentication, and answers no attacker. Clients of one network share a bounded quota that does not depend on their number, and clients of other networks are not affected. |
| Q2 bounded resources | Memory, tasks, streams and queues stay within their configured limits under slow readers, partial writes and connection churn, and return to their starting level afterwards. |
| Q3 failure | Cancellation, reset, disconnection and shutdown at any point release every resource and never record a completed measurement, receipt or settlement for work that did not complete. |
| Q4 VPN session (G2) | The shipping helper, relay and backend carry a paid session through loss, reconnection and a relay restart, and settle each session exactly once within the documented undercharge bound. |
| Q5 privileged Linux (G2) | Q4 holds on Linux with a real TUN device, routes and DNS, and an interrupted setup leaves the host as it was. **Not yet done.** |
| Q6 real network | Q1 to Q4 hold between separate hosts. **Not yet done.** |

## What qualification does not show

Passing T1 to T7 supports one claim: an observer of one link cannot tell from
packet times and sizes whether a strict circuit carries payload. The observer
still learns that the circuit exists, its endpoints, when it starts and ends,
and each skipped slot. An observer of several links can compare those events.
Ordinary QUIC circuits hide neither the volume nor the timing of traffic.
