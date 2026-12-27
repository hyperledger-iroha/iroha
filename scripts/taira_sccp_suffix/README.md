# Historical Taira SCCP transfers and key-block progress

This offline check extends the [Parliament archive replay](../taira_parliament_archive/README.md).
It follows the two enacted TON testnet decisions through block 22412.
The additional native checks cover 22413 through 22417.
Run both checks against the same accepted archive. Neither tool signs, submits,
installs a policy or qualifies a live upgrade.

## Inputs and commands

Use Python 3.11 or newer, a trusted Rust compiler matching the local Iroha
build, and its prebuilt libraries. The two public proposal fixtures in
`crates/iroha_adoption_import/src/taira_parliament/effects/` are pinned by
SHA-256. Compare them with the two originals extracted by the Parliament
archive check. Keep transaction bodies, state replies and executables outside
source control.

Run these commands in Bash at the repository root. Set `DEPS` to the trusted
build's `debug/deps` directory and each `*_RLIB` to the full file path of the
named library in the **same dependency graph**. Set `RUSTC` to the matching
compiler executable. The reference check used Rust 1.99.1. Use a private
temporary output directory. No node or wallet is needed.

```bash
set -euo pipefail
umask 077
work=$(mktemp -d)
source_dir=scripts/taira_sccp_suffix
args=(
  --edition=2024 -C debuginfo=0 -L "dependency=$DEPS"
  --extern "iroha_data_model=$IROHA_DATA_MODEL_RLIB"
  --extern "iroha_sccp=$IROHA_SCCP_RLIB"
  --extern "norito=$NORITO_RLIB"
  --extern "sha2=$SHA2_RLIB"
  --extern "hex=$HEX_RLIB"
  "$source_dir/main.rs"
)
"$RUSTC" "${args[@]}" -o "$work/native"
"$RUSTC" "${args[@]}" --test -o "$work/tests"
"$work/tests" --test-threads=1
python3 -IB "$source_dir/test_check.py"
python3 -IB "$source_dir/check.py" --native "$work/native" --archive "$ARCHIVE"
```

The archive must contain the **unconverted** original public finality proofs
`21669.norito` through `22412.norito`. Repeat `--archive` to combine separate
directories. Overlaps must be byte-identical. The script refuses symlinks,
missing heights and conflicting copies. The native verifier reads its inputs
from a pipe. Only aggregate results are printed.

## Evidence

- The activation anchor at 21669 is the final frame in the second Parliament
  window. The following 743 raw frames have ordered digest
  `03c2f65c850e51bdba1d3cc4bdab9f9267007ae0a712289e0f6122d7b01306e1`.
  This is SHA-256 of their concatenated binary SHA-256 digests. The checker
  pins those frames before decoding and follows every parent using the
  retained `BlockHeaderConsensusProjectionV1` order and Iroha hash marker.
- The script pairs each direct SCCP instruction with its indexed execution
  result. Contract execution is outside this scope. The native checker pins
  the ordered input stream, opens the original key block, and reconstructs
  the head and state hash after each accepted advance. All 275 predecessor
  state guards match across 439 key-block hops. Two rejected advances leave
  the client unchanged.
- The sole accepted outbound message advances revision one's nonce to one.
  The inbound transfer payload matches the registered minter's transaction
  and the claimed payload. Exact amount conversion, route bounds and
  checked arithmetic return the projected liability to zero.
