# P2P admission, queues and metrics

## Mandatory first-release records

After the identity handshake, `NetworkBase` selects a provisional connection
using the complete identity-authenticated session hash. Only connection ids
already reserved by its listener or dialer can enter this bounded owner. Both
endpoints prefer the same full hash; local direction, compact-prefix ties and
relay roles do not define another arbitration policy. Exact configured outbound
hub identity proof remains independent of the selected transport.

The selected connection receives a non-cloneable reader permit before
`Pool::bind`. A replacement cancels its predecessor and waits for actual I/O and
source-ledger destruction. It does not wait for old delivered work: those guards
retain the same strong PeerId partitions and exact byte/count reservations.
Pending replacements never hold another reader. Stale Connected/Terminated
notices cannot publish or retire a different connection generation. The physical
release channel is independent of the service mailbox and dispatch-worker drain.
The permit closes its individual release channel before waking the actor.
One shared notification can cover several closes. The actor checks the
individual channels in connection order, carrying any remaining work across
service budgets. Admission still checks the candidate's identity directly.

Identity, permission wait, `peer/receive_credit/negotiation.rs` geometry exchange
and the Connected handoff share the original authentication deadline. Geometry
uses canonical `GeometryOfferV1` records.
Each offer binds six semantic class ordinals, counts, byte partitions, native
frame maxima, Norito writer flags, the eight-record credit window, the
public transaction zstd size range, the 512 KiB per-record limit for a
gossip run and the maximum run length of four records.
The pool identity commits to the receiver's per-class unspent grant limits
and per-source advance ceiling. The window and the gossip bounds must
agree before registration. Both independently valid offers are
bound into directional authority; outgoing maxima use their per-class minima.
Different valid geometries can connect. Missing classes, malformed layouts and
unfunded protected maxima fail before application registration. Listener diagnostics
separate Authenticated, PeerEnded and DeadlineElapsed. A completion/early-end
timestamp is captured at the peer boundary, so delayed listener polling cannot
turn an earlier close into a timeout; equality with the deadline is expired. Shipping QUIC
is rejected by `validate_shipping_quic_policy`; it is not an alternate stream.

`RecordHeaderV1` has version, kind, class, binding, sequence, canonical plaintext
size and `zstd_len: u32` in that order. The Compact layout has seven one-byte
length prefixes for fields of 1, 1, 1, 32, 8, 8 and 4 bytes. The fixed frame
writer fills the transport prefix directly. The reader validates the Norito
envelope, checksum and every field length before reading any values. The
derived codec is the byte-for-byte oracle in tests.
Kind codes 0 through 9 are Request, Grant, Data, Ping, Pong, RequestRun,
GrantPair, Return, Tail and GrantRun respectively. A bounded length prefix precedes
one canonical Norito header, authenticated verbatim as AEAD associated data.
Data represents exactly one canonical peer/relay message. Control carries an
empty authenticated body. Directional authority binds network, complete connected
PeerIds, session key identity, transport binding and geometry. Application
class and Topic are separate owners:

| Class | Payload family | Scheduling resource |
| --- | --- | --- |
| Safety | consensus safety messages (`ConsensusSafety` topic) | protected high |
| Lane | ordinary consensus control (`Consensus` topic) | high |
| Payload | consensus bodies and chunks (`ConsensusPayload`/`ConsensusChunk`) | high |
| Control | application control/proxy messages | high |
| BlockSync | ordinary block synchronization | low |
| Low | remaining gossip/health/application traffic | low |

The class is a function of the Topic. Existing Topic caps remain authoritative and
are the class maxima: Safety and Control use the control cap, Lane the consensus cap,
Payload and BlockSync the block-sync cap, Low the largest remaining low cap. Reader
admission requires declared, bounded raw and fully decoded classes to agree.
Payload owners implement `ClassifyTopic`. The blanket `ClassifyAdmission`
implementation derives the grant class from that topic. The reader checks
the inner frame layout and padding before calling the raw classifier once,
then applies the exact topic cap before selecting decode limits. After the
checksum and typed decode, the decoded topic must match the raw topic even
when two topics share a class.
The connected-peer authentication does not replace relay-origin or consensus
signature/authority validation by the existing consumers.

## Exact retained owners

A Request obtains a receiver-issued Grant only after its source, scratch,
dispatch byte and count reservations exist. A matching plaintext Data header
transfers that exact reservation to the unique reader solely to allocate the
bounded ciphertext. AEAD, canonical decode and semantic agreement precede
application delivery. Failed tags fence the reader; they cannot release an
unspent grant early. Every transferred guard remains with subscriber and final
consumer work, including retained gossip and supervised proxy work.

The sender moves each payload with one admission lease through refusal,
flush or cancellation. Synchronous limits on post bytes, writer bytes,
source counts and receive class bytes use checked atomic reservations.
Splitting a group transfers the charge without making capacity available.
Physical byte pools retain their waiter queues and safety reserves. A grant
release wakes blocked readers only after returning its count and byte charges.

Each direction admits up to eight outstanding Requests per semantic class.
Sequence numbers start at one, increase without gaps and stop before `u64::MAX`.
At peer admission the sender counts the canonical payload once. For ordinary
relay posts and retries it counts the application field and computes the
envelope size from the validated key lengths, target variant and actual
signature length after hop signing. Nested or metered encoding counts every
field through Norito. The post queue charge includes the outer envelope.
The sender keeps the inner frame length with the post. The stream checks
that length against the negotiated and topic limits, then checks the actual
encoded length before sealing.
The sender may send the following Requests while waiting for the first
Grant. The window includes the Data record being
flushed. Only the head can occupy the class's encoded writer partition. The
other posts keep their original admission leases. The sender encodes the head
directly behind the Data header and nonce slot in the final record buffer.
An exact authenticated Grant permits in-place sealing. Successful flush
acknowledges that post. An already queued successor in the same class with
the same canonical length can then reuse the cleared allocation and writer
charge. An isolated public gossip run of frames up to 16 KiB can also
reuse one raw allocation while it holds an authenticated successor grant.
For compressed public gossip of at least 64 KiB, the same grant can
instead keep one cleared wire buffer with capacity at most 64 KiB.
Each post gets its own header, nonce and tag. Otherwise the writer releases
both storage and charge before another encoding.

The receiver grants a contiguous prefix in FIFO order. Each grant charges
the canonical plaintext size plus the envelope allowance `E`. For a class
with maximum plaintext `M`, the sum of unspent charges per stream is bounded
by `M + E` for all high classes and BlockSync. For ordinary Low it is bounded
by `max(M + E, floor(B / N))`, where `B` is the smallest Low class share of
the source, scratch and dispatch byte pools and `N` is the configured source
limit. Using the configured limit keeps the window stable as peers connect
and disconnect. A maximum frame still fits an empty window. A roomy Low
partition can admit several large frames without serializing their grants.

Every grant still needs all physical reservations and a count slot. A
smaller request cannot bypass a blocked predecessor. Only the exact head
Data header advances the sequence. It transfers the reservations to the
reader. An authenticated handback can release an unused successor without
advancing the sequence. Source and dispatch leases on delivered messages
survive through final consumption.
Duplicate, skipped, mismatched and excess records fail the stream. All
participants implement the same first-release window, geometry offer and
record header.

## Public transaction gossip

Zero `zstd_len` selects the raw body. A nonzero value is valid only on Low
Data for public `TxGossip`. For canonical frame length `L` from 4 KiB through
1 MiB inclusive, it specifies exactly one ordinary, dictionary-free zstd frame
of at most `floor(7L/8)` bytes before encryption. Its content size must equal
`L`. Concatenation, trailing data and skippable frames are invalid. Each
message is independent. Restricted gossip, DA proposals, consensus traffic,
Connect and proxy traffic stay raw.

The sender starts each stream with a 16 KiB minimum. At 128 KiB and above,
it uses zstd level −7 regardless of the timing hint. This reduces synchronous
compression and expansion work when local scheduling delays inflate grant
waits. It can increase wire bytes on bandwidth-limited links.
It times one Low Request from scheduling until its exact authenticated
Grant. The next Request scheduled after the measured Grant starts a new
sample, even when older messages are still queued. Overlapping Requests
cannot count the same wait twice. Scheduling and admission delay contribute
to the interval. It guides compression and idle tail markers on this stream.

| Consecutive Low grant waits on this stream | Minimum frame | zstd level |
|---|---:|---|
| Two of at least 20 ms | 4 KiB | −7 from 128 KiB, otherwise 1 |
| All other cases | 16 KiB | −7 from 64 KiB, otherwise 1 |

A single grant wait below 20 ms restores the default. At negative levels
the sender uses a 1,024-entry match table to limit setup work for each
independent frame. Below 128 KiB it sets the zstd minimum match parameter
to six bytes at these levels. Immediate and queued posts use the same
setting. Faster compression on medium frames can increase wire bytes.
The hint does not estimate available bandwidth. No extra probe is sent.
The receiver checks the entire negotiated range independently.

The sender samples four 1 KiB regions of the canonical frame. A 256-slot
zero-initialized table counts repeats of 32-bit words in order. The sender
checks the count every eight words. Since the count only increases, the
threshold stays at 32 matches for a compression attempt. A failed estimate
or insufficient savings leaves the original bytes intact.
Every receiver checks the actual bound independently.

The Request, Grant, charged-byte window, Topic cap and all retention leases
use `L`. Only the authenticated Data header declares a shorter body. The
reader checks its extent against the exact head grant before reading the
ciphertext. It verifies the tag before expansion, checks the public gossip
cap and expands into the grant's aligned scratch. When the allocation is
already aligned and exactly `L` bytes, the decoder initializes it directly.
Otherwise the decoder receives an aligned slice of exactly `L` bytes.
After successful decoding the next real Low request on this stream can
take the cleared allocation only if it already holds a grant for the same
`L`. Each grant releases its own scratch charge before delivery.
The raw and decoded Topic must both be public `TxGossip`. Inner Norito frames
and signatures are unchanged.

