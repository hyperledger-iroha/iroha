# Trust Gossip Capability

The trust-gossip plane carries signed trust hints about peers (scores, bad-gossip penalties,
unknown-peer penalties) and is intentionally separable from peer-address gossip. This note captures
the capability semantics, gating rules, and operational expectations for both public (NPoS) overlays
and permissioned deployments.

## Decision

We keep the unknown-peer penalty enforced (rather than removing the surface) so permissioned
deployments can reject off-topology trust spam without affecting peer-address gossip. Public (NPoS)
overlays remain penalty-free for unknown peers: they ignore a record about one. Operators should watch
`p2p_trust_penalties_total{reason="unknown_peer"}` and the `trust_min_score` floor for unexpected
drops; scores decay toward zero per `trust_decay_half_life_ms`, allowing recovery without manual
intervention.

## Bounds on what a peer can make a node keep

A trust record is signed by the peer that sends it, and any connected peer can send one. What a
message can change is therefore tied to the roster, not to the sender:

- A node signs one record per peer it trusts. A message with more records than the larger of 98
  (the default connection capacity plus the node itself) and the receiver's own trusted set is
  refused whole, without a penalty: an operator who raised the connection capacity can configure
  more peers than that.
- On a public (NPoS) overlay a record counts only when it is about a validator or a configured
  peer. Records about any other identity are ignored, unpenalized and unverified, so the trusted
  set never leaves the roster and the configured peers.
- On a permissioned overlay a trusted sender can still introduce an identity outside them, until
  the trusted set holds 98 peers. Validators and configured peers always fit; a roster that grows
  past the bound displaces introduced identities.
- A signature is checked only for a record that would change the trusted set or the sender's
  score. A replayed message, and a message padded with records about peers that are already
  trusted, costs no signature check.
- Scores are kept for validators, configured peers and trusted senders. A sender that is none of
  these is never scored; its message ends at its first bad signature. Reading the score of an
  identity never creates an entry for it.

## Capability model

- Two configuration flags participate in capability negotiation:
  - `network.trust_gossip` – local intent to send/receive trust gossip; defaults to `true`.
  - `network.soranet_handshake.trust_gossip` – handshake advertisement; defaults to `true`.
- The handshake ANDs the two flags from each side. Trust frames flow only when **both peers** set both
  flags to `true`. If either side disables the capability, trust gossip is skipped end-to-end while
  peer-address gossip remains unaffected.
- Topic classification is explicit: `NetworkMessage::PeerTrustGossip` maps to `Topic::TrustGossip`,
  and peer-address gossip stays on `Topic::PeerGossip`. Caps/backoffs/relay TTLs are unchanged and
  still shared with peer gossip.

## Send/receive behaviour

- **Send path**
  - Posts/broadcasts on `Topic::TrustGossip` are rejected immediately when the local capability is
    off, emitting `p2p_trust_gossip_skipped_total{direction="send",reason="local_capability_off"}`.
  - When the remote peer did not negotiate trust support, the frame is skipped before queueing,
    tagged with `reason="peer_capability_off"`, and logged at debug level. Peer-address gossip
    continues on the existing Low queue.
- **Receive path**
  - Trust frames are dropped before cap/size enforcement when the local node disabled the capability
    or when the connection was negotiated without trust support. Drops increment the same skip
    counter with `direction="recv"`.
  - Topic caps/backpressure stay intact: trust and peer gossip still share the Low queue and
    `max_frame_bytes_peer_gossip`, so capability gating cannot starve peer gossip.
- **Relay**
  - Relay TTL and forwarding rules mirror peer gossip. Hubs forward trust frames only for peers that
    negotiated trust support; otherwise frames are skipped with the same telemetry labels.

## Configuration checklist

- Public/NPoS overlays: leave both knobs enabled so trust scores propagate network-wide. The skip
  counter should remain at zero; investigate any increments as potential misconfigurations.
- Permissioned overlays: set `network.trust_gossip=false` to suppress trust exchange without touching
  peer-address gossip. Expect `p2p_trust_gossip_skipped_total` to tick up when peers attempt trust
  frames; this is expected and confirms the capability gate.
- Templates: `specs/references/peer.template.toml` now exposes `trust_gossip` under `[network]`
  alongside trust decay/penalties. The config reference documents both knobs and the skip counter.

## Telemetry and diagnostics

- Skip counter: `p2p_trust_gossip_skipped_total{direction,reason}` increments on both send/receive
  drops (`local_capability_off` and `peer_capability_off`). Use it to alarm on unexpected trust
  suppression in public mode and to verify capability gates in permissioned mode.
- Trust scoring metrics: `p2p_trust_penalties_total{reason}`, and one `p2p_trust_score{peer_id}`
  and one `p2p_trust_decay_ticks_total{peer_id}` series for each validator and configured peer.
  Other identities get no per-peer series.
- Logs: debug-level entries accompany capability drops; peer gossip continues, so drops should not
  correlate with address-gossip stalls.

## Non-goals

- No throttling changes: the capability does **not** introduce new rate limits or Low-queue caps.
  Peer-address gossip uses the existing `PeerGossip` topic and caps.
- No peer-address suppression: disabling trust gossip never affects address gossip or relay target
  selection. Mixed deployments (one trust-enabled, one disabled) still exchange addresses and stay
  connected.
- No ABI toggles: trust-gossip opcodes/syscalls remain shipped unconditionally; the capability only
  gates whether frames are sent/accepted on the wire.

## Test surface

- Unit: `trust_gossip_allowed` rejects trust frames when the capability is off.
- Unit (`crates/iroha_core/src/peers_gossiper.rs`): `npos_public_sender_cannot_grow_trust_state`,
  `replayed_trust_message_costs_no_signature_check`, `introductions_stop_at_the_trusted_set_bound`,
  `trust_message_above_the_record_bound_is_refused_whole`, `roster_growth_displaces_introduced_peers`
  and `trust_book_reads_do_not_create_entries` cover the bounds above.
- Integration: `crates/iroha_p2p/tests/integration/p2p_trust_gossip.rs` covers:
  - Trust disabled → trust frames dropped both directions while peer gossip still flows.
  - Trust enabled → trust frames delivered end-to-end under existing caps/fanout.

These behaviours are deterministic and hardware-independent; skips are counted and logged, not
retried.
