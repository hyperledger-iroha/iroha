import Iroha.Isi.Governance.Musubi

/-! Artifact takedown and registry policy; single use of decisions over all four instructions. -/

namespace Iroha.Isi.Governance.Musubi

/-- Highest selectable version of a package (`refresh_directory_for_package`). -/
def latest (rows : Table Nat Row) (pkg : Nat) : Option Nat :=
  ((rows.filter (fun e => e.2.package == pkg && e.2.available && e.2.otherwise)).map (·.2.version)).max?

namespace TakedownArtifact

def checks (c : Codec) (release rev : Nat) (s : State) : List (Bool × Err) :=
  let r := s.releases release
  let row := s.rows.get release
  let pkg := (r.map Release.package).getD 0
  let rows := (row.map (fun x => s.rows.set release { x with available := false, index := s.index + 1 })).getD s.rows
  [(r.isSome, .notFound), (r.all (fun r => r.revision == rev), .policy), (r.all Release.available, .policy),
   (r.all (fun r => decide (r.revision + 1 ≤ u64Max)), .arithmetic), (decide (s.index + 1 ≤ u64Max), .arithmetic),
   (row.isSome, .malformed), ((s.packages pkg).isSome, .notFound),
   (c.validDirectory pkg (latest rows pkg) (s.index + 1), .malformed)]

def after (release : Nat) (s : State) : State :=
  match s.releases release, s.rows.get release with
  | some r, some x =>
    let rows := s.rows.set release { x with available := false, index := s.index + 1 }
    { s with
      releases := put s.releases release (some { r with available := false, revision := r.revision + 1 })
      rows := rows
      directory := put s.directory r.package (some (latest rows r.package, s.index + 1))
      index := s.index + 1 }
  | _, _ => s

def exec (c : Codec) (d : Decision) (release reason rev : Nat) : Prog State Unit :=
  governed c d (.takedown release reason rev) (checks c release rev) (after release)

