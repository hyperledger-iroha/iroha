# Receive-credit measurements

```sh
scripts/cargo_fast.sh --target-slot perf-agents --stable-local-metadata -- \
  bench -p iroha_p2p --features bench --bench receive_credit
```

The target reports absolute Criterion measurements of the first-release record
path. It does not retain a retired implementation or an A/B baseline.

- `receive_credit_control/request_roundtrip/4096` seals an empty Request,
  checks its header and verifies its authentication tag. The Request declares
  4 KiB of future Data. No I/O or credit reservation occurs.
- `receive_credit_control/check_data_header/4096` parses and validates the
  header of an already sealed Data record. The body stays sealed. Both control
  measurements report operations per second.
- `receive_credit_record/seal/B` measures canonical header encoding, allocation of the
  single wire buffer, one plaintext copy and ChaCha20-Poly1305 sealing. Plaintext
  sizes are 256 B, 4 KiB, 64 KiB, 256 KiB and 1 MiB. Keys and plaintext are prepared once.
- `receive_credit_record/open/B` authenticates and decrypts a complete record in place.
  Each iteration seals a fresh record outside the timed interval.
- `receive_credit_record/encode_and_seal/B` counts a vector of B application
  bytes, encodes its canonical Norito frame directly into the outbound record
  and seals that allocation in place. This includes the Data header and excludes
  the network round trip for the grant.
- `receive_credit_record/write_contiguous/B` and `write_4k/B`: advance the
  production partial-write/flush loop over a pre-sealed record, with a sink that
  accepts either the complete remaining buffer or at most 4 KiB per call. This
  isolates writer overhead and includes entering the current-thread executor.
  The sink counts accepted bytes and calls; it performs no socket syscalls, TLS
  encryption or memory copying. Sealing and sink setup are outside timing.
- `receive_credit_release/waiters/N`: drop a real count/byte reservation and
  observe N registered Tokio notifications, for N = 0, 1, 8 or 64. A saturated
  Lane count partition makes each reservation retry fail before release. Timed
  work includes lease refunds, the production conditional `notify_waiters`, wake
  callbacks, readiness polls and waiter cleanup. Registration, initial polls and
  allocation happen before timing. This measures notification work, not scheduler
  latency across OS threads.

Byte throughput uses the input size B, excluding framing and encryption overhead.
The writer fixture verifies canonical decryption and the exact write/flush counts;
the release fixture verifies that every registered waiter is woken once and that
the next sample can reserve the same capacity:

```sh
scripts/cargo_fast.sh --target-slot perf --stable-local-metadata --incremental -- \
  test -p iroha_p2p --lib --features bench benchmark::tests
```

Use `-- --test` for an untimed smoke run. Defaults are 30 samples, one-second
warm-up and two-second measurement. Retain Criterion confidence intervals and
record machine/compiler/profile and competing workloads with any published
numbers. These component timings do not establish whole-node or network release
readiness.

## Four-peer authenticated TLS goodput

```sh
cargo test --release -p iroha_p2p --features bench --test mod four_peer_tls_goodput -- --ignored --nocapture
```

Every run uses the same four benchmark-only node and transport identities.
The peers bind available loopback ports and establish six fresh authenticated
TLS connections. After two warm-up rounds,
each peer sends one 256 KiB TxGossip payload to every other peer per round.
The deterministic opaque template keeps the cipher and I/O workload at full
size even when public transaction compression is available.
Timing covers 32 rounds from the first actor post through receipt and
verification of the final payload at the subscriber. The receivers check the
authenticated sender, destination, round and contents of every message. A run
must deliver 384 messages (96 MiB) to print an elapsed time. Payload preparation,
handshakes and shutdown occur outside the timed interval. Divide 96 MiB by the
reported elapsed seconds for aggregate application goodput. For an A/B run,
use this same test, dependency versions and profile on both revisions and
alternate run order across pairs.

To compare record ciphers at one revision, build this test once with the default
`p2p-accel` feature and once with `--no-default-features`. Keep `--features bench`
on both commands. Build `-p iroha_p2p` alone for the portable run so another
workspace dependency cannot enable `iroha_crypto/p2p-accel`. Both builds use TLS
and the same ChaCha20-Poly1305 records. Report the median paired change alongside
the raw rates, and keep component timings separate from subscriber goodput.

The `four_peer_tls_streaming_goodput` test uses the same mesh and deliveries
with one round of prepared inputs (3 MiB) at a time. It sums the delivery
intervals for the 32 rounds. The original test prepares all 96 MiB before
timing. Use `four_peer_tls_sustained_goodput` to extend the streaming workload
to 512 rounds, verifying 6,144 messages. Divide 1,536 MiB by the reported
elapsed seconds for this workload. Run each workload separately.

