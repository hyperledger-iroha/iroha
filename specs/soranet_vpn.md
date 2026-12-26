# SoraNet paid VPN

The paid VPN carries the IP traffic of a client through one relay to the public
Internet. The client pays in advance on the ledger, signs for what it uses, and
gets the rest back.

| Part | Code |
|---|---|
| Wire messages and cells | `crates/iroha_data_model/src/soranet/{vpn,vpn_session,vpn_packet}.rs` |
| Quotes, sessions and receipts over HTTP | `crates/iroha_torii/src/vpn.rs` |
| Escrow, settlement and refund | `crates/iroha_core/src/smartcontracts/isi/vpn.rs` |
| Sessions on the relay | `tools/soranet-relay/src/runtime/vpn_tunnel/` |
| Cells, pacing and cover on the relay | `tools/soranet-relay/src/{vpn,vpn_adapter}.rs` |
| Exit backend | `tools/sora-vpn-backend` |
| Client library and Linux controller | `tools/sora-vpn-helper` |

The [relay deployment guide](../tools/soranet-relay/deploy/README.md#vpn-exit)
describes the operation of an exit.

**State.** Client and relay open no shipping QUIC connection until the
[transport is qualified](soranet/transport_qualification.md). `install-check` and
`connect` of the Linux controller report that before they do anything else. No
shipping client uses the strict constant-rate transport. The tests that need Linux,
listed at the end, have passed in a virtual machine. They have not been run on a host
in service or between two hosts.

## What the parties learn

- **The relay is the exit.** Its operator sees every packet as the Internet will see
  it, and can link the network address of the client, the session, the destinations,
  the times and the payment. The VPN hides traffic from the networks before the exit.
  It does not make the payer anonymous to the exit.
- **The ledger** shows who paid which operator, when, how much, and the totals of
  bytes and service time of a settled lease.
- **An observer of the connection** sees both endpoints, when a circuit starts and
  ends, and roughly how many cells go in each direction and when. The fixed cell size
  hides the size of a small packet. A large one needs two cells. Cover only goes to
  the client and does not hide the volume. An observer who also sees the traffic of
  the exit can match the two by their timing. The strict constant-rate mode would
  hide the volume and the times inside a circuit, but no shipping client has it.

The ticket and the receipt name the payer by `vpn_account_hash_v1`, which is
derived from the session identifier and the account. It differs in every session,
but whoever has the session identifier can test candidate accounts.

### Traffic that can leave outside the tunnel

The Linux controller cannot prevent these cases. Applications must not depend on
the VPN alone for them.

- **More specific routes win.** Directly connected networks stay outside the
  tunnel, and so does every prefix longer than those of the tunnel that other
  software installs. A DHCP server of the local network can add such routes with
  option 121 and so redirect chosen destinations.
- **Policy routing rules** of other software are consulted before the routes of
  the VPN. `connect` refuses a full tunnel while such a rule leads to the relay, as
  the one of another VPN such as `wg-quick` does: each of the two would carry the
  packets of the other one, and nothing would arrive. The controller does not notice
  another VPN that starts later.
- **During `connect`** the host still uses its own routes until those of the VPN are
  in place. A `connect` that replaces a session first undoes the old one.
- **After a crash of the supervisor** the routes keep blocking, but the interface
  and its name servers are gone. The host then asks its own resolver, and one in
  the local network is reachable.
- **Name queries past systemd-resolved.** The name servers of the VPN are only known
  to it. `connect` refuses a host whose `/etc/resolv.conf` names another server than
  its stub, but the file can change during a session, and a program can ask a server
  of its own choice. One in the local network is reachable.
- **Search domains of another network.** systemd-resolved sends a name to the
  interface with the most specific matching domain. If the local network announces the
  search domain `com`, its name server gets every query below `com`, outside the
  tunnel. Single-label names are also asked in the local network with LLMNR. A user who
  does not trust the local network must ignore its domains and name servers, for
  example with `UseDomains=no` in systemd-networkd or `ipv4.ignore-auto-dns` and
  `ipv6.ignore-auto-dns` in NetworkManager.
- **Removed routes.** If other software removes routes of the VPN, traffic can leave
  until the next [check](#changes-of-the-host), at most about 5 seconds later. After a
  session has failed, nothing checks the routes any more.

## Lease and payment

1. The client asks Torii for a quote (`POST /v1/vpn/quotes`). The operator key signs
   the relay, its transport identities, the tariff, the routes, the name servers, the
   tunnel addresses, the metering key of the client and the expiry. Torii keeps no
   state for a quote. It refuses a quote while the client has a lease that the ledger
   could not release yet, and it avoids address slots in use, because a refused opening
   still costs the network fee. A quote is valid from five seconds before its
   signature, since the time of a block can be behind the clock of Torii.
2. The client submits the returned `OpenVpnLeaseEscrow` instruction. The ledger
   moves the lease fee in XOR into the custody account of that lease. A client has
   at most one active lease, and every active lease has its own address slot.
3. The client names the committed transaction (`POST /v1/vpn/sessions`). Torii finds
   the active lease and returns the **helper ticket**: 789 bytes, signed with the
   same operator key. A repeated request returns the same ticket. Torii holds no
   authority of its own, so a restart or another node gives the same answers.
4. The client uses the relay and signs [vouchers](#vouchers-and-billing).
5. The operator [settles](#settlement) the lease, or the client gets a refund.

`network.soranet_vpn` configures the offer. An enabled node needs the Ed25519
operator key, the relay identity, and a guard directory whose digest is configured
separately. Torii takes the address, the TLS pins and the ML-DSA-65 key of the relay
only from that signed directory. It offers nothing when the trust would end before
the lease. The tariff that Torii signs charges service time only: the lease fee
divided by the lease duration, rounded up. The prices per MiB are zero.

A public relay address must be globally routable. The client resolves a relay name
once, refuses the answer if any address is not public, and connects to one of the
addresses without asking again.

A quote names an **exit class**: `standard`, `low-latency` or `high-security`. The class
is only a label. It goes from the quote through the ticket into the receipt, and the
ledger refuses a receipt with another class. It changes neither the price, the route,
the cover traffic nor the priority of a session. Do not present a class to a user as a
better protection.

Every request except the one for the public offer (`GET /v1/vpn/profile`) is signed
by the account. The body is limited to 16 KiB, and the answers are marked
`private, no-store`. There is no request that deletes a
session, because that could not revoke a ticket or a lease.

## Session protocol

A **session** belongs to one helper ticket. A **circuit** is one connection of that
session. A session survives the loss of its circuit, and also a restart of the relay
or its backend, until the ticket expires. It does not survive new trust: every circuit
proves the directory snapshot, the certificate and the TLS key that the ticket names.
After a relay has replaced one of them, the client of an older ticket cannot connect
again and stays `reconnecting` until the ticket expires. The operator therefore stops
the offer and lets the leases end before a
[rotation](../tools/soranet-relay/deploy/README.md#rotate-the-trust-of-a-vpn-exit).

### Opening and resuming

Both work the same way and need one round trip before the tunnel stream:

1. The client sends the open frame (`SVPNOP1\0`, at most 1,200 bytes) and its client
   hello. The frame has the ticket, an attempt number, the client time and a
   signature of the metering key over all of them and the client hello. A copied
   ticket or a recorded frame is therefore useless.
2. The relay checks the ticket, the time and the signature and answers the
   handshake. The handshake also binds the ticket and all pinned identities of the
   relay. Nothing is spent yet.
3. The client opens the tunnel stream and sends the attach cell (`SVPNAT1\0`). This
   proves that it has the keys of the circuit. It must arrive within 5 seconds.
4. The relay records the session on disk. The ticket counts as spent from here on,
   and only its own session can continue with it.
5. A previous circuit of the session stops first and saves its usage. The attempt
   number decides which circuit is newer. The relay waits at most 10 seconds.
6. The relay sends the terms (`SVPNTM1\0`): the credit that it accepts, the usage so
   far, and the newest voucher that it has.
7. The client sends its first voucher. The relay then connects the exit backend and
   starts the service clock when the backend is ready.

The client offers the handshake suites NK3 and NK2 in this order. The `directory`
program certifies relays with the same order. A circuit needs a suite that is the first
choice of both sides, so the client refuses a relay whose certificate prefers NK2.

The attempt number is the larger of the previous one plus 1 and the client clock in
milliseconds. It therefore also grows across restarts of the client. The relay
accepts a client clock that differs by `vpn.clock_skew_allowance_ms` (5 seconds by
default) and checks it before anything is spent.

### Cells

Everything on the tunnel stream is a cell of 1,024 bytes with a header of 42 bytes.
A packet has a length prefix of two bytes and may span several cells. The tunnel MTU
is 1,280 bytes. Every cell carries the circuit identifier, the flow label and the
next sequence number, all checked by the receiver.

The client sends packets, vouchers and the close cell. Each data cell must complete
a packet or be full. Any other cell ends the circuit, because it would cost work
that nobody pays for: cover, keep-alive, empty data, small fragments, unknown
control, a second attach.

Both ends check the addresses of every packet. A client can only use the addresses
of its lease, and the exit refuses the ranges in `vpn_packet.rs`: private, shared,
link-local, multicast and reserved ones.

**Fragments** of IP packets are not carried in either direction. A UDP datagram that
may be fragmented and does not fit into the MTU, for example a large DNS answer, is
lost without an answer to its sender. TCP and packets that must not be fragmented
work. When a tunnel ends, the backend logs how many packets it discarded.

### Ending

On the relay, only the close cell (`SVPNCL1\0`) or the expiry of the ticket ends a
session. A client that ends without a circuit cannot send the close cell. The relay
then settles the session when the ticket expires.

The client opens the next circuit when one ends. The pause before it doubles from
0.5 to 30 seconds and is shortened at random by up to half. It starts again at 0.5
seconds after a circuit that lasted 30 seconds. The client gives up for good when

- the relay names a final reason: closed, expired, ticket refused, or continued on
  another circuit;
- the terms are malformed, claim more than the client signed, or offer less than
  2,560 bytes or 1 second of credit;
- a voucher cannot be priced or signed; or
- the tunnel interface fails.

A relay can therefore end a session on purpose. The host then stays
[blocked](#when-a-session-ends). `VpnCircuitEndV1` lists the reasons of a relay. The
client shows only these, never other text from the relay.

## Vouchers and billing

A voucher states the highest totals that the client will pay for: bytes in each
direction, service time and the resulting fee. Totals never decrease, so only the
newest voucher matters. Each one needs a higher sequence number, a time inside the
ticket and the correct fee under the signed tariff.

The relay counts whole IP packets that it delivered, without prefixes, padding or
cover. Service time runs on a monotonic clock while a circuit is connected to the
exit, and stops at the credit that the client signed.

| Rule | Default | Setting of the relay |
|---|---|---|
| Byte credit ahead of the usage, per direction | 1 MiB (256 KiB to 16 MiB) | `vpn.usage_voucher_credit_window_bytes` |
| Time credit, and longest wait for a new voucher | 15 s (2 s to 30 s) | `vpn.usage_voucher_max_age_ms` |
| Wait for the first voucher | 30 s (at most 120 s) | `vpn.usage_voucher_setup_timeout_ms` |

- The client signs at most one window ahead, and never more than 4 MiB and 30
  seconds. It renews a voucher after about a third of the time credit, or when half
  of the byte credit is used. A stall of 10 seconds is harmless with the defaults.
- Without credit towards the client, the relay stops reading from the exit. It ends
  the circuit when no voucher arrives in time.
- Packets of a client without paid time are dropped free of charge. More than one
  byte window of them between two vouchers ends the circuit. So does traffic above
  the byte total that the client itself signed.
- The number of vouchers is not limited. The relay checks 64 per second and lets
  further ones wait. An old or repeated voucher ends the circuit.

**Exposure of the client.** The lease fee is the only firm limit for a dishonest
relay. The client cannot prove what it did not get:

- The relay can claim one full window for each circuit without serving it, because
  the next circuit continues from the count of the relay. It can end every circuit
  after the first voucher and repeat this. Only the growing pauses between the
  attempts slow it down.
- It can keep a circuit open and deliver nothing. Service time counts all the same.
- It bills every packet that it sends, also one that the client discards because of
  its addresses. The tariff of Torii has no price for bytes.

The client does refuse a count that exceeds what it has signed.

**Exposure of the operator.** The relay saves the usage when a circuit ends and
every 10 seconds before that. A crash loses at most the usage since the last save,
that is 10 seconds and the time of one disk write. The client is never charged for
it.

### Rate

`vpn.egress_rate_bytes_per_sec` limits the cells that the relay sends on one
circuit, and `vpn.egress_burst_bytes` what it may send at once after a pause. Both
are a decision about capacity. They do not follow from the tariff or from a
profile, and the ledger does not know them.

The default of 12,500,000 bytes per second is 100 Mbit/s of cells. A full packet
needs two cells, so this carries 62.5 Mbit/s of full packets. On a slow path the byte
credit is the tighter limit. A client gets at most one window for each round trip
plus the time in which it notices the usage and signs again. Raise the credit window
for clients with long round trips.

### Cover

With `vpn.cover.enabled`, the relay sends a cover cell after `heartbeat_ms` without
traffic to the client, plus a random part of `max_jitter_millis`. During traffic it
mixes cover cells in at the configured ratio, with a seed that is new for every
batch. Cover uses the same rate limit and is never billed. Clients send none.

## Records of the relay

Two places on durable storage belong together. Neither may be restored from a
backup.

- `vpn.helper_ticket_replay_store_path` lists every spent ticket until it expires. It
  also remembers the latest time it has seen, so a clock that goes back does not
  make a ticket valid again.
- `vpn.receipt_spool_dir` has one hidden record for each open session and one
  settlement file for each finished one. The limit is 8,192 files.

Every change is written to a new file, synchronized, renamed and synchronized
again with its directory. If that fails, the relay ends all VPN service, because it
no longer knows what is on disk. The next start reads all records. It keeps sessions
with a valid ticket and settles the others. While the relay runs, it looks for
expired sessions every 5 seconds. A session without a voucher leaves no settlement
file, since nothing can be claimed for it.

The relay does not start when the ticket ledger has seen a time that is more than 30
seconds ahead of the clock. The guide says
[what to do](../tools/soranet-relay/deploy/README.md#after-a-wrong-clock).

The configuration refuses unknown keys. `VpnConfig` in
`tools/soranet-relay/src/config.rs` lists all settings with their defaults and
limits.

## Settlement

A settlement file has the receipt that the relay signed and the newest voucher of
the client. The operator submits both in a `SettleVpnLease` instruction. The ledger
accepts it only if

- the lease is active and the operator account signs the transaction;
- the block time is before the expiry of the lease plus its grace time;
- receipt and voucher are not dated after the block;
- both belong to this session, quote and relay and carry valid signatures; and
- the usage does not exceed the totals of the voucher.

The ledger computes the fee from the usage and the signed tariff. It pays that
amount to the operator and the rest back to the client. A lease is settled or
refunded once, and never both.

`soranet_vpn_settlement --artifact FILE` verifies a settlement file and prints the
instruction. It needs no key and no network. It refuses for the first 60 seconds after
the newest time in the file. The time of a block may lag behind by that much, and the
ledger would refuse the evidence as dated after the block.

`iroha tx prepare`, `tx submit` and `tx resume` sign the instruction, send it and find
out what became of it, also after a crash. The [guide](../tools/soranet-relay/deploy/README.md#submit-a-settlement)
has the commands.

After the grace time anyone may submit `RefundExpiredVpnLease`, and opening the next
lease refunds the old one too. The whole fee then goes back to the client. The grace
time is `network.soranet_vpn.settlement_grace_secs`, 15 minutes by default, and is
part of the signed quote. It is not longer because the client cannot open its next
lease before the current one is settled or refunded.

`POST /v1/vpn/receipts` is an optional check. It verifies the same evidence and
returns the same instruction. It settles nothing.

## Exit backend

`sora-vpn-backend` owns the TUN interfaces, the firewall and address translation, so
the relay itself needs no network privileges. They talk over a Unix socket, and each
checks the user and group of the other. A shared secret authenticates the first
message, which carries the session and its addresses. The backend refuses a message
that is older than 60 seconds or was used before, also after a restart.

- A session has an interface of its own that must not exist before. A new
  connection for the same client address first ends the previous tunnel.
- The backend uses its own firewall chains. Clients reach the public Internet and
  neither the host nor each other. The ranges that the relay checks in every packet
  are blocked here as well.
- At the end of a session the backend deletes the connection-tracking entries of
  its addresses. A late answer cannot reach the next client with that address.
- It changes the forwarding settings of the host once, records the previous values,
  and restores them when it stops or after a crash at the next start. The kernel
  changes `net.ipv4.conf.all.accept_redirects` together with IPv4 forwarding, so that
  value is restored too. The backend does not know whether another program has come to
  depend on forwarding in the meantime.
- Every minute it checks that its firewall chains, the forwarding settings and the default
  interfaces are still those of its start. If another program has changed them, it ends with an
  error that names the change, because only a new start sets up the host again.
- One client address can have 512 connections at a time, and it can open 512 at once
  and 16 per second after that. The kernel would otherwise let one client fill the
  connection table of the host, also with closed connections, which stay there for two
  minutes. The first packets of further connections are dropped. An answered UDP
  exchange, for example a name query, counts as open for 30 seconds or longer.
- It serves 128 sessions at once.

## Linux controller

`sora-vpn-controller` is installed for root with the set-user-ID bit. It refuses to
run for root itself and for uid 65534. Its actions are `connect`, `status`,
`disconnect --session-id ID`, `repair --session-id ID` and `install-check`. The last
one checks the installation: the issuer key, `ip` and `resolvectl`, `/etc/resolv.conf`,
control groups of Linux 5.14 or newer, and the transport.

### Processes

1. **The action** of the user starts the supervisor and waits until the VPN is ready.
2. **The supervisor** has root rights. It owns the interface, the routes and the
   saved state, and never uses the network.
3. **The network worker** talks to the relay. Before it reads the credentials it
   gives up all rights for good. It becomes uid and gid 65534 without other groups
   or capabilities, also inheritable ones, cannot gain new rights, and has a
   system-call filter. The filter also refuses every device request except two harmless
   ones, so the worker cannot make its interface persistent. The
   supervisor checks this in `/proc` before it hands the credentials over.

The worker does not run as the user, so an attacker who takes it over does not get
the files and programs of the user. What remains is the network, services of this
host that listen on a network address, files that everybody can read, and other
processes with uid 65534. Some distributions run small services with that uid. Two
measures could close more of this and are open: a uid that nothing else uses, and
Landlock rules for files.

The supervisor trusts nothing from the worker. It verifies the ticket itself with the
issuer key and compares every parameter with what the ticket signs. The only trust
anchor is `/etc/sora-vpn-controller/helper-ticket-issuer-public-key.hex`, a file of
root with the operator's public key in 64 lowercase hexadecimal characters. System
programs run with a time limit in a control group, so none of their children can
survive.

### Connect payload

`connect` reads one JSON object from standard input, never from arguments or the
environment. `payload.rs` lists its fields. All of them are required, unknown ones
are refused, numbers are integers, and texts have their canonical form. There are 1
to 64 pushed routes, up to 64 excluded ones and 1 to 8 name servers.

### Changes of the host

The controller saves the complete list of its routes before it adds the first one.
The exempt and the blocking ones carry the protocol number 222, which iproute2
assigns to no routing program. There are three kinds:

- **Exempt routes** keep the relay and the excluded networks on the network of the
  host.
- **Tunnel routes** lead into the interface. A default route is split into two
  halves, which win over every default route of the host, also over one that
  appears later. The host's own default route stays as it is.
- **Blocking routes** cover the same networks with a worse metric. They take over
  when the interface disappears, for whatever reason, and stay until the user
  disconnects.

If the VPN carries only IPv4 or only IPv6, the other family is blocked and the
status says so. The name servers belong to the interface and disappear with it.
`/etc/resolv.conf` is not changed. It must name only the stub of systemd-resolved
(127.0.0.53 or 127.0.0.54), usually as a link to
`/run/systemd/resolve/stub-resolv.conf`.

An exempt route uses the router of the host as the host does. That includes a router
outside the networks of its interface (`onlink`), an IPv6 router for IPv4, and the
source address that the host's own route names (`src`).

The controller checks its routes every 5 seconds, and at once when the circuit is lost
or comes back:

- Missing blocking and tunnel routes are added again. If that fails, the session ends
  as failed.
- Missing exempt routes are added again. While there is no circuit, they also follow
  the host to another network. The status names a problem, and the networks concerned
  stay blocked until a later check succeeds. This does not work for a tunnel to some
  networks only whose relay is reached through the policy routing rules of another one.

### State and repair

The state is in `/run/sora-vpn-controller`. It does not survive a restart of the
host, and neither do the interface and the routes. There is one session per host.
Only the user who opened it can see it, end it or replace it.

`connected` in the status means that the relay has accepted the ticket and the client
has sent its first voucher. No message confirms the voucher or the exit. If one of
them fails, the relay ends the circuit with that reason and the status becomes
`reconnecting`.

### When a session ends

| What happens | Traffic of the host |
|---|---|
| The circuit is lost and the client opens the next one | Blocked. The interface stays, and its packets are dropped |
| A final error, or the ticket expires | Blocked until the user acts. The status says why |
| The supervisor or the worker is killed | Blocked until the user acts, except for the name queries [above](#traffic-that-can-leave-outside-the-tunnel) |
| `disconnect` or `repair` | Leaves directly again |
| Another `connect` | Leaves directly until the new session is ready |
| The supervisor gets Ctrl-C, or a hang-up or termination signal | Leaves directly again. The user and the system can send these |
| `connect` fails before the session was active | Leaves directly again. `connect` reports the failure |
| The host restarts | Leaves directly. Nothing starts the VPN again |

Blocked means what the routes can block. The exempt networks and the cases listed
[above](#traffic-that-can-leave-outside-the-tunnel) stay reachable. The protection
belongs to one session. It is not a permanent kill switch: after the user ends the
session, or without one, nothing is blocked.

`disconnect` and `repair` do the same and can be repeated after an error or a crash.
They remove only routes that are still exactly as the controller installed them, and
delete the interface if it did not disappear with its last process.

## SDKs

The JavaScript, C#, Swift, Python and Kotlin clients cover quotes, sessions, receipts
and the two instructions. They do not open circuits. Fees are canonical decimal
texts, never JSON numbers. Swift also has `SoranetVpnTunnel.swift`, which builds cells
for a packet tunnel extension.

## Metrics

`soranet_vpn_{data,cover,control}_{ingress,egress}_{frames,bytes}_total` count cells
and their payload. `soranet_vpn_sessions_total` counts sessions,
`soranet_vpn_session_receipts_total` and `soranet_vpn_receipt_*` describe the
receipts, and `soranet_vpn_runtime_status` says whether the service is `active` or
`disabled`. Nothing here is evidence for billing. Logs of the VPN contain no client
address and no text that a client chose.

## Tests of a whole session

```
cargo test -p soranet-relay --features dev-tools,loopback-testing --test vpn_end_to_end
```

This runs on every Unix without privileges. The client library, a certified relay and
the session server of the exit backend exchange packets over QUIC on 127.0.0.1 and a
Unix socket, and the settlement tool reads the result. Only the two tunnel interfaces
and the commands of the exit host are simulated. The Linux controller takes no part.

## Linux checks

The other tests run on every Unix, with a simulated host. The following ones need a
Linux kernel. They have passed on Debian 13 (arm64) in a virtual machine, the privileged
ones in a network namespace of their own. That is no evidence for a real network
interface or a real path. Never run the privileged ones on a host whose network matters.

| What | Command |
|---|---|
| Processes, messages between them, and the system-call filter | `cargo test -p sora-vpn-helper` |
| Rights of the worker, also one that root has made inheritable, as root | `cargo test -p sora-vpn-helper --bin sora-vpn-controller -- --ignored privilege` |
| Children of system programs, as root | `cargo test -p sora-vpn-helper --bin sora-vpn-controller -- --ignored command` |
| Interface of the client, also a persistent one, as root | `cargo test -p sora-vpn-helper --bin sora-vpn-controller -- --ignored tun` in a network and mount namespace of its own, with `/sys` mounted there again |
| Routes of a whole session with three kinds of router: preparation, `ip route flush`, roaming, a crash and the clean-up, as root | `cargo test -p sora-vpn-helper --bin sora-vpn-controller -- --ignored kernel` in the same way |
| Interface, firewall, limit of connections and flows of the exit | `sudo -E unshare --net cargo test -p sora-vpn-backend --lib -- --ignored` |

No test exists yet for a `connect` of the installed program, a complete session between
two hosts, or the name servers of a real host. Still to check there:

- `install-check` with the `/etc/resolv.conf` of the common distributions.