- At 22411 the encoded client must match the exact SHA-256 of the row
  authenticated by the adoption importer. The final advance predicts a
  client row at 22412 with SHA-256
  `b63590f957f71491463cd2092d90036c6e2ce34bdb5bac3313eac044ba7f621d`.
  Use [the adoption importer](../../docs/source/stock_replay.md#reconstruct-the-two-closed-taira-parliament-decisions)
  to match this to the independent 24-position keyed response under the
  signed execution root at 22412. The earlier destination-only response
  does not contain the light-client row.

## Native TON verification and V1 comparison

Use `rules.py` to check each TON signature set and state proof and compare
the observed decisions with the unmodified V1 entry points. It runs the
earlier replay first. Supply a trusted Cargo debug directory with its
`.fingerprint`, `deps` and native archives from a matching SCCP build.
The helper calls rustc directly. It compiles the existing SCCP sources with a
private diagnostic entry point in a disposable directory so it can call the
internal TON primitives. A read-only child module in the temporary copy of
`ton_native.rs` inspects additional authenticated header and state fields.
The maintained verification code stays unchanged. If multiple
dependency graphs are present, pass the suffix in
`deps/libiroha_sccp-<suffix>.rlib` as `--sccp-build`.

```bash
python3 -IB scripts/taira_sccp_suffix/rules.py \
  --rustc "$RUSTC" --debug "$DEBUG" --sccp-build "$SCCP_BUILD" \
  --archive "$ARCHIVE" --successor "$ORIGINAL_22413" \
  --public-dir "$PUBLIC" --snapshot-receipt "$SNAPSHOT_RECEIPT"
```

Omit the last three options to end at 22412. The optional successor must
be the exact original proof. The optional public directory must hold the
pinned 22413 captures `capabilities.json` and `ton-testnet.json`. The final
option compares the pinned observation from the independent snapshot
checker. These are observations only. This script authenticates neither
the operator nor the API and does not verify the snapshot signatures.

For 22414 pass both `--successor "$ORIGINAL_22413"` and
`--successor "$ORIGINAL_22414"` in that order. Omit the 22413 snapshot
option. The API comparison then reads `capabilities-22414.json` and
`ton-testnet-22414.json`. The checker verifies each parent link and the
preceding client row before advancing the projection.

For 22415 append `--successor "$ORIGINAL_22415"` after both earlier
successors. With `--public-dir` this requires all three capture pairs,
including `capabilities-22415.json` and `ton-testnet-22415.json`. The
comparison binds each stored API client to the full client reconstructed
at that height, including its state hash.

For the final cut supported by `rules.py`, append `--successor "$ORIGINAL_22416"`.
For a split capture directory, also append `--public-dir "$NEW_PUBLIC"`
with the pair `capabilities-22416.json` and `ton-testnet-22416.json`.
Each capture pair must appear in exactly one directory. Include
`--witness "$SELECTION_NORITO"` to check the independent 22416 keyed
response. Omitting that option yields an explicitly unwitnessed projection.
Every successor requires its original proof, a matching parent, the exact
prefix digest and a matching pre-state. Use the separate 22417 command below
for coverage of every projected TON testnet set.

| Observation | Through 22412 | Through 22413 | Through 22414 | Through 22415 | Through 22416 |
| --- | ---: | ---: | ---: | ---: | ---: |
| Accepted advances | 275 | 276 | 277 | 278 | 279 |
| Accepted key-block hops | 439 | 441 | 442 | 443 | 445 |
| Signatures on accepted hops | 4,462 | 4,482 | 4,492 | 4,502 | 4,522 |
| Recorded rejections with old state guards | 2 | 2 | 2 | 2 | 2 |
| Accepted hops processed after stake unlock | 26 | 26 | 26 | 26 | 26 |

The checker opens config 34, config 28 and config 15 under the authenticated
new state hash of each supplied key block. The native checker validates
the masterchain subset, catchain session, list hash, ordered unique
signatures and strictly more than two thirds of validator weight. Both
rejected instructions repeat earlier accepted bytes. Their 12 hops and
120 signatures check against prior epochs. Their expected state hashes
are stale. No repeated epoch is applied. The inbound proof passes native
verification of its masterchain anchor, shard registration, transaction and
event, including comparison with the registered minter and claimed message.
Four negative controls must refuse an altered signature, block identity,
config root and transaction.

**V1 would refuse this chain.** Initialization fails the V1 freshness
check by 6,586,177 ms. All advance inputs also fail the V1 payload check
when measured separately against their recorded pre-state and actual
Taira time. The reconstruction never installs a refused V1 result.
The rooted epochs each last 3,600 seconds with another 1,800 seconds of
stake lock. The longest observed delay beyond unlock was 12,642,737 ms
among accepted hops. The API reports a deadline 604,800,000 ms later than
V1 at all three heights. The rooted unlock time is unchanged between 22413
and 22414. At 22415 the unlock and reported deadline both move forward
exactly one hour. Two distinct unlocks cannot establish the V2 formula.

The 22415 comparison measures time past the native V1 deadline at all
443 accepted signing hops, 12 duplicate hops, and 444 epoch openings
including bootstrap. Python subtracts each group's maximum delay from
the observed seven-day difference after the native audit finishes.
Even the duplicate hops precede that derived deadline by at least
588,404,856 ms. The offset alone cannot explain the recorded rejections.
No derived deadline enters the verifier or authorizes an advance.
The API's `ws_bound_ms = 0` leaves TON freshness to the dynamic
epoch calculation. The reported exclusive support horizon is also
consistent with V1's inclusive last supported millisecond plus one.

## Independent 22416 checks

The next two accepted key blocks produce a third distinct unlock. The
reported deadline remains exactly seven days beyond V1. The additional
comparison covers all 446 opened epochs and 457 signed key-block hops,
including 12 repeated hops. The two original rejection records, at 21674
and 21764, each explicitly record a failed state guard. Those indexed
statuses are pinned separately from the input bodies.

The offline verifier calls both the maintained detached verifier and the
finite-allocation `PreparedLcFrameV1` path used by Core, with a local 64 MiB
budget per frame. Both return the same V1 stale signing set id and deadline
for the bootstrap and 281 advance payloads. Both accept the inbound proof,
with 343,262 ms remaining under V1, and agree on its event. The prepared
path also verifies the exact masterchain finality point, one shard block
and an empty checkpoint delta. Work estimates agree between the two paths.
The local budget does not reproduce deployment admission, fees or memory
pressure.

All 457 key-block hops use Simplex. The independent count of config 34
signer weights yields a minimum 693,279 parts per million, rounded down.
The native verifier also checks the shuffled subset, list hash, candidate,
carried session, slot and signatures. Ten extra negative controls cover
the network, sequence, subset, catchain, duplicates, ordering, quorum,
Simplex session, slot and candidate. The 458 header and state proof pairs
include the bootstrap. Sequence, vertical sequence and generation time
agree across each pair. Each immediate predecessor sequence is one lower.
Intermediate non-key blocks are outside the proof. The key-block chain is
linked by the named previous key-block sequence and validator signatures.

The only config 15 values are `[3600, 1800, 300, 1800]` in election field
order and the four config 28 words are `[250, 250, 1000, 15]`. Vertical
sequence is zero throughout. No supplied configuration proof opens
config 29. Independent derivation of the Simplex session origin therefore
remains unavailable, as described in [the TON specification](../../specs/sccp.md#4133-per-chain).
Of the 445 accepted headers, 220 have generation times at or up to one
second after the prior config 34 end. A signed generation time is distinct
from a signature timestamp. No observed TON field establishes a seven-day
Taira extension.

The maintained `SccpLcMemoryStateV1` applies the projected storage deltas
from recorded outcomes. Each resulting row, supersession and head matches
the separate reconstruction. The 446 consensus-set frames all pass native
canonical preparation. Exactly 445 sets are superseded, none due for
pruning. The row inventory uses numeric set-id order and SHA-256 of the
concatenated binary SHA-256 row digests. Two additional inventories use
the same construction over compact sorted-key JSON for each snapshot
`blocks` entry and for its `value` object respectively.

The optional witness check compares the three projected rows for ids
103522129, 105445853 and 105454866 and the client byte for byte against
canonical public values. It verifies all four keyed proofs under the
fixed 22416 execution root from the independent NPoS checker. Altered
roots and altered row bytes must all fail. The inventory covers all rows,
while these four proofs individually authenticate only the client and
three sampled sets. The script does not independently verify the Taira
finality certificate or authorize new exposure.

Use `inventory.py` to compare the witnessed replay with the pinned
controller aggregate from the retained 22416 donor. Both files must be
the original JSON outputs. This compares all 446 projected rows against
independently measured digests of the encoded sets and snapshot entries.
The aggregate depends on the independent donor reader and the retained
snapshot checks. It cannot prove individual inclusion on its own.

```bash
python3 -IB scripts/taira_sccp_suffix/inventory.py \
  --inventory "$CONTROLLER_INVENTORY" --replay "$WITNESSED_REPLAY"
```

The maintained and retained testnet declarations each specify a singleton
V1 catalog with the one-hour margin. The CLI test of a two-entry testnet
catalog in `crates/iroha_cli/src/sccp/mod.rs` adds a millisecond of fork
support to a fixture. It does not change the V1 freshness formula. An
additive offset to V1 of seven days would put a deadline beyond stake
unlock, which the existing unsigned subtractive margin cannot express.
The measured offset is insufficient to specify a general verifier,
including its behavior near expiry, rollback, or a different configuration.

## Complete projected lookup at 22417

`epoch_rows.py` extends the same native diagnostic by one pinned original.
It checks the H22416 client and ordered inventory before applying the
one accepted TON advance. Its two key blocks add 20 native signatures.
The previous 445 superseded records remain unchanged. Set 105454866 changes
only its supersession time. Set 105463128 is opened and superseded within
the transaction. Set 105463880 becomes current. The projected client SHA-256
is `334bc562e12470c1f568ce1af8e09652a094c5bd576cc8fa2e217bc99e232064`.

The request consists of all 448 projected sets plus the client. The native
encoder derives the position of each row. Sorting uses the table name and
raw key bytes, which differ from numeric order for these little-endian keys.
The first 14 files each hold 32 positions. The last holds the client.

```bash
args=(
  --rustc "$RUSTC" --debug "$DEBUG" --sccp-build "$SCCP_BUILD"
  --archive "$ARCHIVE"
  --successor "$ORIGINAL_22413" --successor "$ORIGINAL_22414"
  --successor "$ORIGINAL_22415" --successor "$ORIGINAL_22416"
  --successor "$ORIGINAL_22417"
)
python3 -IB scripts/taira_sccp_suffix/epoch_rows.py "${args[@]}" \
  --request-dir "$PRIVATE_REQUEST_DIR"
python3 -IB scripts/taira_sccp_suffix/epoch_rows.py "${args[@]}" \
  --proof-dir "$PRIVATE_RESPONSE_DIR"
```

Request creation does not contact a node. The directory must be private.
The only writes are new mode-0600 `selection-00.json` through
`selection-14.json` request files. Existing requests must match exactly.
For verification, supply the corresponding `selection-NN.norito` originals
from the independent reader. The checker always derives every expected
position and value from the original proposals and advances.

Verification requires the exact signed block and schema, one fixed execution
root, canonical response bytes, all positions in order and the predicted
value bytes. Each lookup must pass the native keyed-state verifier. Replacing
the root or modifying a row must fail. The execution commitment is the one
for 22417, distinct from the published commitment to the preceding state.
Use the independent NPoS continuation check for the certificate itself.
The following invocation explicitly checks a partial observation of the
groups containing the three changed sets and client.

```bash
python3 -IB scripts/taira_sccp_suffix/epoch_rows.py "${args[@]}" \
  --proof-dir "$PRIVATE_RESPONSE_DIR" --subset 1 4 5 14
```

Partial observations list missing groups and never report complete coverage.
The full H22417 check matched all 449 positions in 15 canonical responses
and rejected 898 altered roots or values. The ordered digest of the
binary SHA-256 response hashes is
`e7eb8e483ea18f6f15ff695befe571254c121e5d18314d6d7b07e9bf9118c285`.
Even a complete set of requested inclusion witnesses cannot prove absence
of unrequested extra state. Neither the observed transitions nor their
execution proofs specify the missing live V2 rules.

## Three distinct policy comparisons

The historical source is revision
`4ee11f896dc90c7e275dd561dec64fb45f58f861`, in
`crates/iroha_sccp/src/light_client/profile.rs` (blob
`a60a1703611ace4bf4c5d21f75d9eab8c4e4f6f4`). Its
`retained_taira_genesis_and_first_ton_testnet_activation` test pins both
the fixed TON mainnet V1 hash and the original three-network genesis
selection. The former omits the network discriminator and zerostate fields
for that fixed identity. The current profile includes them. The historical
testnet was absent at genesis and entered by Parliament activation.

| Input | Selection commitment | Core policy |
| --- | --- | --- |
| Original three-network genesis | `89c96537…` | `0c55e052…` |
| Local four-network genesis in the reference build | `f76de87d…` | `7bdd1a8c…` |
| Public 22413 active references, including testnet V2 | `139a7616…` | `6ee69211…` |

The selection commitment is the native Keccak over the ordered profile
versions and hashes. Core's `sccp_policy_hash_of_active_profiles` applies
SHA-256 to the length-prefixed domain and selection commitment.
The snapshot records the **genesis** Core policy. The capabilities API
reports the **active** selection commitment. The two differ by design.
The reconstructed historical genesis policy matches the retained snapshot.
The API's TON mainnet V1 commitment matches the historical source.
The exact testnet V2 policy bytes and its authenticated verifier remain
unavailable. No new policy can be inferred from the commitment alone.

## Limits of the original structural check

The tool consumes recorded Taira outcomes. It does not independently validate
Taira certificates, execute contracts, replay wallet balances, prove TON
transaction inclusion or verify validator signatures. Header openings check
the supplied TON roots, network, sequence, key-block links and timestamps.
Configuration proofs are checked for canonical single-root structure only.
The historical V2 profile commitment is known, but the matching verifier rules
remain unavailable. No V1 policy is substituted. The result has no authority
to create a new state, approve a proposal or authorize deployment.
