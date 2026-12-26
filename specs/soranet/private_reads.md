# SoraNet private reads

A private read fetches one public, immutable SoraFS object through three relays. No
relay learns both who reads and what is read. The client needs a trusted manifest digest,
the canonical manifest with its chunk plan, and a relay directory that the chain has
approved.

The library, the relay service, the publisher commands and the client commands exist. The
service and the client refuse to open a socket until the QUIC transport passes its
[qualification](transport_qualification.md). There is no direct mode: a private read
succeeds through three relays or fails.

## Who learns what

| Party | Learns | Does not learn |
| --- | --- | --- |
| Entry relay (guard) | Client address and port, the next relay, time, number of circuits, volume in 16 KiB steps | Exit, request, content |
| Middle relay | Addresses of the entry and exit relays, time, volume | Client address, request, content |
| Exit relay | Address of the middle relay, manifest digest, byte ranges, content | Client address, entry relay |
| Observer on a link | Both addresses, TLS server name, ALPN `soranet-read/1`, time, volume, number of connections | Other hops, request |
| Name resolver of the client | Nothing. With a DNS name in the certificate: the guard and the time | Other hops, request |
| Name resolver of the guard | Nothing. With a DNS name: the middle relay and the time | Client, request, content |
| Name resolver of the middle relay | Nothing. With a DNS name: the exit and the time | Client, request, content |
| Torii and gateways | Nothing about a read. `private-read update` shows them that a host follows the directory | |

Each relay also learns which directory version its peer used. This table is the whole
claim. It does not extend to these cases:

- **Traffic correlation.** Whoever observes the client and the exit can match time and
  volume. There is no cover traffic and no added delay. The [constant-rate
  profile](constant_rate_profiles.md) belongs to another transport.
- **Guessing from size.** The objects are public. A guard or a link observer can compare
  the volume and the number of circuits with the sizes of known objects.
- **Cooperating relays.** An entry and an exit under one hidden control can correlate their
  traffic. Independence is only as good as the approved evidence.
- **Common resolvers.** `directory issue` refuses a DNS name at a `private-read` endpoint, so
  a circuit needs no lookup. A client still accepts a name from another tool. Every circuit
  then causes up to three lookups within about a second. One operator that resolves names for
  the client, the guard and the middle relay can link the client's address with the exit, but
  not with the content.
- **The directory authority.** It chooses the relays of every client.
- **The client's host and application.** Another request of the same application may
  identify the user.

[Paid VPN](../soranet_vpn.md) and authenticated gateway sessions identify their user to
the service.

## Directory authority

The World holds one custom parameter, `soranet_directory_v1`. Its value is the lowercase
hexadecimal BLAKE3 digest of `iroha.soranet.directory.head.v1` followed by the canonical
Norito `DirectoryHead`. The head names the network, publication number (epoch),
predecessor, snapshot digest, puzzle policy, bond policy, and one row per relay with its
operator, hosting group, autonomous system and bond.

**Every account with `CanSetParameters` can replace the directory and so decides which
relays all clients use.** The network must hold this permission in a governed or
multi-signature account. The chain checks neither the format nor the order of the value.
Clients and relays do. With a malformed or foreign value they keep the last directory until
it expires, and then private reads stop.

A committed publication is corrected by its successor. A second head with the same
predecessor would strand every client that accepted the first. `directory head` therefore
demands the committed value and refuses any other predecessor.

One exception exists. Only if no client can have accepted the committed value may the
authority commit the last accepted value again and then publish its successor. That is the
case for a malformed or foreign value, and for a head that was approved after its snapshot
had expired. If some client did accept the value, this step strands it: that client must
enroll again. The command cannot detect this. It sees only that the committed value and the
predecessor agree.

## Publication

The [`directory` program](directory_publisher_plan.md) of the relay package prepares every
artifact. A publication takes these steps:

1. `issue` and `build`, or `rotate`, make the snapshot. It must be active when the head is
   approved.
2. `head` applies every check of a client, including a usable three-relay path. It writes
   the head and the input of `iroha ledger parameter set`.
3. After approval, `iroha app sorafs private-read evidence` writes one portable file with
   the certified World, the parameters, the head and the snapshot. The account needs
   `CanReadCertifiedOriginals`. Any mirror may distribute the file.
4. Relays record the file with `private-read update` before readers do. A reader uses the
   newest directory at its next circuit, and a relay that has not followed refuses it.

## Following the directory

`private-read update` starts from a finality checkpoint that the operator pins by digest,
and later from its own. It verifies every certificate up to the block of the evidence. The
World snapshot must belong to that block and carry a reviewed schema, and
`world.parameters` must hold the head. A mirror can withhold a new publication only until
the current directory expires.

The result goes to an owner-private **archive**, which keeps 32 publications. Each relay and
reader has its own **checkpoint** with an exclusive lock. It holds the network, chain,
height, block context, epoch, head digest and publication time, and nothing about routes or
content. These rules apply to both:

- A successor has the next epoch and names the accepted head. Its height and publication
  time are later. The same head may be proven again at a greater height.
- The snapshot was active at the certified block time. A proof from before activation never
  becomes valid through the local clock.