The sender keeps the raw record intact while compressing into the body slot
of a second record. The writer reserves prefix space first and encodes
the fixed header once, after selecting the raw or compressed body.
The second allocation, including its header, nonce and
tag, fits in `L` bytes within the existing two-body charge. On success that
allocation becomes the record for sealing. The writer keeps the cleared
canonical buffer under the same charge when the next Low post has equal
length. From 64 KiB it also keeps the buffer through this flush if the
next post has yet to arrive. Only a successful flush with a matching
successor transfers both allocations. With no queued successor the writer releases
the canonical buffer at flush. A funded advance may retain the smaller
wire buffer as described below.

Each worker thread can reuse native workspace for one encoder of up to
640 KiB and one decoder of up to 128 KiB. Each call runs synchronously and
encodes or decodes an independent frame. Only a successful call followed by
a full session and parameter reset returns a context to the thread. Larger
contexts and failed calls release their workspace. No message buffer, grant
or dictionary travels with a cached context.

### Credit for a run of isolated messages

After two isolated ordinary requests for public `TxGossip` of the same
canonical length `L ≤ 512 KiB`, the sender may request credit for the next
matching post and up to three successors. This rule keeps renewal points
independent of grant timing. A run request and its advances do not add
to the count. A Low backlog, a change of length, an ineligible Low post
or a new local heartbeat resets it.

An isolated post has no other Low post queued or flushing. A backlog that
forms before scheduling restores an ordinary Request. No message waits for
a partner. A cold stream starts with ordinary requests.

RequestRun names sequence `s` and length `L` and requires at least two
usable sequence numbers. The receiver checks the public gossip cap first.
Grant, GrantPair and GrantRun authorize one, two and four consecutive
records respectively, starting at `s`, all of length `L` and all strictly
below `u64::MAX`. Only a matching RequestRun permits multiple grants.
Every granted Data record must decode as public `TxGossip`, even after
an ordinary Grant in response to RequestRun.

The receiver funds `s` first. Only a sole Low request can grow into a group
of four or a pair. For a full run the receiver acquires all three optional
Low source permits together and splits them into independently releasable
permits. It reserves the three equal charges together in each count,
class, frame, scratch and dispatch budget. It splits those charges into
independently releasable leases before publishing the grant. If the group
cannot be funded, it returns all partial charges before trying a single
successor. The original head stays funded throughout. The entire grant
must fit the existing window. For `k` records the optional charge satisfies
`(k − 1)(L + E) ≤ floor((B − (M + E)) / N)`. This keeps one maximum frame
of Low byte capacity outside the advances across all sources. The receiver
never waits for optional capacity. For example, with 52 MiB of Low capacity,
a 17 MiB maximum and 97 sources, the per-source allowance for advances
is about 369 KiB. This can cover three 64 KiB successors or one 256 KiB
successor. A 384 KiB request can receive only a single grant.

An isolated, matching successor may send Data directly. An actual Low
request for an advanced sequence relinquishes all advances starting there,
even while the grant is in flight or when the lengths match. Before a
local Ping the sender returns any unused suffix with an exact Return naming
its first sequence and length. Both operations commit the preceding records
to FIFO delivery. A later request or Return cannot move the boundary back.
Credit never expires by time. Closing the stream releases unspent grants
and leaves delivered owners intact.

After flushing an isolated raw record of at most 16 KiB, the sender may
keep its cleared buffer under the existing Low writer charge while the
next grant remains available. Only an exact public gossip successor can
reuse it. A mismatched Low post releases the buffer and charge before
preparing its record.
Returning the advance, spending the last grant or closing the stream ends
this reuse. The same rules apply to a compressed record whose canonical
length is at least 64 KiB and whose wire buffer capacity is at most 64 KiB.
Only that cleared wire buffer remains under the writer charge. The writer
releases all other storage and its charge at an isolated flush without
an eligible buffer and a matching advance.

### Idle tail marker

On a delayed stream, after flushing a GrantPair or GrantRun Data record
of 4 to 16 KiB inclusive, a sender with no backlog may send one empty
authenticated Tail after 20 ms of write inactivity. A new post or scheduled write
cancels a pending marker. Data delivery and flush acknowledgement never
wait for the timer. This gives TCP a later segment that can expose a
missing final segment on a quiet connection. It also costs an extra record
and can increase packet count.

The marker is valid only as the very next record in that direction.
Its binding, Low class, sequence and canonical length must match the
preceding eligible Data. It carries no compressed bytes, grants no credit,
advances no sequence, elicits no reply and provides no liveness evidence.
A duplicate, an unsolicited marker or a marker after a single Grant fails.

## Record processing and scheduling

The inner record cipher is AES-256-GCM. Every peer of a network must use it:
there is no cipher negotiation, and a peer with another cipher fails
authentication at its first encrypted frame. The default `p2p-accel` feature
uses AWS-LC, sharing one immutable cipher context across handles to a session.
The provider selects its CPU kernel locally. The portable RustCrypto path uses
the same 12-byte nonce, associated data and 16-byte tag. Both paths draw a fresh
nonce when sealing and reject failed authentication before decoding. The feature
changes neither the bytes negotiated by peers nor the requirement for TLS.

Both ends of a session seal under one key with random nonces. NIST SP 800-38D
allows 2^32 such seals per AES-GCM key, so each end seals at most 2^31 records,
counted across all handles to the session. The next seal fails and closes the
connection. A new connection negotiates a new key.

The reader requests the four-byte prefix and fixed-width header together,
checking the declared width as soon as the prefix is complete. It reserves
space for the sealed body and its alignment padding only after matching the
Data header to its grant. Reads resume at the last completed offset and stop
at the current record boundary. With no unspent grant, only a control
record is valid. An ordinary read can then include the fixed nonce and tag
in the header buffer, completing a buffered control in one read. A partial
suffix counts as the first body fragment. A request-only probe or a read
with an outstanding grant still stops at the header before reading the
body. The reader consumes up to four ready body fragments per turn.
Only when there is no scheduled writer can a Low Data record with a
canonical length of at least 128 KiB use up to eight ready fragments.
After the first fragment, a pending read immediately returns control to the
scheduler. The parser retains at most 16 KiB of body storage between records.
While a grant funds a larger body, the parser can set aside its cleared
control buffer of at most 64 bytes. It restores that buffer when the
larger allocation is released or transferred to the next grant.
After successful authentication and decoding, a larger cleared buffer can
pass to the next real Low request only if it already holds an equal-length
grant. The reader checks the new wire extent and alignment before reuse.
It drops an undersized buffer before allocating a replacement. For compressed
bodies above the retention limit the reader normally rounds allocations
up to a multiple of 1 KiB. For canonical sizes of at least 64 KiB with a
matching real successor already granted, it rounds to 4 KiB instead.
Even with a fixed compression level, equal-size inputs can have different
compressed extents.
The required compression savings cover this space within the original
grant. Neither the read limit nor the grant charge changes.

When both halves are ready, the stream alternates read and write turns.
A blocked half lets the other proceed immediately. The writer marks ready
positions in the weighted schedule from the ends of each FIFO and the
pending controls. It starts at the current cursor. A blocked grant pass
never retries a class in the same turn. Queued eligible posts keep priority
up to the post burst limit. The peer checks nonempty eligible FIFOs in
weighted order and polls the selected FIFO directly. With none queued,
it can take a ready I/O step immediately. Before parking it polls all
eligible FIFOs so a concurrent post can wake it.

When only ordinary Low Requests are ready, the writer can send up to four
consecutive requests for canonical frames above 16 KiB in one write and
flush. If Low Data is also ready and a Request wins its turn, the writer
can group requests only when the granted head and every grouped request
are at least 128 KiB. Otherwise it sends just the winning request before
serving Data. A competing class or control disables grouping. The group fits one fixed control
cell and never waits for more posts. The writer seals the group directly
into one allocation. Each Request keeps its own framing,
sequence, nonce, tag and grant. A partial write resumes at the byte offset
within the group. Only a subsequent Data flush acknowledges a post.

The first Low request gets a normal grant turn. With a Low backlog and no
scheduled writer, the reader can authenticate up to four consecutive
ordinary Low requests for canonical frames of at least 64 KiB in one turn.
It never waits for another request. A partial record resumes normally.
For a different record the reader keeps the header and leaves the body and
any Data reservation for the next read turn.

When only grants are ready and no other class has a pending request, the
writer can send up to four such Low grants in one fixed control cell.
After the first grant, three equally sized eligible requests can reserve
their combined capacity in one pass. The ledger splits that capacity into
three independently released charges. If the group cannot be funded, it
immediately retries in FIFO order, one request at a time. Every grant has
its own reservation, sequence, header, nonce and tag.
The first ineligible or unfunded request ends the
group and the writer sends the funded prefix immediately. These requests
do not authorize any speculative advance.

The reader sends admitted messages directly to the network actor while the
class queue has space. On the first full queue it starts a FIFO worker for
that class and directs its later messages through the same worker for the rest
of the connection. Other classes can continue independently. Teardown joins
the workers before closing the connection's delivery producer fence.
The producer's closed bit and outstanding delivery count share one atomic
state. Completion wakes waiters only when the producer has closed and
all deliveries have been released, in either order.

For a direct Low post the actor moves the destination key into the
frame and looks up the connected hop by reference. Deferral and relay
fallback retain their own routing keys when needed.

