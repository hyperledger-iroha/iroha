import Iroha.Isi.SorafsPin.PinReach

/-!
# Pin registry: ceilings, alias defects and catalog entries
-/

namespace Iroha.Isi.SorafsPin.Pin
open Pricing

/-- Global usage stays within the configured ceilings. -/
def Bounded (s : State) : Prop :=
  ∀ u, s.globalUsage = some u → u.count ≤ s.cfg.maxManifests ∧ u.bytes ≤ s.cfg.maxBytes

theorem Step.bounded {env} {w w' : World State} (h : Step env w w') (hb : Bounded w.fam) :
    Bounded w'.fam := by
  cases h with
  | register h =>
    obtain ⟨u, v, h1, _, h3, h4, _⟩ := Register.bounded h
    intro x hx
    obtain ⟨p, l, _, _, rfl⟩ := (Register.exec_ok_iff ..).1 h
    rw [h1] at hx; cases hx
    exact ⟨h3, h4⟩
  | approve h => obtain ⟨_, _, _, _, rfl⟩ := (Approve.exec_ok_iff ..).1 h; exact hb
  | retire h =>
    obtain ⟨p, c, hc | ⟨g, t, f, rfl⟩⟩ := (Retire.exec_ok_iff ..).1 h
    · obtain ⟨_, _, rfl⟩ := hc; exact hb
    · obtain ⟨m, rfl⟩ := refreshed_eq f.result
      have hrel := f.released
      simp only [release, Option.bind_eq_bind, Option.bind_eq_some_iff] at hrel
      obtain ⟨g1, ⟨u0, hu0, hg1⟩, u1, _, hrel⟩ := hrel
      intro x hx
      simp only [retiredState, Option.some.injEq] at hx
      split at hrel
      · cases hrel
        subst hx
        obtain ⟨h1, h2⟩ := hb u0 hu0
        obtain ⟨rfl, _⟩ := Usage.release_some hg1
        exact ⟨h1, Nat.le_trans (Nat.sub_le _ _) h2⟩
      · cases hrel
  | bind h => obtain ⟨_, _, _, _, rfl⟩ := (BindAlias.exec_ok_iff ..).1 h; exact hb
  | publication h => rw [Publication.readonly h]; exact hb
  | order _ _ _ => exact hb
  | manual _ _ => exact hb
  | other _ _ h3 h4 _ => unfold Bounded; rw [h3, h4]; exact hb

/-- The retained manifests and live content bytes never exceed the governed global ceilings. -/
theorem Reachable.bounded {env} {init w : World State} (hi : Ok init.fam) (hb : Bounded init.fam)
    (h : Reachable env init w) {u : Usage} (hu : w.fam.globalUsage = some u) :
    w.fam.pins.length ≤ w.fam.cfg.maxManifests ∧ w.fam.pins.sum liveBytes ≤ w.fam.cfg.maxBytes := by
  have hw : Bounded w.fam := by
    clear hu
    induction h with
    | refl => exact hb
    | step _ hs ih => exact hs.bounded ih
  obtain ⟨h1, h2⟩ := (h.ok hi).counted u hu
  obtain ⟨h3, h4⟩ := hw u hu
  omega

/-! ## Defect 1: a retired manifest keeps its alias name for ever -/

theorem aliasUnique_blocked {s : State} {d : Nat} {p : Pin} {b : Binding}
    (hp : s.pins.get d = some p) (hb : p.alias = some b) (other : Option Nat) (h : other ≠ some d) :
    aliasUnique s b.name other = false := by
  have hm := Table.mem_of_get _ _ _ hp
  unfold aliasUnique
  have : (s.pins.all fun e => !(e.2.alias.any fun x => x.name == b.name) || other == some e.1) = false := by
    rw [List.all_eq_false]
    refine ⟨(d, p), hm, ?_⟩
    have : (other == some d) = false := by simp [h]
    simp [hb, this]
  simp [this]

