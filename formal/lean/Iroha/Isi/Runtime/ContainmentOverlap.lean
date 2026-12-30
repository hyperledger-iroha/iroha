import Iroha.Isi.Runtime.ContainmentReach

/-! A restriction that outlives every lease, and the catalog entry.

Incident 1 closes admission of definition 5 until time 150. Incident 2 makes it completion-only
until time 400 and remembers incident 1's restriction as the previous one. Lease 1 ends first and
restores nothing, because it no longer holds the definition. Lease 2 then restores the closed
admission of lease 1, which no containment owns any more. -/

namespace Iroha.Isi.Runtime.Containment

section Example

def exCrypto : Crypto :=
  { id := fun q => q.incident, verify := fun _ => true, protectedWire := fun _ => false,
    terminals := [], lifetime := 1000 }

def exState : State :=
  { network := 0, height := 10, nowMs := 100, panel := some ⟨[1], [2], 1, 1, 1000, 1000000⟩,
    active := [5], bindings := [⟨9, 4, 5⟩], restrictions := fun _ => none,
    definitions := fun d => if d = 5 then some .implementation else none,
    runningMigration := fun _ => false, installed := true, orderbooks := 0,
    sccpVerifiers := [], sccpCompletions := some [], records := fun _ => none }

def world (s : State) : World State :=
  ⟨⟨fun _ => none, fun _ => none, fun _ => 0, fun _ => true⟩, ⟨fun _ => [], fun _ => [], fun _ => none⟩, s⟩

def first : Request := ⟨0, true, 1, [5], .admissionClosed, 150⟩
def second : Request := ⟨0, true, 2, [5], .completionOnly, 400⟩

/-- Hook 5 executes through this block and 6 takes over at the next height.
Neither hook has an instruction binding. -/
def exVerifiers : State :=
  { exState with active := [5, 6], bindings := [], sccpVerifiers := [5, 6],
                 definitions := fun _ => some .implementation }

example : (contain exCrypto [1, 2] ⟨7⟩ first [⟨1, 1, 100, 0⟩]).run (world exVerifiers) =
    .error .policy := by rfl

example :
    verifiersAvailable exVerifiers exVerifiers.restrictions = true ∧
    verifiersAvailable exVerifiers (fun d => if d = 6 then some ⟨.closed, 11⟩ else none) = false ∧
    verifiersAvailable exVerifiers (fun d => if d = 5 then some ⟨.deprecated, 11⟩ else none) = false ∧
    verifiersAvailable { exVerifiers with active := [5] } exVerifiers.restrictions = false ∧
    verifiersAvailable exVerifiers (fun d => if d = 4 then some ⟨.closed, 11⟩ else none) = true := by decide

/-- With live SCCP work on wire 9, closing its implementation would strand completion. -/
def exSccp : State := { exState with active := [4, 5], sccpCompletions := some [9] }

example : (contain exCrypto [1, 2] ⟨7⟩ first [⟨1, 1, 100, 0⟩]).run (world exSccp) =
    .error .policy := by rfl

example :
    sccpAvailable exSccp (fun _ => some ⟨.deprecated, 1⟩) = true ∧
    sccpAvailable exSccp (fun d => if d = 4 then some ⟨.disabled, u64Max⟩ else none) = false ∧
    sccpAvailable exSccp (fun d => if d = 5 then some ⟨.completionOnly, 11⟩ else none) = false ∧
    sccpAvailable { exSccp with bindings := [] } exSccp.restrictions = false ∧
    sccpAvailable { exSccp with active := [5] } exSccp.restrictions = false ∧
    sccpAvailable { exSccp with sccpCompletions := none } exSccp.restrictions = false := by decide

def s1 : State := freshAfter exCrypto first exState
def s1' : State := { s1 with height := 11, nowMs := 120 }
def s2 : State := freshAfter exCrypto second s1'
def s2' : State := { s2 with height := 12, nowMs := 150 }
def rec1 : Record := ⟨first, 10, 100, [⟨5, none, ⟨.closed, 11⟩⟩], .active, none⟩
def rec2 : Record := ⟨second, 11, 120, [⟨5, some ⟨.closed, 11⟩, ⟨.completionOnly, 12⟩⟩], .active, none⟩
def s3 : State := expire 1 rec1 s2'
def s3' : State := { s3 with height := 13, nowMs := 400 }
def s4 : State := expire 2 rec2 s3'

theorem run1 : (contain exCrypto [1, 2] ⟨7⟩ first [⟨1, 1, 100, 0⟩]).run (world exState) = .ok ((), world s1) := by
  rw [contain_ok]
  refine ⟨⟨_, rfl, rfl, rfl, by decide, by decide, Or.inl (by decide), rfl⟩, ?_⟩
  have : renewing (world exState).fam [1, 2] first.incident = none := by decide
  rw [this]
  exact ⟨by decide, rfl⟩

