# SoraNet private reads

The Rust orchestrator can retrieve public, immutable SoraFS objects through
three separately authenticated relays. The caller supplies a trusted manifest
digest, a validated CAR plan and an admitted ordered stream to the entry.
The relay executable still refuses production QUIC startup. No CLI, SDK,
gateway, VPN or streaming endpoint inherits this capability by advertising
a relay or selecting a route.

## Who learns what

| Participant | Observable information in this protocol |
| --- | --- |
| Client | Guard, middle, exit, pinned manifest, plan and verified bytes |
| Entry | Client network address and next relay |
| Middle | Entry and exit addresses |
| Exit | Middle address, manifest and chunk digests, public object bytes |
| Observer on a link | Timing, connection endpoints, direction, approximate volume |

The confidentiality goal assumes uncompromised client trust inputs and
non-colluding relay operators. The same exit can link repeated content.
An observer of both ends can correlate traffic. Routing through distinct
operators, hosting groups and autonomous systems reduces common control
only to the extent that governance verifies the evidence. No claim covers
network-wide observation, a malicious directory authority, hidden ownership
or an identifiable application protocol. Paid VPN leases and authenticated
gateway sessions have a separate [identity boundary](../soranet_vpn.md).

## Publication and route selection

1. Governance reviews a bounded, identity-sorted topology with a nonzero
   minimum exit bond. It commits the whole `DirectoryHead` under the
   `soranet_directory_v1` custom parameter. Its JSON value is the lowercase
   hex BLAKE3 digest of `iroha.soranet.directory.head.v1` followed by the
   canonical Norito head. The head includes the genesis-derived network ID,
   epoch, predecessor, snapshot digest, private-read puzzle policy, bond
   policy and one row per relay. `ReadPuzzle` commits the Argon2 memory
   cost, iterations, lanes, difficulty and minimum and maximum remaining
   lifetimes. The standard SoraNet puzzle parameter checks apply.
2. `DirectoryProof` requires a verified global Sumeragi block and a verified
   World snapshot at the same height and context. The client checks its
   independently trusted chain, network, schema, checkpoint floor and exact
   `world.parameters` preimage. The caller selects a fresh tip independently.
   Publisher-supplied pins alone can support local diagnostics only.
3. `DirectoryChain` validates snapshot bytes, issuer keys, signed SRCv2
   certificates and topology. Both snapshot and certificates must be active
   at the certified block time and at use. A proof from before activation
   cannot become usable through local clock advancement. The client demotes
   exits whose matching bond was inactive or insufficient at publication
   or at the certified block. Ownership and the bond ledger require independent
   checks at publication. A new head must advance the certified height and
   publication time, reference the previous head, and advance the epoch by
   one. A failed verification leaves the last accepted head unchanged. Its
   original expiry still applies.
4. A persistent client uses `DirectoryStore::create` once, then `resume`
   after restart and `update` for new proofs. An exclusive lock protects a
   bounded canonical Norito checkpoint in an owner-private directory. The
   checkpoint records the network, chain digest, schema, block height and
   context, epoch, head digest and publication time. It contains no selected
   guards or content identifiers. The same head can advance the height floor.
   At equal height the exact block context must match. A successor can replace
   an expired snapshot. After several rotations, `resume_with_history` checks
   each missed publication at its certified block time and requires the
   final snapshot to be valid now. It never exposes historical routes or
   persists a partial chain. Skipped epochs, conflicting evidence and missing
   or corrupted state fail closed. The store syncs the checkpoint before exposing
   the new directory. After an uncertain write the caller must reopen it.
   The in-memory API requires caller-managed continuity. Both APIs rely on
   independent freshness and trusted local custody. Rolling back the whole
   client profile and its independent trust inputs is outside this guarantee.