The actor can process up to 32 consecutive ready Low messages between
explicit yields, capped by the peer post queue capacity. It still checks
shutdown, drains priority queues and runs the fair selection for each
message. A broadcast or higher-priority drain ends the run. Parking in the
select also starts a fresh count, so a prior burst cannot force a yield in
the middle of a later one. Control and shutdown waits stay registered
across unrelated turns. The actor reaps completed outbound task handles
on the 50 ms retry tick and before the handle vector would grow. Service
messages still process connection termination immediately. A retry tick
with no pending work, finished task or closed subscriber leaves the actor
waiting for input without refreshing unchanged membership or yielding.
The tick keeps its original cadence.

The actor reuses the authenticated source encoding and process-local reply
source key for deliveries on the same connection. Each delivery still binds
its semantic target, exact connection and unique ordinal independently.
When the authenticated endpoint already has the origin's identity and
current address, it remains the delivery peer and the reply route takes
ownership of the decoded origin key. The delivery binding checks direct
targets against the immutable peer of the exact minting tenure. Only a
distinct relay origin needs a separate key in the binding.
Receive grants share the authenticated
hop identity with the connection. Deliveries retain that identity even when
the semantic origin differs or the connection has closed.
Direct routes compute the delivery digest on first use from the immutable
values captured at delivery. Relayed targets use their own encoding and
are hashed at delivery. Reconnecting creates a fresh cache.

All transport controls, including run grants, returns and Tail, use fixed,
independently precharged cells. The writer can reuse one cleared control
buffer after a successful flush. Scheduled writes share the reader's fixed
Norito header layout. Each control is independently encoded and sealed.
Remote Ping requests retain a two-token
burst and one-token refill per half idle interval. An exact authenticated Pong
retires the sole outstanding local probe without spending remote Ping credit.
Unknown, duplicate and substituted Pongs fail. Grant/control progress never waits
on a data credit it must release. One bounded record scheduler gives each high
class two ranks and each low class one rank. Each scheduling pass tries a blocked
class at most once. When grants are the only ready action, the stream
registers for a capacity release before attempting the reservation. A
release during a blocked pass remains observable on the first poll.
A successful grant ends the wait before grouping or sealing. If another
write is ready, the stream can always schedule work and will check
capacity again after the write completes.
Each source and class keeps FIFO order.
This removes application-backpressure blockage on an honest ordered stream. It
cannot bypass earlier bytes that the sender/network never delivers.

Let `H`/`L` be configured high/low byte budgets, `P` the existing per-PeerId
progress reserve and `N` the admitted connection/source bound. Each owner keeps
its existing physical ceiling. High class sublimits partition `H`, and
BlockSync/other Low partition `L`. Private `P` first funds all three physical
allocations for the full Safety maximum plus fixed control cells, then
deterministically divides the residual. Shared class/scratch
saturation does not spend another admitted PeerId's private protected reserve.
Startup rejects insufficient geometry; no extra pool is created to make it fit.
Large ordinary bodies have no claim to a full private protected maximum.

Unspent grants, partial reads, delivered guards and pending writer ACKs retain
strong PeerId ownership. Reconnect reuses that owner; closing a tenure reclaims
only its unspent grants after I/O closes. Old delivered work keeps its original
reservations until physical consumption. Outbound posts likewise reserve
semantic `H`/`L`/`P` bytes before joining a peer FIFO and keep them through flush.

The network actor has four protected classes: Safety, Lane, Payload and BlockSync.
The actor class derives from the actual payload, never caller priority. For each
of `T = 2N` authorized target slots, every class retains 65 FIFO metadata ranks
(260 total). Source and waiter capacities derive from that same class inventory.
Each source may retain up to eight small frames within its existing single-frame
byte cap; the item window never increases that byte cap. A full byte allowance or
item window returns the original ranked ticket until physical ownership releases.
The independent safety and low owners are unchanged.

Physical inbound and daemon subscriber queues partition their existing count
budgets across the semantic classes. Default high count is 8192, low count
32768, post count 2048, and subscriber count 8192. Default byte budgets are
128 MiB high and 64 MiB low. Validated nonzero partitions and checked
arithmetic are mandatory. These are retained-owner bounds,
not measured process RSS; kernel/TLS state, fixed parser storage and application
execution graphs have separate owners and qualification obligations.

TODO: qualify the composed actor/post/record/subscriber/final-consumer path with
native P2P and Core controls and fresh networks. Uncompiled fixtures and source
geometry proofs are not throughput, memory or adversarial-liveness measurements.

### Low-Priority Rate Limiting ([network] settings)

- `low_priority_rate_per_sec` (optional; msgs/sec)
  - Enables per-peer token-bucket for Low-priority traffic (gossip/sync) on both ingress and egress. When unset, disabled.
- `low_priority_burst` (optional; msgs)
  - Bucket burst capacity; defaults to `low_priority_rate_per_sec` when unset.

When enabled, inbound Low-priority frames are dropped before relay dispatch (tx gossip, peer/trust gossip, health/time), and outbound Low-priority posts/broadcast deliveries are throttled per peer. Fixed transport Request/Grant records use their separately precharged cells; they are not application Low traffic. Remote Ping requests have the explicit two-token rate limit; exact correlated Pongs retire locally owned probes. High-priority consensus/control traffic is otherwise unaffected.

### DNS Hostname Refresh ([network] setting)

If your `P2P_PUBLIC_ADDRESS` is a hostname, you can optionally refresh connections on an interval to pick up IP changes:

- `dns_refresh_interval_ms` (optional; disabled if unset)
  - When set, the peer will periodically disconnect and re‑dial hostname‑based peers so the OS resolver can re‑resolve the host name.
  - Recommended values: 300000–600000 (5–10 minutes) depending on your DNS TTL and operational needs.

### P2P Telemetry Metrics

The following gauges are exposed via Prometheus when telemetry is enabled:

- `p2p_dropped_posts`: number of post messages dropped due to a full bounded queue (monotonic).
- `p2p_dropped_broadcasts`: number of broadcast messages dropped due to a full bounded queue (monotonic).
- `p2p_subscriber_queue_full_total`: number of inbound messages dropped because subscriber queues were full.
- `p2p_subscriber_queue_full_by_topic_total{topic="ConsensusSafety|Consensus|ConsensusChunk|Control|BlockSync|TxGossip|PeerGossip|Health|Other"}`: per-topic subscriber-queue drops.
- `p2p_subscriber_unrouted_total`: number of inbound messages dropped because no subscriber matches the topic.
- `p2p_subscriber_unrouted_by_topic_total{topic="ConsensusSafety|Consensus|ConsensusChunk|Control|BlockSync|TxGossip|PeerGossip|Health|Other"}`: per-topic unrouted inbound drops.
- `p2p_queue_depth{priority="Safety|Progress|High|Low"}`: bounded network actor queue depth by scheduling lane.
- `p2p_queue_dropped_total{priority="High|Low",kind="Post|Broadcast"}`: bounded network actor queue drops by priority/kind.
- `p2p_handshake_failures`: number of P2P handshake failures (timeouts, signature/verification errors).
- `soranet_pow_revocation_store_total{reason}`: count of SoraNet PoW revocation-store failures
  (for example, a poisoned store lock, exhausted capacity, or an unwritable snapshot). Alert when
  this rises; the corresponding handshake fails closed and replay protection is never downgraded
  to an in-memory-only fallback.
- `p2p_low_post_throttled_total`: number of Low-priority post messages throttled by per-peer token-buckets.
- `p2p_low_broadcast_throttled_total`: number of Low-priority broadcast deliveries throttled by per-peer token-buckets.
- `p2p_post_overflow_total`: number of per-peer post channel overflows (bounded per-topic channels).
- `p2p_dns_refresh_total`: number of DNS interval-based refresh cycles performed.
- `p2p_dns_ttl_refresh_total`: number of DNS TTL-based refresh cycles performed.
- `p2p_dns_resolution_fail_total`: number of DNS resolution/connection failures for hostname peers.
- `p2p_dns_reconnect_success_total`: number of reconnect successes after refresh cycles.
- `p2p_backoff_scheduled_total`: number of per-address connect backoffs scheduled.
- `p2p_accept_throttled_total`: number of incoming connections rejected by per-IP throttle.
- `p2p_accept_bucket_evictions_total`: number of accept bucket evictions (idle timeout or cap).
- `p2p_accept_buckets_current`: current number of active accept buckets (prefix + per-IP).
- `p2p_accept_prefix_cache_total{result="hit|miss"}`: prefix bucket cache utilisation.
- `p2p_accept_throttle_decisions_total{scope="prefix|ip",decision="allowed|throttled"}`: accept throttle outcomes split by prefix vs per-IP buckets.
- `p2p_incoming_cap_reject_total`: number of incoming connections rejected due to `max_incoming`.
- `p2p_total_cap_reject_total`: number of connections rejected due to `max_total_connections`.
- `p2p_preauth_source_cap_reject_total`: number of accepted unauthenticated TCP or
  address-validated QUIC transports rejected by `preauth_max_connections_per_ip`.
- `p2p_scion_inbound_total`: accepted inbound SCION P2P connections (reserved for future inbound listener support).
- `p2p_scion_outbound_total`: successful outbound SCION-guided P2P connections.

These metrics help identify saturation scenarios and networking issues. Drop counters remain at zero as long as queues keep up with traffic.

Example `/metrics` snippet (Prometheus):

