import Iroha.Isi.Musubi.Ownership

/-! Revisions and invitations: each governance change advances the revision by one, and a pending
invitation is rebound to the new revision. The finding at the end is a consequence of that rebinding. -/

namespace Iroha.Isi.Musubi
open Iroha.Isi.Nexus

theorem applyUpdates_hit {n : Nat} {y : Invitation} : ∀ (us : List (DirKey × Invitation × Bool)) (g : Gov),
    (∀ u ∈ us, u.2.1.id = n → u.2.1 = y) → (∃ u ∈ us, u.2.1.id = n) ∨ g.invitations.get n = some y →
    (g.applyUpdates us).invitations.get n = some y
  | [], g, _, h => by
    rcases h with ⟨u, hu, _⟩ | h
    · cases hu
    · exact h
  | u :: t, g, hall, h => by
    refine applyUpdates_hit t (g.apply1 u) (fun v hv => hall v (List.mem_cons_of_mem _ hv)) ?_
    by_cases hu : u.2.1.id = n
    · right
      have := hall u List.mem_cons_self hu
      simp [Gov.apply1, ← this, hu]
    · rcases h with ⟨v, hv, hn⟩ | h
      · rcases List.mem_cons.1 hv with rfl | hv
        · exact absurd hn hu
        · exact Or.inl ⟨v, hv, hn⟩
      · right; simp [Gov.apply1, hu, h]

/-- A pending, unexpired invitation survives any advance that does not target it, rebound to the new
revision. -/
theorem plan_keeps {g : Gov} {p : Package} {h : Nat} {x : Plan} {k : DirKey} {v : Invitation}
    (hp : g.plan p h none = some x) (hk : (k, DirEntry.pending v) ∈ g.directory) (hpk : k.1 = p.id)
    (he : h ≤ v.expires) : ∀ g' : Gov,
      (g'.applyUpdates x.updates).invitations.get v.id = some { v with expected := x.rev } := by
  intro g'
  unfold Gov.plan at hp
  split at hp
  · cases hp
  · rename_i rev hrev
    split at hp
    · rename_i hc
      cases hp
      simp only [Bool.and_eq_true] at hc
      have hok := List.all_eq_true.1 hc.1.2
      have hmem : (k, v) ∈ g.pendings p.id := by
        unfold Gov.pendings Gov.entries
        rw [List.mem_filterMap]
        exact ⟨(k, .pending v), by simp [hk, hpk], rfl⟩
      have hget : ∀ e ∈ g.pendings p.id, g.invitations.get e.2.id = some e.2 := by
        intro e hm
        have := hok e hm
        simp only [pendingOk, Bool.and_eq_true, beq_iff_eq] at this
        exact this.2
      have hst : ∀ i : Invitation, h ≤ i.expires → step h rev none i = ({ i with expected := rev }, true) := by
        intro i hi
        have : ¬ i.expires < h := by omega
        simp [step, this]
      refine applyUpdates_hit _ _ ?_ (Or.inl ⟨(k, step h rev none v), List.mem_map_of_mem hmem, ?_⟩)
      · intro u hu hid
        obtain ⟨e, hm, rfl⟩ := List.mem_map.1 hu
        have hid' : e.2.id = v.id := by
          unfold step at hid
          simp only [Option.any_none, Bool.false_eq_true, if_false] at hid
          split at hid <;> exact hid
        have h1 := hget e hm
        have h2 := hget (k, v) hmem
        rw [hid', h2] at h1
        cases h1
        rw [hst e.2 he]
      · rw [hst v he]
    · cases hp

/-! ## Finding: removing a member does not cancel its pending invitations -/

/-- A removed member keeps every pending invitation addressed to it. After the removal the
invitation is still pending and carries exactly the package's new revision, so the removed account
can accept it and is a member again without any owner acting. -/
theorem Remove.rejoin_counterexample {a i b e} {w w' : W} {k : DirKey} {v : Invitation}
    (hg : Owned w.fam.gov) (h : (Remove.exec a i b e).run w = .ok ((), w'))
    (hk : (k, DirEntry.pending v) ∈ w.fam.gov.directory) (hpk : k.1 = i) (hv : v.account = b)
    (he : w.fam.height ≤ v.expires) (hst : v.state = .pending) :
    ∃ q u, w'.fam.gov.packages.get i = some q ∧ b ∉ q.members ∧
      w'.fam.gov.invitations.get v.id = some u ∧ u.account = b ∧ u.package = v.package ∧
      u.state = .pending ∧ u.expected = q.govRev ∧ w'.fam.height ≤ u.expires := by
  obtain ⟨p, hp, _, m, hm, _, x, hx, rfl⟩ := (ok_iff ..).1 h
  have hid : (p.remove b).id = i := hg.key _ p hp
  have hk' := plan_keeps hx hk (hpk.trans hid.symm) he
    ((w.fam.gov.putPackage i ((p.remove b).at_ x)).dropMember i b)
  refine ⟨(p.remove b).at_ x, { v with expected := x.rev }, ?_, ?_, hk', hv, rfl, hst, rfl, he⟩
  · simp [after, Gov.dropMember, Gov.putPackage]
  · show b ∉ dropId b p.members
    simp [mem_dropId]

/-- The same holds for an invitation issued by the removed owner: `by_ = b` instead of
`account = b`; a removed owner's standing offers stay open. -/
theorem Remove.offers_survive_counterexample {a i b e} {w w' : W} {k : DirKey} {v : Invitation}
    (hg : Owned w.fam.gov) (h : (Remove.exec a i b e).run w = .ok ((), w'))
    (hk : (k, DirEntry.pending v) ∈ w.fam.gov.directory) (hpk : k.1 = i) (hv : v.by_ = b)
    (he : w.fam.height ≤ v.expires) (hst : v.state = .pending) :
    ∃ q u, w'.fam.gov.packages.get i = some q ∧ b ∉ q.owners ∧
      w'.fam.gov.invitations.get v.id = some u ∧ u.by_ = b ∧ u.role = v.role ∧
      u.state = .pending ∧ u.expected = q.govRev := by
  obtain ⟨p, hp, _, m, hm, _, x, hx, rfl⟩ := (ok_iff ..).1 h
  have hid : (p.remove b).id = i := hg.key _ p hp
  have hk' := plan_keeps hx hk (hpk.trans hid.symm) he
    ((w.fam.gov.putPackage i ((p.remove b).at_ x)).dropMember i b)
  refine ⟨(p.remove b).at_ x, { v with expected := x.rev }, ?_, ?_, hk', hv, rfl, hst, rfl⟩
  · simp [after, Gov.dropMember, Gov.putPackage]
  · show b ∉ dropId b p.owners
    simp [mem_dropId]

/-! ## No replay -/

/-- An invitation identifier is used once, and acceptance leaves it terminal. -/
theorem Invite.fresh {a m} {w w' : W} (h : (Invite.exec a m).run w = .ok ((), w')) :
    w.fam.gov.invitations.get m.id = none ∧ w.fam.height < m.expires ∧
      ∃ u, w'.fam.gov.invitations.get m.id = some u ∧ u.state = .pending ∧ u.account = m.account := by
  obtain ⟨_, p, hp, hg, x, _, rfl⟩ := (ok_iff ..).1 h
  have h4 := hg.nth 4 rfl
  have h2 := hg.nth 2 rfl
  refine ⟨by simpa using h4, by simpa using h2, m.invitation a x.rev, ?_, rfl, rfl⟩
  have : (m.invitation a x.rev).id = m.id := rfl
  simp [after, Gov.putInvite, this]

end Iroha.Isi.Musubi
