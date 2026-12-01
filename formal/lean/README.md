# Lean models and proofs

This Lake project holds the machine-checked mathematics behind Kotodama verification and the Iroha
Special Instructions. It uses Lean core only (pinned in `lean-toolchain`), has no external package,
and is never linked into a node, an SDK or a contract.

| Library | Contents |
| --- | --- |
| `Iroha.Core` | Exact quantities, the shared numeric ledger, ledger events, instruction programs, transactions and blocks |
| `Iroha.Isi` | One model per registered instruction (and per variant of a boxed instruction) with its theorems |
| `Kotodama` | The obligation logic, the certificate checker and its soundness proof |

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

## Findings

When a handler does not satisfy a property it evidently should, do not weaken the theorem silently.
State the strongest true theorem, prove the counterexample as a theorem
(`theorem …_counterexample`), and record it in `findings/<family>.md` with the Rust location, a
concrete triggering state and the proposed fix.
