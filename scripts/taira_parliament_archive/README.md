# Taira Parliament archive verifier

Run this offline verifier to reconstruct the two enacted TON testnet route decisions from their retained release, original proof intervals and signed state replies. It has no network, signing, governance dispatch or runtime-selection path. It does not authorize an upgrade.

## Inputs

Use Python 3.11 or later on the retained macOS arm64 build host. Supply the trusted historical Rust compiler executable and matching debug directory, including its original dependency graph and native archives. The driver verifies the compiler and direct library digests in `replay.py`. It also stages the original crate-private draw module from `$RETAINED_DEBUG/../../source/iroha/crates/iroha_core/src/governance` after checking all three source digests. Treat the entire toolchain and dependency tree as trusted build inputs. A new Cargo build or a later release cannot substitute for these artifacts.

- The archive directory contains the raw original `HEIGHT.norito` finality proofs at 17188, 17891–18071 and 21447–21669.
- The tip directory contains raw originals 22410 and 22411. Supply the separate 22412 original via `--successor` if it is elsewhere. Both directories default to the archive. The tool rejects converted block encodings, even if a newer verifier accepts them.
- The evidence directory must be owner-only. It contains `rows.norito` and `sccp.norito` at 22411, and `destination.norito` at 22412. Keep state replies, historical bodies, any selectors and participant data out of source control.

The following shell variables stand for local paths. Run from the repository root.

```sh
python3.11 -IB scripts/taira_parliament_archive/replay.py \
  --rustc "$RUSTC" --debug "$RETAINED_DEBUG" \
  --archive "$ARCHIVE" --evidence "$EVIDENCE" \
  --tip-archive "$TIP_ARCHIVE" --successor "$ORIGINAL_22412"
```

The default run only uses private temporary build storage. To supply the adoption importer, add `--emit-proposals`. After a successful check it writes the original adaptive payloads `plan.bin`, `proposal-18071.bin` and `proposal-21669.bin` into the evidence directory with mode 0600. Existing identical originals remain untouched. A conflicting file or symlink causes refusal. The only standard output of a successful replay is the public [commitment manifest](pins.json).

Run the synthetic tests without an archive or state replies.

```sh
python3.11 -IB scripts/taira_parliament_archive/replay.py \
  --rustc "$RUSTC" --debug "$RETAINED_DEBUG" --self-test
```

## Verification boundary

The archive intervals and the prior authenticated 22410 decision are independent fixed inputs. The checker binds the two exact intervals with a SHA-256 over the ascending sequence of raw proof SHA-256 values. It checks every original proof frame, height, header linkage, successful instruction result, accepted ballot position and block-start lifecycle event used in the reconstruction. It does not reestablish the historical committee schedule from genesis.

For the final two edges the retained native verifier checks the original global result, quorum certificate, scheduled NPoS committee succession, parent block, consensus and result identities and signed payload availability. Keyed reads use the signed execution root of the requested height. Snapshots use the separate publication root bound by the successor. The two cannot be interchanged. The 17 Parliament positions include both attempts, two boards, ten registrations, two proven due absences and runtime selection. The eight SCCP positions include a repeated runtime selection and the initial raw destination-key absence. The corrected standalone destination key is checked at 22412.

Historical purpose tag 2 denotes `taira_testnet` here. The original profile, activation plan and owner authorization must agree across the schedule, attempts, certificates and boards where present. The verifier rebuilds the certificate from the eight body results, reconstructs the Certified state, and compares it with the independent position-0 lifecycle digest. It applies the observed successful enactment at position 1. The historical terminal lifecycle item 9, the post-state digest and every stored byte must agree. Substituting the prior position must fail. Neither variant is interpreted as a modern request. Each of the sixteen body seals is reconstructed. The independent full ballot verifier checks both eight-block casting intervals, including all ten accepted inputs, and the registration ledger independently verifies the ten credential proofs. The full reconstructed board bytes must equal the authenticated rows.

The first proposal activated two profiles and registered the route. The second initialized the light client and activated the revision. The route comparison checks their effects on the stored profile activations, governance counters, escrow, deployment, committee, cap, revision and client parameters. The later outbound transfer nonce and evolving external light-client head are outside this replay. Current static policy rejects the first historical profile activation. No policy exemption is installed. The verifier establishes the recorded effects for the two exact archives. It cannot qualify a new proposal or replace a whole-world replay.

## Replaying the historical decisions

The 17188 schedule must have the ordered committee in its original proof, an authenticated transaction, four valid plan signatures, unexpired timing, and sufficient notice for 17201. Its eight definitions and eleven transitions install four Parliament tables, activate three interfaces and their native implementation, and bind those three wires. The authenticated runtime selection must still contain those tables and bindings. The native descriptor's reference closure derives from the module name. It cannot establish which source code ran. The signed plan commits the owner authorization, release, source closure and qualification by digest. The historical profile is present on the attempts, outside the plan. Recovering its grants and the original qualification policy still requires the corresponding authentic materials.

For each attempt, the checker verifies the network and signature of each successful proposal, creation, initial draw registration, invitation response, credential registration and finding endorsement. The exact slot's certified pulse must derive the recorded governance seed. The retained allocator recomputes the minimum feasible cap, primaries and alternates. The authority check below also verifies both threshold signatures against the original public key session.

