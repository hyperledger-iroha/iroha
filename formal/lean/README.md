# Lean models and proofs

This Lake project holds the machine-checked models of Sumeragi consensus, Kotodama verification
and the Iroha Special Instructions. It uses the pinned Lean distribution in `lean-toolchain`, has no external package,
and is never linked into a node, an SDK or a contract.

| Library | Contents |
| --- | --- |
| `Iroha.Core` | Exact quantities, the shared numeric ledger, ledger events, instruction programs, transactions and blocks |
| `Iroha.Isi` | One model per registered instruction (and per variant of a boxed instruction) with its theorems |
| `Kotodama` | The obligation logic, the certificate checker and its soundness proof |
| `Sumeragi` | Certificate and chain agreement, signed RS16 payload custody and repair, lost-record recovery and conditional consensus progress |
| `Conformance` | Conformance vectors: concrete runs of registered models that the Rust handlers replay |

Build and check:

```sh
cd formal/lean && lake build
python3 scripts/formal/isi_catalog.py --check   # from the repository root
```

## What a proof here says, and what it does not

A theorem is about the *model* in this directory. It is checked by Lean's kernel, without `sorry`
and without axioms beyond Lean's own `propext`, `Quot.sound` and `Classical.choice`. The model is
tied to the Rust handler by review: every catalog entry names its handler items, the checker pins a
digest of each item's source, and a changed handler makes the entry stale until somebody re-reads
it. Nothing here proves that a Rust function refines its model, that cryptography is sound, or that
the Rust compiler is correct. Report results in those words.

## Sumeragi safety and liveness

Run the proof build and source checks from the repository root.

```sh
(cd formal/lean && lake build Sumeragi && lake env leanchecker Sumeragi)
python3 scripts/formal/sumeragi_contract.py --check
pytest -q pytests/scripts/sumeragi_contract_test.py
```

| Theorem | Result |
| --- | --- |
| `preparedAfterCommit`, `agreement` | For a fixed instance, epoch and height, every PrepareQC at or above a CommitQC's view certifies the same block hash and result. Any two CommitQCs agree, in either arrival order. |
| `Durability.historyFollows`, `Durability.visibleHasSource` | Every reachable history of the persist-before-send model satisfies the honest voting guards. Each visible signature traces to its original durable reservation, including across retransmission and intact restart. |
| `Chain.prefixAgreement`, `Chain.commitValidity` | Ledgers from one anchor agree through their common length, including when the agreed prefix selects new validators. Every commit has a nonempty hash-bound payload, extends its agreed parent, carries the deterministic execution result and traces back to a proposal signed by its origin leader. |
| `Recovery.priorSigningBound` | After an honest key loses its record and completes the fresh probe at tip `t`, every earlier signing height is at most `t + 2`. The proof includes responders who also lost their records. |
| `Synchronization.catchUpToView`, `Synchronization.noPrematureJoin` | A retained TC or PrepareQC advertised by a live holder brings peers to at least its target view or a commit. An honest timeout triggered by a join traces back to an honest deadline or fault indication. |
| `Liveness.height_progress`, `boundedFinality` | Starting at a fresh synchronized view, one exact live quorum can complete both voting phases after timers become long enough. With work at each eligible leader, at most `f` more failed views precede an eligible turn. Every modeled honest running member commits the same value by the derived deadline. |
| `Bootstrap.firstFresh`, `boundedFinalityFromCut` | Begin at one height with different local views at a finite post-GST cut. Timeout collection, retained certificates and bounded Status delivery force either a decision or a first entry beyond the initial frontier. The timed voting rules then give common finality. |
| `Liveness.sparse_height_progress` | If one non-demoted live leader retains admissible work, it obtains a turn within one full rotation once timers suffice. |

All names above are under `Sumeragi`. Safety permits arbitrary message ordering and delay.
The signing model counts genuine original signatures under the authenticated committee,
uses exact `q = n − f` signer sets, and requires honest keys to preserve their effective
record or abstain. Hash binding, signature authentication, deterministic application
execution, and the driver's persist-before-effect ordering are interfaces to the model.
Heights, views and times range over naturals within the implementation's representable range.