5. Client-local random sampling preserves eligible guard pins and samples
   without replacement within the best eligible class. Weights saturate at
   1,024 with floor one. A governed route requires three distinct operators,
   hosting groups and ASNs. Hops sharing an ML-DSA key, TLS SPKI pin or
   signed QUIC address are ineligible together regardless of the topology
   labels. A generic DNS endpoint overlaps IPv4 and IPv6 DNS endpoints for
   the same host and port. An IPv4 address and its IPv4-mapped IPv6 form
   also overlap at the same port. Comparison uses signed addresses without
   resolving names. The client rechecks the plan before connecting.
   A `RoutePlan` and its latency samples carry no transport authority.
6. Explicit route refresh admits at most 16 distinct pinned guards. A failed
   refresh retires existing paths and exposes no partial selection.
   Immediate lifecycle events contain the detailed route for the caller.
   The manager retains only the last 64 retirement reasons and optional
   aggregate latency snapshots, without route identifiers, addresses or
   timestamps. Debug output redacts pins and paths. The authenticated guard
   cache is plaintext. Protect the cache and detailed events as private data.

## Read protocol

`DirectoryChain::fetch_private` checks transport, compliance, plan geometry,
resource limits and integrity settings before the first connection. The
ordinary gateway and callback paths refuse mandatory SoraNet requests before
their own discovery or fetch I/O. A direct-only conflict fails the request.
Provider PQ preferences influence scheduling only. The private read protocol
always requires hybrid authentication and has no direct retry.

Ordinary fetches ignore private guard pins when ranking, weighting and
limiting providers. Public directory weights apply only to matching
provider IDs. Profile aliases cannot claim another relay's rank. Capacity
and reputation bonuses come from that directory. The base score counts
once, even when the directory has no matching entry. The
strongest eligible candidates are selected before the provider limit is
applied. A configured guard set still requires a current directory.
Direct polling of advertised HTTPS privacy feeds is opt-in.
Omitting `privacy_events` or setting it to `null` disables polling. An object
enables it, exposing the client's address and timing to feed operators.
Private reads never start this collector.

Each `serve_hop` call accepts one ordered stream after transport admission.
The transport owner authenticates the endpoint, rejects early data and
enforces connection limits, peer quotas and timeouts. This API opens no
listener. Connectors receive only the next relay identity and the
exact signed endpoint selected for its role. A TLS connector verifies the
certificate chain and selected server name, then uses
`RelayTarget::verify_tls_peer` to check ALPN and the leaf SPKI pin before
opening a stream.

### Admission at each hop

