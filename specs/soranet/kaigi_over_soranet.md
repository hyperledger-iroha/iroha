# Kaigi over SoraNet

Members of a [typed Kaigi call](../kaigi_sessions.md) exchange end-to-end encrypted
media. A member reaches a *hub* through one SoraNet exit relay, and the hub copies
encrypted payloads to the other members. The ledger, validators and Torii carry no media.

| Part | Source |
| --- | --- |
| Credentials, records, bounds and close codes | `crates/iroha_data_model/src/soranet/kaigi_route.rs` |
| Membership, media keys, rooms and ticket issue | `crates/iroha/src/kaigi/` |
| Hub, `kaigi-hub` command and route client | `crates/iroha_kaigi_route/` |
| Exit relay | `tools/soranet-relay/src/runtime/kaigi.rs` |

A relay without a configured hub refuses every Kaigi route. The relay's production QUIC
listener stays unavailable pending [transport qualification](transport_qualification.md).
The process worker below exercises the listener on loopback. It cannot bind a public address.

## Trust model

| Party | Learns | Can do | Cannot do |
| --- | --- | --- | --- |
| Call host | Members' accounts, which relay each one uses and when it connects | Issue and end sessions | Open a channel that no hub granted |
| Relay | Member's IP address, hub, channel, session, sizes and times | Drop, delay, count, close | Read, change or forge media, act for a member, dial an address outside its configuration |
| Hub | Relay, channel, sessions, who sends to whom, sizes and times, members' media public keys and seat tags | Drop, delay, misdeliver, refuse | Read, change or forge media, learn an IP address or an account on its own |
| Validators | Accounts, seats and media-key hashes from the ledger | | See a route, a ticket or media |

- **Confidentiality and authenticity of media** hold end to end. Neither the relay nor
  the hub is trusted for them. Media key agreement requires both X25519 and ML-KEM-768.
  Authentication still depends on the media signatures and one-use Ed25519 keys. This
  construction makes no claim of fully post-quantum authentication.
- **Anonymity** is limited to the split in the table. Relay and hub together link an IP
  address to a session, and with the host to an account. Someone who can read
  the roster on the ledger can match a media key that the hub sees to a seat. One relay
  is not onion routing.
- **Unlinkability**: each circuit uses a new route key and a new session. The same IP address,
  the same channel and the same media key still link sessions.
- **Traffic analysis** remains possible. The relay and hub see timing and can read the
  frame length. Frame padding and the strict member-to-relay schedule cover different
  observations. Neither hides which sessions share a hub.

The relay descriptors, the 3 to 8 hop manifests and the HPKE keys on the ledger advertise
operators. This route uses one hop, and nothing in it consumes those HPKE keys.

### Decisions for the product owner

The implementation follows the recommended defaults. Product-owner confirmation is outstanding.

| Question | Implemented | Consequence |
| --- | --- | --- |
| Who issues a member's credential? | The call host, with a key made for this call | No further party learns who is in a call. The host must be reachable when a member connects or renews. |
| Who operates the hub? | Any operator that signs a grant for the host's key. A relay operator lists the hubs it serves. | A hub cannot be used without its operator's consent, and a relay is no open proxy. |
| How much may one relay link? | IP address to a session name | Hiding this from a relay needs several hops, with more delay and cost. |

## Media keys and rooms