theorem run2 : (contain exCrypto [1, 2] ⟨7⟩ second [⟨2, 1, 120, 0⟩]).run (world s1') = .ok ((), world s2) := by
  rw [contain_ok]
  refine ⟨⟨_, rfl, rfl, rfl, by decide, by decide, Or.inl (by decide), rfl⟩, ?_⟩
  have : renewing (world s1').fam [1, 2] second.incident = none := by decide
  rw [this]
  exact ⟨by decide, rfl⟩

theorem complete1 : Complete [1, 2] (world exState).fam := by intro i r h; cases h

theorem complete2 : Complete [1, 2] (world s1').fam := by
  intro i r h
  have h' : put (fun _ => none) 1 _ i = some r := h
  by_cases e : i = 1
  · subst e; decide
  · rw [put_ne e] at h'; cases h'

/-- Unratified containment outlives its lease: both leases have ended, no containment is active, and
the definition stays closed although governance never restricted it. -/
theorem contain_overlap_counterexample :
    ∃ w, Reach (Step exCrypto) (world exState) w ∧ Sound exCrypto exState ∧
      exState.restrictions 5 = none ∧ w.fam.restrictions 5 = some ⟨.closed, 11⟩ ∧
      (∀ i r, w.fam.records i = some r → r.status ≠ .active ∧ r.request.leaseUntil ≤ w.fam.nowMs) ∧
      (contain exCrypto [1, 2] ⟨7⟩ first [⟨1, 1, 100, 0⟩]).run (world exState) = .ok ((), world s1) := by
  refine ⟨world s4, ?_, ⟨fun i r h => (by cases h), fun i j r t h => (by cases h)⟩, rfl, by decide, ?_, run1⟩
  · have a1 : Reach (Step exCrypto) (world exState) (world s1) := .next .refl (.contain complete1 run1)
    have a2 : Reach (Step exCrypto) (world exState) (world s1') :=
      .next a1 (.block (w := world s1) (h := 11) (now := 120) (by decide) (by decide))
    have a3 : Reach (Step exCrypto) (world exState) (world s2) := .next a2 (.contain complete2 run2)
    have a4 : Reach (Step exCrypto) (world exState) (world s2') :=
      .next a3 (.block (w := world s2) (h := 12) (now := 150) (by decide) (by decide))
    have a5 : Reach (Step exCrypto) (world exState) (world s3) :=
      .next a4 (.expire (w := world s2') (i := 1) (r := rec1) (by decide) rfl (by decide))
    have a6 : Reach (Step exCrypto) (world exState) (world s3') :=
      .next a5 (.block (w := world s3) (h := 13) (now := 400) (by decide) (by decide))
    exact .next a6 (.expire (w := world s3') (i := 2) (r := rec2) (by decide) rfl (by decide))
  · intro i r h
    have h' : put (put (put (put (fun _ => none) 1 (some rec1)) 2 (some rec2)) 1
      (some { rec1 with status := .expired 12 })) 2 (some { rec2 with status := .expired 13 }) i = some r := h
    by_cases e2 : i = 2
    · subst e2; rw [put_self] at h'; cases h'; decide
    · rw [put_ne e2] at h'
      by_cases e1 : i = 1
      · subst e1; rw [put_self] at h'; cases h'; decide
      · rw [put_ne e1, put_ne e2, put_ne e1] at h'; cases h'

end Example

isi "iroha.runtime.contain.v1" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/world.rs::impl Execute for runtime_upgrade::ContainRuntimeV1 {",
    "crates/iroha_core/src/runtime/containment.rs::pub fn contain(",
    "crates/iroha_core/src/runtime/containment.rs::fn check_target<S, M>(",
    "crates/iroha_core/src/runtime/containment.rs::fn already_restricted(",
    "crates/iroha_core/src/runtime/containment.rs::fn set_restriction(",
    "crates/iroha_core/src/runtime/containment.rs::pub fn committed_panel(",
    "crates/iroha_core/src/runtime/containment.rs::pub fn expire_due(",
    "crates/iroha_data_model/src/runtime/lifecycle.rs::pub fn check_endorsements(",
    "crates/iroha_data_model/src/runtime/lifecycle.rs::pub fn renewal_opens_ms(",
    "crates/iroha_core/src/runtime/native_escrow_capture.rs::pub(crate) fn orderbook_admission_gap(",
    "crates/iroha_core/src/runtime/catalog/sccp.rs::pub(crate) fn retains_profiles_at(",
    "crates/iroha_core/src/runtime/catalog/sccp.rs::pub(crate) fn selected(",
    "crates/iroha_core/src/smartcontracts/isi/sccp/risk.rs::pub(crate) fn preserves_obligations(",
    "crates/iroha_core/src/smartcontracts/isi/sccp/risk/continuity.rs::fn required(",
    "crates/iroha_core/src/smartcontracts/isi/sccp/risk/continuity.rs::fn supports(",
    "crates/iroha_core/src/smartcontracts/isi/sccp/risk/continuity.rs::pub(in crate::smartcontracts::isi::sccp) fn executable(",
    "crates/iroha_core/src/smartcontracts/isi/sccp/risk/continuity.rs::pub(super) fn preserves("]
  model := contain
  characterization := [contain_ok]
  effects := [contain_within]
  authority := [contain_authority]
  invariant := [contain_once, contain_sound, contain_strengthens, contain_started, contain_sccp,
    contain_verifiers]
  property := [contain_targets, contain_overlap_counterexample]

end Iroha.Isi.Runtime.Containment
