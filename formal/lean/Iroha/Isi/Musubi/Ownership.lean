import Iroha.Isi.Musubi.Members

/-! Authority, revision and ownership facts of the membership instructions. -/

namespace Iroha.Isi.Musubi
open Iroha.Isi.Nexus

theorem Package.valid_owner {p : Package} (h : p.valid = true) :
    p.owners ≠ [] ∧ ∀ a ∈ p.owners, a ∈ p.members := by
  simp only [Package.valid, Bool.and_eq_true, Bool.not_eq_true', List.all_eq_true,
    List.contains_iff_mem] at h
  refine ⟨fun e => ?_, h.2⟩
  have := h.1.1.1.1.1.1.2
  rw [e] at this
  cases this

/-- The terminal invitation is the stored one with its new state and revision. -/
theorem plan_terminal {g : Gov} {p : Package} {h id : Nat} {st : InviteState} {x : Plan}
    {t : Invitation} (hp : g.plan p h (some (id, st)) = some x) (ht : x.terminal = some t) :
    ∃ i, g.invitations.get id = some i ∧ t = { i with expected := x.rev, state := st } := by
  unfold Gov.plan at hp
  split at hp
  · cases hp
  · split at hp
    · rename_i hc
      cases hp
      simp only [Bool.and_eq_true] at hc
      simp only [Option.bind_some, Option.map_eq_some_iff] at ht
      obtain ⟨i, hf, rfl⟩ := ht
      have hm := List.mem_of_find?_eq_some hf
      have hi : i.id = id := by simpa using List.find?_some hf
      obtain ⟨e, he, hei⟩ := List.mem_map.1 hm
      have hok := List.all_eq_true.1 hc.1.2 e he
      simp only [pendingOk, Bool.and_eq_true, beq_iff_eq] at hok
      have hg := hok.2
      rw [hei, hi] at hg
      refine ⟨i, hg, ?_⟩
      simp [step, hi]
    · cases hp

/-! ## Authority -/

theorem ownerGuards_owner {p : Package} {a : AccountId} {e : Nat} (h : (ownerGuards p a e).hold) :
    a ∈ p.owners ∧ p.govRev = e := by
  have h0 := h.nth 0 rfl
  have h1 := h.nth 1 rfl
  exact ⟨by simpa using h0, by simpa using h1⟩

theorem Invite.authority {a m} {w w' : W} (h : (Invite.exec a m).run w = .ok ((), w')) :
    ∃ p, w.fam.gov.packages.get m.package = some p ∧ a ∈ p.owners ∧ p.govRev = m.expected := by
  obtain ⟨_, p, hp, hg, _⟩ := (ok_iff ..).1 h
  have h0 := hg.nth 0 rfl
  have h1 := hg.nth 1 rfl
  exact ⟨p, hp, by simpa using h0, by simpa using h1⟩

/-- Only the invited account accepts, and only a pending unexpired invitation of the package. -/
theorem Accept.authority {a i id e} {w w' : W} (h : (Accept.exec a i id e).run w = .ok ((), w')) :
    ∃ v, w.fam.gov.invitations.get id = some v ∧ v.account = a ∧ v.package = i ∧
      v.state = .pending ∧ w.fam.height ≤ v.expires := by
  obtain ⟨v, hv, h1, h2, h3, h4, _⟩ := (ok_iff ..).1 h
  exact ⟨v, hv, h2, h1, h3, h4⟩