Before dialing the guard, the client builds three independent client
hellos and solves the [SoraNet Argon2 puzzles](../soranet_handshake.md#argon2-puzzle-service-snnet-6a).
The issued V1 ticket binds the descriptor commitment, the recipient relay
ID and this service-specific transcript hash

```text
BLAKE3.derive_key("iroha.soranet.private.read.admission.v1",
                  pow::derive_admission_transcript(hello))
```

This keeps the private-read ledger separate from the general relay ledger.
Even with the same hello and recipient, neither service can redeem the other
service's ticket. The hello in turn binds the directory head and role.
Each ticket is a 74-byte payload preceded by a big-endian 16-bit length,
immediately followed by that hop's framed client hello. Only the recipient
sees its ticket inside the preceding encrypted layers. No account, payment
credential or storage ticket accompanies the proof.

`ReadRelay::create` enrolls an exclusive, owner-private replay ledger per
relay. `ReadRelay::resume` requires the original durable history. The ledger
namespace follows the relay identity across directory rotations. A detected
change to the named lock permanently disables writes through that handle.
Each identity needs one authoritative ledger for this service. The operator
must protect that directory against rollback and concurrent replicas. The relay
checks the hello and the ledger before Argon2 verification and persists
each spent ticket before sending its handshake response. A competing copy
cannot verify concurrently on the same relay. Missing or corrupt history,
invalid proofs, occupied stream slots and exhausted ledger capacity fail
closed. The operator sets the stream and ledger limits. Keep the ledger TTL
at least as long as the approved maximum future skew. Durable ledger custody
currently requires Unix.

The process admits at most two simultaneous client searches and two
relay jobs on blocking workers. Each relay job holds its slot through
verification, durable ticket consumption and hybrid signing. A cancelled search stops
after the current Argon2 evaluation. No worker slot is recycled until its
work finishes. The earlier of the fetch deadline and 30-second circuit
deadline bounds puzzle generation. The client rechecks all three ticket
windows before the first dial and each ticket before extending the path.
Relays recheck the deadline before dialing the next hop and before
reading local content. Each writer checks both clocks before and after
writes, flushes and shutdown, including forwarding and the final encrypted
record. A late completion fails the operation. A ticket spent before a
timeout stays spent.

### Content and stream completion

The exit operator chooses public pins independently of requests.
`PublicReadSource` admits a pin after checking its canonical manifest, plan,
complete payload, CAR and PoR. Only the pinned manifest and its exact chunk
ranges are available. The response type binds both digests to the original
request, including when identical chunk bytes exist in multiple manifests.
The operator controls which sources remain available and caps their total
memory. Each payload is limited to 64 MiB.

* The client runs a fresh two-flight hybrid handshake with each hop through
  the preceding encrypted layers. Each flight uses a big-endian 16-bit length
  and at most 16 KiB. Ed25519 and ML-DSA-65 authentication binds the exact
  certificate bundle digest, descriptor, role, suite vector, ALPN and server
  name. The transcript's optional 32-byte binding is mandatory here. It is
  BLAKE3 over `iroha.soranet.private.read.v1`, the head commitment, relay ID
  and one role byte (entry 1, middle 2, exit 4).
* Every fresh session consumes its own key for one client-initiated
  bidirectional SNR1 stream at index zero. After authenticating each transit
  relay the client sends only the next 32-byte relay ID inside that layer.
  Only an encrypted `SCR1` from the authenticated exit establishes the path.
* The single-use request is 1,024 bytes. A big-endian 16-bit length precedes
  canonical Norito `ReadRequest` bytes and zero padding. The encrypted response
  carries a big-endian 32-bit object length and the object padded with zeros
  to a positive multiple of 16 KiB. Objects are capped at 4 MiB. Noncanonical
  padding, trailing data or a digest mismatch fails the read. The client
  closes its sending direction after one request. The exit requires EOF
  before accessing content. Relays propagate each FIN independently and
  the client requires EOF before returning bytes. Padding hides exact object
  lengths within each bucket. Timing and bucket counts remain visible.
* A path lasts at most 30 seconds and expires with its plan, directory or
  first expiring hop. Transit forwarding is bounded at 128 KiB upstream and
  8 MiB downstream. Each manifest or chunk uses fresh sessions. The client
  checks the pinned canonical manifest, plan, chunk lengths and digests,
  payload digest, CAR and PoR before returning any content. The eager limit
  is 64 MiB. The session deadline starts before plan validation. Synchronous
  verification may finish after that deadline, in which case the result is
  discarded.

## Qualification

The component tests in
[`private_fetch.rs`](../../crates/sorafs_orchestrator/src/soranet/tests/private_fetch.rs)
use signed synthetic World preimages and separate loopback listeners.
They cover checkpoint restart and rollback, [ticket replay, concurrency and rotation](../../crates/sorafs_orchestrator/src/soranet/tests/private_fetch/admission.rs),
shared relay keys, endpoint selection, pin substitution and a
[multi-chunk QUIC read](../../crates/sorafs_orchestrator/src/soranet/tests/private_fetch/quic.rs)
through three TLS 1.3 connections per circuit. Rotation invalidates old
plans and unspent proofs even if every key and puzzle cost stays the same.
The QUIC tests check FIN acknowledgement, a reset during the first chunk
and a fresh fetch with one stream slot per relay. The synthetic directory uses
low-cost test puzzles. Live governance, production puzzle costs and production
listeners remain unqualified.
Production requires independently operated relays, admission and resource
qualification, replay and rotation tests, failure injection and an assessment
of correlation under realistic workloads. The [strict DATAGRAM
scheduler](constant_rate_profiles.md) is separate from this ordered-stream
profile.
