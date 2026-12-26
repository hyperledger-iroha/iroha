# Native beacon DKG operator contract

`iroha3d_taira beacon-bootstrap` prepares public DKG evidence and private
per-seat credentials. It never submits a transaction or activates a committee.
Every command requires a positive, explicit operation cap before its subcommand:
`iroha3d_taira beacon-bootstrap --credential-max-memory-bytes <bytes> <subcommand> ...`.
The supervisor supplies this cap from its deployment resource policy. One finite
pool is retained for that command's authenticated session graphs and verification
workspace; insufficient local capacity aborts without becoming cryptographic
invalidity. The cap does not yet cover all raw public-frame, DKG-state or encoded
credential buffers. The node's separately configured retained-credential pool is
not a substitute for this standalone operation cap.

The first release has one signed, encrypted all-edge DKG layout; the former
central dealer and decimal-height commands are removed.

For a fresh four-voter NPoS genesis, start one `provision-genesis-seat` process
per exact signed-genesis voter. Each process takes the canonical request,
signed prepared genesis manifest and block wire, genesis public key, canonical
height-one `BridgeFinalityProof`, independently pinned `--network-id` and
`--chain-discriminant`, and that voter's signed-roster identity on `--key-fd 198`
or `--config-fd 198`. The daemon verifies the exact signed roster, possession
proofs, network, chain, context and fixed h1–h4 DKG schedule. Both session and
attempt IDs derive deterministically from the signed network ID, through the
same Core functions the in-process ceremony uses
(`iroha_core::beacon::ceremony::global_beacon_genesis_{session,attempt}_id_v1`).
Generation is zero. A new reset nonce cannot authorize another DKG for the same genesis.
Seat credentials are encoded and imported by Core's credential codec
(`iroha_core::beacon::credential`). The network deployment cutover deletes this
subcommand; `iroha network apply` drives the Core ceremony
(`iroha_core::beacon::ceremony`) instead.

Each process exclusively claims `attempt-<attempt-id>-seat-N` under an existing
owner-private `--attempt-root` before drawing its one dealer polynomial and
recipient secret. A crash consumes that attempt; missing local state is not
recreated under the same root. The process writes a signed public publication,
then one encrypted private share for every recipient, then one signed
acceptance for every received edge. No share scalar or dealer secret is
published. The supervisor relays only complete canonical public snapshots on
`--public-fd` and a separate contiguous authenticated h2–h4 finality chain on
`--finality-fd`. Both are FIFOs with four-byte big-endian frame lengths. Each
recipient verifies its encrypted edge against that dealer's exact signed
commitment before accepting it. Missing, duplicate, malformed or replayed
edges abort; a frozen roster is not shrunk or rerolled.

After every seat accepts every edge, its owner-private attempt directory
contains `iroha-global-beacon-partial-signer-v1.norito` and
`pending-share.bin`. Public `provider.json` and `public-session.norito` bind
that one seat to the exact finalized transcript. `assemble-genesis-dkg` takes
all four provider manifests, the public session and the h2–h4 proof files,
revalidates the complete chain and writes a public bundle with an unsigned
`FinalizeGlobalBeaconKey` draft. `sign-genesis-install` independently checks
that bundle and signs with one zero-based genesis voting index. Three distinct
current voters must sign. `assemble-genesis-install` verifies the exact quorum
and writes only the lifecycle instruction for ordinary fee-paying admission.
The certificate's effective height must follow finalization and precede the
first signed NPoS mandatory pulse.

