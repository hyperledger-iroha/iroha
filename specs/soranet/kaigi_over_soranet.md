# Kaigi over SoraNet

The relay rejects every Kaigi exit route before opening a catalog or forwarding
traffic. The Rust SDK in `crates/iroha/src/kaigi.rs` handles encrypted pairwise
and group media over application-supplied transport. Every endpoint needs
the current authenticated record, each original account's active signer and
committed time. A public summary or a peer's claim cannot establish membership.
Drop the keys on loss of trusted state. Single-key accounts, including ML-DSA,
authenticate the handshake. Ephemeral X25519 and ChaCha20-Poly1305 provide
classical confidentiality. The application still needs a transport and a
trusted source of membership changes.

## Certified private membership

On a network with the native keyed State profile, the Rust SDK's
`kaigi::certified::CertifiedKaigiMediaRoster` reads a private call from Torii.
The application supplies a fresh independently verified Global block and
the trusted selected State schema. The reader verifies the `world.domains`
row, then the `world.accounts` rows for the host and occupied seats. It binds
every lookup to the same block, uses the header time, and rejects rollback
or a different decision at an already observed height.

The signed reader needs [State read authority](../ledger_state_finality.md)
for the entire domain and each required account row. These grants expose
other domain metadata too. Joining a call grants no such permissions.
The reader supports original, registered single-key signers. After account
rekeying, a missing original row stops delivery because these proofs alone
cannot establish the complete successor lineage.

Keep one reader per local endpoint and call. Use the verified view's
`host_signer()` and `signers()` to obtain the host's signing account ID and
the full set of active signer IDs. A successful read establishes membership
at that block. The handshake checks each supplied key against those IDs.
To require the host, bind the publisher key with
`view.host_signer().bind_signer_key(publisher)` before accepting the offer.
The application tracks finality and restores its checkpoint across restarts.

Polling `refresh` invalidates the previous view. A successful refresh with
unchanged membership preserves the local sessions. A failed or cancelled
refresh breaks continuity, including when the second batch fails after the
domain proof succeeds. Discard pending offers, pairwise channels and group
keys and start fresh handshakes. A different reader or an independently
constructed view cannot resume those channels. The local binding stays off
the wire so each endpoint can authenticate membership independently.

Permission revocation stops subsequent reads. It cannot erase keys already
delivered to a listener. To remove a listener, commit the eviction, revoke
unneeded read grants and distribute fresh group keys to the remaining signers.

## Membership and media keys

For a private call, `KaigiMediaRoster::from_private_record` computes a common
epoch from the retained participation ledger. Start at one, add twice each
original seat's sequence minus two, and add one for each occupied seat.
A join, voluntary departure or host eviction advances the epoch. A departure
followed by a rejoin advances it twice even when nobody observes the intermediate
roster. Invitations and usage reports leave the epoch unchanged. Transparent
rooms discard departed seats, so callers of `from_committed` supply their
own authenticated membership counter. Both paths also bind the network,
call, roster, original owners and active signing accounts.

Each pair starts with authenticated Norito key updates. Pairwise media derives
a fresh content key for each frame from a directional transport secret.
For group delivery, use one publisher per speaker. The sender performs a
fresh pairwise handshake with every other active signer, including the host
when a participant speaks. `KaigiGroupPublisher::start` requires exactly that
set and consumes all the publisher channels. It returns one recipient-specific
key packet per listener. Deliver only the corresponding packet to each listener
and keep those packets for retransmission until acknowledged.

Each packet carries a Norito `ContentKeyUpdate` wrapping the same random
32-byte group content key under the recipient's dedicated transport key.
The single-use key ID and first segment are both one. The speaker's account
certifies the roster digest, speaker key, ephemeral Ed25519 signing key,
issue time and BLAKE3 digest of the content key. A successful
`KaigiGroupReceiver::accept` destroys the viewer's pairwise keys. The packet
can never install a key twice on that channel.

The speaker signs each encrypted frame, binding its channel, sequence and
ciphertext. Send the same bytes to all listeners. Each listener checks the
signature before decryption. Knowing the shared decryption key does not confer
speaker authority. A listener can still copy plaintext. Recipients can be
linked by their common sender certificate and identical ciphertext.