theorem ok_iff (c : Codec) (d : Decision) (release reason rev : Nat) (w w' : World State) :
    (exec c d release reason rev).run w = .ok ((), w') ↔
      Executed c d (.takedown release reason rev) (checks c release rev) (after release) w w' :=
  governed_ok ..

theorem within (c : Codec) (d : Decision) (release reason rev : Nat) :
    (exec c d release reason rev).Within Effects.tables := governed_within _ _ _ _ _

theorem authority {c d release reason rev w w'}
    (h : (exec c d release reason rev).run w = .ok ((), w')) :
    Decided c d (.takedown release reason rev) w.fam := governed_decided h

/-- An available artifact is taken down once, in the release and in the resolver row together. -/
theorem exact {c d release reason rev w w'} (h : (exec c d release reason rev).run w = .ok ((), w')) :
    ∃ r r' x', w.fam.releases release = some r ∧ r.available = true ∧ r.revision = rev ∧
      w'.fam.releases release = some r' ∧ r'.available = false ∧ r'.revision = rev + 1 ∧
      w'.fam.rows.get release = some x' ∧ x'.available = false ∧ w'.fam.index = w.fam.index + 1 := by
  obtain ⟨hc, rfl⟩ := (ok_iff ..).1 h
  have hk : ∀ g ∈ checks c release rev w.fam, g.1 = true := fun g hg => hc g (List.mem_append_right _ hg)
  have h₁ := hk ((w.fam.releases release).isSome, .notFound) (by simp [checks])
  have h₂ := hk ((w.fam.releases release).all (fun r => r.revision == rev), .policy) (by simp [checks])
  have h₃ := hk ((w.fam.releases release).all Release.available, .policy) (by simp [checks])
  have h₄ := hk ((w.fam.rows.get release).isSome, .malformed) (by simp [checks])
  obtain ⟨r, hr⟩ := Option.isSome_iff_exists.1 h₁
  obtain ⟨x, hx⟩ := Option.isSome_iff_exists.1 h₄
  have hv : r.revision = rev := by simpa [hr] using h₂
  refine ⟨r, { r with available := false, revision := r.revision + 1 },
    { x with available := false, index := w.fam.index + 1 }, hr, by simpa [hr] using h₃, hv, ?_, rfl,
    by simp [hv], ?_, rfl, ?_⟩
  · simp [consume, after, hr, hx]
  · simp [consume, after, hr, hx, Table.get_set]
  · simp [consume, after, hr, hx]

isi "iroha.musubi.v1.parliament.artifact_takedown" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/musubi.rs::impl Execute for SetMusubiArtifactTakedownV1", "crates/iroha_core/src/smartcontracts/isi/musubi.rs::fn verify_parliament_decision(", "crates/iroha_core/src/smartcontracts/isi/musubi.rs::fn refresh_directory_for_package("]
  model := exec
  characterization := [ok_iff]
  effects := [within]
  authority := [authority]
  invariant := [exact]

end TakedownArtifact

namespace SetRegistryPolicy

def checks (c : Codec) (p : Policy) (rev : Nat) (s : State) : List (Bool × Err) :=
  [(s.policy.revision == rev, .policy), (p.revision == s.policy.revision + 1 &&
      decide (s.policy.revision + 1 ≤ u64Max) && c.validSuccessor s.policy p, .malformed),
   (decide (s.index + 1 ≤ u64Max), .arithmetic)]

def after (p : Policy) (s : State) : State := { s with policy := p, index := s.index + 1 }

def exec (c : Codec) (d : Decision) (p : Policy) (rev : Nat) : Prog State Unit :=
  governed c d (.policy p.content rev) (checks c p rev) (after p)

theorem ok_iff (c : Codec) (d : Decision) (p : Policy) (rev : Nat) (w w' : World State) :
    (exec c d p rev).run w = .ok ((), w') ↔
      Executed c d (.policy p.content rev) (checks c p rev) (after p) w w' := governed_ok ..

theorem within (c : Codec) (d : Decision) (p : Policy) (rev : Nat) :
    (exec c d p rev).Within Effects.tables := governed_within _ _ _ _ _

theorem authority {c d p rev w w'} (h : (exec c d p rev).run w = .ok ((), w')) :
    Decided c d (.policy p.content rev) w.fam := governed_decided h

/-- The registry policy advances by exactly one revision from the compared one. -/
theorem exact {c d p rev w w'} (h : (exec c d p rev).run w = .ok ((), w')) :
    w.fam.policy.revision = rev ∧ w'.fam.policy = p ∧ p.revision = rev + 1 := by
  obtain ⟨hc, rfl⟩ := (ok_iff ..).1 h
  have hk : ∀ g ∈ checks c p rev w.fam, g.1 = true := fun g hg => hc g (List.mem_append_right _ hg)
  have h₁ := hk (w.fam.policy.revision == rev, .policy) (by simp [checks])
  have h₂ := hk (p.revision == w.fam.policy.revision + 1 && decide (w.fam.policy.revision + 1 ≤ u64Max) &&
    c.validSuccessor w.fam.policy p, .malformed) (by simp [checks])
  simp only [Bool.and_eq_true, beq_iff_eq] at h₁ h₂
  exact ⟨h₁, rfl, by rw [h₂.1.1, h₁]⟩

isi "iroha.musubi.v1.parliament.registry_policy.set" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/musubi.rs::impl Execute for SetMusubiRegistryPolicyV1", "crates/iroha_core/src/smartcontracts/isi/musubi.rs::fn verify_parliament_decision(", "crates/iroha_data_model/src/musubi/registry_policy_impl.rs::pub fn validate_successor("]
  model := exec
  characterization := [ok_iff]
  effects := [within]
  authority := [authority]
  invariant := [exact]

end SetRegistryPolicy

/-! ## Single use over the whole family -/

/-- An own write of the family leaves consumed decisions, proposals and heights alone. -/
inductive Step (c : Codec) : World State → World State → Prop
  | run {d x checks after} (hk : ∀ s, (after s).consumed = s.consumed) :
      (governed c d x checks after).run w = .ok ((), w') → Step c w w'
  | other : w'.fam.consumed = w.fam.consumed → Step c w w'

theorem keeps_consumed (d : Decision) :
    (∀ pkg owners s, (RecoverPackage.after pkg owners s).consumed = s.consumed) ∧
    (∀ a t s, (RetargetAlias.after d a t s).consumed = s.consumed) ∧
    (∀ r s, (TakedownArtifact.after r s).consumed = s.consumed) ∧
    (∀ p s, (SetRegistryPolicy.after p s).consumed = s.consumed) := by
  refine ⟨fun pkg o s => ?_, fun a t s => ?_, fun r s => ?_, fun p s => rfl⟩
  · unfold RecoverPackage.after; split <;> rfl
  · unfold RetargetAlias.after; split <;> rfl
  · unfold TakedownArtifact.after; split <;> rfl

inductive Reachable (c : Codec) (start : World State) : World State → Prop
  | start : Reachable c start start
  | step : Reachable c start w → Step c w w' → Reachable c start w'

/-- A consumption record is written once and never changes, so one decision acts at most once. -/
theorem reachable_consumed {c start w} (h : Reachable c start w) (i : Nat) (x : Consumption)
    (hx : start.fam.consumed i = some x) : w.fam.consumed i = some x := by
  induction h with
  | start => exact hx
  | step _ hs ih =>
    cases hs with
    | other he => rw [he]; exact ih
    | run hk hr =>
      rename_i d x' checks after
      have hu := (governed_decided hr).unused
      obtain ⟨_, rfl⟩ := (governed_ok ..).1 hr
      have hne : i ≠ d.id := fun e => by rw [e, hu] at ih; cases ih
      simp only [consume, hk, put_ne _ _ hne]
      exact ih

end Iroha.Isi.Governance.Musubi
