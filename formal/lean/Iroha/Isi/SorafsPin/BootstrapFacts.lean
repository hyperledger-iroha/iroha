import Iroha.Isi.SorafsPin.Bootstrap

/-!
# SoraFS bootstrap repair: authority, once-only and least privilege
-/

namespace Iroha.Isi.SorafsPin.Bootstrap

variable {p : Plan} {a : AccountId} {w w' : World State}

/-- Success needs the exact admitted plan, its successor selection, its height and no earlier repair;
the submitting account is irrelevant. -/
theorem Apply.authority (h : (Apply.exec p a).run w = .ok ((), w')) :
    w.fam.entrypoint = some p.id ∧ w.fam.selection = p.successor ∧ w.fam.height = p.height ∧
    w.fam.record = none ∧ w.fam.certificate = none := by
  obtain ⟨x, g, _⟩ := (Apply.exec_ok_iff ..).1 h
  have hb := g.boundary
  have he := g.empty
  simp only [boundary, Bool.and_eq_true, beq_iff_eq, Option.isNone_iff_eq_none] at hb
  simp only [uninitialized, Bool.and_eq_true, Option.isNone_iff_eq_none] at he
  exact ⟨hb.1.1.1, hb.1.1.2, hb.1.2, hb.2, he.1.1.1.1.1⟩

theorem Apply.outside_boundary (h : w.fam.entrypoint ≠ some p.id) :
    (Apply.exec p a).run w = .error .unauthorized := by
  have : boundary w.fam p = false := by simp [boundary, h]
  simp [Apply.exec, this]

/-- The repair happens at most once, whatever later plan is presented. -/
theorem Apply.no_replay {q : Plan} {b : AccountId} (h : (Apply.exec p a).run w = .ok ((), w')) :
    ¬ ∃ v, (Apply.exec q b).run w' = .ok ((), v) := by
  obtain ⟨x, g, rfl⟩ := (Apply.exec_ok_iff ..).1 h
  rintro ⟨v, hv⟩
  have := (Apply.authority hv).2.2.2.1
  simp [applied] at this

inductive Step : World State → World State → Prop
  | apply {q : Plan} {b : AccountId} {m n : World State} (h : (Apply.exec q b).run m = .ok ((), n)) : Step m n
  /-- Any other write keeps the two receipts. -/
  | other {m n : World State} (h1 : n.fam.record = m.fam.record)
      (h2 : n.fam.certificate = m.fam.certificate) : Step m n

inductive Reachable (init : World State) : World State → Prop
  | refl : Reachable init init
  | step {m n : World State} : Reachable init m → Step m n → Reachable init n

/-- The two receipts are written together in every reachable state. -/
theorem Reachable.paired {init w : World State}
    (hi : init.fam.record = none ↔ init.fam.certificate = none) (h : Reachable init w) :
    w.fam.record = none ↔ w.fam.certificate = none := by
  induction h with
  | refl => exact hi
  | step _ hs ih =>
    cases hs with
    | apply h => obtain ⟨x, g, rfl⟩ := (Apply.exec_ok_iff ..).1 h; simp [applied]
    | other h1 h2 => rw [h1, h2]; exact ih

/-- After one repair no reachable state admits another. -/
theorem Reachable.once {init w v : World State} {q : Plan} {b : AccountId}
    (h : (Apply.exec p a).run init = .ok ((), w)) (hr : Reachable w v) :
    ¬ ∃ u, (Apply.exec q b).run v = .ok ((), u) := by
  have hk : v.fam.record ≠ none := by
    induction hr with
    | refl => obtain ⟨x, g, rfl⟩ := (Apply.exec_ok_iff ..).1 h; simp [applied]
    | step _ hs ih =>
      cases hs with
      | apply h => obtain ⟨x, g, rfl⟩ := (Apply.exec_ok_iff ..).1 h; simp [applied]
      | other h1 _ => rw [h1]; exact ih
  rintro ⟨u, hu⟩
  exact hk (Apply.authority hu).2.2.2.1

theorem Apply.reachable_once {w v : World State} {q : Plan} {b : AccountId}
    (h : (Apply.exec p a).run w = .ok ((), w')) (hr : Reachable w' v) :
    ¬ ∃ u, (Apply.exec q b).run v = .ok ((), u) := Reachable.once h hr

/-! ## Least privilege -/

theorem holds_addPerm {z : Authz} {b c : AccountId} {q r : Perm}
    (h : (addPerm z b q).holds c r = true) : z.holds c r = true ∨ (c = b ∧ r = q) := by
  simp only [Authz.holds, addPerm, Bool.or_eq_true, List.contains_eq_mem, decide_eq_true_eq] at h ⊢
  rcases h with h | h
  · split at h
    · rename_i hc
      rcases List.mem_cons.1 h with h | h
      · exact Or.inr ⟨hc, h⟩
      · left; left; rw [hc]; exact h
    · exact Or.inl (Or.inl h)
  · exact Or.inl (Or.inr h)

theorem grantAll_holds {l : Ledger} {o : Bool} {gs : List Grant} {z z' : Authz} {c : AccountId} {r : Perm}
    (h : grantAll l o gs z = some z') (hh : z'.holds c r = true) :
    z.holds c r = true ∨ ∃ g ∈ gs, g.account = c ∧ g.perm = r := by
  induction gs generalizing z with
  | nil => cases h; exact Or.inl hh
  | cons g gs ih =>
    simp only [grantAll, Option.bind_eq_some_iff] at h
    obtain ⟨y, hy, h⟩ := h
    unfold grant at hy
    split at hy
    · cases hy
      rcases ih h with h' | ⟨x, hx, h1, h2⟩
      · rcases holds_addPerm h' with h' | ⟨h1, h2⟩
        · exact Or.inl h'
        · exact Or.inr ⟨g, List.mem_cons_self, h1.symm, h2.symm⟩
      · exact Or.inr ⟨x, List.mem_cons_of_mem _ hx, h1, h2⟩
    · cases hy

theorem roleAll_holds {l : Ledger} {rl : RoleId} {ops : List AccountId} {z z' : Authz} {c : AccountId}
    {r : Perm} (h : roleAll l rl ops z = some z') (he : z.rolePerms rl = some [])
    (hh : z'.holds c r = true) : z.holds c r = true := by
  induction ops generalizing z with
  | nil => cases h; exact hh
  | cons b ops ih =>
    simp only [roleAll] at h
    split at h
    · have := ih h (by simpa [addRole] using he)
      simp only [Authz.holds, addRole, Bool.or_eq_true, List.contains_eq_mem, decide_eq_true_eq,
        List.any_eq_true] at this ⊢
      rcases this with h | ⟨x, hx, h2⟩
      · exact Or.inl h
      · split at hx
        · rename_i hc
          rcases List.mem_cons.1 hx with rfl | hx
          · rw [he] at h2; simp at h2
          · right; exact ⟨x, by rw [hc]; exact hx, h2⟩
        · right; exact ⟨x, hx, h2⟩
    · cases h

theorem operators_holds {l : Ledger} {s : State} {ops : List AccountId} {z z' : Authz} {c : AccountId}
    {r : Perm} (h : operators l s ops z = some z') (hh : z'.holds c r = true) : z.holds c r = true := by
  unfold operators at h
  split at h
  · cases h; exact hh
  · split at h
    · cases h
    · rename_i hc
      simp only [not_or, ne_eq, Classical.not_not] at hc
      have := roleAll_holds h (by simp) hh
      simp only [Authz.holds, Bool.or_eq_true, List.any_eq_true] at this ⊢
      rcases this with h | ⟨x, hx, h2⟩
      · exact Or.inl h
      · right
        refine ⟨x, hx, ?_⟩
        by_cases he : x = s.compliance
        · subst he; simp at h2
        · simpa [he] using h2

/-- No account gains any permission that the signed payload does not list for it. -/
theorem Apply.least_privilege (h : (Apply.exec p a).run w = .ok ((), w')) {c : AccountId} {r : Perm}
    (hh : w'.authz.holds c r = true) :
    w.authz.holds c r = true ∨ ∃ g ∈ p.payload.grants, g.account = c ∧ g.perm = r := by
  obtain ⟨x, g, rfl⟩ := (Apply.exec_ok_iff ..).1 h
  have he := g.effect
  simp only [effect, Option.bind_eq_some_iff, Option.map_eq_some_iff] at he
  obtain ⟨_, _, _, _, z, hz, z', hz', rfl⟩ := he
  exact grantAll_holds hz (operators_holds hz' hh)

/-- Every grant is a first grant: with complete indexes, nobody held the granted name before. -/
theorem Apply.first_holder (h : (Apply.exec p a).run w = .ok ((), w'))
    (hg : ∀ b, w.authz.direct b ≠ [] → b ∈ w.fam.grantees) {g : Grant} (hm : g ∈ p.payload.grants)
    {b : AccountId} {r : Perm} (hr : r ∈ w.authz.direct b) : r.name ≠ g.perm.name := by
  obtain ⟨x, gd, _⟩ := (Apply.exec_ok_iff ..).1 h
  have he := gd.empty
  simp only [uninitialized, unheld, Bool.and_eq_true, List.all_eq_true] at he
  have hb : b ∈ w.fam.grantees := hg b (fun hn => by rw [hn] at hr; cases hr)
  have := he.1.2.1 b hb
  simp only [Bool.not_eq_true', List.any_eq_false] at this
  intro hn
  have := this r hr
  simp only [named, List.any_eq_true, beq_iff_eq, not_exists, not_and] at this
  exact this g hm hn.symm

isi "iroha.sorafs.bootstrap.repair.apply.v1" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/sorafs_bootstrap.rs::impl Execute for ApplySorafsRepairV1",
    "crates/iroha_core/src/smartcontracts/isi/sorafs_bootstrap.rs::pub(crate) fn apply_certified_sorafs_bootstrap_v1(",
    "crates/iroha_core/src/smartcontracts/isi/sorafs_bootstrap.rs::fn check_uninitialized(",
    "crates/iroha_core/src/smartcontracts/isi/sorafs_bootstrap.rs::fn canonical_grant(",
    "crates/iroha_core/src/smartcontracts/isi/sorafs_provider_admission.rs::fn apply_inner("]
  model := Apply.exec
  characterization := [Apply.exec_ok_iff]
  effects := [Apply.exec_within]
  authority := [Apply.authority, Apply.outside_boundary]
  invariant := [Apply.no_replay, Apply.reachable_once, Apply.least_privilege, Apply.first_holder]

end Iroha.Isi.SorafsPin.Bootstrap