Pairwise and group receivers tolerate loss and discard reordered or repeated
frames. Rekey on changed membership, changed signing accounts, 64 MiB of
payload or five minutes on either clock. Retire prior streams on replacement.
This profile supplies neither post-quantum confidentiality nor an exit route.
The optional usage receipts apply to pairwise channels only.

## Exit relay behaviour
- Token-bearing Kaigi filesystem routing is disabled in V1. Relay configuration
  rejects `kaigi_stream.spool_dir` at startup, and a route-open fails even when a
  route is configured. There is no static/read-only exception.
- The `RouteOpenFrame` stream tag `0x02` selects the Kaigi exit path. Its second
  byte is reserved and must be zero; it is not an authentication assertion.
  The relay records the configured public GAR category for diagnostics, then
  returns `FilesystemPublicationDisabled`. A missing configured route returns
  `StreamDisabled`. Neither read-only nor authenticated records are admitted.
- The disabled adapter code derives room identifiers by BLAKE3-blinding the
  `{channel_id, route_id, stream_id}` tuple after a future route has passed the
  missing proof and revocation boundaries.
- `exit_multiaddr` is retained only as signed diagnostic metadata. Exit adapters
  dial the operator-configured exact canonical `wss://` `hub_ws_url` and never
  convert, redirect, or fall back to any catalog address. Configuration rejects
  plaintext WebSockets, userinfo, queries, fragments, authority escapes, ambiguous or
  non-canonical hosts/ports, and zero ports. The exit token is attached only
  after the exact configured TLS WebSocket handshake succeeds. Compliance
  logging records the channel, route, stream, room id, GAR category, diagnostic
  multiaddr, and configured exit target for every future admitted open.

## Local proxy bridge (browser/SDK)
- The optional bridge requires an explicit public spool and policy. Configure
  `--local-proxy-kaigi-spool=DIR` with `--local-proxy-kaigi-policy=public`.
  It streams a local file such as `DIR/kaigi/<target>.norito` and acknowledges
  `room-policy=public`. The proxy client credential does not prove call membership.
- Missing, unknown and authenticated policies fail configuration. Keep nonpublic
  files out of every public spool. Bridge mode alone never enables a Kaigi spool.

## Operator checklist
- Omit the retired `[streaming.soranet]` node table and relay
  `kaigi_stream.spool_dir`. Either configuration is a startup error in V1.
- Re-enablement requires a replay-protected RouteOpen proof binding viewer
  authority, selected route, and authoritative segment plus a durable
  unpublish/tombstone lifecycle. The intended custody contract is a direct
  effective-UID-owned mode-`0700` directory chain with no named symlink
  component and one direct single-link mode-`0600` channel-bound token file,
  published through private write-sync-atomic-replace-directory-sync steps.
- Validate proxy bridging locally with
  `cargo test -p sorafs_orchestrator --features local-quic-proxy kaigi_bridge_streams_spool_payload_with_policy`
  to exercise the spool, cache tags, and policy acknowledgement.
- Treat any Kaigi exit-routing activity in V1 as a configuration error; no GAR
  category is active while token-bearing filesystem routes are disabled.

## Outstanding work

Nothing consumes `KaigiRelayHop.hpke_public_key` yet: no client seals to it and
no relay opens with it. The disabled adapter (`handle_kaigi_stream`) is compiled
out and no longer builds against its surroundings. Enabling routing needs:

1. **A trust model (owner decision).** Who issues a viewer's route credential, how
   much an exit relay may link across viewers, what replaces a media "segment" for
   a live call, and who operates the hub the exit dials.
2. A route-open proof type bound to relay, channel, route, stream and validity
   window, carried in a `RouteOpenFrame` that is a fixed 34 bytes today. The VPN
   helper ticket (`VpnHelperTicketV1`) is the closest template: issuer-signed,
   relay-bound and replay-reserved.
3. Session binding through the circuit's handshake transcript hash, a verifier and
   its configuration, and a replay ledger on `PersistentReplayLedger`.
4. A revocation decision. Short-lived credentials alone are small; durable
   tombstones with a publisher are large.
5. Reviving the exit adapter, then building the hub receiver and the client dial
   and sender, neither of which exists.