```
# HELP p2p_dropped_posts Number of p2p post messages dropped due to backpressure
# TYPE p2p_dropped_posts gauge
p2p_dropped_posts 0

# HELP p2p_dropped_broadcasts Number of p2p broadcast messages dropped due to backpressure
# TYPE p2p_dropped_broadcasts gauge
p2p_dropped_broadcasts 12

# HELP p2p_subscriber_queue_full_total Number of inbound messages dropped because subscriber queues were full
# TYPE p2p_subscriber_queue_full_total gauge
p2p_subscriber_queue_full_total 3

# HELP p2p_subscriber_queue_full_by_topic_total Per-topic inbound drops caused by full subscriber queues
# TYPE p2p_subscriber_queue_full_by_topic_total gauge
p2p_subscriber_queue_full_by_topic_total{topic="Consensus"} 2

# HELP p2p_subscriber_unrouted_total Number of inbound messages dropped because no subscriber matches the topic
# TYPE p2p_subscriber_unrouted_total gauge
p2p_subscriber_unrouted_total 7

# HELP p2p_subscriber_unrouted_by_topic_total Per-topic inbound drops caused by no matching subscriber
# TYPE p2p_subscriber_unrouted_by_topic_total gauge
p2p_subscriber_unrouted_by_topic_total{topic="Consensus"} 1

# HELP p2p_handshake_failures Number of p2p handshake failures
# TYPE p2p_handshake_failures gauge
p2p_handshake_failures 1

# HELP p2p_dns_refresh_total Number of DNS interval-based refresh cycles performed
# TYPE p2p_dns_refresh_total gauge
p2p_dns_refresh_total 3

# HELP p2p_dns_ttl_refresh_total Number of DNS TTL-based refresh cycles performed
# TYPE p2p_dns_ttl_refresh_total gauge
p2p_dns_ttl_refresh_total 7

# HELP p2p_dns_resolution_fail_total Number of DNS resolution/connection failures for hostname peers
# TYPE p2p_dns_resolution_fail_total gauge
p2p_dns_resolution_fail_total 2

# HELP p2p_dns_reconnect_success_total Number of DNS reconnect successes after refresh cycles
# TYPE p2p_dns_reconnect_success_total gauge
p2p_dns_reconnect_success_total 5

# HELP p2p_backoff_scheduled_total Number of per-address connect backoffs scheduled
# TYPE p2p_backoff_scheduled_total gauge
p2p_backoff_scheduled_total 1

# HELP p2p_accept_throttled_total Number of inbound accepts rejected by per-IP throttle
# TYPE p2p_accept_throttled_total gauge
p2p_accept_throttled_total 0

# HELP p2p_accept_bucket_evictions_total Number of accept throttle bucket evictions (idle or cap)
# TYPE p2p_accept_bucket_evictions_total gauge
p2p_accept_bucket_evictions_total 0

# HELP p2p_accept_buckets_current Current number of active accept throttle buckets (prefix + per-IP)
# TYPE p2p_accept_buckets_current gauge
p2p_accept_buckets_current 0

# HELP p2p_accept_prefix_cache_total Prefix bucket cache hits/misses for accept throttle (label `result` = hit|miss)
# TYPE p2p_accept_prefix_cache_total gauge
p2p_accept_prefix_cache_total{result="hit"} 0
p2p_accept_prefix_cache_total{result="miss"} 4

# HELP p2p_incoming_cap_reject_total Number of inbound accepts rejected by incoming cap
# TYPE p2p_incoming_cap_reject_total gauge
p2p_incoming_cap_reject_total 0

# HELP p2p_total_cap_reject_total Number of connections rejected by total cap
# TYPE p2p_total_cap_reject_total gauge
p2p_total_cap_reject_total 0

# HELP p2p_preauth_source_cap_reject_total Number of accepted unauthenticated transports rejected by the concurrent per-source cap
# TYPE p2p_preauth_source_cap_reject_total gauge
p2p_preauth_source_cap_reject_total 0

# HELP p2p_scion_outbound_total Successful outbound SCION P2P connections
# TYPE p2p_scion_outbound_total gauge
p2p_scion_outbound_total 0
```

### Per-Topic Scheduling

- Outbound traffic is separated into logical topics to avoid head-of-line blocking and to prioritize consensus/control messages:
  - High: `Consensus`, `Control` (biased priority)
  - Low: `BlockSync`, `TxGossip`, `PeerGossip`, `Health`, `Other` (fair scheduling)
- Message payload types implement `iroha_p2p::network::message::ClassifyTopic` to supply their topic. `iroha_core::NetworkMessage` provides the mapping for core messages.
- Import `iroha_p2p::ClassifyAdmission` to query the derived admission class or read the raw topic and class together with `inbound_classification`.
- Inbound and forwarded egress scheduling derive their lanes exclusively from
  that semantic topic. Relay envelopes carry no independent priority field, so
  a remote peer cannot request promotion into a protected queue at either hop.
- A small fairness budget guarantees Low topics make progress during sustained High traffic.

### Proxy Support (HTTP CONNECT / SOCKS5)

- Knobs (`[network]`):
  - `p2p_proxy` (string; optional): outbound proxy URL (e.g., `http://proxy.example.com:8080`, `socks5://proxy.example.com:1080`, or `https://user:pass@proxy.example.com:8443`). Credentials are accepted only on pinned HTTPS.
  - `p2p_proxy_required` (bool; default `false`): when true, require `p2p_proxy` to be set, disallow `p2p_no_proxy` exemptions, and fail startup otherwise. Note: QUIC bypasses the proxy, so `quic_enabled=true` is rejected when `p2p_proxy_required=true`.
  - `p2p_no_proxy` (array of strings): host suffixes to bypass the proxy (e.g., `.example.com`, `localhost`). Must be empty when `p2p_proxy_required=true`.
  - `outbound_dial_allow_cidrs` / `outbound_dial_deny_cidrs` (arrays of CIDRs): constrain every literal or resolved peer and proxy address. Empty allow-lists are unrestricted; deny entries take precedence.
  - `outbound_dial_allow_dns_suffixes` / `outbound_dial_deny_dns_suffixes` (arrays of DNS suffixes): constrain peer and proxy hostnames at DNS label boundaries. Empty allow-lists are unrestricted; deny entries take precedence.
  - `p2p_proxy_tls_verify` (bool; default `true`): must remain true for an `https://` proxy hop.
  - `p2p_proxy_tls_pinned_cert_der_base64` (string; optional): pinned end-entity proxy certificate (DER, base64). Required for every `https://` proxy.
- When `p2p_proxy` is set and the target host is not exempted, the dialer tunnels via:
  - HTTP `CONNECT host:port` for `http://...` / `https://...`
    - `http://...` uses plaintext TCP to the proxy.
    - `https://...` wraps the proxy connection in pinned TLS before issuing `CONNECT`. TLS support is an unconditional part of `iroha_p2p`.
  - SOCKS5 `CONNECT` for `socks5://...` / `socks5h://...`
- Notes:
  - Basic authentication is supported via `user:pass@...` only for an `https://` proxy with an exact leaf-certificate pin. Credentials on HTTP or SOCKS5 are rejected before connecting or writing bytes.
  - HTTP CONNECT authorities are constructed from the typed socket address.
    Hostnames must be ASCII DNS names with valid LDH labels; malformed names
    are rejected before credentials or any other bytes are written to the
    proxy.
  - Proxy exemptions and outbound DNS policy suffixes match only complete DNS labels, so `example.com` never matches `notexample.com`. IPv4-mapped IPv6 literals and mapped-specific (`/96` or narrower) CIDRs are canonicalized to IPv4 for both dial admission and exact-IP proxy exemptions; deny rules additionally retain the original IPv6 match so representation changes cannot weaken them.
  - The outbound policy checks the logical name before lookup and every concrete address returned by the one lookup used for the dial. One lookup may retain at most 64 raw answers; a 65th answer fails the attempt before dialing. TCP, QUIC, SCION-preferred QUIC, SOCKS5, and HTTP(S) CONNECT share the same fail-closed policy.
  - When a CIDR policy applies to a proxied hostname, the node resolves it locally before opening the proxy connection and tunnels to an admitted numeric endpoint. This prevents remote proxy DNS from bypassing the CIDR policy and avoids a second resolution window.
  - Malformed proxy hosts, CIDRs, and DNS suffixes abort startup before listeners are bound.
  - Disabling `p2p_proxy_tls_verify` for an HTTPS proxy is rejected before connecting.
  - Proxies apply only to the mandatory TLS-over-TCP dial. QUIC (UDP) bypasses the proxy; set `quic_enabled=false` and `p2p_proxy_required=true` (with no `p2p_no_proxy` exemptions) if you must force all outbound P2P traffic through a proxy.
  - If no proxy is configured, connections go direct.

### Relay Mode (Hub/Spoke/Assist)

Iroha can optionally use a relay hub to improve reachability when some peers are behind NAT/firewalls or in censored networks. This is an application-level relay (forwarding encrypted frames), not a special Internet routing mechanism.