The checker applies the frozen qualification, invitation, deliberation, voting and enactment deadlines. Public findings require endorsements from distinct seated signers before the deadline and the exact quorum witness over the sealed seats. A binding jury uses its native approval and confirmation rules. Each block-start image includes only transactions from earlier blocks and lifecycle items through its position. The resulting 60 intermediate digests per attempt must match all original receipts before the two terminal outcomes can pass.

### Comparing the recorded candidate sets

After the native verification, the optional diagnostic needs the complete raw archive from height 1 through 21669. It checks the ordered input hashes before decoding each segment and reports only aggregate results.

```sh
python3.11 -IB scripts/taira_parliament_archive/check_electorate.py \
  --archive "$ARCHIVE" --evidence "$EVIDENCE"
```

Both Constitutional SCCP pipelines have the same 22 candidates. The candidate sets equal the sixteen accepted genesis registrations plus six later accepted registrations. One rejected registration contributes nothing. Both proposal signers have an earlier accepted registration, and every recorded amount meets both frozen sortition floors. There are no direct unregister calls or literal `CanProposeSccpRouteGovernance` tokens in this interval. This comparison cannot establish uninterrupted permission, the proposer bond floor in force at admission, implicit operations or account rekeys. Those claims require earlier authenticated World state or equivalent replay evidence.

### Checking the signed authority inputs

Use the complete H1–21669 raw archive, the restricted H22411 evidence directory, the original H22410–22411 directory, the five consecutive original continuation proofs, and the restricted H22416 reply for `state.gov` and `world.global_beacon_key_sessions`. No additional account selectors are used.

```sh
python3.11 -IB scripts/taira_parliament_archive/check_authority.py \
  --rustc "$RUSTC" --debug "$RETAINED_DEBUG" \
  --archive "$ARCHIVE" --evidence "$EVIDENCE" --history "$TIP_ARCHIVE" \
  --following "$ORIGINAL_22412" --following "$ORIGINAL_22413" \
  --following "$ORIGINAL_22414" --following "$ORIGINAL_22415" \
  --following "$ORIGINAL_22416" --proof "$SELECTION_22416"
```

The native checker authenticates the two H22416 positions under the original NPoS continuation. It follows the signed genesis roster through H5 and verifies the signed lifecycle transaction and its exact validator quorum. The public installation record must become the authenticated active key record at H6. The verifier checks the public distributed key generation transcript, validates both draw pulses against their actual parent block and consensus contexts, and rejects a substituted parent result.

For every original block through H21669 the checker reads the typed transaction results, including success with nonempty trigger steps. It checks the signatures and canonical payloads of direct governance, parameter, registration, grant, revoke and multisig inputs used in this comparison, including instructions inside mixed batches. Pending multisig proposals are inspected for relevant changes without treating their contents as executed. The same 22 accepted citizenship records must reproduce the complete candidate set of each authenticated Parliament attempt.

At H22416 the authenticated governance policy's citizenship minimum was 1,000,000 units. Both proposal signers had a prior direct registration meeting that minimum. The historical admission rule accepts an exact SCCP proposal permission, including one through a role, or a qualifying citizenship record. The visible direct history contains no such permission grant. A later policy proof cannot establish the exact configuration at each earlier proposal. The 15,493 successful batch contract calls also require full execution to rule out implicit changes. The aggregate receipt therefore keeps `historical_world_continuity` false. This check grants no permission to admit another action.

### Checking the donor and successor

Use the same trusted retained compiler and libraries as above. With the
original H22410–H22417 proofs the checker verifies seven edges, including
the signed publication root for H22416 and the execution root used for each
keyed read. The supplementary H22416 directories each contain a private
`selection.norito` frame. The policy frame covers the governance parameters
and beacon session. The TON frame covers the client and three validator sets.

```sh
python3.11 -IB scripts/taira_parliament_archive/check_successor.py \
  --rustc "$RUSTC" --debug "$RETAINED_DEBUG" --history "$TIP_ARCHIVE" \
  --parent "$ORIGINAL_22412" --head "$ORIGINAL_22413" \
  --following "$ORIGINAL_22414" --following "$ORIGINAL_22415" \
  --following "$ORIGINAL_22416" --following "$ORIGINAL_22417" --test
cargo build --locked -p iroha_adoption_import --features adoption-tools --bin taira-replay-parliament
python3.11 -IB scripts/taira_parliament_archive/check_import.py \
  "$PWD/target/debug/taira-replay-parliament" "$EVIDENCE" "$DIR_22412" \
  "$DIR_22413" "$DIR_22414" "$DIR_22415" "$POLICY_22416" "$TON_22416"
```

Use absolute paths and the corresponding trusted binary if building outside
`target`. The importer checks the three consecutive post-bootstrap client
changes through H22415. It reports the six H22416 lookups separately.
The [SCCP replay](../taira_sccp_suffix/README.md) covers all projected
H22417 validator sets. A later matching witness cannot establish every
historical permission, the original owner policy or all V2 admission rules.

## Manifest

All `*_sha256` fields are lowercase SHA-256. The three reply hashes cover entire canonical frames. The schedule, proposal, action vector, attempt, board, certificate, execution and ballot closure hashes cover their original adaptive payloads. The lifecycle hash includes the terminal output's anchor and event. The registration aggregate hashes the sorted sequence of five binary row-value SHA-256 digests. The effect preimage, proposal content and terminal attempt digests use the native protocol algorithms. Executions appear in height order. No roster, assignment identifier, credential or selector appears in the manifest.