To measure peak process memory on macOS, build with `--no-run` and
invoke the resulting test executable under `/usr/bin/time -l` with the test
name and `--ignored --nocapture`. Record both maximum resident set size and
peak memory footprint. These cover the complete four-peer process lifetime.

## WAN measurements

`four_peer_tls_wan` measures two workloads on the same six connections after
two warm-up rounds. A single batch sends one message per directed link. A
queued batch offers eight per link before draining the subscribers. Links can
interleave, but each sender must deliver its complete sequence in order.
The default payload is 64 KiB. The two phases deliver 12 and 96 messages per
batch respectively. Timing excludes application input preparation. Both
warm-up rounds exchange real requests and grants, so timed samples exercise
the established stream's compression policy. Cold starts can differ.
Two consecutive Low grant waits of at least 20 ms lower the minimum frame
size for compression to 4 KiB. Two isolated ordinary requests for equal-size
public gossip up to 512 KiB including framing qualify the next matching
request for a run of up to four messages. With Core limits and free receiver
capacity, the 64 KiB workload can renew every fourth single batch and the
256 KiB workload every second batch. Use a multiple of four for `--samples`
to cover whole runs. Measure renewals separately from posts spending
existing grants. Each renewal exchanges controls. Only frames up to 16 KiB
can reuse a raw allocation between isolated posts. The writer can reuse
one control buffer across renewals.
A length change, a heartbeat, a backlog or a smaller grant can interrupt
this pattern. Only a delayed stream can send an authenticated marker after
20 ms without another write following a 4–16 KiB run record. Include packet
count and link bytes when assessing its effect on loss recovery.
The sender uses level −7 from 128 KiB. From 64 KiB up to that threshold
it uses level −7 after two waits of at most 4 ms and 1 after two waits
of at least 20 ms. Otherwise it uses −3 for an immediate post and −7
for a queued successor prepared at flush. Negative levels use a 1,024-entry
match table with a six-byte minimum match setting below 128 KiB.
Compare both verified throughput and link bytes
when testing this trade-off. See
[public transaction gossip](../../../specs/p2p.md#public-transaction-gossip).

In the queued phase, up to four waiting Low requests above 16 KiB can share
a write when only Low requests are ready. If Low Data is also ready, the
request rank must win and the granted head and all grouped requests must
be at least 128 KiB. Consecutive equal-length posts can reuse both encoding buffers
after flush. From 64 KiB, a compressed Low post keeps the cleared raw
buffer through flush even when the next post has yet to arrive. An
already granted Low successor can reuse receive storage. From 64 KiB
canonical size with a matching funded successor, the reader rounds large
compressed allocations to 4 KiB to cover changes in compressed length.
The reader keeps its small control buffer across large Data reads and grant handoffs.
When no writer is scheduled, Low Data at or above 128 KiB can consume up
to eight ready body fragments per turn. Count authenticated requests,
transport writes and body read turns separately when comparing queued
and single-batch results.

The default `--workload transactions` fills each message with distinct
canonical signed asset transfers up to the gossip batch ceiling. Each has a
deterministic Ed25519 sender, recipient and timestamp. One template is reused
with a unique eight-byte delivery tag. A deterministic pseudorandom tail fills
any space left after the last complete frame. The CSV reports the count and
byte length of these frames **per message**. Its `workload_digest` covers
the template except the tag. The controller checks these three values across
every run before emitting each complete pair. The subscriber checks both the
authenticated connection and the declared sender. This synthetic public TxGossip
container measures peer transport. It excludes the core's routing arrays,
transaction validation and execution.

Use `--workload opaque` for the pseudorandom control. The repeating byte
sequence in `--workload pattern` represents a highly compressible extreme.
Use `--profiles capped` for 80 ms RTT and 20 Mbit/s without jitter or loss.
The `regional` profile adds jitter and loss at the same limits.

Build the release test executable with the command below. Preserve a separate
executable with a distinct filename for each implementation, using the same
harness and dependencies.

```sh
cargo test --locked --release -p iroha_p2p --features bench --test mod --no-run
python3 scripts/p2p_wan.py /path/to/before /path/to/after --pairs 4 --samples 3 --payload 262144 --profiles capped regional long >wan.csv
python3 scripts/p2p_wan.py /path/to/before /path/to/after --pairs 4 --samples 3 --payload 262144 --profiles capped regional --workload opaque >opaque.csv
python3 scripts/p2p_wan.py /path/to/before /path/to/after --pairs 6 --samples 2 --payload 262144 --profiles regional --limits core --summary >core.csv
python3 scripts/p2p_wan.py /path/to/before /path/to/after --pairs 8 --samples 60 --payload 4096 --profiles loopback >local.csv
python3 scripts/p2p_wan.py /path/to/before /path/to/after --profiles long --pairs 12 --samples 32 --payload 4096 --single-only --summary >tail.csv
```

The controller runs unprivileged. It starts a relay using `sudo -n` in Linux
with Python 3.12+, iproute2, ethtool and kernel netem support. On macOS add
`--lima NAME` for a running Linux guest with loopback port forwarding. Only the
relay changes network settings, in a fresh network namespace destroyed on exit.
Each end of each Linux TCP pair has a distinct seeded netem queue. The guest
loopback uses MTU 1500 with TSO, GSO and GRO disabled. The relay also sets
and verifies `gso_max_segs 1` before opening its TCP connections. This keeps
one loss decision from covering multiple TCP segments. The relay forwards opaque TLS
bytes between local sockets and the shaped TCP connections. This exercises
real kernel packet drops and retransmissions inside the relay. The additional
socket buffers, host load and VM forwarding affect timings.

See `PROFILES` in the script for one-way delay, uniform jitter, loss percentage
and Mbit/s per direction. Select a subset with `--profiles delay regional long`
or vary message size with `--payload 262144`. Each pair uses the same seeds in
alternating executable order. Timing affects segmentation, so drop locations
can differ. Use `bytes * 1e9 / elapsed_ns` for aggregate bytes per second. The
probe RTT and kernel counters cover an entire mesh, including calibration,
handshakes and warm-up. They repeat on every row for that mesh. Count them once
per binary, profile, seed, limits, workload and payload size. `link_bytes` counts
transmitted bytes across the twelve shaped queues, including TCP headers,
ACKs and retransmissions. `bytes` counts verified application data.
The observed loss fraction is `drops / (packets + drops)`. Compare it with
the requested loss over many packets. Kernel `ip_requests` is sampled after
the queues in the private namespace. The controller rejects a count below
`packets + drops`, which can indicate aggregation. In-flight packets can
make the IP count higher. `tcp_timeouts` and `tcp_loss_probes` come from
`TcpExt`. TCP can retransmit even with zero queue drops. These totals cannot
identify which batch stalled. To measure run-to-run variability, compare two
distinctly named copies of the same binary under identical conditions.
The `loopback` profile runs the native test directly without the relay or
guest. Probe and kernel counters are blank. Seeds label pairs only. The
default profile list includes only shaped links.

Use `--summary` with two executables in baseline, candidate order. It writes
aggregate verified MiB/s, relative change and pair wins to stderr, leaving
the CSV on stdout. For shaped links it also reports median probe RTT, total
traffic, observed loss and TCP recovery counters, counting each mesh once across both
phases. Each rate divides all delivered bytes by all elapsed time
for that profile and phase. With at least two pairs, the 95% interval uses
the 2.5th and 97.5th percentiles of 10,000 paired bootstrap draws (seed 2103).
Each draw samples whole mesh pairs with replacement, preserving all batches
within each mesh. Treat intervals from a few pairs as descriptive. Increase
`--pairs` for independent meshes and `--samples` for longer runs on each mesh.

`--single-only` retains both warm-ups and skips the queued phase. Build
both executables with the same test harness. The latency summary reports
the median and maximum of all batches in each phase, the inclusive p95
from 20 batches and the inclusive p99 from 100. Each batch waits for the
last verified delivery across the mesh. These percentiles describe batch
completion times. They cannot identify a particular packet or estimate
the latency of a typical individual message.

The default `--limits tight` fixture sets the Low frame cap to 512 KiB, with 36 MiB of
Low class capacity and four possible sources. The receiver's 9 MiB share
can admit all eight 256 KiB messages with their envelopes when the physical
reservations are available. Use `--limits core` to apply the Core frame,
queue and connection limits, including the 17 MiB gossip cap and 97 possible
sources. The single maximum frame allowance already covers this workload at
Core defaults. Both cases run four live peers with test identities and a
60-second idle timeout. The CSV records the verified limits for every row.

To check whether the credit limit affects a burst, compare `delay`, `jitter`
and `loss` at 100 Mbit/s, then `capped` and `regional` at 20 Mbit/s. At 80 ms
RTT the bandwidth-delay products per direction are 1,000,000 and 200,000
bytes respectively. A single 256 KiB frame is smaller than the former and
larger than the latter. Use opaque data to keep the wire size close to the
charged size. Compare the two binaries within each profile and repeat with
fresh seeds. TCP congestion control, buffering and grant timing also affect
delivery. The bandwidth-delay product alone cannot predict throughput.