A relay envelope that a hop may forward carries an end-to-end origin
signature over a domain-separated commitment to the origin, final target, and
canonical application payload. The origin signs at the hand-off to such a hop:
a direct frame addressed to another peer, or a broadcast sent to a relay hub.
First-release node and target identities are BLS-normal, so relay admission
has one fixed 96-byte signature geometry and no per-algorithm verification
branch. Hubs preserve that signature and may only decrement the unsigned
hop-limit (`relay_ttl`). Receivers verify every present signature against the
origin peer key before forwarding or local delivery, and accept a frame whose
origin differs from the authenticated sender only from a relay hub, so
selecting a hub grants routing authority but never grants authority to
impersonate another peer's semantic origin. Only signed frames are forwarded.
A frame that the next hop consumes itself is link-local and carries no origin
signature: the authenticated session (TLS channel binding, the identity-bound
handshake, and the per-direction AEAD binding with per-class sequences)
already proves its sender. A receiver accepts an unsigned frame only when its
origin is the authenticated sender and it targets the receiver or is a
broadcast. TTL is deliberately hop-local rather than cryptographically
monotonic: the shipped forwarder only decrements it, while a Byzantine relay
can still replay a valid envelope or replace its TTL without changing any
signed semantic field.
Ingress and forwarded-egress scheduling derive priority from the authenticated
payload topic; the envelope has no competing priority metadata.
Every receiver clamps that mutable TTL to its own configured `relay_ttl` before
delivery/forwarding decisions. A hub address learned from topology gossip is a
dial candidate, not relay authority: a spoke or assist node grants hub
authority only after its own exact address-and-PeerId dial authenticates a peer
advertising the Hub role. That proof remains pinned until local configuration or
the peer ACL revokes it, and its exact outbound attempt is not suppressed by an
unproven inbound connection for the same identity. Assist and Spoke nodes reserve
one slot below `max_total_connections` while no authenticated hub or exact hub
dial occupies it. Ordinary inbound and outbound connections cannot spend that
slot; only a current address-snapshot entry whose PeerId and address match a
configured hub candidate may do so, and the physical hard cap is never exceeded.
For Assist mode, operators must size `max_total_connections` for the direct
protected-source topology plus the hub. An invalid origin signature or a
mismatch between the signed origin and the authenticated direct sender rejects
and quarantines that exact connection tenure until queued deliveries drain. A
violation without an exact connection tenure is dropped and cannot evict a
replacement session by PeerId alone.

Reliable semantic-progress delivery signs its relay envelope once on first
actor dispatch and retains that exact allocation across direct, broadcast, and
hub-fallback retries. The target cursor, writer-flush receipts, byte lease, and
topology/reply authority remain in one bounded actor-owned item, so retry cannot
repeat BLS signing or create an uncharged payload copy.

- Knobs (`[network]`):
  - `relay_mode` (string; `disabled` | `hub` | `spoke` | `assist`)
    - `disabled`: default; direct peer-to-peer mesh.
    - `hub`: accept inbound peers and forward traffic between them.
    - `spoke`: dial only the hub and rely on forwarding (useful when inbound connectivity is not possible).
    - `assist`: keep direct connections where possible but also keep a hub connection and route via the hub when the target peer is not directly connected.
  - `relay_hub_addresses` (array of socket addr; required for `spoke` and `assist`)
    - Addresses of the hub(s) to dial (peers that run with `relay_mode="hub"`). If multiple are supplied, entries are tried in order and the node may fall back to later hubs if the preferred one is unreachable.
  - `relay_ttl` (u8; default 8)
    - Hop limit for forwarded frames (prevents relay loops).

Recommended deployment pattern:
- Run at least one hub on a stable public address (e.g., a data center node).
- Run constrained nodes as `spoke` so they only need outbound connectivity to the hub.
- Run validators / well-connected peers as `assist` so they can reach spokes without requiring every peer to use a relay.

Example `config.toml` snippets:

```toml
[network]
relay_mode = "hub"
```

```toml
[network]
relay_mode = "spoke"
relay_hub_addresses = ["hub.example.com:1337"]
```

```toml
[network]
relay_mode = "assist"
relay_hub_addresses = ["hub.example.com:1337"]
```

Multi-hub example (censorship/failover):

```toml
[network]
relay_mode = "assist"
relay_hub_addresses = ["hub1.example.com:1337", "hub2.example.com:1337"]
```

### Dialing Strategy (Happy Eyeballs)

- Iroha dials multiple addresses per peer (e.g., hostname, IPv6, IPv4) in parallel with a small stagger so a reachable path wins quickly without waiting for slower/unreachable paths.
- Address preference (default): hostname first, then IPv6, then IPv4.
- Stagger interval: configurable via `[network]` as `happy_eyeballs_stagger_ms` (default 100ms). Increase if you have very large peer lists and want to further reduce burst dials; decrease for faster failover on slow networks.
- Per-address backoff: failed attempts back off independently per address with exponential jitter (up to 5s), avoiding stampedes.
- A failed configured-peer dial retains exactly one pending retry at its backoff deadline. Reconnection therefore does not depend on a later topology update, gossip tick, or outbound application frame.
- Replacing the peer-address snapshot revokes pending retries and backoff state for superseded endpoints; every due retry revalidates its exact `(PeerId, address)` before dialing.
- A later termination from a superseded or differently advertised endpoint cannot restore that endpoint's authority. If the same configured identity still has a current endpoint, the actor schedules that replacement immediately through the normal topology, ACL, validator-roster, hub, and capacity gates.

### SCION Capability Dialing

SCION preference is automatic and capability-driven.

Behavior:
- Each peer advertises `scion_supported` in handshake metadata.
- Peers gossip observed transport capabilities (`scion_supported`) alongside peer-address gossip.
- Outbound dialing prefers SCION only when both peers advertise SCION support.
- If SCION preference fails for a peer, dialing continues with the standard transport strategy.
- Peers without SCION capability use optional QUIC and mandatory TLS; raw TCP and WebSocket are not peer transports.
- Successful SCION-preferred outbound connections increment `p2p_scion_outbound_total`.

There are no `network.scion_*` configuration keys. SCION selection is derived
only from the signed peer-capability exchange; retired configuration keys are
unknown-field errors.

### Example: `[network]` TOML and Feature Flags

Minimal `config.toml` snippet (values shown are defaults tuned for ~20k TPS):

```toml
[network]
# Internal bind address and advertised address
P2P_ADDRESS = "0.0.0.0:1337"
P2P_PUBLIC_ADDRESS = "peer1.example.com:1337"

# Bounded queue capacities
p2p_queue_cap_high = 8192     # consensus/control
p2p_queue_cap_low  = 32768    # gossip/sync
p2p_post_queue_cap = 2048     # per-peer post channel
p2p_subscriber_queue_cap = 8192  # inbound relay subscriber queue

# Other networking parameters (for reference)
block_gossip_size = 4        # fanout cap for block-sync gossip (peer samples and block-sync updates)
block_gossip_period_ms = 10000
block_gossip_max_period_ms = 30000
peer_gossip_period_ms = 1000
peer_gossip_max_period_ms = 30000
transaction_gossip_size = 500 # configurable batch limit; canonical wire ceiling is 512
transaction_gossip_period_ms = 1000
transaction_gossip_resend_ticks = 3
idle_timeout_ms = 60000
preauth_timeout_ms = 30000
preauth_max_connections_per_ip = 8
reply_writer_flush_timeout_ms = 30000
connect_startup_delay_ms = 0
# Trust decay/penalties for gossip senders (decays toward 0)
trust_decay_half_life_ms = 300000  # halve negative scores every 5 minutes
trust_penalty_bad_gossip = 5       # penalty applied per invalid trust gossip
trust_penalty_unknown_peer = 3     # penalty applied when gossip references peers outside topology
trust_min_score = -20              # drop trust gossip at or below this score
```

- Gossip, idle, pre-authentication, and exact reply-writer timeout intervals are clamped to >=100ms
  to prevent zero-duration spin loops.
- `preauth_timeout_ms` is one absolute deadline shared by admission, TLS/QUIC
  setup, required-stream acceptance, and the signed application handshake for
  an accepted transport. It starts when TCP accepts the socket or when QUIC
  completes address validation, before the connection waits for global
  pre-authentication capacity.
  Successful peers are governed only by `idle_timeout_ms` after authentication.
- Mandatory Argon2 work uses separate process-wide outbound mint and inbound
  verification limits. Each outbound handshake admits one primary search;
  additional searches use spare outbound permits and independent random streams.
  Helpers yield before or after an Argon2 evaluation when another primary is
  waiting. A winning credential or handshake cancellation stops the other searches,
  but each running evaluation retains its permit and admission owner until it
  exits. This preserves the configured memory bound across cancellation and
  runtime teardown; puzzle parameters and authentication deadlines are unchanged.
- Each authenticated connection admits a burst of two remote `Ping` requests
  and refills one request credit every `idle_timeout_ms / 2`. Excess requests
  receive no response and do not refresh liveness. An authenticated `Pong` must
  match the sole outstanding local probe and retires it without spending or
  replenishing remote Ping credit. Unknown, duplicate and substituted responses
  fail. Admitted requests, correlated responses and application data refresh
  liveness. Both endpoints can probe every half idle interval without consuming
  each other's response budget; fixed response cells bound amplification.
- `preauth_max_connections_per_ip` caps concurrent accepted-but-unauthenticated
  transports from one canonical source IP (default: 8). One shared reservation
  gate covers TCP and address-validated QUIC, and reserves the source before
  global capacity. IPv4-mapped IPv6 addresses canonicalise to native IPv4.
  All other IPv6 addresses of one /64 count as one source, because one customer
  usually owns the whole /64. The reservation is released
  when authentication completes or the pending connection is cancelled or
  terminated. Operators whose legitimate peers share a NAT may raise the cap,
  but it remains enabled by default. Rejections increment
  `p2p_preauth_source_cap_reject_total` without consuming a global slot.
- A full connection table (`max_total_connections` or `max_incoming`) stays open
  to new sources. A newcomer that passes the address policy takes the slot of the
  oldest unauthenticated connection of the source that holds the most slots,
  unless that source would end up with fewer slots than the newcomer's. Sources
  are compared by IPv4 /24 or IPv6 /48, and within one of those by IPv4 address or
  IPv6 /64. A dial of this node to a topology member or relay hub takes such a slot
  from any source. A connection from the configured IP address of a topology member
  never yields.