[Certified membership](../kaigi_sessions.md#who-may-read-a-call) gives each member the owner,
media-key hash and epoch of every seat. Every media operation takes this view. A view
after a failed read, an earlier view or another reader's view is refused. Drop all
channels when trusted State is no longer available.

A pairwise handshake signs both owners, both media keys, the call instance, the epoch and the
roster digest. The ledger does not prove that a member holds the key that its seat names.
A member who names someone else's key cannot answer a handshake for it.

The SDK uses `iroha_crypto::hybrid::HybridSuite::X25519MlKem768ChaCha20Poly1305`.
The publisher offers fresh X25519 and ML-KEM public keys. The listener returns a fresh
X25519 public key and the ML-KEM ciphertext. Both messages carry media-key and one-use
Ed25519 signatures. Missing or invalid components abort the exchange without a classical
fallback.

`KaigiGroupPublisher` makes one stream for each speaker. Listeners get the same random
32-byte group key, each wrapped for its own pairwise link, and then the same signed
frames. Every group key comes with a new signing key, so a listener who holds the group key still
cannot speak for the speaker. The speaker's media key signs a one-use key in each handshake, and
that key certifies the signing key to the one listener. A key package therefore stays below 512
bytes, also with a post-quantum media key. A listener can copy what it received.

- Every change of the epoch ends the group key. Someone who left cannot open what follows,
  and someone who joined cannot open what was said before.
- Links between members who stay remain valid for at most five minutes. A speaker sends a new
  group key over them and needs a handshake only with members who are new, changed their key or
  have an old link.
- A group key also ends after 64 MiB or five minutes.
- A seat holder who does not answer gets no key and stops nobody else. Every member can have one
  unanswered offer, and gets the next one after 15 seconds at the earliest, whatever it sends.
- Receivers tolerate loss and refuse reordered or repeated frames.

`KaigiRoom` runs this for a whole call and does no input or output. A member proves its seat with a
claim that its media key signs for one transport session. Only speakers ask for claims, and
listeners answer them, so the traffic grows with the pairs of a speaker and a listener and not
with the square of the room. The answer also says whether the listener still has the speaker's key,
so an application that was restarted gets a new handshake at once. A member who cannot use what a
session sends asks it, after two seconds, for its claim, a new handshake or both.

`KaigiLive` drives a room, the certified reads and a transport together. Media goes on during a
read for [at most ten seconds](../kaigi_sessions.md#who-may-read-a-call). When the view ends, so do
all of the member's keys. After the next successful read it makes new handshakes over the same
connection, and the others need no part in that.

## Credentials

| Object | Signed by | Binds |
| --- | --- | --- |
| Grant | Hub | Hub, channel, issuer key, most sessions, most bytes, window of at most 25 hours |
| Ticket | Issuer (the host's route key) | Grant, relay, holder key, one-use session, generation, bytes, broadcast right, windows |
| Open or renewal proof | Holder (one member's route key) | Ticket digest, circuit transcript, transport profile and stream or lane ID |
| Hub close | Granting hub | Opening ticket digest, holder challenge and terminal code |
| Hub proofs | Relay and holder | The hub's fresh nonce, the ticket and the session |
| Revocation | Issuer | Channel, increasing sequence, lowest valid generation, ended sessions |

A ticket opens its route within two minutes and holds it for at most 15. No object
names an account, a call or a network. The host gives a ticket to whoever signs a request with
the media key of a present seat. It keeps no ticket for a member who left, and its next
revocation names all of that member's sessions. One member gets at most 16 tickets whose time has
not run out, also if it leaves, returns or changes its media key. A revocation names at most
1,024 sessions. If more ended, it ends them all, and the members who stay get new tickets.

When the call is over, the host closes the channel for everybody with
`KaigiRelayChannel::end_call`. If it does not, the sessions end with their tickets.

Credentials use canonical Norito and strict Ed25519. Every message has a length limit, and an
unknown record, field value or signature closes the route.

## Opening a route

1. The member completes a SoraNet circuit handshake with the relay. Only then does it ask the
   host for a ticket, so a relay that does not answer costs none of its 16, and the relay's puzzle
   takes nothing from the opening window. Without an answer from the host, the circuit waits. The
   member opens one exit stream or strict lane and sends the fixed `RouteOpenFrame` with
   tag `0x02` and the channel, then an `Open` record. Circuit records or strict cells
   encrypt and authenticate these bytes.
2. The relay checks, in this order, the configured hub, grant, ticket, holder proof over this
   circuit and path, windows, stored revocation and free capacity. It then records the use of
   the ticket on disk and writes the compliance record. It dials only after both succeeded.
3. The relay makes one TLS 1.3 WebSocket connection to the exact `wss://` address in its
   configuration. It follows no redirect and has no fallback.
4. The hub sends a nonce. The relay signs it, and the hub verifies the grant, ticket, relay and
   its own ledger of used tickets. It records the use on disk before it answers `Accepted`.
5. The hub challenges the holder through the relay. Only a member that proved its key gets a
   label, is shown to the others and may send. A relay has a quarter of the hub's places for
   openings, and a member that has not answered yet takes none of them. It counts against its grant.

A member renews on the same path with a new ticket for the same relay and key. Its label
stays. Without a renewal the route ends with `Expired`.

A relay and a hub each keep used tickets until their opening windows end, and the newest
revocation of every channel until its grant ends. Both stores are owner-private, locked and
replaced atomically. A damaged, missing or foreign store stops the start.

One channel can occupy at most half of a relay's ledger, and no more than four entries for each
session of its grant. It can also have at most half of the routes that the relay carries at a time.
Its next ticket gets `Busy`, and a ticket refused for lack of room stays unused. Two channels with
large grants can still fill a relay together.

All channels of a relay share room for 65,536 ended sessions. The relay drops the sessions that a
revocation names after 15 minutes, when no ticket for them can hold. While there is no room, it ends
the session that brings a revocation with `Busy`, and the host turns to the next relay.

An issuer must not date a ticket ahead of the time it signs it. A verifier cannot see this, and a
relay could forget that such a ticket was revoked. The hub keeps the names until the grant ends and
refuses it. An issuer whose clock was ahead ends those tickets by raising the generation.

## Path binding, padding and accounting

The holder signs the digest of its ticket, the authenticated handshake transcript, one
profile tag and the big-endian 64-bit ID under separate opening and renewal domains.
`quic.stream.v1` uses a client-initiated bidirectional QUIC stream ID greater than zero.
Stream zero belongs to admission. `strict.core.exit.bulk.v1` uses a nonzero logical lane ID
on the authenticated Exit channel with class Bulk. Application, control and measurement
lanes cannot open Kaigi routes. Both profiles share the same durable ticket replay key.

A `Frame` body consists of a four-byte big-endian length, that many canonical Norito bytes
and the minimum zero fill needed to reach a multiple of 1,024 bytes. A body cannot exceed
65 KiB. Receivers reject nonzero fill, extra blocks and noncanonical encodings. Other
records retain their own length limits. Ordinary QUIC additionally accepts only all-zero
padding DATAGRAMs of the size selected in the relay's signed capabilities, with 4 KiB of
receive buffering. The relay's global padding budget applies.

The strict client requires an explicit loopback address and a signed strict Core response.
After admission it uses one Exit lane, ID 1, with no unscheduled streams. It sends at
most one authenticated 1,024-byte DATAGRAM per 5 ms slot. Payload, repair, acknowledgements
and cover share the schedule. A late or blocked slot is skipped. A one-second gap ends
the circuit. Replayed cells never extend that deadline. Both directions use the shared
`iroha_crypto::soranet::constant_rate` codec, its 128-delivery credit window and bounded
repair. The client queues four outgoing fragments and holds inbound credit while a
reader stalls. The Core relay admits at most eight constant-rate neighbours and twelve
lanes per circuit, subject to its other admission and route quotas.

The relay charges the ticket in both directions for each forwarded frame and for member
revocations. An ordinary record costs its body length, including all frame padding. A
strict record reserves `1024 * ceil((5 + body_length) / CONSTANT_RATE_MAX_PAYLOAD_BYTES)`
bytes. Five bytes cover the route header. This deterministic reservation is independent of
fragmentation and scheduling. Cover, retransmissions and extra fragments use the circuit's
fixed slots and consume no new ticket credit. Traffic counters measure body bytes.
A failed debit ends the session with `Budget`. An authenticated revocation still takes
effect. Opening, renewal and terminal records have separate size and admission limits.
A renewal resets the budget only when the hub accepts it.

## Delivery

The relay holds at most one record in each direction and reads the next after it wrote
the last, so a slow reader slows its own sender and no other route.

The hub copies a payload to a named session, or to all others if the ticket allows it. It
never waits for a receiver. Each receiver has a bounded control queue and a bounded media
queue. New media replaces the oldest, and the receiver learns how much was lost. A receiver
whose control queue is full ends with `Slow`, and one that takes nothing for 30 seconds ends
too. A token bucket limits each sender before its payload is copied.

Channels share the hub's queues fairly, but not its processors or its network link. A call with a
large grant can slow the others when many of its members broadcast at their full rate. The operator
bounds this with the sessions it grants.

The hub pings each relay every 15 seconds. A relay that hears nothing from the hub for 45 seconds
ends the route as `Unavailable`, so that a member who only listens notices a hub that vanished.
The hub ends a session whose relay has been silent for two minutes.

Labels are unique in a channel for the life of the grant. Labels, arrivals and departures are
the hub's statements. The media layer proves who speaks and does not rely on them.

## Endings and recovery

| Code | Meaning |
| --- | --- |
| `Left` | The member ended the route |
| `Refused` | A credential or record was invalid or already used |
| `Revoked` | The issuer ended the session or its generation |
| `Expired` | A window or lease ended |
| `Budget` | The ticket's bytes are used up |
| `Slow` | The member did not read |
| `Busy` | No capacity |
| `Unavailable` | A hub, store, log or clock failed |

Whatever the code, a member that did not leave gets a new ticket and tries the next relay. It stays
with its relay only while the host gives it no ticket.

A connection that ends without a code is an interruption, also when a relay stops in order.
The client moves to the next relay with delays that double up to 30 seconds and carry random
jitter. It gets a new label. Media links stay valid while the roster is unchanged. The transport
does not repeat payloads across sessions, and `KaigiRoom` repeats what had no answer.

After a successful join the hub signs its terminal code in a `HubClose` record (kind 7).
The signature binds the digest of the opening ticket and the challenge in the verified
hub hello, even after renewals. The relay checks the ticket and signature and forwards the
proof unchanged. The member also checks the challenge and reports `RouteError::HubClosed`.
An unsigned refusal before join, a relay's own `Close` or a silent interruption has no
hub attribution. A malformed proof fails the route. A relay can suppress any ending.

All endings are recoverable. Only the member's own certified view ends a call or removes
the member when the call is over, the seat is gone, or it names another media key. A host
that refuses a ticket may be some blocks behind, so the client asks it again.

`KaigiRelayChannel` (feature `kaigi-soranet` of the `iroha` crate) connects a `KaigiLive` call to all
this. The host's `KaigiRouteDesk` answers ticket requests, which the application may carry over any
channel, and passes revocations to the hub after each certified read.

## Operation

The relay reads `exit_routing.kaigi_stream` ([configuration](../references/configuration.md)).
Without a hub in the list it opens no store and refuses every route.

Build the operator command with
`cargo build --release -p iroha_kaigi_route --features hub-cli --bin kaigi-hub`.
The hub library remains available in the default build.

The hub's operator runs `kaigi-hub identity`, `kaigi-hub serve --config hub.json` and, for each
call, `kaigi-hub grant`. Give the grant more sessions than members, because a session whose
relay vanished keeps its place for a while. Let only relays reach the hub's port.

- **Hub address.** A hub may be public, on the relay's host or on a private network. For each
  route the relay resolves the host of `ws_url` once, checks every address of the answer and
  dials only those. If one of them is the unspecified address, a multicast or broadcast address
  or in a documentation range, it dials nothing: the member gets `Unavailable` and the relay logs
  `Kaigi hub is unreachable` with the kind `PermissionDenied`. The TLS certificate for the name
  in the URL, under the pinned or the platform authorities, decides whether the peer at a
  dialled address is the hub.
- **Clocks.** Both ledgers remember the latest time they saw, and refuse every ticket that ends
  before it. This also covers revocations that a clock ahead made them forget. While they run, a
  relay and a hub whose clock went back answer `Unavailable`, so members move on. Neither starts
  with a store that is more than 30 seconds ahead. Correct the clock, or wait. To start earlier
  with a correct clock, stop the process, wait two minutes, which is the longest open window of a
  ticket, and move its Kaigi stores away: both files of the relay, or the state directory of the
  hub. This needs the rule above that no ticket is dated ahead.
- **Stores.** Otherwise never copy, share or delete one. Replace a lost store together with the
  identity, or a ticket of the last two minutes can be used again.
- **Rate.** Each opening waits for a disk sync, so the sync rate bounds how fast a room fills
  after a restart.
- **Logs and metrics** hold no ticket, session, holder key or payload. Compliance records hold
  keyed hashes.

## Isolated listener

Build the qualification worker with
`cargo build --locked -p soranet-relay --features dev-tools,loopback-testing --bin soranet-relay-loopback`.
Its `--config PATH` must specify an Exit on `127.0.0.1:0`, pinned local WSS hubs, and no
admin, VPN or private-read listener. It loads the usual relay identity and directory and
runs the same QUIC admission, replay, routing and orderly shutdown code. The worker and
hub report their bound addresses as `listen=ADDRESS` on stdout. For a strict run use
`--strict` with the default Core profile, no configured constant-rate capability, and a
member using `RelayTarget::with_strict_constant_rate()`. This option exists only on
the worker. The shipping daemon and its strict configuration remain gated.

## Tests

| Claim | Test |
| --- | --- |
| Strict and best-effort signed transport profiles | `cargo test -p iroha_crypto --lib kaigi_strict_constant_rate` |
| Every binding, bound and signature of the credentials | `cargo test -p iroha_data_model --lib kaigi_route` |
| Handshakes, group keys, rooms, ticket issue and revocation | `cargo test -p iroha --lib kaigi` |
| Relay order, replay and revocation across a crash, limits, hub addresses | `cargo test -p soranet-relay --features dev-tools,loopback-testing kaigi` |
| Strict negotiation, mux, cell loss, pacing and credit | `cargo test -p soranet-relay --lib strict` |
| Hub, client, failover, and the whole path with a real relay | `cargo test -p iroha_kaigi_route --features hub-cli` |

## Outstanding work

- Complete the [G1 and G3 gates](transport_qualification.md) on the release candidate.
  Loopback evidence cannot establish public-listener readiness, a released strict peer,
  independent external packet capture or multi-host performance.
- Obtain the product owner's confirmation of the three decisions above before deployment.