theorem RevokeInvite.authority {a i id e} {w w' : W}
    (h : (RevokeInvite.exec a i id e).run w = .ok ((), w')) :
    ∃ p, w.fam.gov.packages.get i = some p ∧ a ∈ p.owners := by
  obtain ⟨p, hp, hg, _⟩ := (ok_iff ..).1 h
  exact ⟨p, hp, (ownerGuards_owner hg).1⟩

theorem SetRole.authority {a i b r e} {w w' : W}
    (h : (SetRole.exec a i b r e).run w = .ok ((), w')) :
    ∃ p, w.fam.gov.packages.get i = some p ∧ a ∈ p.owners := by
  obtain ⟨_, p, hp, hg, _⟩ := (ok_iff ..).1 h
  exact ⟨p, hp, (ownerGuards_owner hg).1⟩

theorem Remove.authority {a i b e} {w w' : W}
    (h : (Remove.exec a i b e).run w = .ok ((), w')) :
    ∃ p, w.fam.gov.packages.get i = some p ∧ a ∈ p.owners := by
  obtain ⟨p, hp, hg, _⟩ := (ok_iff ..).1 h
  exact ⟨p, hp, (ownerGuards_owner hg).1⟩

/-! ## Ownership -/

theorem Invite.owned {a m} {w w' : W} (hg : Owned w.fam.gov)
    (h : (Invite.exec a m).run w = .ok ((), w')) : Owned w'.fam.gov := by
  obtain ⟨_, p, hp, _, x, _, rfl⟩ := (ok_iff ..).1 h
  refine hg.update (q := p.at_ x) hp rfl (hg.owner _ p hp) (fun a => hg.subset _ p a hp) ?_ ?_ ?_ ?_
  · simp [after, Gov.putInvite, Gov.putPackage]
  · intro j a _; simp [after, Gov.putInvite, Gov.putPackage]
  · intro a; simp only [after, Gov.putInvite, applyUpdates_members, Gov.putPackage]
    exact hg.member _ p a hp
  · intro a m' hm; simp only [after, Gov.putInvite, applyUpdates_members, Gov.putPackage] at hm
    exact hg.role _ p a m' hp hm

theorem RevokeInvite.owned {a i id e} {w w' : W} (hg : Owned w.fam.gov)
    (h : (RevokeInvite.exec a i id e).run w = .ok ((), w')) : Owned w'.fam.gov := by
  obtain ⟨p, hp, _, _, _, _, x, _, _, rfl⟩ := (ok_iff ..).1 h
  refine hg.update (q := p.at_ x) hp rfl (hg.owner _ p hp) (fun a => hg.subset _ p a hp) ?_ ?_ ?_ ?_
  · simp [after, Gov.putPackage]
  · intro j a _; simp [after, Gov.putPackage]
  · intro a; simp only [after, applyUpdates_members, Gov.putPackage]
    exact hg.member _ p a hp
  · intro a m' hm; simp only [after, applyUpdates_members, Gov.putPackage] at hm
    exact hg.role _ p a m' hp hm

theorem Accept.owned {a i id e} {w w' : W} (hg : Owned w.fam.gov)
    (h : (Accept.exec a i id e).run w = .ok ((), w')) : Owned w'.fam.gov := by
  obtain ⟨v, hv, _, _, _, _, p, hp, hgd, x, hx, t, ht, rfl⟩ := (ok_iff ..).1 h
  obtain ⟨v', hv', rfl⟩ := plan_terminal hx ht
  rw [hv] at hv'; cases hv'
  have hnew : a ∉ p.members := by simpa using hgd.nth 2 rfl
  have hown : a ∉ p.owners := fun e => hnew (hg.subset _ _ a hp e)
  have hmem : ∀ b, (((w.fam.gov.putPackage i ((p.join a v.role).at_ x)).applyUpdates x.updates).putMember
      i a (member a i { v with expected := x.rev, state := .accepted } w.fam.height x.rev)).members.get (i, b) =
      if a = b then some (member a i { v with expected := x.rev, state := .accepted } w.fam.height x.rev)
      else w.fam.gov.members.get (i, b) := by
    intro b
    simp [Gov.putMember, Gov.putPackage]
  refine hg.update (q := (p.join a v.role).at_ x) hp rfl ?_ ?_ ?_ ?_ ?_ ?_
  · show (if v.role = .owner then insertId a p.owners else p.owners) ≠ []
    split
    · exact insertId_ne_nil _ _
    · exact hg.owner _ _ hp
  · intro b hb
    show b ∈ insertId a p.members
    have hb : b ∈ (if v.role = .owner then insertId a p.owners else p.owners) := hb
    rw [mem_insertId]
    split at hb
    · rcases mem_insertId.1 hb with h | h
      · exact Or.inl h
      · exact Or.inr (hg.subset _ _ b hp h)
    · exact Or.inr (hg.subset _ _ b hp hb)
  · simp [after, Gov.putMember, Gov.putPackage]
  · intro j b hj
    have : (i, a) ≠ (j, b) := fun e => hj (congrArg Prod.fst e).symm
    simp [after, Gov.putMember, Gov.putPackage, this]
  · intro b
    show b ∈ insertId a p.members ↔ _
    rw [show (after w.fam a i (p.join a v.role) x _).gov.members.get (i, b) = _ from hmem b, mem_insertId]
    split
    · rename_i e; simp [e]
    · rename_i e
      rw [hg.member _ _ b hp]
      exact ⟨fun h => h.elim (fun h => absurd h.symm e) (fun h => h), Or.inr⟩
  · intro b m' hm
    rw [show (after w.fam a i (p.join a v.role) x _).gov.members.get (i, b) = _ from hmem b] at hm
    show b ∈ (if v.role = .owner then insertId a p.owners else p.owners) ↔ _
    split at hm
    · rename_i e
      cases hm
      subst e
      show _ ↔ v.role = .owner
      by_cases hr : v.role = .owner
      · simp [hr, mem_insertId]
      · simp [hr, hown]
    · rename_i e
      rw [← hg.role _ _ b m' hp hm]
      split
      · rw [mem_insertId]; exact ⟨fun h => h.elim (fun h => absurd h.symm e) (fun h => h), Or.inr⟩
      · exact Iff.rfl

theorem SetRole.owned {a i b r e} {w w' : W} (hg : Owned w.fam.gov)
    (h : (SetRole.exec a i b r e).run w = .ok ((), w')) : Owned w'.fam.gov := by
  obtain ⟨_, p, hp, _, m, hm, hgd, x, _, rfl⟩ := (ok_iff ..).1 h
  have hv := Package.valid_owner (hgd.nth 4 rfl)
  have hmem : ∀ c, (after w.fam i b (p.setRole b r) x m r).gov.members.get (i, c) =
      if b = c then some { m with role := r, revision := x.rev } else w.fam.gov.members.get (i, c) := by
    intro c
    simp [after, Gov.putMember, Gov.putPackage]
  refine hg.update (q := (p.setRole b r).at_ x) hp rfl hv.1 hv.2 ?_ ?_ ?_ ?_
  · simp [after, Gov.putMember, Gov.putPackage]
  · intro j c hj
    have : (i, b) ≠ (j, c) := fun e => hj (congrArg Prod.fst e).symm
    simp [after, Gov.putMember, Gov.putPackage, this]
  · intro c
    show c ∈ p.members ↔ _
    rw [hmem, hg.member _ _ c hp]
    split
    · rename_i e; subst e; simp [hm]
    · exact Iff.rfl
  · intro c m' hm'
    rw [hmem] at hm'
    show c ∈ (if r = .owner then insertId b (dropId b p.owners) else dropId b p.owners) ↔ _
    split at hm'
    · rename_i e
      subst e
      cases hm'
      show _ ↔ r = .owner
      by_cases hr : r = .owner
      · simp [hr, mem_insertId]
      · simp [hr, mem_dropId]
    · rename_i e
      rw [← hg.role _ _ c m' hp hm']
      have e' : c ≠ b := fun x => e x.symm
      split
      · rw [mem_insertId, mem_dropId]
        exact ⟨fun h => h.elim (fun h => absurd h e') (·.1), fun h => Or.inr ⟨h, e'⟩⟩
      · rw [mem_dropId]; exact ⟨(·.1), fun h => ⟨h, e'⟩⟩

theorem Remove.owned {a i b e} {w w' : W} (hg : Owned w.fam.gov)
    (h : (Remove.exec a i b e).run w = .ok ((), w')) : Owned w'.fam.gov := by
  obtain ⟨p, hp, _, m, hm, hgd, x, _, rfl⟩ := (ok_iff ..).1 h
  have hv := Package.valid_owner (hgd.nth 1 rfl)
  have hmem : ∀ c, (after w.fam i b (p.remove b) x).gov.members.get (i, c) =
      if b = c then none else w.fam.gov.members.get (i, c) := by
    intro c
    simp [after, Gov.dropMember, Gov.putPackage]
  refine hg.update (q := (p.remove b).at_ x) hp rfl hv.1 hv.2 ?_ ?_ ?_ ?_
  · simp [after, Gov.dropMember, Gov.putPackage]
  · intro j c hj
    have : (i, b) ≠ (j, c) := fun e => hj (congrArg Prod.fst e).symm
    simp [after, Gov.dropMember, Gov.putPackage, this]
  · intro c
    show c ∈ dropId b p.members ↔ _
    rw [hmem, mem_dropId, hg.member _ _ c hp]
    split
    · rename_i e; subst e; simp
    · rename_i e; exact ⟨(·.1), fun h => ⟨h, fun x => e x.symm⟩⟩
  · intro c m' hm'
    rw [hmem] at hm'
    split at hm'
    · cases hm'
    · rename_i e
      show c ∈ dropId b p.owners ↔ _
      rw [mem_dropId, ← hg.role _ _ c m' hp hm']
      exact ⟨(·.1), fun h => ⟨h, fun x => e x.symm⟩⟩

end Iroha.Isi.Musubi
