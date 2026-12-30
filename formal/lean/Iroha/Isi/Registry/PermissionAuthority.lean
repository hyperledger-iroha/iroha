import Iroha.Isi.Registry.PermissionInvariants

/-! Authority obtained from the Initial-executor guards. A genesis exception is admitted only
when the header has height one and the committed block hash collection is empty. -/

namespace Iroha.Isi.Registry.Permissions

theorem checkResult_granted {r : Check} {genesis : Bool}
    (h : ∀ g ∈ checkResult r genesis, g.1 = true) :
    ∃ b, r = .ok b ∧ (genesis = true ∨ b = true) := by
  cases r with
  | error e => have h' := h (false,e) (by simp [checkResult]); contradiction
  | ok b =>
    have h' := h (genesis || b,.unauthorized) (by simp [checkResult])
    exact ⟨_,rfl,by simpa using h'⟩

theorem delegation_authority {w : World State} {who : AccountId} {p : Perm} {role : Bool} {req : Request}
    (h : ∀ g ∈ delegationGuards w who p role req, g.1 = true) :
    w.fam.genesis = true ∨ ∃ r, classify p = some r ∧ delegated w who p r req = .ok true := by
  by_cases hg : w.fam.genesis = true
  · exact Or.inl hg
  · right
    cases hr : classify p with
    | none =>
      have nope := h (false,.closed) (by simp [delegationGuards, hr])
      contradiction
    | some r =>
      have checked : ∀ g ∈ checkResult (delegated w who p r req) w.fam.genesis, g.1 = true := by
        intro g mem
        apply h
        apply List.mem_append_right
        have hn : ¬ (role = true ∧ w.fam.genesis = true) := fun both => hg both.2
        simpa only [hr, Bool.and_eq_true, if_neg hn] using mem
      obtain ⟨b, hb, gen | rfl⟩ := checkResult_granted checked
      · contradiction
      · exact ⟨r,rfl,hb⟩

theorem direct_authority {give : Bool} {w w' : World State} {a who : AccountId} {p : Perm}
    (h : ((Cmd.direct give a p).exec who).run w = .ok ((),w')) :
    w.fam.genesis = true ∨ ∃ r, classify p = some r ∧ delegated w who p r ⟨exchange give,some a⟩ = .ok true := by
  apply delegation_authority (role := false)
  intro g mem
  exact admission_of_ok h g (List.mem_append_right _ mem)

theorem membership_authority {give : Bool} {w w' : World State} {a who : AccountId} {r : RoleId}
    (h : ((Cmd.membership give a r).exec who).run w = .ok ((),w')) :
    w.fam.genesis = true ∨ r ∈ w.authz.roles who ∧
      ∀ p ∈ (w.authz.rolePerms r).getD [], ∃ rule,
        classify (Fee.normalizeRoleToken p) = some rule ∧
        delegated w who (Fee.normalizeRoleToken p) rule ⟨exchange give,none⟩ = .ok true := by
  by_cases gen : w.fam.genesis = true
  · exact Or.inl gen
  · have ha := admission_of_ok h
    have hh := ha (w.fam.genesis || member w.authz r who, .unauthorized) (by simp [Cmd.admission])
    refine Or.inr ⟨by simpa [member,gen] using hh,?_⟩
    intro p hp
    apply Or.resolve_left (delegation_authority (role := true) ?_) gen
    intro g hg
    apply ha
    exact List.mem_append_right _ (List.mem_flatMap.mpr ⟨p,by simpa using hp,hg⟩)

theorem content_authority {give : Bool} {w w' : World State} {who : AccountId} {r : RoleId} {p : Perm}
    (h : ((Cmd.content give r p).exec who).run w = .ok ((),w')) :
    w.fam.genesis = true ∨ (r ∈ w.authz.roles who ∨ ownerRevoke w give p = true) ∧
      ∃ rule, classify (Fee.normalizeRoleToken p) = some rule ∧
        delegated w who (Fee.normalizeRoleToken p) rule ⟨exchange give,none⟩ = .ok true := by
  by_cases gen : w.fam.genesis = true
  · exact Or.inl gen
  · have ha := admission_of_ok h
    have hh := ha (w.fam.genesis || member w.authz r who || ownerRevoke w give p, .unauthorized)
      (by simp [Cmd.admission, gen])
    refine Or.inr ⟨by simpa [member,gen] using hh,?_⟩
    apply Or.resolve_left (delegation_authority (role := false) ?_) gen
    intro g hg
    apply ha
    simp [Cmd.admission, gen, hg]

theorem manager_authority {w : World State} {who : AccountId}
    (h : ∀ g ∈ managerGuard w who, g.1 = true) :
    w.fam.genesis = true ∨ w.ledger.account who = true ∧ w.authz.holds who (unitToken "CanManageRoles") = true := by
  by_cases gen : w.fam.genesis = true
  · exact Or.inl gen
  · simp only [managerGuard, if_neg gen] at h
    obtain ⟨b, hb, no | rfl⟩ := checkResult_granted h
    · contradiction
    · by_cases acc : w.ledger.account who = true
      · exact Or.inr ⟨acc, by simpa [holds, acc] using hb⟩
      · simp [holds, acc] at hb

theorem register_authority {w w' : World State} {who dest : AccountId} {r : RoleId} {ps : List Perm}
    (h : ((Cmd.register r dest ps).exec who).run w = .ok ((),w')) :
    w.fam.genesis = true ∨ (w.authz.holds who (unitToken "CanManageRoles") = true ∧
      ∀ p ∈ ps, ∃ rule, classify (Fee.normalizeRoleToken p) = some rule ∧
        delegated w who (Fee.normalizeRoleToken p) rule ⟨.register,none⟩ = .ok true) := by
  have ha := admission_of_ok h
  rcases manager_authority (fun g hg => ha g (List.mem_append_right _ hg)) with gen | ⟨_,manager⟩
  · exact Or.inl gen
  · by_cases gen : w.fam.genesis = true
    · exact Or.inl gen
    · refine Or.inr ⟨manager,?_⟩
      intro p hp
      apply Or.resolve_left (delegation_authority (role := true) ?_) gen
      intro g hg
      exact ha g (List.mem_append_left _ (List.mem_append_right _ (List.mem_flatMap.mpr ⟨p,by simpa using hp,hg⟩)))

theorem unregister_authority {w w' : World State} {who : AccountId} {r : RoleId}
    (h : ((Cmd.unregister r).exec who).run w = .ok ((),w')) :
    w.fam.genesis = true ∨ w.ledger.account who = true ∧ w.authz.holds who (unitToken "CanManageRoles") = true :=
  manager_authority (fun g hg => admission_of_ok h g (List.mem_append_right _ hg))

end Iroha.Isi.Registry.Permissions
