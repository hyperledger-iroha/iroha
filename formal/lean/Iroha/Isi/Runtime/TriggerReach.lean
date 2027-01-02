import Iroha.Isi.Runtime.TriggerVariants

/-! Histories of both trigger registries: an identifier lives in at most one of them, a candidate row
always has its C10 action, every registration advances the generation, and a live registration is
never overwritten. -/

namespace Iroha.Isi.Runtime.Triggers

/-- Removal of either registry's row (another family's instruction), with its generation. -/
def remove (i : Nat) (s : State) : State :=
  { s with rows := put s.rows i none, c10 := put s.c10 i none, candidates := put s.candidates i none,
           generations := put s.generations i none, eligibility := put s.eligibility i none }

inductive Step (e : Env) : World State → World State → Prop
  | c10 {w w' ids a r} : (registerC10 e ids a r).run w = .ok ((), w') → Step e w w'
  | current {w w' ids a r} : (registerCurrent e ids a r).run w = .ok ((), w') → Step e w w'
  | remove {w : World State} {i} : Step e w { w with fam := remove i w.fam }
  /-- Block boundaries and other families: the registries themselves are kept. -/
  | other {w : World State} {t} : t.rows = w.fam.rows → t.c10 = w.fam.c10 → t.candidates = w.fam.candidates →
      t.generation = w.fam.generation → t.generations = w.fam.generations → Step e w { w with fam := t }

structure Sound (s : State) : Prop where
  single : ∀ i, s.rows i = none ∨ s.c10 i = none
  candidate : ∀ i k, s.candidates i = some k → ∃ r, s.c10 i = some r ∧ r.kind = k
  issued : ∀ i g, s.generations i = some g → g ≤ s.generation

theorem current_fresh {e ids a r} {w : World State} (k : CurrentOk e ids a r w) : w.fam.rows r.id = none := by
  have := k.store ((w.fam.rows r.id).isNone, .alreadyExists) (by simp [storeGuards])
  simpa using this

theorem put_some {κ ν : Type} [DecidableEq κ] {t : κ → Option ν} {k i : κ} {v x : ν}
    (h : put t k (some v) i = some x) : (i = k ∧ x = v) ∨ (i ≠ k ∧ t i = some x) := by
  by_cases e : i = k
  · subst e; rw [put_self] at h; cases h; exact Or.inl ⟨rfl, rfl⟩
  · rw [put_ne e] at h; exact Or.inr ⟨e, h⟩