The progress proofs require an exact live signing quorum, admissible work at the specified
turns, and bounds for payload acquisition, execution, persistence, timer service, vote
delivery and Status processing. From different local views, the cut also requires monotone
view floors while the height is undecided, live custody of certified view evidence, and a
frontier covering pre-cut evidence and fences. A fresh entry must give the live voters
enough overlap to execute and exchange both phases before their individual deadlines.
`Pacemaker.timedWindow` checks when the integer timeout table reaches each voter's cap.
The bound ends at consensus installation of the height. Execution of a lagging node's
backlog, durable application, and establishing the timing and custody premises across
concrete driver restarts remain separate obligations.

The target instantiates the proofs on four-validator executions with one silent key and
audits transitive theorem axioms. The source checker pins the Rust items reviewed for each
protocol rule. After a pin changes, review its model and assumptions, update the proof as
needed, then run `python3 scripts/formal/sumeragi_contract.py --refresh`. Rust-to-Lean
refinement and whole-node timing remain open. [Protocol specification](../../specs/sumeragi.md#126-verification-discipline)

### Public multilane consensus

| Theorem under `Sumeragi` | What Lean checks |
| --- | --- |
| `Lanes.commitMergeValidity`, `Lanes.rangeAgreement` | With execute-before-vote at the global height, every global CommitQC has ordered, checked lane references. Independent authenticated reads of a range agree on every native block hash and result, including intermediate frames. |
| `Lanes.globalPrefixAgreement`, `Lanes.noRepeatedHeight` | From common global and native anchors, honest global histories agree on each global value and its expanded sequence of inputs through their common height. Subsequent merges of one incarnation have disjoint native height ranges. |
| `Lanes.staleHasNoInputs`, `Lanes.admitUnique` | Stale frames supply no execution inputs. The appended suffix preserves the first admissible carrier of each work identity and excludes work already present among the direct inputs. |
| `LaneLiveness.certifiedLaneMerged`, `LaneLiveness.frontierBy` | A live native committee installs the target height. After handoff of its readable prefix, the global frontier reaches the target within `gap × lanes` global commits under the finite service assumptions below. |

Each lane incarnation has its own authenticated genesis and Sumeragi execution.
The safety proof uses unique hash openings, deterministic routing and admission on
the parent state, and an authenticated live record per lane number. A four-validator
witness certifies two distinct native batches and merges them under a third, global
CommitQC. The batches share a transaction which occurs once in the expanded block.

For the progress bound, `gap` is the number of native heights still to merge and
`lanes` counts the active entries in the builder's rotation. The target incarnation,
its slot and the active order must remain stable for the window. Global heights must
have work and satisfy the per-height consensus assumptions. At each still-needed
first slot, the winning proposal must originate from the rotating builder, its next
contiguous frame must be readable and fit the full input capacity, and the per-lane
merge limit must allow a frame. Rotation alone cannot force a winning proposal to
include a lane. A stale frame moves the frontier even when it contributes no inputs.
The bound starts after handoff and is measured in committed heights. Storage and
network timing, Rust refinement, transaction acceptance and consensus of independently
signed data space roots lie outside these multilane theorems. [Multilane protocol](../../specs/sumeragi_lanes.md#44-why-this-is-safe)

### Signed RS16 payload availability (DA/RBC)

The broadcast under verification is the signed `PayloadManifest` / `PayloadChunk`
path in §12.8. Each receiver starts from an independently selected block hash and
height configuration. Its first delivery event is the local issuance of
`AvailableBody`. A durable body write and consensus certification are later events.
The results below use the namespace `Sumeragi.Availability`.

| Theorem | Guarantee |
| --- | --- |
| `Acquired.authenticatedRow`, `Frontier.cached_guard_iff_ready` | Every counted row came from an actual admitted chunk matching the original author's signed coordinate, length and digest. On every such history the receiver's cached readiness check succeeds exactly when **each** stripe has at least `k` distinct rows. |
| `Delivered.regeneratedRow`, `Delivered.zeroPadding`, `payloadAgreement` | Reconstruction checks even the missing data and parity rows against the ordered table, verifies terminal zero padding and binds the exact payload bytes to the header. Two receivers completing the same requested block agree under header and payload hash binding. |
| `Interpolation.nativeRowRecovers` | For every field and every polynomial of degree below `k`, the Lagrange coefficient formula used for a missing symbol recovers its original value from any `k` distinct consistent evaluation points and their correct inverse-product weights. |
| `Progress.eventuallyDeliveredWhileRunnable`, `Progress.issuanceUnique` | Given a verified original encoding, sufficient authentic rows in each stripe and service for enabled reconstruction and sharing, a retained acquisition issues the original bytes exactly once. Delays and temporary resource refusals can be arbitrarily long. |
| `Broadcast.commitHolders`, `Broadcast.certifiedPayloadAgreement`, `Broadcast.certifiedRepair` | Under the honest Prepare and ordered persistence rules, a certificate for a non-genesis block implies at least `n − 2f` distinct honest validators had durable custody. Certified deliveries agree across views. A live quorum intersects those holders. If a retained holder fairly serves the systematic rows and the receivers get worker service, all requesters in a finite group eventually obtain the certified bytes. |

At the receiver, progress requires funded access to the original job and actual row
delivery. A certificate establishes custody **at signing time**. Later retention,
repair bandwidth and worker admission are separate premises. Under selective withholding
one receiver can finish while another polls forever. The checked executions
`Sumeragi.AvailabilityExample.eventualRetryDelivery` and `selectiveDelivery` use the
same signed table and include parity-only recovery, duplicate input and resource refusal.
The model provides eventual delivery with these premises. A wall-clock bound for
consensus still requires the timing assumptions above.

The field proof covers interpolation mathematics. Applying it to the native compact codec
requires correspondence for the GF(2¹⁶) tables, selected points and weights,
little-endian byte packing and scalar/SIMD kernels. Signature verification and hash
binding are cryptographic assumptions. The source gate tracks reviewed Rust items,
and native tests exercise acquisition, withholding and erasure patterns. [Protocol and custody rules](../../specs/sumeragi.md#128-payload-availability-mandatory-signed-rs16-custody)

## Modelling rules

1. **Read the handler first.** Model what the code does, not what a comment, a name or a
   specification says. Follow every helper the handler calls until you reach a pure function, a
   table read, a table write or a primitive of `Iroha.Core`.
2. **Complete state effect.** Every table the handler (or a helper) writes is a field of the family
   state and is written by the model. Every table it reads to decide success is a field too. A
   value the handler only logs, meters or emits as an event is not state; say so in a comment when
   the event is consensus-visible and omitted.
3. **Guards in order, as decidable conditions.** Each rejection of the handler is a `require`,
   `expect`, `expectNone`, `requirePerm` or failing ledger event, in the handler's order.
4. **Opaque only where it is opaque.** Signature, proof, certificate, hash and canonical-encoding
   checks may be abstract predicates (fields such as `verifies : Args → Bool`). Arithmetic, bounds,
   counters, heights, permissions, ownership, status machines, replay protection and value
   movements may not.
5. **Value moves only through `Iroha.Core`.** Use `move`, `mint`, `burn`, `ledger (.relocate …)`,
   `ledger (.account …)`, `ledger (.define …)` and `ledger (.retire …)`. A helper that charges a
   fee, settles a maintenance charge, funds an escrow or pays a reward is a `move` in the model.
   Numeric quantities are `Nat` counts of `10^-28` units.
6. **`return` leaves the whole definition.** Inside `let x ← match … with`, `let x ← if … then` or a
   nested `do` of those, `return e` ends the surrounding `do` block with `e`; it does not bind `x`. End
   such a branch with `pure e`. (A `return` inside `fun … => do` only leaves the function.)
7. **No shortcuts.** No `sorry`, `axiom`, `native_decide`, `unsafe`, `partial` definitions inside
   statements, or theorems that restate a definition under a stronger name.

## What every instruction must prove

| Fact | Statement |
| --- | --- |
| `characterization` | `(exec …).run w = .ok ((), w') ↔ guards ∧ w' = successor`, the exact success condition and the exact successor state. For an instruction that never succeeds use `refusal` instead: `(exec …).run w = .error …`. |
| `effects` | `(exec …).Within c` for the smallest effect class `c`. The frame, conservation, no-escalation and backing theorems of `Iroha.Core` then apply without further work. |
| `authority` | On success the authority held the permission, role, ownership or signature the instruction demands. If anyone may submit it, prove a theorem named `…_permissionless` that exhibits success for an arbitrary authority. |
| `conservation` | For instructions that touch value: what each named balance and total becomes (for example custody in equals custody out, payout plus refund equals the locked amount), or that totals are unchanged. |
| `invariant` | The family's safety invariant is preserved: solvency of custody, status machine monotone, no replay (a nonce, nullifier, receipt or one-shot marker cannot be consumed twice), revisions strictly increase, quorum and bound limits respected. |
| `property` | Anything else worth proving. |
| `witness` | A concrete environment, authority, argument list and world in which the model succeeds (`Iroha/Isi/Witness`, attached with the `witness` command of `Iroha/Core/Witness.lean`). It shows that the characterization is not vacuous; an instruction that only refuses needs none. |

A characterization may compose shared sub-programs: where a handler calls the numeric movement
kernel, a batch loop or another instruction, its right-hand side can name that sub-program's own
exact run instead of unfolding it. It never mentions the registered model itself.

Every state-machine family must prove at least one invariant over *all* its instructions: define
`inductive Step : State → State → Prop` (or a list of commands) and prove that the invariant holds
in every reachable state, not only after one step.

Register each instruction with the `isi` command (see `Iroha/Isi/Kernel.lean`). Anchors in `rust`
are `path::text`, where `text` is a substring of exactly one line of the file: the line that starts
the handler item. List the helpers whose behaviour the model depends on as well.

## Conformance vectors

A review pins a model to its handler's source; a conformance vector checks that they agree on one
input. `Conformance/Vector.lean` builds a small concrete world: accounts, definitions, balances,
NFTs, asset metadata, direct grants and roles, on top of the neutral world of each family's
success witnesses. Each case module lists cases: an authority, a world and an instruction.
`scripts/formal/isi_conformance.py --write` runs every case's registered model in Lean and writes
the outcome to `vectors/`. The outcome is the refusal class, or the observed balances, definition
totals with their mintability, accounts, NFT owners, asset metadata, transfer-control records,
direct permissions and role memberships afterwards. The export refuses a case whose model is not
its catalog entry's registered model, and a case that touches a balance it cannot observe.

`crates/iroha_core/tests/isi_conformance.rs` builds the same world in a `State` after an
authenticated genesis. Roles and memberships are registered and granted by that genesis, the only
public way to seed membership. It then executes the instruction through the executor as the case's
authority, in a transaction with a call hash, and compares. The test owns the correspondence
between the two worlds: identities, decimal quantities, and the table from executor errors to
`Err` classes.

```sh
python3 scripts/formal/isi_conformance.py --check      # from the repository root
cargo test -p iroha_core --features iroha-core-tests --test isi_conformance
```

A changed model or case makes the committed vectors stale until `--write`. A disagreement is either
a model error (fix the model and its theorems) or a handler defect (record a finding). Vectors are
tests: agreement on the listed inputs says nothing about others.

After a success the Rust test also checks the frame. No balance, definition total or asset
metadata row may change outside the global partitions of the observed accounts and definitions.
The observed set contains every key the model's ledger trace touches, so the two comparisons
together cover those tables of the world. A refusal is compared by its class only: a refused
instruction aborts its transaction, so no partial write survives it.

Not compared: events, holder and owner indexes, permission epochs and cache invalidation, role
contents, and the per-transaction counters of account admission.

| Vectors | Instructions | Cases |
| --- | --- | --- |
| `asset_numeric.json` | numeric `iroha.mint`, `iroha.burn`, `iroha.transfer` of `Asset` | 50 |
| `nft.json` | `iroha.transfer` of `Nft` | 12 |
| `asset_metadata.json` | `SetAssetKeyValue`, `RemoveAssetKeyValue` | 16 |
| `transfer_controls.json` | transfer availability, blacklist, outbound limits, holding limit | 20 |
| `permissions.json` | `iroha.grant` and `iroha.revoke` of `Permission` | 16 |
| `roles.json` | `iroha.grant` and `iroha.revoke` of `Role` | 9 |

The replays found refusals that the models classified or ordered differently from the handlers;
every one was a model error, and the models were corrected:

- **Unknown definition:** the executor refuses a mint, or a burn by a non-holder, as not found,
  before it consults permissions.
- **Unregistered authority:** a permission lookup reads the authority's account, so it is refused
  as not found. This applies to mint, burn, transfer and NFT transfer.
- **Burn beyond the balance:** the reward-custody precheck refuses it as an invariant violation.
- **NFT transfer:** the executor's `can_transfer_nft` runs before the handler's source lookup, and
  the handler's own repeat of it refuses as an invariant violation.
- **Transfer controls:** the handler, not the executor, checks authority, and refuses as an
  invariant violation.

No vector has shown a handler defect.

## Findings

When a handler does not satisfy a property it evidently should, do not weaken the theorem silently.
State the strongest true theorem, prove the counterexample as a theorem
(`theorem …_counterexample`), and record it in `findings/<family>.md` with the Rust location, a
concrete triggering state and the proposed fix.