- A topology member that is configured by host name, or that connects from another
  address than the configured one, is recognized by the source on which it proved its
  identity last since this node started. While the member has no connection here, the
  newest unauthenticated connection from that source does not yield to newcomers, and
  a dial of this node takes it only if no other unauthenticated connection is left.
  This is one slot for each member, which the member keeps anyway once it has
  identified itself. The node makes no DNS lookup for this and uses no DNS answer:
  whoever forges one could otherwise protect connections of its own. Before the first
  proof, and after a proof on an outbound connection only, such a member is an
  ordinary source, and this node's own dial reaches it.
- A newcomer never ends an authenticated session. If no unauthenticated connection
  is left, a dial of this node to a topology member or relay hub ends an inbound
  observer instead, one at a time and at most one every 30 seconds, so the repeated
  dials to a dead validator do not end one session after another. An observer is an
  authenticated peer that is neither a topology member nor trusted nor a relay hub;
  the committee peers of data spaces are observers here. Its slot is free after its
  teardown, so the dial gets it with a later attempt.
- `transaction_gossip_size` may be lowered to reduce per-message admission work,
  but cannot exceed 512. The canonical decoder rejects transaction, route, or
  routing-plan sequences above that ceiling before allocating or decoding their
  elements.
- `reply_writer_flush_timeout_ms` is the base timeout for one actor-owned exact
  reply. Its immutable deadline starts on first actor dispatch, before writer
  admission. An observed timeout doubles only that semantic item's next
  attempt, with checked saturation; an ordinary writer close or reconnect
  preserves the attempt, and a complete writer flush resets it. The
  actor-minted flush receipt binds the admitted attempt, and consumers reject
  a receipt whose attempt differs from the retained target. Exponential
  scaling provides qualitative eventual expiry for each finite attempt, not a
  fixed operational wall-clock SLA; a recovered writer may still flush before
  the current deadline.
- Peer-address gossip is change-driven with exponential backoff up to `peer_gossip_max_period_ms`
  (and is throttled when the relay drops inbound frames); block-sync sampling similarly backs off
  up to `block_gossip_max_period_ms` when no progress is observed.
- A newly admitted transaction, local or relayed, is forwarded to its gossip targets without
  waiting for the next tick. The first admission after a forward waits at most 5 ms for
  companions; a full `transaction_gossip_size` batch leaves at once. The periodic tick every
  `transaction_gossip_period_ms` sends resends, each one at least
  `transaction_gossip_resend_ticks` periods after the previous offer. Forwards and ticks share
  per-peer suppression, target caps, frame caps and data space planes.
- Transaction gossip, forwards included, pauses when relay backpressure is active (recent
  subscriber-queue drops) and resumes after
  `transaction_gossip_period_ms * transaction_gossip_resend_ticks` to avoid flooding under load.
- `connect_startup_delay_ms` delays outbound dials immediately after startup to reduce
  connection-refused noise when peers come up in waves (localnet or orchestrated rollouts).
- Revision-4 `TimeoutVote` messages (the NEW_VIEW equivalent) are sent to the
  complete frozen committee. Any validator may aggregate the exact
  `q = 2f + 1` equal-vote quorum into a `TimeoutCertificate`.
- Trust scoring is deterministic: scores start at 0, penalties subtract `trust_penalty_bad_gossip`,
  and the debt halves every `trust_decay_half_life_ms` until it reaches 0. In permissioned mode,
  a trust record that reports a peer outside the validator roster and the configured peers as
  untrusted applies `trust_penalty_unknown_peer`; public (NPoS) mode ignores every record about
  such a peer, without penalty. Gossip from peers at or below
  `trust_min_score` is ignored until decay lifts them above the floor. Metrics:
  `p2p_trust_penalties_total{reason}`, and for validators and configured peers only
  `p2p_trust_score{peer_id}` and `p2p_trust_decay_ticks_total{peer_id}`.
- Unknown-peer trust gossip enforcement (permissioned mode): off-topology trust reports trigger a
  warning and increment `p2p_trust_penalties_total{reason="unknown_peer"}`. Scores decay using
  `trust_decay_half_life_ms`; once a sender climbs above `trust_min_score` it is reinstated and
  trust gossip resumes. Public/NPoS overlays skip the penalty.
- Trust gossip is bounded by the roster. A node signs one record per peer it trusts, so a message
  with more records than the larger of 98 (the default connection capacity plus the node itself)
  and the receiver's own trusted set is refused whole. Only a permissioned node adds identities
  outside the validator roster and the configured peers, only on the word of a trusted sender and
  only until its trusted set holds 98 peers; a roster that grows past that displaces them. A
  record's signature is checked only when the record would change the trusted set or the
  sender's score. A sender that is neither trusted nor a validator is never scored: its message
  ends at its first bad signature.
- Trusted peers configured locally remain in the P2P topology even if they are not in the
  world-state topology (e.g., observers). They still receive gossip and block sync but do not
  change the consensus roster.
- Peer-address gossip is accepted only from a current topology member or a
  locally configured peer; runtime trust promotion does not create metadata
  authority. Address votes are narrower: only active validators contribute,
  the complete roster must have exact `3f + 1` geometry (including the local
  node exactly when it is an active validator),
  and a uniquely top-ranked mapping backed by at least `f + 1` distinct
  active-validator reports is required before a non-configured mapping reaches
  the dialer. Conflicting top-count mappings fail closed.
  Honest nodes advertise only their operator-provided startup mappings, never a
  connected peer's self-asserted handshake address, so one Byzantine peer
  cannot manufacture independent echo endorsements. Startup mappings retain
  precedence over all gossip. Before the first committed block, the configured
  validator roster is authoritative. After replay and after every applied block,
  a supervised daemon task publishes the exact committed roster to the gossiper;
  a lagged event receiver reconciles directly from the latest committed state,
  so removed validators lose address-vote authority without a restart.
  A new or rotated non-startup mapping cannot bootstrap from its target's
  handshake claim; at least `f + 1` active validators must be configured with
  the identical mapping and observe that peer online.
- Transport capability metadata is self-authoritative only: a gossiped
  capability entry is accepted only when its subject is the authenticated
  sender. Third-party capability hints cannot force preferred-transport dial
  attempts for another peer; directly observed signed handshake capabilities
  remain available for reconnect scheduling.
- Trust gossip capability: peers advertise `trust_gossip` during the handshake. When a peer sets
  `trust_gossip=false`, it will neither send nor accept trust gossip frames, but regular peer-address
  gossip continues unaffected. The default is `true`, and public (NPoS) deployments should leave it on
  so trust scores propagate network-wide.

#### Trust gossip capability and gating

The trust gossip plane is intentionally separable from peer-address gossip so permissioned networks
can opt out without starving connectivity updates, while public (NPoS) overlays keep trust exchange
wide open. The handshake advertises two booleans that must both be true for trust frames to flow:

- `network.trust_gossip` — local capability knob; defaults to `true`.
- `network.soranet_handshake.trust_gossip` — handshake advertisement; defaults to `true`.

Both flags are AND-ed during the handshake; the resulting capability is stored on the peer handle and
checked on every send/receive. Behaviour matrix:

- **Send:** `NetworkMessage::PeerTrustGossip` is classified into the `TrustGossip` topic. If either
  side disabled the capability, the frame is skipped before queueing, tagged with
  `p2p_trust_gossip_skipped_total{direction="send",reason="local_capability_off|peer_capability_off"}`,
  and a debug log explains why. Peer-address gossip remains on `PeerGossip` and is unaffected by the
  trust toggle.
- **Receive:** trust frames are dropped early when the local node disabled the capability or when the
  connected peer did not negotiate trust support. Drops increment the same skip counter with
  `direction="recv"` labels. Topic caps/backpressure stay unchanged because trust and peer gossip
  still share the existing Low queue and per-topic caps.
- **Relay:** hubs only forward trust frames for peers that negotiated trust support; `relay_ttl` and
  throttles are the same as peer gossip.

Operator guidance:

- Public/NPoS deployments should leave both knobs enabled so trust scores propagate across the overlay
  and observers can scrape `p2p_trust_score`/`p2p_trust_penalties_total`. The skip counter should stay
  at zero in this mode.
- Permissioned/air-gapped overlays can set `network.trust_gossip=false` to suppress trust exchange
  without affecting peer-address gossip or relay caps. Expect `p2p_trust_gossip_skipped_total` to tick
  up when trust frames are attempted; this is expected and indicates the capability gate is working.
- Topic classification and Low-queue throttles are unchanged by the capability: peer-address gossip
  still uses the `PeerGossip` topic and the same caps/backoffs, so disabling trust gossip does not
  starve peer updates.

Network-bound signatures are mandatory. Every inbound and outbound peer
handshake signs one canonical V1 claim containing the BLS-normal node public
key, advertised address, relay/consensus/confidential/crypto/trust
capabilities, configured `NetworkId`, full 256-bit session binding, and the
mandatory TLS/QUIC certificate fingerprint. The network start API requires a `NetworkId`;
changing any advertised claim, replaying it into another session or transport,
or connecting from another network fails signature verification before the peer
can enter the authenticated set or exchange network traffic. The compact
64-bit disambiguator is a diagnostic prefix, not a second selection policy. There is no
feature flag or unbound mode. Only the TLS-over-TCP and QUIC listeners can enter
the `ConnectedFrom` handshake state; each adds its server-certificate fingerprint
to the common signed claim. There is no raw TCP listener or external stream
admission API.

### ACL: Allow/Deny (Keys and CIDRs)

- Keys:
  - `allowlist_only` (bool, default false): when true, only peers whose public keys are listed in `allow_keys` are permitted (outbound dialing and inbound post‑handshake).
  - `allow_keys`: array of peer public keys.
  - `deny_keys`: array of peer public keys to always reject.
