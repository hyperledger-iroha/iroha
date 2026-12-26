---
title: SoraNet Transport Specification
summary: SoraNet services, their privacy limits, trust assumptions and shared connection layers.
---

# SoraNet Transport Specification

SoraNet carries selected Iroha traffic over QUIC relays with a hybrid post-quantum
handshake. This document says what each service protects, whom a user must trust and which
layers all services share. The linked documents own the details.

## Services

| Service | Path | State |
| --- | --- | --- |
| [Private reads](private_reads.md) of public SoraFS objects | Three relays | Implemented. No socket opens before QUIC is qualified |
| Exit streams for [Norito](../soranet_handshake.md#exit-stream-negotiation-routeopenframe) and [Kaigi](kaigi_over_soranet.md) | One relay | Gated like the relay, with further conditions of their own |
| [Paid VPN](../soranet_vpn.md) | One relay | Implemented. The helper and the relay are gated |
| [Constant-rate DATAGRAM profile](constant_rate_profiles.md) | One relay | Strict mode has a gate of its own. No released client uses it |
| Sessions between nodes | None | Nodes use the handshake to authenticate each other |

The [transport qualification](transport_qualification.md) defines the evidence that opens
each gate. An endpoint tag in the directory (`private-read`, `vpn`, `norito-stream`) names a
service. It grants nothing by itself.

## Who learns what

Only private reads separate the user from the request. The general relay does not extend a
circuit to a second relay.

| Party | Private read | Exit stream | Paid VPN |
| --- | --- | --- | --- |
| First relay | Client address. Not the exit or the request | Client address, service and channel | Client address, destinations, session and payment evidence |
| Middle relay | Neighbor relays | None | None |
| Last relay | Request and content. Not the client | The first relay is the last | The first relay is the last |
| Observer of the client's link | The relay, time, volume | The relay, time, volume | The relay, time, volume |

Not even a private read hides that a client uses SoraNet, when it does, or how much it
transfers. An observer of both ends of a path can match time and volume. The constant-rate
profile is meant to hide from an observer of one link whether a circuit carries data. This
claim still needs its [measurements](transport_qualification.md). The
[private-read table](private_reads.md#who-learns-what) names every party and the cases that
no claim covers.

## Trust assumptions

- **Directory authority.** Whoever holds `CanSetParameters` chooses the relays of every
  private read. See the [directory authority](private_reads.md#directory-authority).
- **Independent relays.** The entry and exit operators do not cooperate. The chain approves
  evidence for this. It cannot detect hidden common control. `directory issue` certifies only
  IP addresses for private reads. If another tool publishes a DNS name, the relay is compared
  by names, keys and approved labels, not by the network behind the name.
- **Chain finality.** A client starts from a checkpoint that it obtained independently. It
  accepts a directory only with a certified block and an authenticated World.
- **Local custody.** Owner-private files are neither read nor rolled back by others. This
  applies to relay keys, ticket ledgers, directory checkpoints and guards.
- **Clocks.** Validity windows use the local clock. Private reads tolerate a difference of 30
  seconds between client and relay.
- **Cryptography.** A recorded session stays confidential while either X25519 or ML-KEM
  holds. Relay authentication requires both Ed25519 and ML-DSA-65.

## Connection layers

- Base transport: QUIC v1 with TLS 1.3.
- Every post-handshake relay application stream is additionally protected by
  the mandatory SoraNet record protocol (`SNR1`). TLS protects the live QUIC
  transport; `SNR1` uses the hybrid handshake secret so recorded application
  traffic retains the negotiated post-quantum confidentiality guarantee.
  Direction- and QUIC-stream-specific ChaCha20-Poly1305 keys are derived with
  HKDF-SHA-256. The non-clone negotiated session key is consumed by one
  record-layer root so a safe caller cannot open a second nonce registry over
  the same session. Each record carries
  `magic("SNR1") || sequence(u64 BE) || plaintext_len(u32 BE) || ciphertext || tag`.
  The header is authenticated as associated data, sequences start at zero and
  must be contiguous, and plaintext length must be in `1..=64 KiB` before
  allocation. Zero-length records are rejected so authenticated input always
  makes application progress.
  Invalid, replayed, out-of-order, truncated, or unauthenticated records close
  the affected stream without exposing plaintext. Node-to-node SoraNet sessions
  use their existing equivalent ChaCha20-Poly1305 application framing.
  The interoperable v1 derivation is
  `HKDF-SHA-256(salt="iroha.soranet.record.hkdf-sha256.v1",
  IKM=session_key).expand(info, 32)`, where `info` is the byte concatenation
  `"iroha.soranet.record.chacha20poly1305.key.v1" || direction ||
  initiator || stream_kind || stream_index:u64be`. Direction is `0` for
  client-to-relay and `1` for relay-to-client; initiator is `0` for the QUIC
  client and `1` for the QUIC server; stream kind is `0` for bidirectional and
  `1` for unidirectional; and stream index is the QUIC stream number after
  removing the two type bits. The ChaCha20-Poly1305 nonce is four zero bytes
  followed by the record sequence as `u64be`. Each stream context may be
  derived only once per session. Implementations retain at most 65,536 used
  contexts per first-release session and reject reuse or capacity exhaustion.
- Relays reject TLS 0-RTT and VPN helper clients do not offer it, so relay or
  helper authentication and hybrid key derivation always complete before
  application streams can carry data.
- On top of TLS, the required `snnet.suite_list` capability selects one of the
  two first-release, two-flight hybrid suites: `nk2.hybrid.v1` or
  `nk3.pq_forward_secure.v1`. The retired Noise XX/three-flight transcript is
  not accepted. Both suites bind the authenticated directory identity,
  descriptor commitment, exact capability bytes, X25519 material, and ML-KEM
  material before deriving application keys.
- The classical schedule is contributory rather than cosmetic: both peers
  derive ordered X25519 `ee`, `es`, and `se` Noise-XX terms, reject any all-zero
  DH output, and length-prefix all three into the HKDF-SHA3-256 input before the
  suite's ML-KEM secret material. Changing any one contribution therefore
  changes the session key. NK2's relay confirmation comes from that same hybrid
  schedule; NK3's per-KEM confirmation tags remain transcript-bound checks of
  their respective ML-KEM secrets.
- Steps:
  1. **QUIC/TLS**: the connector checks the directory-authorized endpoint, TLS server name and leaf SPKI. The hybrid handshake derives the application session key.
  2. **Hybrid client flight**: the client sends the exact sorted capability
     vector, fresh nonce and ephemeral material required by its preferred
     suite. `NK2` carries the X25519 plus baseline ML-KEM contribution;
     `NK3` additionally binds its forward-secure ML-KEM commitment.
  3. **Authenticated relay flight**: the relay intersects capabilities,
     returns the selected suite and KEM material, and authenticates the exact
     transcript with both Ed25519 and ML-DSA-65 keys pinned by the certified
     directory. The client verifies both signatures and the descriptor
     binding before accepting keys. See the [relay authentication
     contract](../soranet_handshake.md) for the exact preimage.
  4. **Capability TLVs**: the transcript contains the governed
     `snnet.pqkem`, `snnet.pqsig`, `snnet.transcript_commit`,
     `snnet.suite_list`, relay-only `snnet.role`, `snnet.padding`, optional
     `snnet.constant_rate`, and reserved `0x7Fxx` GREASE entries. Unknown
     non-GREASE types, malformed payloads, duplicate singletons, repeated
     algorithm identifiers, unknown, retired, or duplicate suite identifiers,
     undefined flags, or vectors above 4,096 bytes are rejected rather than
     assigned fallback meaning.

## Admission

- Clients must send a `PowTicketV1` frame *before* the client hello unless they
  present a valid admission token. The frame is prefixed with a 16-bit length and carries:

  ```norito
  struct PowTicketV1 {
      version: u8,
      difficulty: u8,
      expires_at: u64,
      client_nonce: [u8; 32],
      solution: [u8; 32],
  }
  ```

  The fixed-width `client_nonce` slot is the domain-separated commitment
  `BLAKE3("soranet.pow.ticket_binding.v1" || u64be(len(descriptor_commit)) ||
  descriptor_commit || u64be(len(relay_id)) || relay_id ||
  u64be(len(transcript_hash)) || transcript_hash)`. The relay recomputes and
  compares it in constant time before Argon2id, then reconstructs the challenge
  by hashing the descriptor commitment, relay identifier, required admission
  transcript binding, exact commitment, and expiry. The general relay computes
  `transcript_hash` with `pow::derive_admission_transcript` over the exact
  serialized client hello including any resume hash. The dedicated
  [private-read profile](private_reads.md#circuit-protocol) further
  binds this digest to its service and requires a head and role commitment
  in the resume-hash field. The
  resulting digest must contain at least `difficulty` leading zero bits once the
  client-supplied solution is hashed with `Argon2id(memory_kib, time_cost,
  lanes)`. The first-release default is 6 bits and zero is invalid. Tickets
  must expire within `max_future_skew_secs` of the relay's
  clock and remain valid for at least `min_ticket_ttl_secs` seconds. The solver
  mints each Argon2 candidate against a freshly anchored expiry and discards a
  candidate if the clock moves backwards or the completed trial would leave
  less than the required remaining lifetime. A configured mint target must
  exceed the minimum remaining lifetime while remaining below the future-skew
  ceiling, preserving headroom for clock differences between peers. A relay
  persistently consumes the ticket fingerprint before accepting the handshake;
  a replay, concurrent duplicate, full replay store, or unavailable replay
  store fails closed. Missing or invalid tickets cause the relay to terminate
  the connection before it runs the hybrid handshake.
- Relays may also issue signed admission tokens to trusted clients. Tokens are
  sent as a standalone frame prefixed with the `SNTK` magic *before* any puzzle
  ticket and carry the relay identifier, handshake transcript hash, validity
  window, and an ML-DSA-44 signature from the configured issuer. When a token is
  presented and verifies against the active policy (including revocation
  checks), the relay skips the puzzle requirement for that handshake. Tokens are
  single-use: relays store consumed `token_id_hex` entries in a bounded replay
  ledger configured by `pow.token.replay_store_capacity` and the mandatory
  durable `pow.token.replay_store_path`. Retention covers the maximum token TTL
  plus both clock-skew edges (`max_ttl + 2 * clock_skew`). Active entries are
  never evicted: an unreadable, malformed,
  unwritable, or exhausted ledger fails startup or rejects admission instead of
  admitting a replay. The first-release ledger ceiling is 65,536 entries. Its
  capacity-derived byte limit and explicit Norito allocation budget are checked
  before replay maps are allocated; the final path component must remain a
  stable direct regular file and cannot be a symbolic link or reparse point.
  Each relay identity must have one authoritative ledger;
  a process-lifetime exclusive sidecar lock rejects a second owner, and cloned
  active replicas with independent stores are invalid. The Prometheus counter
  `soranet_token_verify_total{issuer,relay,outcome}` records accepted/replay/
  mismatch/expiry outcomes for dashboards and alerting.
  The token body includes a reserved `flags` byte (must be `0` in v1) and
  requires `issued_at < expires_at` for a non-zero validity window.
- Transcript binding:
  - Relay authentication binds the exact ALPN, TLS server name and authenticated metadata digest. It makes no TLS exporter claim.
  - Ticket and token admission binds the whole client hello. A caller-provided
    resume hash alone cannot authorize a different hello.
  - Ticket/token validation and single-use consumption complete before the relay
    validates or encapsulates client ML-KEM material.
  - Downgrades are rejected during handshake verification. Keep per-session transcripts out of shared telemetry.
- If the post-quantum negotiation fails, the connection ends. There is no classical-only fallback.

## Capabilities

The handshake carries capability TLVs with a 16-bit type, a 16-bit length and a value. The
[capability registry](capability_registry.md) defines every type, its flags and the
downgrade rules. Unknown types outside the reserved GREASE range end the handshake.

## Directory

The relays, their keys, roles, endpoints and handshake suites come from SRCv2 certificates
that two issuer signatures protect. A snapshot holds the certificates of one publication.
Private reads accept a snapshot only through the certified
[directory head](private_reads.md#directory-authority). The other services use a snapshot
digest from their own configuration. The [publisher guide](directory_publisher_plan.md)
describes the tools.

## Blinded cache labels

A SoraFS gateway can resolve a manifest by the label
`BLAKE3("soranet.blinding.canonical.v1" || salt || cid)` in the header
`Sora-Req-Blinded-CID`. The salt is public, so anyone can compute the label of a known
object. The label partitions caches by epoch and hides nothing from the gateway. Private
reads do not use it. Gateways load salts from a local directory
(`torii.sorafs_gateway.salt_schedule_dir`). Automatic
[salt publication](../soranet_salt_plan.md) is not implemented.

## Telemetry

The relay exports Prometheus metrics on its authenticated loopback admin listener. For the
handshake these are `soranet_handshake_{success,failure,throttled,capacity_reject}_total`,
`sn16_handshake_mode_total{handshake}`, `sn16_handshake_downgrade_total{reason}`,
`sn16_puzzle_verify_seconds` and `soranet_token_verify_total{issuer,relay,outcome}`. No
label names a client.

The optional [privacy feed](privacy_metrics_pipeline.md) aggregates circuit events in time
buckets and suppresses low counts. A [count threshold](reports/privacy_metrics_dp.md) does
not count users and gives no differential privacy. Session transcripts and client addresses
stay out of shared telemetry.
