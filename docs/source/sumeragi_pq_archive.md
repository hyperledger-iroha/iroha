# Sumeragi PQ vote archive

The file adapter in `iroha_core::sumeragi::finality::pq::archive` lets a
validator publish ML-DSA-65 votes and independently replayable Global
decisions. Any party can copy the public artifacts, assemble evidence or
verify a prefix. Only a validator occupying the authenticated native and
post-quantum slot can contribute its vote.

The native Sumeragi certificate and a second exact ML-DSA-65 quorum are both
required. On a native ML-DSA-65 committee the verifier also requires an
ML-DSA-65 authority on the signed genesis block and its transactions.
Stock wallets require this native suite throughout the prefix.
The validator selects the next execution from local State and
durable Kura. Every vote binds the executed decision, genesis, preceding
authenticated digest, current ordered assignments and any successor
assignment. A mirror can delay progress by withholding votes. It cannot
select the execution, authorize a key transition or supply a trusted tip.

## Commission a validator

1. Authenticate the original signed Global genesis, chain label, network,
   ordered native validators and independent ordered ML-DSA-65 public keys.
   Pin the authorized key plan locally by the last height of each incumbent
   epoch. Keep historical assignments for replay. Each supplied handoff must
   coincide with a certified native transition.
2. Commission a fresh dedicated ML-DSA-65 key once with
   `PqFinalitySignerV1::create` in a separate empty private directory. Protect
   both the key and the signing record against duplication and rollback.
   Resume only with `PqFinalitySignerV1::open` and the original record.
   Retire a key if its last durable intent is lost.
3. Reserve a second, empty private directory for output. Each archive binds
   the network, genesis seed and native validator, with one exclusive writer.
   Supply up to 31 distinct, already provisioned local peer directories.
   Keep input directories separate from output and signing custody. Use
   locally replicated, owner-controlled files with bounded I/O latency.
4. Pass a deferred runtime to `irohad::run_with_sumeragi_pq_finality`.
   In the callback check the supplied network and validator against the
   commissioned deployment, open the existing signer, and initialize
   `SumeragiPqVerifierV1` with the independent pins. Call `verify_genesis` with
   the original height-one proof. Construct `PqFinalityPublisherV1::new` with
   this genesis-only verifier and the pinned transition plan, then return
   `PqFinalityArchiveV1::new(publisher, &output, &mirrors)`.

The launcher can wrap its deployment-specific commissioning function directly.
The supervisor calls it once after successful native recovery.

```rust
use iroha_core::sumeragi::finality::pq::archive::PqFinalityArchiveV1;

let runtime = PqFinalityArchiveV1::deferred(commission);
irohad::run_with_sumeragi_pq_finality(build, registry, runtime)
```

The adapter performs local file exchange. A deployment supplies replication
between machines, its own commissioning function, credentials and trust
anchors. Configuring a mirror alone grants no signing authority.

## Public files

Replicate only the following exact file names, substituting a 20-digit,
zero-padded decimal height beginning at two. Publish complete files atomically.
Keep private signing records, keys, owner bindings, locks and staging files
out of public exports. Never expose a directory listing of validator storage.

| File for height two | Maximum size | Contents |
| --- | ---: | --- |
| `vote-00000000000000000002.norito` | 4 KiB | One signed canonical vote from this validator, when eligible |
| `quorum-00000000000000000002.norito` | 128 KiB | Canonical Norito `Vec<Vec<u8>>` containing up to 21 complete standalone vote frames |
| `decision-00000000000000000002.norito` | 33 MiB | Canonical `PqArchivedDecisionV1` with the original public execution proof, optional public successor keys and sorted exact quorum |

Each poll reads at most one bounded quorum file and one vote file per local
or peer directory. Sources rotate, starting with the local quorum. Up to 31
frames reach the publisher. Invalid and duplicate signatures cannot displace
an authenticated vote. Reads use retained directory handles and refuse
indirect, changing and oversized files. The validator never consumes a
peer's decision file. Capacity planning must account for retention of every
height and the full public block in each decision.

## Delivery and recovery

The writer checks each local signature against the durable intent. A retry
with different valid ML-DSA-65 signature bytes for the same intent preserves
the original vote. The archive rechecks each decision against its own
contiguous verifier, writes a replay quorum first, then publishes the
immutable decision. A retry with another valid quorum for the same decision
preserves the original decision bytes. The supervisor retries an unacknowledged
delivery before requesting a new signature.

After restart, supply the original genesis and replay from height two. Keep
local Kura history and quorum files available, or restore the public vote
frames through mirrors. The publisher replays heights below its last signing
intent without signing them. At the last intent it can retry only the same
decision. A crash after writing the quorum but before publishing the decision
can be recovered from that quorum and the original execution. Preserve the
signer's original private record throughout recovery.

## Wallet consumption

Read each height in order using `PqArchivedDecisionV1::read(directory, height)`
or bound a remote body by `PqArchivedDecisionV1::MAX_BYTES` before calling
`decode(bytes, height)`. Both return untrusted data. A standalone reader
calls `decision.verify(&mut verifier)` for every successor after independently
authenticating genesis. A Stock evidence assembler can move the same fields
into the wallet's own schema.

```rust
use iroha_wallet::stock::StockSuccessorV1;

let successor = StockSuccessorV1 {
    proof: decision.proof,
    next_keys: decision.next_keys,
    votes: decision.votes,
};
```

Include every successor in `StockEvidenceV1` together with the original
genesis proof, the exact game session, authenticated World membership and
current signed Stock witness responses. The wallet verifies this evidence
against its independently installed policy and retained position. An archive
alone cannot establish freshness, World membership, a settlement receipt or
spending authority.