- Networks:
  - `allow_cidrs`: list of IPv4/IPv6 CIDRs that are permitted for inbound IPs (e.g., `192.168.1.0/24`, `2001:db8::/32`). A non-empty list gates inbound IPs independently of the peer-key `allowlist_only` switch.
  - `deny_cidrs`: list of IPv4/IPv6 CIDRs rejected for inbound IPs (checked before throttles).
- Invalid CIDR entries fail network startup. A malformed hot-reload update is
  rejected as a unit and leaves the installed ACL unchanged. IPv4-mapped IPv6
  CIDRs with prefixes from `/96` through `/128` are canonicalized to the
  equivalent IPv4 network; broader mapped prefixes are rejected.
- Precedence: `deny_*` takes precedence. CIDR checks apply before per‑IP throttling; key checks apply after handshake (and are also applied to topology for outbound).

### Accept throttle (prefix + per-IP)

- Knobs (`[network]`):
  - `accept_rate_per_prefix_per_sec` / `accept_burst_per_prefix` *(optional)*: prefix-level token bucket (default disabled). Applied before per-IP buckets.
  - `accept_prefix_v4_bits` / `accept_prefix_v6_bits` *(u8; defaults: 24 / 64)*: prefix width used for the prefix bucket key.
  - `accept_rate_per_ip_per_sec` / `accept_burst_per_ip` *(optional)*: per-IP token bucket keyed by full address (/32, /128). Disabled when unset.
  - `max_accept_buckets` *(usize, default: 4096)*: combined cap for active prefix + per-IP buckets (LRU eviction when exceeded).
  - `accept_bucket_idle_ms` *(default: 600000 / 10 minutes)*: idle timeout before buckets are evicted.
- Behaviour:
  - CIDR allowlists still gate access first; allowlisted IPs bypass both prefix and per-IP buckets.
  - Prefix bucket (when enabled) runs before per-IP buckets; a throttled prefix stops evaluation early.
  - Buckets prune idle entries on every evaluation and evict the least-recently-used entry when above `max_accept_buckets`.
  - The cap must retain at least one bucket for each enabled throttle dimension
    (two when both prefix and per-IP throttles are enabled); smaller geometry is
    rejected before listener binding.
- Telemetry:
  - `p2p_accept_buckets_current` gauges active bucket count; `p2p_accept_bucket_evictions_total` tracks idle/LRU evictions.
  - `p2p_accept_prefix_cache_total{result}` surfaces prefix cache hit/miss ratios.
  - `p2p_accept_throttle_decisions_total{scope,decision}` splits allow/throttle outcomes across prefix vs per-IP buckets; `p2p_accept_throttled_total` remains the aggregate throttle counter.

### Optional QUIC Transport

- Build-time: enable `iroha_p2p/quic` to include QUIC support.
- Current shipping status: `[network].quic_enabled = true` is rejected before
  any UDP socket is created. The lockfile resolves patched quinn-proto
  0.11.19; dependency memory and panic fixes do not replace complete
  authenticated-transport, resource and interoperability qualification.
  Mandatory authenticated TLS-over-TCP remains the active P2P transport.
- The QUIC implementation remains dormant shipping material; focused
  local tests exercise bounded DATAGRAM delivery with the patched dependency.
  Complete the abuse and interoperability suites before allowing
  `[network].quic_enabled = true` again.
- Dormant QUIC authentication: nodes use self-signed transport certificates. Rustls verifies
  the TLS `CertificateVerify` proof, then the Iroha identity handshake signs the
  certificate fingerprint together with the active SoraNet session and V5
  transport-delegation binding. A certificate issued by an untrusted root is
  therefore acceptable, but replaying another node's certificate without its
  private key is not.
- Best-effort datagrams are independently fail-closed. The default is
  `[network].quic_datagrams_enabled = false`, and startup rejects an explicit
  `true` before binding sockets. QUIC endpoints advertise no DATAGRAM receive
  support and retain no DATAGRAM send queue; `TxGossip`, `PeerGossip`,
  `TrustGossip`, and `Health` therefore use their reliable-stream fallback.
  - The payload and per-connection buffer knobs remain in the schema for
    requalification but cannot currently enable the extension.
  - Locked `quinn-proto` 0.11.19 charges its private receive and send
    buffers by payload plus fixed `Datagram` overhead, including empty entries.
    Private requalification requires each buffer to hold one maximum payload
    plus that overhead. Shipping DATAGRAM enablement still requires complete
    transport qualification.
  - The dormant P2P ingress still has eager pre-authentication draining,
    exact-size payload compaction, a serialized authentication boundary, and a
    256-entry handoff charged to the process-wide low-priority byte budget.
    These defenses and focused tests remain for transport requalification;
    the dependency-owned pre-poll queue has its own fixed-overhead accounting.

### Mandatory TLS-over-TCP

- TLS-over-TCP is compiled unconditionally; there is no feature or supported build profile that removes it.
- `[network].address` is the TLS 1.3 listener and outbound TCP dials always upgrade to TLS 1.3 with the exact `iroha-p2p/1` ALPN. There is no plaintext listener, retry, or runtime downgrade knob.
- Both endpoints limit outgoing peer TLS fragments to 16,320 plaintext bytes.
  A full encrypted record fits within 16 KiB including the header, inner content
  type and authentication tag. The local writer accepts up to four such fragments
  per empty buffer. This leaves inbound record limits, message credit accounting
  and the outer HTTPS proxy connection unchanged.
- The TLS provider offers hybrid X25519 + ML-KEM-768 (`X25519MLKEM768`) first. Nodes using the defaults negotiate this group.
- Identity remains authenticated by the canonical V5 application handshake, which binds the certificate fingerprint and configured `NetworkId`; rustls separately verifies possession of the self-signed certificate key.
- Requesting QUIC currently aborts startup because of the locked dependency;
  requesting it without compiled support also remains an error. There is no
  silent downgrade from an explicitly requested transport.

### No WebSocket peer transport

The first release exposes no Torii WebSocket peer route, build feature, dialer,
or external stream adapter. Shipping peer traffic enters through the
process-owned TLS 1.3 listener; dormant QUIC uses the same exact certificate
fingerprint in V5 channel-binding admission.

### First-release SoraNet P2P authentication (V5)

V5 is the only P2P preface accepted in the first release. V4, V3, and every
other version are rejected at the five-byte magic/version header; there is no
version negotiation, compatibility parser, downgrade retry, or legacy
authentication path.

The protocol keeps three mandatory, non-interchangeable identity roles:

- the application/consensus `PeerId` is the BLS-normal node identity;
- the configured dedicated Ed25519 transport identity supplies cheap online proofs;
- a process-lifetime ML-DSA-65 identity supplies the mandatory post-quantum
  online proof.

Network startup consumes the configured Ed25519 identity unchanged, generates
the process-lifetime ML-DSA-65 identity, retains their private keys behind
shared ownership, and signs one canonical Norito
`SoranetTransportCertificateV5` with the BLS-normal node key. The certificate
contains exactly `p2p_preface_version = 5`, `NetworkId`, node `PeerId`, the
32-byte Ed25519 public key, and the 1,952-byte ML-DSA-65 public key. Its BLS
signature uses `iroha:p2p:soranet-transport-certificate:v5|`. The signed
certificate and its
`iroha:p2p:soranet-transport-certificate-digest:v5|` hash are cached for the
life of the network process; an unauthenticated inbound preface never triggers
a new BLS certificate signature. The later encrypted application hello still
uses the node identity as described below.

Every TLS and QUIC stream runs this exact V5 exchange before admission work or
ML-KEM processing:

1. The initiator seeds a CSPRNG from operating-system entropy and generates a
   fresh 32-byte challenge. All-zero and all-identical-byte output fails closed.
   It sends `"I2P2" || 0x05 || challenge || binding_tag || [binding]`: exactly
   70 bytes because tag one must carry the 32-byte TLS/QUIC certificate
   fingerprint. A missing binding is rejected unconditionally.
2. The responder verifies the magic, exact V5 byte, and rejects all-zero or
   all-identical-byte challenges before signing anything. It validates the
   claimed transport binding against the accepted transport and replies with
   `"I2P2" || 0x05` (5 bytes). TLS and QUIC require the exact certificate
   fingerprint; no unbound transport reaches this exchange.
3. The responder constructs a proof statement containing exactly the cached
   certificate digest, fresh challenge, and validated transport
   binding. The Ed25519 transport key signs its canonical encoding under
   `iroha:p2p:soranet-transport-proof:v5|`. The responder combines this fresh
   proof with the cached BLS certificate and sends the canonical Norito frame
   behind a big-endian `u16` length. Empty, non-canonical, or larger-than-4,525
   byte frames are rejected; 4,525 bytes is the exact maximum V5 frame with a
   present binding.
4. The initiator performs bounded canonical decoding and verifies the exact
   V5 certificate version, `NetworkId`, expected `PeerId`, challenge, transport
   binding, key algorithms and lengths, BLS certificate signature, certificate
   digest, and Ed25519 proof. Any failure terminates the connection before an
   admission credential is minted or released and before client-hello or
   ML-KEM work.
5. Both sides hash the complete canonical certificate-plus-proof frame under
   `iroha:p2p:soranet-transport-delegation-binding:v5|`. Admission commits to
   the exact serialized client hello and this full-frame binding under
   `iroha:p2p:soranet-admission:v5|`; a ticket cannot be replayed against a
   different node certificate, challenge, transport, or client hello.

