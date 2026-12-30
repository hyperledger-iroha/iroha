import Iroha.Isi.Runtime.ObligationTypes

/-! StageRuntimeCarrierArtifactV1: immutable raw carrier code under its content identity. The code
hash and the restricted-profile verifier are parameters. -/

namespace Iroha.Isi.Runtime.Carrier
open Obligation (Selection Binding blocking bindingOf)

/-- `ContractArtifactId`. -/
structure ArtifactId where
  dataspace : Nat
  codeHash : Nat
  deriving DecidableEq

inductive Scope | global | dataspace (id : Nat) deriving DecidableEq

/-- The release's own identities of the staging addition. -/
structure Release where
  wire : Nat
  interface : Nat
  implementation : Nat
  storage : Nat

structure State where
  height : Nat
  canonical : Selection
  executing : Selection
  /-- The published descriptor equals the one this release compiled. -/
  same : Nat → Bool
  /-- `execution_root_scope`, when the root has an authenticated one. -/
  scope : Option Scope
  currentDataspace : Option Nat
  worldDataspace : Option Nat
  artifacts : ArtifactId → Option (List UInt8)

structure Crypto where
  hash : List UInt8 → Nat
  verifies : List UInt8 → Bool

def maxBytes : Nat := 1048576

/-- `selected`: the ordinary binding and storage, unrestricted and published as compiled. -/
def selected (r : Release) (s : State) : Bool :=
  decide (s.executing = s.canonical) &&
    (s.executing.bindings.any fun b => b.wire == r.wire && b.interface == r.interface &&
      b.implementation == r.implementation) &&
    s.executing.storage.contains r.storage &&
    [r.interface, r.implementation, r.storage].all fun d => !blocking s.executing d s.height && s.same d

/-- `captured_dataspace`. -/
def dataspace (s : State) : Option Nat :=
  match s.scope, s.currentDataspace with
  | some sc, some d =>
    if s.worldDataspace = some d then
      match sc with
      | .global => some d
      | .dataspace id => if d = id then some d else none
    else none
  | _, _ => none

def guards (c : Crypto) (r : Release) (a : AccountId) (id : ArtifactId) (code : List UInt8) (w : World State) :
    Guards :=
  let s := w.fam
  [(selected r s, .closed), (w.ledger.account a, .notFound), ((dataspace s).isSome, .policy),
   (dataspace s == some id.dataspace, .policy), (decide (code.length ≤ maxBytes), .policy),
   (c.hash code == id.codeHash, .verification), (c.verifies code, .verification),
   ((s.artifacts id).all (· == code), .alreadyExists)]

/-- A repeated identical stage writes nothing. -/
def after (id : ArtifactId) (code : List UInt8) (s : State) : State :=
  if (s.artifacts id).isSome then s else { s with artifacts := put s.artifacts id (some code) }

def stage (c : Crypto) (r : Release) (a : AccountId) (id : ArtifactId) (code : List UInt8) : Prog State Unit :=
  update (guards c r a id code) (fun w => after id code w.fam)

structure StageOk (c : Crypto) (r : Release) (a : AccountId) (id : ArtifactId) (code : List UInt8)
    (w : World State) : Prop where
  selected : selected r w.fam = true
  account : w.ledger.account a = true
  dataspace : dataspace w.fam = some id.dataspace
  size : code.length ≤ maxBytes
  hash : c.hash code = id.codeHash
  verified : c.verifies code = true
  same : ∀ old, w.fam.artifacts id = some old → old = code

