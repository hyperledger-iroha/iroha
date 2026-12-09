import Iroha.Isi.Registry.PermissionMutations

/-! Exact effects on effective permissions and referential integrity over mixed permission and
role lifecycles. The ledger and all direct permissions are framed under role deletion. -/

namespace Iroha.Isi.Registry.Permissions

theorem direct_exact {give : Bool} {a b who : AccountId} {p q : Perm} {w w' : World State}
    (h : ((Cmd.direct give a p).exec who).run w = .ok ((),w')) :
    q ∈ w'.authz.direct b ↔
      (b = a ∧ q = p ∧ give = true) ∨
      (q ∈ w.authz.direct b ∧ (b ≠ a ∨ q ≠ p ∨ give = true)) := by
  obtain ⟨_, rfl⟩ := (exec_ok ..).1 h
  simp only [Cmd.after]
  split
  · rename_i skipped
    simp only [Bool.and_eq_true, List.contains_iff_mem] at skipped
    rcases skipped with ⟨rfl,hp⟩
    by_cases hb : b = a <;> by_cases hq : q = p <;> simp_all
  · exact setDirect_membership ..

theorem direct_no_escalation {give : Bool} {a b who : AccountId} {p q : Perm} {w w' : World State}
    (h : ((Cmd.direct give a p).exec who).run w = .ok ((),w')) (other : b ≠ a ∨ q ≠ p) :
    w'.authz.holds b q = w.authz.holds b q := by
  obtain ⟨_, rfl⟩ := (exec_ok ..).1 h
  simp only [Cmd.after]
  split
  · rfl
  · exact direct_other_holds _ _ _ _ _ _ other

theorem membership_exact {give : Bool} {a b who : AccountId} {r u : RoleId} {w w' : World State}
    (h : ((Cmd.membership give a r).exec who).run w = .ok ((),w')) :
    u ∈ w'.authz.roles b ↔
      (b = a ∧ u = r ∧ give = true) ∨
      (u ∈ w.authz.roles b ∧ (b ≠ a ∨ u ≠ r ∨ give = true)) := by
  obtain ⟨_, rfl⟩ := (exec_ok ..).1 h
  exact setMember_membership ..

theorem membership_no_escalation {give : Bool} {a b who : AccountId} {r : RoleId} {p : Perm}
    {w w' : World State} (h : ((Cmd.membership give a r).exec who).run w = .ok ((),w'))
    (has : w'.authz.holds b p) :
    w.authz.holds b p ∨ (give = true ∧ b = a ∧ ∃ ps, w.authz.rolePerms r = some ps ∧ p ∈ ps) := by
  obtain ⟨_, rfl⟩ := (exec_ok ..).1 h
  simp only [Cmd.after, setMember, Authz.holds, Bool.or_eq_true, List.any_eq_true] at has ⊢
  rcases has with hd | ⟨u, hu, hp⟩
  · exact Or.inl (Or.inl hd)
  · have hmem : u ∈ (setMember w.authz a r give).roles b := hu
    rcases (setMember_membership ..).1 hmem with ⟨rfl,rfl,g⟩ | ⟨old,_⟩
    · cases he : w.authz.rolePerms u with
      | none => simp [he] at hp
      | some ps => exact Or.inr ⟨g,rfl,ps,rfl,by simpa [he] using hp⟩
    · exact Or.inl (Or.inr ⟨u, old, hp⟩)

theorem content_exact {give : Bool} {who : AccountId} {r : RoleId} {p q : Perm} {w w' : World State}
    (h : ((Cmd.content give r p).exec who).run w = .ok ((),w')) :
    q ∈ (w'.authz.rolePerms r).getD [] ↔
      (q = p ∧ give = true) ∨ (q ∈ (w.authz.rolePerms r).getD [] ∧ (q ≠ p ∨ give = true)) := by
  obtain ⟨_,rfl⟩ := (exec_ok ..).1 h
  by_cases hp : q = p <;> cases give <;> simp [Cmd.after, setContents, hp]

theorem content_other_holds {give : Bool} {a who : AccountId} {r : RoleId} {p q : Perm}
    {w w' : World State} (h : ((Cmd.content give r p).exec who).run w = .ok ((),w'))
    (other : q ≠ p ∨ r ∉ w.authz.roles a) : w'.authz.holds a q = w.authz.holds a q := by
  obtain ⟨_,rfl⟩ := (exec_ok ..).1 h
  apply Bool.eq_iff_iff.mpr
  simp only [Authz.holds, Cmd.after, setContents, Bool.or_eq_true, List.any_eq_true] at *
  apply or_congr_right
  constructor <;> rintro ⟨u,hu,hp⟩ <;> refine ⟨u,hu,?_⟩ <;> by_cases he : u = r
  · subst u
    have hn := other.resolve_right (fun h => h hu)
    cases hs : w.authz.rolePerms r <;> cases give <;> simp_all
  · simpa [he] using hp
  · subst u
    have hn := other.resolve_right (fun h => h hu)
    cases hs : w.authz.rolePerms r <;> cases give <;> simp_all
  · simpa [he] using hp

theorem role_cascade {who : AccountId} {r : RoleId} {w w' : World State}
    (h : ((Cmd.unregister r).exec who).run w = .ok ((),w')) :
    w'.authz.rolePerms r = none ∧ (∀ p, w'.fam.epoch r p = none) ∧
    (∀ a u, u ∈ w'.authz.roles a ↔ u ∈ w.authz.roles a ∧ u ≠ r) ∧
    w'.authz.direct = w.authz.direct ∧ (∀ a p, w'.authz.holds a p → w.authz.holds a p) := by
  obtain ⟨_,rfl⟩ := (exec_ok ..).1 h
  exact ⟨by simp [Cmd.after,deleteRole], by simp [Cmd.after,Tables.setEpoch],
    fun a u => deleted_membership _ _ u a, rfl, deleted_holds_subset _ _⟩

/-- Every account-role edge points to an existing role row. -/
def LiveMembership (z : Authz) : Prop :=
  ∀ a r, r ∈ z.roles a → (z.rolePerms r).isSome = true

theorem live_preserved {c : Cmd} {a : AccountId} {w w' : World State}
    (h : (c.exec a).run w = .ok ((),w')) (live : LiveMembership w.authz) : LiveMembership w'.authz := by
  have admission := admission_of_ok h
  obtain ⟨_, rfl⟩ := (exec_ok ..).1 h
  intro b u hu
  cases c with
  | direct give dest p =>
    simp only [Cmd.after] at hu ⊢
    split at hu <;> rename_i hh <;> simp only [hh, if_true] <;> exact live _ _ hu
  | membership give dest r =>
    rcases (setMember_membership ..).1 hu with ⟨_, rfl, _⟩ | ⟨old, _⟩
    · change (w.authz.rolePerms u).isSome = true
      exact admission ((w.authz.rolePerms u).isSome, .unauthorized) (by simp [Cmd.admission])
    · exact live b u old
  | content give r p =>
    by_cases eq : u = r
    · simp [Cmd.after, setContents, eq]
    · simpa [Cmd.after, setContents, eq] using live b u hu
  | register r dest ps =>
    rcases (setMember_membership ..).1 hu with ⟨_, rfl, _⟩ | ⟨old,_⟩
    · simp [Cmd.after,setContents,setMember]
    · by_cases eq : u = r
      · simp [Cmd.after,setContents,setMember,eq]
      · simpa [Cmd.after,setContents,setMember,eq] using live b u old
  | unregister r =>
    obtain ⟨old, ne⟩ := (deleted_membership ..).1 hu
    simpa [Cmd.after, deleteRole, ne] using live b u old

inductive Step : World State → World State → Prop
  | apply (cmd : Cmd) (who : AccountId) : cmd.covered w →
      (cmd.exec who).run w = .ok ((),w') → Step w w'

inductive Reachable (start : World State) : World State → Prop
  | refl : Reachable start start
  | next : Reachable start w → Step w w' → Reachable start w'

theorem reachable_live {start w : World State} (h : Reachable start w)
    (live : LiveMembership start.authz) : LiveMembership w.authz := by
  induction h with
  | refl => exact live
  | next _ step ih => obtain ⟨_,_,_,ok⟩ := step; exact live_preserved ok ih

end Iroha.Isi.Registry.Permissions