The relay response then carries a mandatory dual-authentication tail: scheme
byte `0x01`, a 64-byte Ed25519 signature, and a 3,309-byte ML-DSA-65 signature.
Both signatures cover one length-delimited SHA3-256 digest containing, in
order, the `soranet.handshake.relay-auth.v1` domain, authentication version,
scheme, selected NK2/NK3 suite, exact client hello, exact signed relay body,
transcript hash, Ed25519 public key, ML-DSA-65 public key, cached certificate
digest, transport ALPN (`iroha-p2p/1`), and TLS server name (`iroha-quic`).
ML-DSA-65 uses the explicit `soranet.handshake.relay-auth.v1` signing context.
The client verifies Ed25519 and then ML-DSA-65 before capability acceptance or ML-KEM decapsulation;
omitting either signature, changing its size, or substituting either certified
key fails the handshake.

The final mutual BLS application hello signs a canonical
`iroha:p2p:identity-binding:v1|` claim over the full session-key hash,
`NetworkId`, complete V5 frame binding, mandatory TLS/QUIC fingerprint, identity
public key, advertised address, and all relay, consensus,
confidential, crypto, and trust capabilities. Thus a captured certificate or
proof cannot authenticate a new challenge, handshake transcript, session, or
transport. The mandatory SoraNet ML-KEM-derived session key remains the sole
P2P content-encryption key.

After AEAD authentication, an encrypted stream frame is one atomic batch. Any
invalid inner header, truncated object, decode failure, topic-cap violation, or
message-count overflow discards the whole batch and closes the peer connection;
decoded prefixes are never delivered from a malformed batch.

After V5 authentication and SoraNet key establishment, hello frames carry
identity, consensus caps, and confidential caps (enabled/assume_valid/backend
plus the `ConfidentialFeatureDigest` containing `vk_set_hash`, `poseidon_params_id`,
`pedersen_params_id`, and `conf_rules_version`). The encrypted payload is
length-prefixed with a `u16`, so metadata larger than `65_535` bytes is rejected
with a deterministic `HandshakeMessageTooLarge` error rather than panicking.

#### After a wrong clock

The replay store for handshake tickets, `network.soranet_handshake.pow.revocation_store_path`,
never goes back in time. A node that accepted a ticket while its clock was ahead
therefore refuses every inbound peer until that time is reached, also after a
restart. It logs that its replay store has seen a much later time than the clock
shows, and counts it in `soranet_pow_revocation_store_total`. Connections that the
node dials itself still work. A start with a wrong clock alone does not cause this.

1. Correct the clock, and check that it stays correct.
2. Stop the node, move the store and its `.lock` file away, and start the node. It
   creates an empty store.

The empty store does not let anybody use a ticket twice. A ticket is bound to the
client hello and to the transport certificate of the node, and the node makes a new
certificate at every start. The restart therefore ends every older ticket.

#### Confidential Capability Outcomes

Validator nodes require `confidential.enabled=true`, `assume_valid=false`, the expected verifier backend, and a digest that matches their local registries. Outcomes mirror the matrix in [`confidential_assets.md`](confidential_assets.md#node-capability-negotiation):

| Remote advertisement | Result (validator role) | Operator action |
|----------------------|-------------------------|-----------------|
| `enabled=true`, `assume_valid=false`, backend matches, digest matches | Accepted | Peer enters rotation; no action needed. |
| `enabled=true`, `assume_valid=false`, backend matches, digest stale/missing | Rejected (`HandshakeConfidentialMismatch`) | Apply pending registry/parameter activations or wait for the scheduled `activation_height`. |
| `enabled=true`, `assume_valid=true` | Rejected (`HandshakeConfidentialMismatch`) | Configure the node as an observer or disable `assume_valid`. |
| `enabled=false`, missing fields, or backend differs | Rejected (`HandshakeConfidentialMismatch`) | Upgrade the peer and align backend + digest before reconnecting. |

Observers that intentionally skip verification (`assume_valid=true`) must avoid consensus connections; they can still ingest blocks via Torii/Web APIs but validators drop their P2P handshakes until capabilities match.

### Per-Peer Post Overflow Policy

- Knob: `[network].disconnect_on_post_overflow` (bool, default true)
  - When true (default), if a per-topic bounded post channel overflows for a peer, the connection is dropped.
  - When false, overflowed messages are dropped but the connection stays up. The counter `p2p_post_overflow_total` increments in both cases.

Per-topic metrics (when telemetry enabled):

- `p2p_post_overflow_total{priority="High|Low",topic="ConsensusSafety|Consensus|Control|BlockSync|TxGossip|PeerGossip|Health|Other"}`
- `p2p_subscriber_queue_full_by_topic_total{topic="ConsensusSafety|Consensus|ConsensusChunk|Control|BlockSync|TxGossip|PeerGossip|Health|Other"}`
- `p2p_subscriber_unrouted_by_topic_total{topic="Consensus|Control|BlockSync|TxGossip|PeerGossip|Health|Other"}`

Behavior matrix (bounded queues enabled):

| Setting                          | Effect on overflow                  | Metric updates                         |
|----------------------------------|-------------------------------------|----------------------------------------|
| disconnect_on_post_overflow=true | Disconnect peer; drop pending posts | `p2p_post_overflow_total{topic=..}↑`   |
| disconnect_on_post_overflow=false| Keep connection; drop overflowed    | `p2p_post_overflow_total{topic=..}↑`   |

Because queues are always bounded, overflow counters rise whenever a channel drops messages. Use `disconnect_on_post_overflow` to choose whether to drop the connection or just the overflowing messages.

Actor-owned exact replies are stricter than this best-effort policy. A full
writer queue does not drop the exact occurrence or perform the knob-selected
overflow action: the network actor retains its bounded owner until the writer
flushes or the occurrence reaches `reply_writer_flush_timeout_ms` after its
adaptive scaling. At timeout the actor marks only the bound reply tenure
unwritable, retires only the same connection if it is still current, and
reports `TimedOut`; it never reports a successful flush. A successful full
flush already published by the exact writer is polled first and therefore wins
simultaneous deadline, route-retirement, and connection-replacement
observation. An empty or closed writer completion cannot retain a stale route
or terminate its replacement. Ordinary topology-routed traffic does not
acquire this reply deadline.

### Frame Size Caps

- Global encrypted cap: `[network].max_frame_bytes` (default 17 MiB plus the 28-byte
  AES-256-GCM nonce/tag expansion) rejects oversized frames early. The largest topic
  plaintext ceiling remains exactly 17 MiB.
  The limit applies uniformly to authenticated TLS and QUIC accepts and outbound
  dials, with `p2p_frame_cap_violations_total`
  counters incremented whenever an inbound frame is dropped by the topic caps.
  This cap is enforced on encrypted frames, so AEAD overhead (nonce + tag) counts
  toward the limit (currently 28 bytes for AES-256-GCM). Because the wire
  stream format stores the encrypted-frame body length in a `u32`; its wire ceiling is
  4,294,967,295 bytes. The deterministic runtime/configuration ceiling is
  2,147,483,643 encrypted-body bytes: with the four-byte prefix, the contiguous
  stream buffer remains within `i32::MAX` on both 32-bit and 64-bit hosts.
  Startup and `iroha3d --check-config` reject larger values before binding any
  listener. Before materializing an outbound frame, the sender performs an
  exact counting Norito pass and rejects an oversized result; it then checks
  generic AEAD expansion, the `u32` conversion, and prefix-inclusive queue
  accounting. Incoming stream readers reject lengths above the runtime cap and
  grow their buffer in bounded increments rather than reserving the entire
  unauthenticated declared length. Each authenticated encrypted frame may carry
  at most 32 concatenated inner Norito objects; the receiver rejects object 33
  before measuring or decoding it while preserving the first 32 admitted objects.
- Topic caps (post-decode enforcement, tightened defaults) apply to complete decrypted and authenticated P2P frame bytes:
  - `[network].max_frame_bytes_consensus` (default 17 MiB plaintext ceiling;
    caps the `Consensus` topic, which no Sumeragi traffic class uses)
  - `[network].max_frame_bytes_control` (default 2 MiB; caps the
    `ConsensusSafety` topic, which carries the Sumeragi control class: votes,
    certificates, timeout votes and certificates, status, requests and
    application control; startup refuses a value below the complete P2P frame
    of the longest control frame the core decodes, 19,735 bytes)
  - `[network].max_frame_bytes_block_sync` (default = 17 MiB plaintext ceiling;
    caps the `ConsensusPayload`, `ConsensusChunk` and `BlockSync` topics:
    Sumeragi `Proposal` and `PayloadManifest` frames, which carry signed
    metadata and the availability table but never the payload, `PayloadChunk`
    rows of at most 256 KiB, and `SyncResponse` frames; startup refuses a value
    below the complete P2P frame of the node's largest sync response)
  - `[network].max_frame_bytes_tx_gossip` (default = 17 MiB plaintext ceiling;
    carries the maximum committed transaction with its signed relay metadata)
  - `[network].max_frame_bytes_peer_gossip` (default 64 KiB)
  - `[network].max_frame_bytes_health` (default 32 KiB)
  - `[network].max_frame_bytes_other` (default 128 KiB)

Recommended:
- Keep the global cap at or above the largest expected BlockSync frame.
- Tighten gossip/health caps to minimize attack surface.

### TCP Defaults

- `[network].tcp_nodelay = true` by default to minimize consensus latency.
- `[network].tcp_keepalive_ms = 60000` by default to keep long-lived connections healthy.

### QUIC/TLS Tuning

- TLS: TLS 1.3 and the exact raw-P2P ALPN are unconditional.
- QUIC: configure idle timeout via `[network].quic_max_idle_timeout_ms`.
- QUIC DATAGRAM (best-effort): unavailable in the shipping profile until
  the locked quinn-proto 0.11.19 transport is requalified. Leave
  `[network].quic_datagrams_enabled = false`; an explicit `true` aborts startup.