theorem stage_ok (c r a id code) (w w' : World State) :
    (stage c r a id code).run w = .ok ((), w') ↔
      StageOk c r a id code w ∧ w' = { w with fam := after id code w.fam } := by
  rw [stage, update_ok]
  simp only [guards, List.forall_mem_cons, List.not_mem_nil, false_implies, implies_true, and_true,
    beq_iff_eq, decide_eq_true_eq, Option.all_eq_true, and_assoc]
  constructor
  · rintro ⟨h1, h2, _, h3, h4, h5, h6, h7, rfl⟩; exact ⟨⟨h1, h2, h3, h4, h5, h6, h7⟩, rfl⟩
  · rintro ⟨k, rfl⟩
    exact ⟨k.selected, k.account, by simp [k.dataspace], k.dataspace, k.size, k.hash, k.verified, k.same, rfl⟩

theorem stage_within (c r a id code) : (stage c r a id code).Within Effects.tables := update_within _ _

/-- Any registered account may stage; the artifact carries no right to run. -/
theorem stage_permissionless (c r) (a b : AccountId) (id code) (w : World State)
    (ha : w.ledger.account a = true) (hb : w.ledger.account b = true) :
    (stage c r a id code).run w = (stage c r b id code).run w := by
  simp [stage, update, guards, ha, hb]

/-- Every stored artifact is content-addressed, bounded and verified. -/
def Sound (c : Crypto) (s : State) : Prop := ∀ id code, s.artifacts id = some code →
  c.hash code = id.codeHash ∧ c.verifies code = true ∧ code.length ≤ maxBytes

inductive Step (c : Crypto) (r : Release) : World State → World State → Prop
  | stage {w w' a id code} : (stage c r a id code).run w = .ok ((), w') → Step c r w w'
  | block {w : World State} {t} : t.artifacts = w.fam.artifacts → Step c r w { w with fam := t }

theorem step_sound {c r} {w w' : World State} (sd : Sound c w.fam) (st : Step c r w w') : Sound c w'.fam := by
  cases st with
  | @stage w' a id code h =>
    obtain ⟨k, rfl⟩ := (stage_ok ..).1 h
    intro i x hx
    simp only [after] at hx
    split at hx
    · exact sd i x hx
    · by_cases e : i = id
      · subst e
        have hx' : put w.fam.artifacts i (some code) i = some x := hx
        rw [put_self] at hx'; cases hx'
        exact ⟨k.hash, k.verified, k.size⟩
      · have hx' : put w.fam.artifacts id (some code) i = some x := hx
        rw [put_ne e] at hx'; exact sd i x hx'
  | block h => intro i x hx; exact sd i x (by rw [← h]; exact hx)

/-- Stored bytes never change. -/
theorem step_permanent {c r} {w w' : World State} (st : Step c r w w') {i : ArtifactId} {x : List UInt8}
    (hx : w.fam.artifacts i = some x) : w'.fam.artifacts i = some x := by
  cases st with
  | @stage w' a id code h =>
    obtain ⟨k, rfl⟩ := (stage_ok ..).1 h
    simp only [after]
    split
    · exact hx
    · rename_i hn
      have e : i ≠ id := by intro e; subst e; simp [hx] at hn
      show put _ _ _ i = _
      rw [put_ne e, hx]
  | block h => show _ = _; rw [h]; exact hx

theorem reach_sound {c r} {w w' : World State} (h : Reach (Step c r) w w') (sd : Sound c w.fam) :
    Sound c w'.fam := h.invariant (P := fun w => Sound c w.fam) step_sound sd
theorem reach_permanent {c r} {w w' : World State} (h : Reach (Step c r) w w') {i : ArtifactId} {x : List UInt8}
    (hx : w.fam.artifacts i = some x) : w'.fam.artifacts i = some x :=
  h.invariant (P := fun w => w.fam.artifacts i = some x) (fun a b => step_permanent b a) hx

theorem stage_sound {c r a id code} {w w' : World State} (sd : Sound c w.fam)
    (h : (stage c r a id code).run w = .ok ((), w')) : Sound c w'.fam := step_sound (r := r) sd (.stage h)
theorem stage_permanent {c r a id code} {w w' : World State}
    (h : (stage c r a id code).run w = .ok ((), w')) {i : ArtifactId} {x : List UInt8}
    (hx : w.fam.artifacts i = some x) : w'.fam.artifacts i = some x := step_permanent (r := r) (.stage h) hx

isi "iroha.runtime.generic_carrier.stage_artifact.v1" where
  rust := ["crates/iroha_core/src/runtime/generic_carriers/artifact_staging.rs::impl Execute for StageRuntimeCarrierArtifactV1 {",
    "crates/iroha_core/src/runtime/generic_carriers/artifact_staging.rs::pub(crate) fn execute_original(",
    "crates/iroha_core/src/runtime/generic_carriers/artifact_staging.rs::fn selected(",
    "crates/iroha_core/src/executor/root_scope.rs::pub fn captured_dataspace(",
    "crates/iroha_core/src/state/generic_carrier_storage.rs::pub(crate) fn stage_artifact("]
  model := stage
  characterization := [stage_ok]
  effects := [stage_within]
  authority := [stage_permissionless]
  invariant := [stage_sound, stage_permanent]

end Iroha.Isi.Runtime.Carrier
