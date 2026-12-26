import ParliamentUpgrade.G3Rust
import ParliamentUpgrade.ActivationRust

/-! Generated from G3's actual schedule admission, staged native transition validation
and row/event writes. An identity on successful encoding projects to the ID of its
canonical bytes. The private failure projection preserves a captured resource refusal first,
then a missing parser for a recognized public-key algorithm. Other failures reject. -/
-- Rust: crates/iroha_core/src/runtime/change_set.rs::pub(super) fn checked_support_window(
-- Rust: crates/iroha_core/src/runtime/change_set.rs::fn spartan_cutover(
-- Rust: crates/iroha_core/src/runtime/change_set/anonymous.rs::pub(super) fn upgrade_policy(
-- Rust: crates/iroha_core/src/runtime/change_set/anonymous.rs::pub(crate) fn require_global(
-- Rust: crates/iroha_core/src/runtime/change_set/anonymous.rs::fn id(
-- Rust: crates/iroha_core/src/runtime/change_set/anonymous.rs::fn codec<T>(
-- Rust: crates/iroha_core/src/runtime/change_set/anonymous.rs::fn apply_checked(
-- Rust: crates/iroha_core/src/runtime/change_set/anonymous.rs::fn transition(
-- Rust: crates/iroha_core/src/runtime/change_set/anonymous.rs::fn admit(
-- Rust: crates/iroha_core/src/runtime/change_set/anonymous.rs::pub(crate) fn enact(
-- Rust: crates/iroha_core/src/execution_attempt.rs::pub(crate) fn canonical_decode_attempt_error<E>(
-- Rust: crates/iroha_core/src/execution_attempt.rs::pub(crate) fn canonical_decode_deferral(
-- Rust: crates/iroha_core/src/execution_attempt.rs::fn classify_canonical_decode_deferral(
-- Rust: crates/iroha_core/src/execution_attempt.rs::pub fn crypto_public_key_decode_deferred(
-- Rust: crates/iroha_crypto/src/implementation.rs::pub fn from_public_key_decode_error(
-- Rust: crates/iroha_core/src/runtime/change_set.rs::fn check_transition_support_after_keyed(
-- Rust: crates/iroha_core/src/runtime/change_set.rs::impl<S> DefinitionLookup for Staged<'_, '_, S>
-- Rust: crates/iroha_data_model/src/runtime/lifecycle/checked.rs::pub fn apply_checked_v1(

namespace ParliamentUpgrade.ScheduleAdmission
open Iroha.Isi.Runtime (satAdd)
open Iroha.Isi.Runtime.ChangeSets
open Upgrade (Definitions Publications Store)
open Enactment (Context Anchor)

inductive Fault | reject | localRefusal (original : Nat) deriving DecidableEq
abbrev Attempt := Except Fault

structure Applied where
  selection : Nat
  published : Publications

abbrev Row := Nat × Record

structure Host where
  records : List Row
  current : Store
  /-- Committed policy read at enactment, including the original lookup refusal. -/
  policyWindow : Attempt Nat
  /-- Checked canonical change ID, or its original semantic/local error. -/
  identify : ChangeSet → Attempt Unit
  pointerMax : Nat
  pairBytes : Nat
  reserveDecode : Nat → Attempt Unit
  reserveVec : Nat → Nat → Attempt Unit
  /-- `apply_checked_v1`: ordered descriptors/transitions, closure and identities. -/
  checked : ChangeSet → Store → Attempt Applied
  c10 : Nat → Nat → Bool
  keyed : Nat → Nat → Definitions → Attempt Unit
  completionTransition : ChangeSet → Bool
  identityCutover : Nat → Nat → Definitions → Publications → Bool
  migrationSupported : ChangeSet → Bool → Nat → Nat → Nat → Definitions → Bool
  ironwoodEnabled : Store → Bool
  ironwoodValid : Nat → Definitions → Bool

def afterApply (prev : Store) (a : Applied) : Store :=
  ⟨a.selection, ActivationRust.insertAll prev.definitions a.published⟩

/-- `if rejected { return Err(invalid(...).into()); }` in the native admission owner. -/
def guardOk (rejected : Bool) : Attempt Unit := if rejected then .error .reject else .ok ()

def transition (h : Host) (cs : ChangeSet) (prev : Store) (a : Applied) : Attempt Unit := do
  guardOk (!h.c10 prev.selection a.selection)
  let next := afterApply prev a
  h.keyed prev.selection a.selection next.definitions
  guardOk (h.completionTransition cs)
  let identity := h.identityCutover prev.selection a.selection prev.definitions a.published
  guardOk (!h.migrationSupported cs identity h.current.selection prev.selection a.selection next.definitions)
  return ()

def due (cs : ChangeSet) (r : Record) : Bool :=
  r.status == .scheduled && decide (r.changeSet.effective < cs.effective)

def order (l r : Row) : Bool :=
  decide (l.2.changeSet.effective < r.2.changeSet.effective ∨
    l.2.changeSet.effective = r.2.changeSet.effective ∧ l.1 ≤ r.1)

def timeline (h : Host) (cs : ChangeSet) : List Row :=
  ((h.records.filter (fun row => due cs row.2)).mergeSort order)

def step (h : Host) (prev : Store) (cs : ChangeSet) : Attempt Store := do
  let a ← h.checked cs prev
  transition h cs prev a
  return afterApply prev a

def replay (h : Host) (prev : Store) : List Row → Attempt Store
  | [] => .ok prev
  | row :: rest => do
    let next ← step h prev row.2.changeSet
    replay h next rest

/-- `Staged` overlays the prior successful rows, then `Added` overlays the proposed row.
A verified final step is used only as an admission witness. Its selection stays uninstalled. -/
def readWindow (h : Host) (cs : ChangeSet) : Attempt Nat :=
  if cs.spartan then .ok 1 else h.policyWindow

/-- The value is installed only on a successful checked read. -/
def projectedWindow (h : Host) (cs : ChangeSet) : Nat :=
  (readWindow h cs).toOption.getD 0

def check (h : Host) (cs : ChangeSet) : Attempt Unit := do
  h.identify cs
  let rows := timeline h cs
  let bytes := rows.length * h.pairBytes
  guardOk (bytes > h.pointerMax)
  h.reserveDecode bytes
  h.reserveVec rows.length bytes
  let meets ← replay h h.current rows
  let next ← step h meets cs
  guardOk (h.ironwoodEnabled meets && !h.ironwoodValid next.selection next.definitions)
  let width ← readWindow h cs
  guardOk (!validWindow cs.effective width)

def envelope (c : Context) (cs : ChangeSet) : Bool :=
  !(cs.network != c.network || cs.root != .universal) &&
  !decide (cs.effective < satAdd c.atPass.height (1 : Nat))

/-- The ordered model of World table entries is finite and uniquely keyed. -/
def findRow (h : Host) (id : Nat) : Option Record :=
  (h.records.find? (fun row => row.1 == id)).map Prod.snd

structure Scheduled where
  id : Nat
  record : Record
  review : Nat × ChangeSet × Nat
  event : Nat × Nat

/-- Global scope decoding happens before the schedule branch. A new row stores the frozen
proposal notice, while `envelope` uses the Rust enactment's one-block minimum. -/
def schedule (h : Host) (scope : Attempt Bool) (c : Context) (cs : ChangeSet)
    (proposed : Nat) (notice : Notice) : Attempt Scheduled := do
  guardOk (!(← scope))
  guardOk (!envelope c cs)
  check h cs
  guardOk ((findRow h cs.id).isSome)
  return ⟨cs.id, ⟨cs, .scheduled, proposed, c.atPass.height, c.atPass.time, notice, projectedWindow h cs, []⟩,
    (cs.id, cs, c.atPass.height), (cs.id, cs.effective)⟩

end ParliamentUpgrade.ScheduleAdmission