/-- In every reachable continuation no other manifest can reserve or bind the retired name, and the
retired manifest itself cannot rebind it: the name is lost. -/
theorem Retire.alias_lost_counterexample {env} {a : AccountId} {d : Nat} {r : Option Reason}
    {w m w' : World State} {p : Pin} {b : Binding}
    (hp : w.fam.pins.get d = some p) (hb : p.alias = some b)
    (hl : p.status.label ≠ .retired)
    (h : (Retire.exec env a d r).run w = .ok ((), m)) (hr : Reachable env m w') :
    (∀ c man par dg enc x, x.name = b.name →
      ¬ ∃ v, (Register.exec env c man (some x) par dg enc).run w' = .ok ((), v)) ∧
    (∀ c j x bound expiry, x.name = b.name →
      ¬ ∃ v, (BindAlias.exec c j x bound expiry).run w' = .ok ((), v)) := by
  obtain ⟨p', c, hc | ⟨g, t, f, rfl⟩⟩ := (Retire.exec_ok_iff ..).1 h
  · have := c.stored; rw [hp] at this; cases this
    exact absurd (by rw [hc.1]; rfl) hl
  have := c.stored; rw [hp] at this; cases this
  obtain ⟨mus, rfl⟩ := refreshed_eq f.result
  have hq : ({ w with fam := { retiredState w.fam d p r g.1 g.2 with musubi := mus } } : World State).fam.pins.get d =
      some (retirePin p w.fam.epoch r) := by simp [retiredState]
  obtain ⟨y, hy, hlater⟩ := hr.later hq
  have hfin : y = retirePin p w.fam.epoch r := hlater.final rfl
  subst hfin
  have hal : (retirePin p w.fam.epoch r).alias = some b := hb
  refine ⟨fun c man par dg enc x hx => ?_, fun c j x bound expiry hx => ?_⟩
  · rintro ⟨v, hv⟩
    obtain ⟨_, _, g', _, _⟩ := (Register.exec_ok_iff ..).1 hv
    have hu := (g'.alias x rfl).2.2
    rw [hx, aliasUnique_blocked hy hal none (by simp)] at hu
    cases hu
  · rintro ⟨v, hv⟩
    obtain ⟨_, q, e, g', _⟩ := (BindAlias.exec_ok_iff ..).1 hv
    by_cases hj : j = d
    · subst hj
      have := g'.stored
      rw [hy] at this; cases this
      have := g'.approved
      simp [retirePin] at this
    · have hu := g'.unique
      rw [hx, aliasUnique_blocked hy hal (some j) (by simp [hj])] at hu
      cases hu

/-! ## Defect 2: same-second re-approval rewrites the alias binding without any authority -/

/-- Any account, with no envelope and no permission, re-approves a manifest in the second of its
approval and thereby becomes `bound_by` of its alias record with the full retention as expiry. -/
theorem Approve.reapproval_counterexample (a : AccountId) {d : Nat} {p : Pin} {b : Binding}
    {x od : Nat} {enc : Bool} {w : World State} (hp : w.fam.pins.get d = some p)
    (hs : p.status = .approved w.fam.epoch) (he : p.envelope = some x) (hb : p.alias = some b)
    (h1 : p.submitted ≤ w.fam.epoch) (h2 : w.fam.epoch < p.retention)
    (hu : aliasUnique w.fam b.name (some d) = true) :
    ∃ v, (Approve.exec a d none none od enc).run w = .ok ((), v) ∧ v.authz = w.authz ∧
      v.fam.aliases.get b.name = some ⟨b, d, a, w.fam.epoch, p.retention⟩ := by
  refine ⟨_, (Approve.exec_ok_iff ..).2 ⟨p, x, none, ⟨hp, h1, h2, ?_, ?_, ?_, ?_, ?_, ?_⟩, rfl⟩, rfl, ?_⟩
  · simp [transitionOk, hs, Status.label]
  · intro _ h; cases h
  · intro _ h; cases h
  · simp [digestToStore, hs, he]
  · intro y hy; rw [hb] at hy; cases hy; exact hu
  · simp [approvalOrder, hs]
  · simp [approvedState, approvePin, hb, bindAlias]

theorem mem_put {κ α : Type} [DecidableEq κ] {t : Table κ α} {j : κ} {v : α} {e : κ × α}
    (h : e ∈ t.put j v) : e = (j, v) ∨ e ∈ t := by
  induction t with
  | nil => simp [Table.put] at h; exact Or.inl h
  | cons x t ih =>
    obtain ⟨k, u⟩ := x
    simp only [Table.put] at h
    split at h
    · rcases List.mem_cons.1 h with h | h
      · exact Or.inl h
      · exact Or.inr (List.mem_cons_of_mem _ h)
    · rcases List.mem_cons.1 h with h | h
      · exact Or.inr (h ▸ List.mem_cons_self)
      · rcases ih h with h | h
        · exact Or.inl h
        · exact Or.inr (List.mem_cons_of_mem _ h)

/-- The governed binding made by an alias operator in the approval second, with any shorter expiry,
is overwritten by an arbitrary account. -/
theorem Approve.overrides_binding_counterexample (mallory : AccountId) {a : AccountId} {d : Nat}
    {p : Pin} {b : Binding} {bound expiry x od : Nat} {enc : Bool} {w m : World State}
    (hp : w.fam.pins.get d = some p) (hs : p.status = .approved w.fam.epoch)
    (he : p.envelope = some x) (h1 : p.submitted ≤ w.fam.epoch) (h2 : w.fam.epoch < p.retention)
    (h : (BindAlias.exec a d b bound expiry).run w = .ok ((), m)) :
    m.fam.aliases.get b.name = some ⟨b, d, a, bound, expiry⟩ ∧
    ∃ v, (Approve.exec mallory d none none od enc).run m = .ok ((), v) ∧
      v.fam.aliases.get b.name = some ⟨b, d, mallory, w.fam.epoch, p.retention⟩ := by
  obtain ⟨_, _, _, _, _, _, _, hal⟩ := BindAlias.window h
  obtain ⟨_, q, e, g, rfl⟩ := (BindAlias.exec_ok_iff ..).1 h
  have := g.stored; rw [hp] at this; cases this
  refine ⟨hal, ?_⟩
  have hq : (boundState w.fam a d p b bound expiry).pins.get d = some { p with alias := some b } := by
    simp [boundState]
  have hu : aliasUnique (boundState w.fam a d p b bound expiry) b.name (some d) = true := by
    have hu0 := g.unique
    simp only [aliasUnique, Bool.and_eq_true, List.all_eq_true] at hu0 ⊢
    refine ⟨fun y hy => ?_, ?_⟩
    · rcases mem_put hy with rfl | hy
      · simp
      · exact hu0.1 y hy
    · have : (boundState w.fam a d p b bound expiry).aliases.get b.name = some ⟨b, d, a, bound, expiry⟩ := hal
      rw [this]; simp
  obtain ⟨v, hv, _, hvb⟩ := Approve.reapproval_counterexample mallory (od := od) (enc := enc)
    (w := { w with fam := boundState w.fam a d p b bound expiry }) (p := { p with alias := some b })
    hq hs he rfl h1 h2 hu
  exact ⟨v, hv, hvb⟩

isi "iroha.instruction.v1::sorafs::RegisterPinManifest" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/sorafs.rs::impl Execute for iroha_data_model::isi::sorafs::RegisterPinManifest",
    "crates/iroha_core/src/smartcontracts/isi/sorafs.rs::fn prepare_pin_admission_accounting(",
    "crates/iroha_core/src/smartcontracts/isi/sorafs.rs::fn select_auto_replication_providers(",
    "crates/iroha_core/src/smartcontracts/isi/sorafs.rs::fn build_auto_replication_order(",
    "crates/iroha_core/src/smartcontracts/isi/sorafs.rs::fn active_automatic_allocations(",
    "crates/iroha_core/src/smartcontracts/isi/sorafs.rs::pub(crate) fn automatic_replication_profile_capacity_gib(",
    "crates/iroha_core/src/smartcontracts/isi/sorafs.rs::pub(crate) fn validate_stored_automatic_replication_order(",
    "crates/iroha_core/src/smartcontracts/isi/sorafs.rs::fn collect_public_pin_fee(",
    "crates/iroha_core/src/smartcontracts/isi/sorafs.rs::fn ensure_alias_unique(",
    "crates/iroha_core/src/smartcontracts/isi/sorafs.rs::fn validate_manifest_alias_binding(",
    "crates/iroha_data_model/src/sorafs/pricing.rs::pub fn public_pin_fee("]
  model := Register.exec
  characterization := [Register.exec_ok_iff]
  effects := [Register.exec_within]
  authority := [Register.permissionless, Register.alias_authority]
  conservation := [Register.conserves]
  invariant := [Register.preserves, Register.no_replay, Register.bounded]
  property := [Register.record, Register.successor_counterexample]

isi "iroha.instruction.v1::sorafs::ApprovePinManifest" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/sorafs.rs::impl Execute for iroha_data_model::isi::sorafs::ApprovePinManifest",
    "crates/iroha_core/src/smartcontracts/isi/sorafs.rs::fn verify_council_envelope(",
    "crates/iroha_core/src/smartcontracts/isi/sorafs.rs::fn validate_council_approval_policy(",
    "crates/iroha_core/src/smartcontracts/isi/sorafs.rs::fn prepare_pin_status_transition(",
    "crates/iroha_core/src/smartcontracts/isi/sorafs.rs::fn bind_alias_record("]
  model := Approve.exec
  characterization := [Approve.exec_ok_iff]
  effects := [Approve.exec_within]
  authority := [Approve.authority]
  invariant := [Approve.preserves, Approve.monotone, Approve.retired_final]
  property := [Approve.reapproval_counterexample, Approve.overrides_binding_counterexample]

isi "iroha.instruction.v1::sorafs::RetirePinManifest" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/sorafs.rs::impl Execute for iroha_data_model::isi::sorafs::RetirePinManifest",
    "crates/iroha_core/src/smartcontracts/isi/sorafs.rs::fn prepare_pin_retirement_accounting(",
    "crates/iroha_core/src/smartcontracts/isi/sorafs.rs::fn drop_alias_binding_if_matches(",
    "crates/iroha_data_model/src/sorafs/pin_registry.rs::pub fn retire(&mut self"]
  model := Retire.exec
  characterization := [Retire.exec_ok_iff]
  effects := [Retire.exec_within]
  authority := [Retire.authority]
  invariant := [Retire.preserves, Retire.final, Retire.no_replay, Retire.keeps_promise]
  property := [Retire.alias_lost_counterexample]

isi "iroha.instruction.v1::sorafs::BindManifestAlias" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/sorafs.rs::impl Execute for iroha_data_model::isi::sorafs::BindManifestAlias",
    "crates/iroha_core/src/smartcontracts/isi/sorafs.rs::fn ensure_alias_unique(",
    "crates/iroha_core/src/smartcontracts/isi/sorafs.rs::fn bind_alias_record("]
  model := BindAlias.exec
  characterization := [BindAlias.exec_ok_iff]
  effects := [BindAlias.exec_within]
  authority := [BindAlias.authority]
  invariant := [BindAlias.preserves, BindAlias.window, BindAlias.exclusive]
  property := [BindAlias.time_free_counterexample]

isi "iroha.sorafs.v1.publication.assert" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/sorafs/publication.rs::impl Execute for AssertSorafsPublicationV1"]
  model := Publication.exec
  characterization := [Publication.exec_ok_iff]
  effects := [Publication.exec_within]
  authority := [Publication.authority]
  invariant := [Publication.readonly, Publication.complete]

end Iroha.Isi.SorafsPin.Pin
