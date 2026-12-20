# Keyed game session proof retention

[Core](../../crates/iroha_core/src/state/keyed_state/game_session_retention.rs)
can retain the exact public session row needed for an execution receipt, even
when its PQ quorum arrives after a later block. This requires the governed
Global keyed State commitment and a recovered, commissioned
[PQ publisher](sumeragi_pq_archive.md). Selecting sessions changes only local
exports. It grants no custody, signing or settlement authority.

## Local inputs

Add `--retain-public-stock` to `iroha3d_pq enroll` to capture public Stock
session creations and changes without any per-session approval. Automatic
capture uses the replay journal after the governed Stock cutover. It selects only
version-one records with matching network and session IDs, the compiled
Stock application and replay profile, and public access. An invitation or
unrelated game cannot trigger automatic export. An unchanged session can
still need a fresh observation at a later tip.

From an enrolled validator's working directory, use the
[launcher](../../crates/irohad/src/pq_launcher.rs) for optional continuous
subscriptions. Include only exact session IDs approved for retention.

```sh
iroha3d_pq sessions "$SESSION_HEX"
iroha3d_pq sessions --replace "$SESSION_HEX" "$OTHER_SESSION_HEX"
```

The second command replaces the entire list. The private
`pq-finality/sessions.norito` file holds a canonical Norito `Vec<Hash>` of
1 to 64 strictly ordered unique IDs, at most 8192 bytes. A missing file
disables subscriptions. An invalid initial manifest or inaccessible session
directory disables both export modes and logs an error. PQ signing and vote
publication remain independent. Correct the local problem and restart the
process to reattach the exporter.
The worker rereads the file before each notice and after two idle seconds.
A malformed replacement logs a warning and leaves the last valid list active.
A valid change also applies to the current live execution. Removing an ID
leaves earlier files intact.

## Output and validation

Each file under `pq-finality/export/sessions/` is a canonical
`KeyedStateRowsV1` of at most 32 MiB with exactly one present session row.
The original execution's selection determines the table for a subscription.
Before cutover it is `world.game_sessions`. After cutover it is
`world.replay_game_sessions`, including for previously opened games. A
Stock witness requires the latter table and the exact `ReplayGameSessionV1`
bytes. The name is
`session-<session>-<height>-<block>.norito`. Both hashes use 64 lowercase
hex digits and the decimal height has 20 digits with leading zeros.
The proof comes from the original pre-tail execution. Its value must also
match the published row. Genesis, baseline LtHash, absent sessions and
snapshot-only restores yield no files.

Replicate only complete, selected proofs. Keep invitation IDs private where
required. The exporter uses atomic create-only writes and accepts a prior
file only if its bytes are identical. Never serve the validator's directory.
Verify each frame against the matching independently authenticated header,
execution root, pinned schema and expected session before
[Stock witness collection](stock_replay.md). These files can precede the
corresponding execution certificate.

## Capacity and gaps

The publication thread offers fixed-size notices to a two-slot queue after
releasing State writers. One worker detaches proofs under a shared 64 MiB
allocation budget and releases the State version before encoding or disk I/O.
Automatic selection examines up to 1024 touched game records in key order
and captures at most 64 public Stock IDs per block before processing up to
64 subscribed IDs. Repeated IDs produce one proof. Exceeding a bound logs
a warning and leaves the omitted rows available to the current Torii route.
Provision storage for one file per selected present session per block.
No automatic pruning removes receipts. Monitor worker warnings, archive lag,
free space and missing heights independently of validator health.

A full queue, slow disk or unavailable original can leave gaps. The worker
retries a failed live tip while idle. Obtain missing historical proofs from
another replica that retained the same execution. While the exact tip is
still current, the [public Torii route](../../crates/iroha_torii/src/game/proof.rs)
`GET /v1/games/sessions/{id}/proof` with `Accept: application/x-norito`
can supply it. A later snapshot cannot fill an earlier receipt.

## Recover a missed proof by replay

If no replica retained a height, a stopped node with complete history and
an earlier authenticated starting point can try the [offline replay
command](../../crates/irohad/src/replay_check/stock_row.rs). Run it with the
same independently pinned configuration as an ordinary `--check-replay`.
Configuration parsing reads the configured node key files. Recovery opens
no signer, makes no vote and submits no transaction.

```sh
iroha3d_pq --config "$CONFIG" --check-replay \
  --recover-stock-row "$HEIGHT:$SESSION_HEX" --stock-row-output "$NEW_DIRECTORY"
```

Use the exact execution height in decimal, a lowercase marked session hash
and a new absolute destination under an owner-controlled directory outside
node data and configuration. Use canonical paths to the configuration
file, Kura store and output parent. For example, resolve the macOS
`/var` alias before launching the command. A missing snapshot directory
derived from the store path is still protected and must not be reached
through a symlink. The normal replay start must be **before**
the requested block. A snapshot at or beyond it, an unavailable body, a
runtime history boundary or a mismatch anywhere in the reproduced suffix
can prevent recovery. Do not remove a checkpoint, snapshot or block to
force a different start. Use another intact historical store when needed.

The command extracts one public Stock row at the original execution only.
Require exit status zero and the new `row.norito` file. A matched replay
report on stdout alone certifies no session. After a successful recovery,
supply the file to `iroha-stock witness` and `iroha-stock publish` with
`--row "$NEW_DIRECTORY/row.norito"` and the same height and session.
The ordinary closed policy, original signed execution, schema, membership
and quorum checks still apply.

## Local verification

Run the focused [fixture tests](../../crates/iroha_core/src/state/keyed_state/game_session_retention/tests.rs)
with `cargo test --locked -p iroha_core --lib game_session_retention`.
The in-process chain signs genesis and native committee votes with ML-DSA,
admits only ML-DSA transactions and executes both free and paid operations.
The tests check automatic selection, live subscriptions, witness verification,
restart and stalled or conflicting publication.

The [paid race fixture](../../crates/iroha_core/src/state/keyed_state/game_session_retention/tests/paid.rs)
funds two drivers and a separate relayer at signed genesis. The drivers
each stake 3 test XOR and authorize the recorded Sakura race. The relayer
settles it with an ordinary transaction. Each of the six operations pays
1 test XOR. The test checks the approved transaction, fee, session witness
and custody at each decision, then verifies the 6 XOR payout and final
balances. This fixture exercises one native executor with four validator
keys. The [commissioned network tests](stock_replay.md#commissioned-publication-checks-on-15-december-2026)
also cover live retention, offline replay and a public Torii proof for an
unchanged session after a validator restart.

For an offline verifier test, set `STOCK_KEYED_GATE_DIR` to a new absolute
child of the canonical workspace `target` directory. Run
`cargo test --locked -p iroha_core --lib export_paid_stock_gate -- --ignored`.
Only this ignored test retains the disposable public handoff. It writes the
six original session proofs under `sessions/`, the seven canonical native
`SumeragiFinalityProof` frames as `proof-1.norito` through `proof-7.norito`,
and finally `gate.norito`. That canonical tuple contains the original signed
genesis bytes, genesis public key, chain label, keyed schema digest and
session ID. Independent execution votes and Stock witnesses must be obtained
separately. These fixture keys and trust anchors are for local tests only.