For a threshold-beacon rotation, `provision-rotation-seat` pins signed frozen-selection
[evidence](#export-rotation-evidence), the signed genesis network ID, chain ID, target epoch, transition ID,
exact target seat and authority generation. The same one-owner DKG process
emits pending custody. `assemble-rotation-dkg`, `sign-rotation` and
`assemble-rotation` verify the complete authenticated phase chain and require
the current exact quorum for the draft. `beacon-prepare-custody` retains an
incumbent's exact current share while preparing the pending one from the
independently verified provisioning evidence. Only certified boundary finality
can activate the prepared committee; a missing target seat causes certified
retention or a safety halt, never an implicit roster change.

The supervisor must supply a disposable copy for each ceremony invocation.
`--key-fd 198` consumes a single-link, mode-`0600` regular file containing
one canonical private key followed by one newline. The reader overwrites
and truncates that file. Never pass the persistent validator key or node
configuration on a consumed descriptor.

The public-reset Taira controller currently holds four validator configuration
copies on one administrative host while spawning separate per-seat DKG
processes. That tests signed all-edge protocol behavior but is not
operator-isolated custody. Disposable-network 4→7→4 activation and live
phase-time qualification remain open; a staged credential or completed public
transcript alone is not evidence of activation.

A validator generation is the exact ordered voting roster under a
monotonic generation number. The authenticated voting suite may be BLS
or ML-DSA-65. This ceremony applies to an installed threshold beacon.
A signed `PqV1` beacon uses `AdmitPqSeat` and a separate readiness policy.
Generation zero is the signed genesis topology. The frozen committee of
an activated preparation becomes the next generation.

## Export rotation evidence

Use the CLI configuration for the independently authenticated chain and
genesis-derived NetworkId. Obtain the exact frozen target epoch and 64-digit
hexadecimal transition ID independently. Save the original Norito response
from `GET /v1/nexus/validator-committee?target_epoch=...` as `status.norito`.
Pair it with a canonical `NativeFinalityJournal` containing every original
block from signed genesis through the same observed tip. Place the files
under a trusted directory and use absolute paths. Use an existing private
directory for the new output. The following commands use a 512 MiB local
verification budget.

```sh
iroha app staking committee export-selection-evidence \
  --status "$DIR/status.norito" --journal "$DIR/history.norito" \
  --target-epoch "$EPOCH" --transition-id "$ATTEMPT" \
  --verification-bytes 536870912 --output "$DIR/selection.norito"
```

Use this result for `--selection-evidence` in the rotation ceremony. Pass
`--output "$DIR/install-instruction.json"` and
`--credentials-output "$DIR/prepare-credentials.json"` to `assemble-rotation`.
Retain the original one-instruction JSON from `--output` for custody export.
First submit that lifecycle instruction and verify its certified inclusion.
Check that the pending on-chain session ID and transcript hash match the
quorum-certified transcript. Then **one** selected validator owner submits
the separate `PrepareCredentials` operation for the frozen target. For target
first height H it must be included by H−3.

```sh
iroha --config "$OWNER_CONFIG" --fee-payer authority app nexus public-lane \
  committee-submit --file "$DIR/prepare-credentials.json"
```

After the pending credentials commit, obtain a fresh status and a matching
complete history for the same attempt.

```sh
iroha app staking committee export-custody-evidence \
  --status "$DIR/pending.norito" --journal "$DIR/pending-history.norito" \
  --install "$DIR/install-instruction.json" \
  --target-epoch "$EPOCH" --transition-id "$ATTEMPT" \
  --verification-bytes 536870912 --output "$DIR/custody.norito"
```

Pass `custody.norito` to `beacon-prepare-custody --evidence`. Both exports
verify the complete prefix offline and refuse existing output names.
The custody export additionally checks the incumbent quorum, transcript
and pending progress. Neither command signs, submits or activates a key.
Each evidence frame must fit 64 MiB, including its status and final journal.
Use a shorter final page if necessary. Keep every preceding block.

### Prove each target seat

Each seat's supervisor runs [`beacon-prepare-custody`](README.md#pending-beacon-custody)
with a disposable copy of its own `pending-share.bin` on FD 198. For a
joining seat, use the selected peer ID and the local provider's handle,
positive revision and credential budget. Choose a new absolute generation
directory under an owner-private parent.

```sh
iroha3d beacon-prepare-custody --evidence "$DIR/custody.norito" \
  --network-id "$NETWORK_ID" --chain-id "$CHAIN_ID" \
  --target-epoch "$EPOCH" --transition-id "$ATTEMPT" --local-validator "$PEER_ID" \
  --handle "$HANDLE" --revision "$REVISION" --output "$GENERATION" \
  --credential-max-memory-bytes "$CREDENTIAL_BYTES" --finality-allocated-bytes 536870912
```

Incumbents also supply `--current-catalog` and the retained credential
on FD 200. The command publishes the private restart
credential, public catalog, receipt and `admit-seat.json` together. The
receipt's `admission_hash` binds the exact public operation bytes. Only
the public operation goes to `committee-submit`.

For a [joined Taira node](../iroha_cli/README.md#join-public-taira), stop
the candidate and install its own `iroha-global-beacon-partial-signer-v1.norito`
as `$NODE/secrets/beacon.cred` with mode `0600`. Restart with `candidate.toml`
and confirm the node is synchronized. Each target validator owner reviews
the attempt, epoch and zero-based validator index and submits its seat's
operation for inclusion by H−2.

```sh
iroha --config "$OWNER_CONFIG" --fee-payer authority app nexus public-lane \
  committee-submit --file "$GENERATION/admit-seat.json"
```

Verify each recorded seat in the authenticated transition before the
boundary at H−1. Confirm the certified decision and the first successor
block at H before treating the new committee as active.

### Collect and verify paged rotation history

For larger histories, collect consecutive canonical `NativeFinalityJournal`
files. Use inclusive heights and a fresh output name per file. The collector
reads the public Global proof endpoint with a shared deadline per invocation
(`--timeout-ms`, default 120000). Files from any source remain untrusted until
the offline verifier authenticates signed genesis, the genesis result through
H2, every successor and both exact attachments in the status.

For example, if the saved status observes height 120, choose ranges that
fit each file and the final envelope. This shell example uses three ranges.
Set `HISTORY_BYTES` to a positive limit covering the sum of all three file
sizes, including the headers of the standalone journals. Set `VERIFY_BYTES`
to the cumulative decode and verification budget sized for this history.

```sh
iroha app staking committee collect-history-page \
  --from 1 --through 60 --output "$DIR/a.norito"
iroha app staking committee collect-history-page \
  --from 61 --through 119 --output "$DIR/b.norito"
iroha app staking committee collect-history-page \
  --from 120 --through 120 --output "$DIR/end.norito"

iroha app staking committee export-selection-evidence \
  --status "$DIR/status.norito" --journal "$DIR/end.norito" \
  --history-page "$DIR/a.norito" --history-page "$DIR/b.norito" \
  --history-max-bytes "$HISTORY_BYTES" --verification-bytes "$VERIFY_BYTES" \
  --target-epoch "$EPOCH" --transition-id "$ATTEMPT" \
  --output "$DIR/selection.norito"
```

Repeat `--history-page` in ascending order for every file before `--journal`.
Only the final journal is embedded. Supply the same preceding pages and
`--history-max-bytes` alongside `--selection-evidence` for
`provision-rotation-seat`, `assemble-rotation-dkg`, `sign-rotation` and
`assemble-rotation`, including restarts. Set `--finality-allocated-bytes`
for the entire walk. The default 128 MiB may be too small. The separate
`--credential-max-memory-bytes` still applies. Each journal has at most
`--finality-block-count` blocks (maximum 65,536). The cumulative count from
H1 uses the same limit by default. For longer histories set an explicit
`--history-max-blocks` on export and every reader. Include the three later
phase heights in that budget. All heights still need their original blocks.
Each page and each evidence envelope must fit `--finality-journal-bytes`
(maximum 64 MiB). The ceremony bundle has a separate encoded size limit.

For paged selection, let S be the **observed tip** of the selection evidence.
The original selecting boundary can be earlier. Collect three more journals
for the following ranges. Use these exact journals on the length-prefixed
finality FIFO and as the three `--phase-proof` inputs in order.

| Phase | Inclusive range | Example for S = 120 |
| --- | --- | --- |
| Commitments | S+1 through S+1 | 121 |
| Deliveries | S+1 through S+2 | 121–122 |
| Acceptances | S+1 through S+3 | 121–123 |

A restart reauthenticates the original selection and every intervening block
in its saved phase journal. A single late block cannot replace a missing
prefix. When selection uses one self-contained journal, each phase journal
still starts at H1.

For custody, collect through the **new** pending status tip. Supply the
corresponding preceding pages and aggregate limit to both
`export-custody-evidence` and `beacon-prepare-custody --evidence`.
The verifier checks the exact effective height, incumbent authorization
and pending transcript before the signer opens private credentials.