- A host that was offline checks each missed publication in order. After more than 32
  it must enroll again, with a new archive and state.
- Skipped epochs, forks, rollback and damaged state fail. The checkpoint is durable before
  a new directory is used.
- A checkpoint belongs to its directory and lock file. A copy, or a checkpoint of a build
  that still recorded the World schema, must be enrolled again.
- A checkpoint directory without its checkpoint is refused, because an interrupted first
  start and a lost file look the same. To enroll again, stop the program and remove only
  the `directory` folder inside its state directory. The spent tickets of a relay and the
  guards of a reader stay. The next start trusts the archive, so check first that the
  archive holds the newest publication.

Rolling back the archive and the state together is outside this protection.

## Route selection

A client accepts at most 64 relays and 16 issuers. A relay with an inactive certificate, or
an exit whose bond is missing, too small or later than the publication, loses its roles. The
other relays remain usable.

Three relays form a path only if their operators, hosting groups and autonomous systems
differ. Signed certificates overrule these labels: two relays never share a path if any of
their endpoints or keys have the same identity key, TLS key, TLS name, DNS host or network.
A network is an IPv4 /24, also in IPv4-mapped form, or an IPv6 /48. Smaller networks are not
normally routed between autonomous systems. Ports never separate two relays.

Names are not resolved for this check. If a certificate from another tool has DNS names,
only the approved labels separate two such relays, even if both names lead to one network.
The client, and each relay for its next hop, repeats the check at use.

A relay offers private reads at an endpoint with the tag `private-read`. `directory issue`
demands an IP address there. The TLS name is a separate field and remains a DNS name, which
nobody has to look up. A new address needs a new publication. Clients ignore endpoints with
other tags. A malformed endpoint invalidates the directory.

## The reader

`PrivateReader` and `iroha app sorafs private-read fetch` keep an owner-private state: the
checkpoint and the entry guards. A guard sees the client's address, so the reader keeps the
same few for 30 days, across restarts and rotations. They are on disk before the first
connection. Damaged state is an error and never leads to new guards. If the clock was set
back, a guard from the future counts as new and stays.

- One object uses one path. The middle and the exit are chosen again for the next object.
- A failed connection to the guard is repeated for 10 seconds with the same unused
  tickets. If the guard was silent all this time, the object starts again at the next guard.
- After a connection or a refusal the object stays with its guard and fails with it. Otherwise
  a guard could send the client on in the middle of an object. The price is availability: a
  guard that answers every connection with an error stops all reads of this client until the
  directory withdraws it.
- A guard can still be silent from the start. The reader then shows its address to the next
  of its few guards, but never to other relays.
- A circuit is repeated only if the directory changed in the meantime.
- Only complete, verified content is returned. The command writes it to a new file.

```bash
iroha app sorafs private-read fetch --manifest-id <digest> --manifest object.manifest \
  --plan object.plan.json --archive <archive> --state <state> --tls-roots roots.pem --output object
```

The digest must come from a trusted source, and the client needs the manifest and the plan
before the read. Whoever supplies them for a single object can learn who wants it. Obtain
them with the application or in a list that covers many objects.

An ordinary fetch with a mandatory SoraNet policy is refused before any network access.
Ordinary fetches never use the reader's guards. Provider preferences for post-quantum
transport influence scheduling only. The poll of public relay privacy feeds
(`privacy_events`) is off by default. It shows the client's address and time to the feed
operators, and private reads never start it.

## Circuit protocol

Every circuit is new and carries one request. The client opens one QUIC stream to the guard
and runs a [hybrid handshake](../soranet_handshake.md) with each relay inside the encrypted
layer of the relay before it.

**First flight.** The client sends one role byte (entry 1, middle 2, exit 4), a 74-byte
Argon2 ticket and its hello. Ticket and hello follow a big-endian 16-bit length, and a hello
is at most 16 KiB. The hello's 32-byte binding is BLAKE3 over
`iroha.soranet.private.read.v1`, the head commitment, the relay ID and the role byte. A
relay thus accepts only a role that its own certificate grants, under the exact directory.
It signs its answer with its Ed25519 and ML-DSA-65 identity keys.

**Tickets.** The client solves the three puzzles together before its first connection and
within 120 seconds. A ticket binds the relay, its descriptor and
`BLAKE3.derive_key("iroha.soranet.private.read.admission.v1", pow::derive_admission_transcript(hello))`,
so the general relay service cannot redeem it, nor the reverse. The directory sets the
cost. An approved policy allows at most 128 MiB filled per evaluation, 8 GiB per expected
search and tickets of 900 seconds. It must leave time to solve three tickets and to read. A
relay checks its ledger, verifies the ticket, stores it durably and only then answers. A
client with a solved ticket waits for a busy verifier within the lifetime of its circuit.

**Extension.** The client sends the 32-byte ID of the next relay together with its complete
flight for that relay. A relay dials only when both have arrived and the next relay is
certified for the role and independent of itself. A silent client therefore occupies its
guard and no other relay. The exit confirms the path with an encrypted `SCR1`.

