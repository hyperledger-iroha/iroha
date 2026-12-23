---
title: SoraNet Directory Publication
summary: Commands and rules for issuing, approving, rotating and distributing a relay directory.
---

# SoraNet Directory Publication

A relay directory is a snapshot of relay certificates. The chain approves it for
[private reads](private_reads.md#directory-authority) through a directory head. Relays and
VPN clients that name a snapshot in their configuration pin its digest instead.

The program `directory` of the relay package makes and checks every artifact:

```bash
cargo run --locked -p soranet-relay --bin directory -- <command>
```

Its help calls it `soranet-directory`, and so do the examples below.

| Command | Result |
| --- | --- |
| `relay-identity` | Identity of one relay: a private manifest and a public record |
| `issuer-keys` | Keys of a directory issuer |
| `issue` | Certificates for all relays of one publication, with the input of `build` |
| `build` | Snapshot |
| `rotate` | Snapshot with the same relays under a new issuer |
| `head` | Head that approves a snapshot, with its parameter proposal |
| `inspect` | Content of a snapshot, without authentication |
| `verify-proof`, `collect-proofs` | Check of the guard pinning proofs that relays write |

`issue`, `rotate` and `head` use the current time. `--at-unix` sets another ceremony time.
No command replaces a private file. The others replace an output only with `--overwrite`.

## First publication

**1. Each relay operator** makes an identity and sends `relay.public.json` and the TLS
certificate chain to the issuer. The manifest stays on the relay host as
`handshake.descriptor_manifest_path`.

```bash
soranet-directory relay-identity --manifest-out relay.json --public-out relay.public.json
```

**2. The issuer** makes its keys once, in an owner-private directory.

```bash
soranet-directory issuer-keys --keys-out issuer
```

**3. The issuer** lists all relays and issues their certificates. Paths are relative to
the list.

```json
{
  "valid_for_secs": 604800,
  "relays": [
    {
      "name": "alpha",
      "identity": "alpha.public.json",
      "roles": ["entry", "middle"],
      "guard_weight": 100,
      "bandwidth_bytes_per_sec": 125000000,
      "reputation_weight": 100,
      "endpoints": [
        {
          "quic_multiaddr": "/ip4/93.184.216.34/udp/4433/quic",
          "tls_server_name": "alpha.example",
          "tls_certificate": "alpha.crt",
          "tags": ["private-read"]
        }
      ]
    }
  ]
}
```

```bash
soranet-directory issue --config relays.json --issuer-keys issuer --out-dir certificates
soranet-directory build --config certificates/build.json --out directory.snapshot
```

Roles are `entry`, `middle` and `exit`. An endpoint has the tag of its service:
`private-read`, `vpn` or `norito-stream`. A `private-read` endpoint needs an IP address, so
that no resolver sees the circuits. Other endpoints may use `/dns/<name>`. The certificate
pins the address and the TLS key of the leaf, so a relay needs a new one when either changes.
`build` prints the snapshot digest.

**4. The authority** reviews who controls and hosts each relay and writes this evidence
down. Relays under common control must have the same label. Every relay of the snapshot
needs one entry, and an exit needs its bond ledger entry.

```json
{
  "network_id": "<network id>",
  "read_puzzle": {
    "memory_kib": 65536,
    "time_cost": 2,
    "lanes": 1,
    "difficulty": 6,
    "min_ttl_secs": 30,
    "max_future_skew_secs": 300
  },
  "bonds": {
    "minimum_exit_bond": "<amount>",
    "bond_asset_id": "<asset definition id>",
    "uptime_floor_per_mille": 900
  },
  "relays": [
    {
      "relay_id_hex": "<relay id>",
      "operator": "example-operator",
      "hosting": "example-hosting",
      "asn": 64500,
      "bond": null
    }
  ]
}
```

```bash
soranet-directory head --config topology.json --snapshot directory.snapshot \
  --expected-snapshot-digest <digest> --committed none \
  --out directory.head --proposal proposal.json
```

`head` applies every check of a client and refuses a directory without a usable path through
three relays. Private reads need at least three independent relays. Four or more let a
client replace one that fails.

**5. The authority** commits the proposal through its governed or multi-signature account:

```bash
iroha ledger parameter set < proposal.json
```

The snapshot must be valid at the time of the block that carries the proof.

**6. The publisher** collects the evidence and distributes the file. Any mirror will do.

```bash
iroha app sorafs private-read evidence --head directory.head \
  --snapshot directory.snapshot --output directory.evidence
```

**7. Relay hosts, then readers**, record it. The first time they also need a finality
checkpoint that they trust independently.

```bash
iroha app sorafs private-read update --evidence directory.evidence --archive <directory_path> \
  --trusted-checkpoint checkpoint.nrt --checkpoint-blake3 <digest>
```

A running relay finds the publication within `poll_secs`. Run the command as the user of the
relay service, because the archive is owner-private.

## The next publication

Publish a successor before the current snapshot expires. `issue` and `build` make one with
any set of relays. `rotate` keeps the relays and replaces the issuer. It authenticates the
source, which must still be valid, by its digest.

```bash
soranet-directory rotate --snapshot directory.snapshot --expected-snapshot-digest <digest> \
  --out next.snapshot --keys-out next-issuer
```

`head` then needs the value that the chain holds now and the publication behind it:

```bash
soranet-directory head --config topology.json --snapshot next.snapshot \
  --expected-snapshot-digest <next digest> --committed <value of soranet_directory_v1> \
  --previous-head directory.head --previous-snapshot directory.snapshot \
  --out next.head --proposal next-proposal.json
```

Keep every head, snapshot and evidence file. A host that was offline needs each publication
that it missed, up to 32.

**Withdraw a relay** by leaving it out of the successor. Relays that record the successor
stop serving and dialing it at once. A client that has not recorded it can still choose the
withdrawn relay and then fails.

**Replace a compromised issuer** with `rotate` or with new `issuer-keys`. The new snapshot
does not list the old issuer, so all of its certificates end with the old directory.

**Correct a committed mistake** with a successor of the mistaken head. `--previous-head`
names the mistaken head, never the one before it. The only exception applies if no client
can have accepted the committed value, and it strands clients if that judgment is wrong.
[Directory authority](private_reads.md#directory-authority) states the condition.

## Custody

- The issuer keys sign certificates, and the authority's account approves heads. Hold them
  separately. An issuer alone cannot change what private reads use.
- Services that pin a snapshot digest trust whoever gives them the digest. Send it over
  another channel than the snapshot. `inspect` reads a snapshot without authenticating it.
- `issuer-keys` and `rotate` publish the complete key directory before anything that depends
  on it. If `rotate` cannot write the snapshot, it removes the new keys again.
- The relay manifest holds both private identity keys. It never leaves the relay host.

## Guard pinning proofs

A relay with `guard_directory.pinning_proof_path` writes a JSON proof after each successful
check of its snapshot: directory hash, relay ID, descriptor commitment, validity and
weights. `verify-proof` checks one proof against a snapshot. `collect-proofs` checks a
directory of them and can write a summary. `build --guard-proofs-dir` does the same check for
the snapshot that it builds. The proofs show what a relay has loaded. They authorize nothing.