theorem c10_sound {e ids a r} {w w' : World State} (sd : Sound w.fam)
    (h : (registerC10 e ids a r).run w = .ok ((), w')) : Sound w'.fam := by
  obtain ⟨k, rfl⟩ := (registerC10_ok ..).1 h
  refine ⟨fun i => ?_, fun i kd hc => ?_, fun i g hg => ?_⟩
  · by_cases q : i = r.id
    · subst q; exact Or.inl k.fresh.1
    · rcases sd.single i with z | z
      · exact Or.inl z
      · exact Or.inr (by show put _ _ _ i = none; rw [put_ne q]; exact z)
  · have hc' : (if r.kind = .byCall then w.fam.candidates else put w.fam.candidates r.id (some r.kind)) i = some kd := hc
    show ∃ x, put w.fam.c10 r.id (some (newRow a r w.fam)) i = some x ∧ x.kind = kd
    have old : ∀ j, w.fam.candidates j = some kd → j ≠ r.id ∧ ∃ x, w.fam.c10 j = some x ∧ x.kind = kd := by
      intro j hj
      obtain ⟨x, hx, hk⟩ := sd.candidate j kd hj
      refine ⟨?_, x, hx, hk⟩
      intro q; subst q; rw [k.fresh.2] at hx; cases hx
    split at hc'
    · obtain ⟨ne, x, hx, hk⟩ := old i hc'
      exact ⟨x, by rw [put_ne ne, hx], hk⟩
    · rcases put_some hc' with ⟨rfl, rfl⟩ | ⟨ne, hc'⟩
      · exact ⟨_, put_self _ _ _, rfl⟩
      · obtain ⟨_, x, hx, hk⟩ := old i hc'
        exact ⟨x, by rw [put_ne ne, hx], hk⟩
  · rcases put_some (show put w.fam.generations r.id (some (w.fam.generation + 1)) i = some g from hg) with ⟨_, rfl⟩ | ⟨_, q⟩
    · exact Nat.le_refl _
    · exact Nat.le_succ_of_le (sd.issued i g q)

theorem current_sound {e ids a r} {w w' : World State} (sd : Sound w.fam)
    (h : (registerCurrent e ids a r).run w = .ok ((), w')) : Sound w'.fam := by
  obtain ⟨k, rfl⟩ := (registerCurrent_ok ..).1 h
  refine ⟨fun i => ?_, fun i kd hc => sd.candidate i kd hc, fun i g hg => ?_⟩
  · by_cases q : i = r.id
    · subst q; exact Or.inr k.fresh
    · rcases sd.single i with z | z
      · exact Or.inl (by show put _ _ _ i = none; rw [put_ne q]; exact z)
      · exact Or.inr z
  · rcases put_some (show put w.fam.generations r.id (some (w.fam.generation + 1)) i = some g from hg) with ⟨_, rfl⟩ | ⟨_, q⟩
    · exact Nat.le_refl _
    · exact Nat.le_succ_of_le (sd.issued i g q)

theorem step_sound {e : Env} {w w' : World State} (sd : Sound w.fam) (st : Step e w w') : Sound w'.fam := by
  cases st with
  | c10 h => exact c10_sound sd h
  | current h => exact current_sound sd h
  | @remove i =>
    refine ⟨fun j => ?_, fun j k h => ?_, fun j g h => ?_⟩ <;> by_cases q : j = i
    · subst q; exact Or.inl (put_self _ _ _)
    · rcases sd.single j with z | z
      · exact Or.inl (by show put _ _ _ j = none; rw [put_ne q]; exact z)
      · exact Or.inr (by show put _ _ _ j = none; rw [put_ne q]; exact z)
    · subst q; have h' : put w.fam.candidates j none j = some k := h; rw [put_self] at h'; cases h'
    · have h' : put w.fam.candidates i none j = some k := h
      rw [put_ne q] at h'
      obtain ⟨x, hx, hk⟩ := sd.candidate j k h'
      exact ⟨x, by show put _ _ _ j = _; rw [put_ne q]; exact hx, hk⟩
    · subst q; have h' : put w.fam.generations j none j = some g := h; rw [put_self] at h'; cases h'
    · have h' : put w.fam.generations i none j = some g := h
      rw [put_ne q] at h'; exact sd.issued j g h'
  | other h1 h2 h3 h4 h5 =>
    exact ⟨fun i => by show _ ∨ _; rw [h1, h2]; exact sd.single i,
      fun i k h => by rw [h3] at h; show ∃ r, _; rw [h2]; exact sd.candidate i k h,
      fun i g h => by rw [h5] at h; rw [h4]; exact sd.issued i g h⟩

theorem reach_sound {e : Env} {w w' : World State} (h : Reach (Step e) w w') (sd : Sound w.fam) :
    Sound w'.fam := h.invariant (P := fun w => Sound w.fam) step_sound sd

/-- A new incarnation is strictly newer than every live one, so a match snapshot taken before it
never includes it. -/
theorem registerC10_newer {e ids a r} {w w' : World State} (sd : Sound w.fam)
    (h : (registerC10 e ids a r).run w = .ok ((), w')) :
    ∃ g, w'.fam.generations r.id = some g ∧ ∀ i g', i ≠ r.id → w'.fam.generations i = some g' → g' < g := by
  obtain ⟨_, rfl⟩ := (registerC10_ok ..).1 h
  refine ⟨w.fam.generation + 1, put_self _ _ _, fun i g' ne hg => ?_⟩
  have hg' : put w.fam.generations r.id (some (w.fam.generation + 1)) i = some g' := hg
  rw [put_ne ne] at hg'
  exact Nat.lt_succ_of_le (sd.issued i g' hg')

theorem registerCurrent_newer {e ids a r} {w w' : World State} (sd : Sound w.fam)
    (h : (registerCurrent e ids a r).run w = .ok ((), w')) :
    ∃ g, w'.fam.generations r.id = some g ∧ ∀ i g', i ≠ r.id → w'.fam.generations i = some g' → g' < g := by
  obtain ⟨_, rfl⟩ := (registerCurrent_ok ..).1 h
  refine ⟨w.fam.generation + 1, put_self _ _ _, fun i g' ne hg => ?_⟩
  have hg' : put w.fam.generations r.id (some (w.fam.generation + 1)) i = some g' := hg
  rw [put_ne ne] at hg'
  exact Nat.lt_succ_of_le (sd.issued i g' hg')

isi "iroha.trigger.c10.register.v1" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/triggers/mod.rs::impl Execute for RegisterTriggerC10V1 {",
    "crates/iroha_core/src/smartcontracts/isi/triggers/mod.rs::pub(crate) fn register_c10_trigger_internal(",
    "crates/iroha_core/src/smartcontracts/isi/world.rs::pub(crate) fn ensure_new_c10_registration(",
    "crates/iroha_core/src/smartcontracts/isi/world.rs::fn c10_registration_binding<'a>(",
    "crates/iroha_core/src/runtime/catalog/ivm_c10.rs::pub(crate) fn selected(",
    "crates/iroha_core/src/runtime.rs::pub(crate) fn blocking_restriction(",
    "crates/iroha_core/src/smartcontracts/isi/triggers/mod.rs::fn registration_metadata(",
    "crates/iroha_core/src/smartcontracts/isi/triggers/registration_policy.rs::pub(super) fn ensure_admitted(",
    "crates/iroha_data_model/src/parameter/trigger_registration.rs::pub fn registrars(",
    "crates/iroha_core/src/smartcontracts/isi/triggers/mod.rs::fn enforce_ivm_trigger_program_policy(",
    "crates/iroha_core/src/smartcontracts/isi/triggers/mod.rs::fn enforce_data_trigger_scope_and_capacity(",
    "crates/iroha_core/src/state/output_capacity.rs::pub(crate) fn validate_execution_output_registration(",
    "crates/iroha_core/src/runtime/deferred_consent.rs::pub(crate) fn prepare_trigger_action(",
    "crates/iroha_core/src/smartcontracts/isi/triggers/set.rs::pub(crate) fn register_c10_incarnation("]
  model := registerC10
  characterization := [registerC10_ok]
  effects := [registerC10_within]
  authority := [registerC10_selected, registerC10_authority, registerC10_scope, registerC10_admitted]
  invariant := [c10_sound, registerC10_newer]

isi "iroha.runtime.consent.trigger.current.v1" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/runtime_deferred.rs::impl Execute for RegisterCurrentBindingTriggerV1 {",
    "crates/iroha_core/src/runtime/deferred_consent.rs::pub(crate) fn require_enabled(",
    "crates/iroha_core/src/runtime/deferred_consent.rs::fn require_current_execution(",
    "crates/iroha_core/src/smartcontracts/isi/triggers/mod.rs::pub(crate) fn register_trigger_internal_with_consent(",
    "crates/iroha_core/src/smartcontracts/isi/triggers/mod.rs::fn registration_metadata(",
    "crates/iroha_core/src/smartcontracts/isi/triggers/registration_policy.rs::pub(super) fn ensure_admitted(",
    "crates/iroha_data_model/src/parameter/trigger_registration.rs::pub fn registrars(",
    "crates/iroha_core/src/smartcontracts/isi/triggers/mod.rs::fn enforce_ivm_trigger_program_policy(",
    "crates/iroha_core/src/runtime/deferred_consent.rs::pub(crate) fn prepare_trigger_action(",
    "crates/iroha_core/src/smartcontracts/isi/triggers/set.rs::fn add_to<F:"]
  model := registerCurrent
  characterization := [registerCurrent_ok]
  effects := [registerCurrent_within]
  authority := [registerCurrent_authority, registerCurrent_scope, registerCurrent_admitted]
  invariant := [current_sound, registerCurrent_newer, registerCurrent_consent]

end Iroha.Isi.Runtime.Triggers