**Request.** The request is 1,024 bytes: a 16-bit length, a canonical Norito `ReadRequest`
and zeros. It names a manifest, or a manifest with a byte range of at most 4 MiB. The answer
is a 32-bit length and the bytes, padded with zeros to a multiple of 16 KiB. Consecutive
chunks share a range, so an object of 64 MiB, the maximum, takes at most 32 circuits.

**Verification.** The client checks size, padding and end of stream, then the digest of
every chunk. The manifest, plan, payload digest, CAR and proof-of-retrievability root are
checked before any byte is returned.

**Time.** A circuit lives at most 30 seconds and ends with its directory or its first
expiring certificate. The default session of 15 minutes covers the largest object at the
highest approved cost. Relays forward at most 128 KiB up and 8 MiB down.

**Rotation.** A relay serves the newest directory it knows. It honors the directly preceding
one for 30 seconds more, so that open circuits can finish. This ends at once if the new
directory withdraws the relay, its keys or its issuer, or if a publication was skipped.

### Outbound QUIC

`ReadConnector` needs the feature `private-read-quic`. A connection uses TLS 1.3 with the
signed name, a trusted chain, the ALPN `soranet-read/1` and the signed key of the leaf
certificate. Resumption, early data, reusable tokens, spin bits and datagrams are off at both
ends, and the listener refuses a change of the peer address. A resolver answer with a disallowed
address is refused as a whole. The first address is used once.

Connections share one local UDP port, which links the circuits of one process at the guard.
Restrict transport logs, including `quinn_udp` and `quinn_proto`, because they may contain
addresses.

## Relay service

The section `private_read` of the relay configuration enables the service. It has its own
UDP socket, TLS key and ALPN. The general relay protocol cannot reach it, nor the reverse.
Every path is absolute.

| Setting | Default | Meaning |
| --- | --- | --- |
| `listen` | required | UDP address behind the `private-read` endpoint |
| `tls_certificate_path`, `tls_private_key_path` | required | PEM chain, leaf first, and its owner-private key |
| `tls_roots_path` | required | PEM authorities for the TLS name of the next relay |
| `network_id`, `chain_id` | required | Network whose World approves the directory |
| `directory_path` | required | Archive that `private-read update` maintains |
| `state_path` | required | Checkpoint and ticket ledger of this relay |
| `pins_path` | none | Objects to serve as an exit. Without it, exit requests are refused |
| `max_pin_mib` | 256 | Memory for pinned objects |
| `max_circuits` | 64 | Circuits at once. An exit may hold 4 MiB for each |
| `max_pending` | 32 | Of these, circuits without an accepted ticket |
| `max_pending_per_source` | 8 | Pending circuits of one IPv4 address or IPv6 /64 |
| `max_verifications` | 2 | Tickets verified at once, each with the approved puzzle memory |
| `ticket_ledger_entries` | 65536 | Spent tickets kept until they expire. A full ledger refuses every client. 65536 is also the upper limit |
| `poll_secs` | 5 | Interval between checks for a new directory or pin |
| `drain_secs` | 30 | Time for open circuits after a stop request. The end of the service takes up to 6 seconds more |

An object is served from `<pins_path>/<manifest digest>/manifest.norito` and `payload.bin`.
The relay loads it into memory after a complete check against the digest. Removing the
directory withdraws the object. Requests never cause file access.

The state directory must survive restarts. If the ledger is missing from a used state
directory, the relay does not start, because spent tickets would be valid again. One
identity needs one ledger, so two processes must not share an identity.

A connection closes with code 0 after a complete exchange and with code 1 otherwise. The
reason is always empty, so a peer cannot tell why it was refused. Logs and the four counters
`soranet_private_read_{refused,completed,failed,ledger_faults}_total` name no peer, neighbor
relay, role or content. A log line names only a pin that the operator stored and that does not
verify. `ledger_faults` counts tickets that the relay refused because its ledger is full or
cannot be used. The service does not start if the ledger has seen a time that is more than
30 seconds ahead of the clock.

A source counts after it has shown that it receives at its address. An entry connection
stays pending until the complete flight for the next relay has arrived. An inner one stays
pending until its ticket is accepted. These limits have known gaps:

- A junk ticket costs its sender nothing and the relay one Argon2 evaluation. The limit per
  source bounds one network, not a distributed attacker.
- A valid ticket can hold one of the circuits for 30 seconds.
- Whoever solves enough puzzles fills the ticket ledger. With the default size and tickets that live for
  300 seconds, this takes 218 puzzles a second, and 73 at the longest permitted life of 900 seconds.
- A middle or exit relay sees the clients of one guard under one address. A guard with many
  honest clients can reach the limit.

## Qualification

The tests cover the protocol in memory and over loopback QUIC, the listener, and a complete
sequence with the shipped publisher program: four relays, a rotation during a read, a
withdrawn guard, an orderly stop and a restart. They use a synthetic chain, cheap puzzles
and one host. One ignored test measures the largest object at production cost.

Before production, the network needs a qualified QUIC transport, independently operated
relays, a review of the topology evidence, resource limits measured under load, and an
assessment of correlation under real traffic.
