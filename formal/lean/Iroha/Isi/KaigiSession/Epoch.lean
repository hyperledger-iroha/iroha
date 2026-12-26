import Iroha.Isi.KaigiSession.Good

/-! What a change of a call leaves alone: the identity of the call, the roster of an epoch, and the
account index of everyone the instruction does not bring in line. -/

namespace Iroha.Isi.KaigiSession
open Iroha.Isi.Kaigi (CallId Hop Manifest Lineage UsageArgs)

/-- What stays the same from the creation of a call to its removal. -/
structure SameCall (c d : Call) : Prop where
  id : d.id = c.id
  inst : d.inst = c.inst
  host : d.host = c.host
  createdAt : d.createdAt = c.createdAt
  commitment : d.hostCommitment = c.hostCommitment
  limit : d.limit = c.limit
  isPrivate : d.isPrivate = c.isPrivate
  authenticated : d.authenticated = c.authenticated
  /-- A tariff is set once. -/
  tariff : ∀ t, c.tariff = some t → d.tariff = some t
  /-- A closed call stays closed, with the same end. -/
  ended : c.ended = true → d.ended = true ∧ d.endedAt = c.endedAt
  serial : c.nextDeposit ≤ d.nextDeposit

theorem Change.same {now : Nat} {r n : Room} {fav xs : List AccountId} (h : Change now r fav n xs) :
    SameCall r.call n.call := by
  cases h with
  | close ho ht he =>
    exact ⟨rfl, rfl, rfl, rfl, rfl, rfl, rfl, rfl, fun _ h => h,
      fun h => absurd (ho.symm.trans h) Bool.false_ne_true, Nat.le_refl _⟩
  | tariff ho hn =>
    exact ⟨rfl, rfl, rfl, rfl, rfl, rfl, rfl, rfl, fun t h => absurd (hn.symm.trans h) (by simp),
      fun h => ⟨h, rfl⟩, Nat.le_refl _⟩
  | first => exact ⟨rfl, rfl, rfl, rfl, rfl, rfl, rfl, rfl, fun _ h => h, fun h => ⟨h, rfl⟩, Nat.le_succ _⟩
  | _ => exact ⟨rfl, rfl, rfl, rfl, rfl, rfl, rfl, rfl, fun _ h => h, fun h => ⟨h, rfl⟩, Nat.le_refl _⟩

/-- The media roster of a call: live seats with their keys, the host's key, and whether the call is
open. This is what one epoch names. -/
structure SameRoster (r n : Room) : Prop where
  epoch : n.call.epoch = r.call.epoch
  pages : n.pages = r.pages
  hostKey : n.call.hostMediaKey = r.call.hostMediaKey
  ended : n.call.ended = r.call.ended

/-- An epoch only grows, by one, and only with the roster. Every change of a live seat, of a media key
or of the call's status advances it. -/
theorem Change.epoch {now : Nat} {r n : Room} {fav xs : List AccountId} (h : Change now r fav n xs) :
    SameRoster r n ∨ n.call.epoch = r.call.epoch + 1 := by
  cases h with
  | enter => exact .inr rfl
  | depart => exact .inr rfl
  | evict => exact .inr rfl
  | close => exact .inr rfl
  | hostKey => exact .inr rfl
  | seatKey => exact .inr rfl
  | _ => exact .inl ⟨rfl, rfl, rfl, rfl⟩

/-- The same as a statement about any two states around one instruction. -/
theorem Change.epoch_names {now : Nat} {r n : Room} {fav xs : List AccountId} (h : Change now r fav n xs) :
    r.call.epoch ≤ n.call.epoch ∧ (n.call.epoch = r.call.epoch → SameRoster r n) := by
  rcases h.epoch with h | h
  · exact ⟨Nat.le_of_eq h.epoch.symm, fun _ => h⟩
  · exact ⟨by omega, fun e => by omega⟩

/-- Every page entry records an epoch at which it was written, and no later one. -/
theorem Room.Good.stamped {r : Room} {now p : Nat} {a : AccountId} {e : Presence} (h : r.Good now)
    (hg : Rows.get (r.pages p) a = some e) : 1 ≤ e.epoch ∧ e.epoch ≤ r.call.epoch :=
  (h.rows.presence p a e hg).epoch

/-! ## Account index -/

theorem needs_congr {r n : Room} {a : AccountId} (h1 : n.call.host = r.call.host)
    (h2 : n.call.ended = r.call.ended) (h3 : (0 < n.call.openDeposits) ↔ (0 < r.call.openDeposits))
    (h4 : n.sits a = r.sits a) (h5 : (Rows.get n.deposits a).isSome = (Rows.get r.deposits a).isSome)
    (h6 : n.call.route = r.call.route) : n.needs a = r.needs a := by
  unfold Room.needs
  unfold Room.sits at h4
  rw [h1, h2, h4, h5, h6, decide_eq_decide.2 h3]

theorem modify_isSome {β : Type} (r : Rows β) (a b : AccountId) (f : β → β) :
    (Rows.get (Rows.modify r a f) b).isSome = (Rows.get r b).isSome := by
  rw [Rows.get_modify]
  split
  · rename_i e; subst e; rw [Option.isSome_map]
  · rfl

/-- An account whose index entry an instruction does not visit keeps the entry it needs. -/
theorem Change.index {now : Nat} {r n : Room} {fav xs : List AccountId} (h : Change now r fav n xs)
    (g : r.Good now) {a : AccountId} (ha : a ∉ xs) : n.needs a = r.needs a := by
  have k := g.rows
  cases h with
  | enter ho hx hp hd hs hh hc he hn =>
    refine needs_congr rfl rfl .rfl ?_ (modify_isSome ..) rfl
    rw [sits_entered k.seatsSorted hx, beq_eq_false_iff_ne.2 (mt List.mem_singleton.2 ha),
      Bool.false_or]
  | invite ho hx hp => exact needs_congr rfl rfl .rfl (sits_seated hx hp _ a) rfl rfl
  | lift ho hr hx => exact needs_congr rfl rfl .rfl (sits_withdrawn k.seatsSorted hx a) rfl rfl
  | depart ho hg hp =>
    refine needs_congr rfl rfl .rfl ?_ (modify_isSome ..) rfl
    rw [sits_vacated k.seatsSorted, bne_iff_ne.2 (mt List.mem_singleton.2 ha), Bool.true_and]
  | evict ho hx hg hp =>
    have o1 := (open_facts ho).1
    refine needs_congr rfl rfl .rfl ?_ (modify_isSome ..) rfl
    rw [sits_vacated (withdrawn_ok k o1 hx).seatsSorted,
      bne_iff_ne.2 (mt List.mem_singleton.2 ha), Bool.true_and]
    exact sits_withdrawn k.seatsSorted hx a
  | uninvite ho hx => exact needs_congr rfl rfl .rfl (sits_withdrawn k.seatsSorted hx a) rfl rfl
  | ban ho hx hp => exact needs_congr rfl rfl .rfl (sits_seated hx hp _ a) rfl rfl
  | close ho ht he =>
    simp only [Room.parties, List.mem_append, List.mem_cons, List.mem_flatMap, List.mem_range,
      not_or, not_exists, not_and] at ha
    obtain ⟨⟨h1, h2⟩, h3⟩ := ha
    have hs : r.sits a = false := by
      cases hs : r.sits a
      · rfl
      · obtain ⟨s, h4, h5⟩ := sits_iff.1 hs
        obtain ⟨p, hp⟩ := Option.isSome_iff_exists.1 h5
        obtain ⟨_, e, he, _⟩ := (k.seat ho a s h4).live p hp
        exact absurd (List.mem_map.2 ⟨_, Rows.get_mem he, rfl⟩) (h2 p (k.listed he))
    have hr : (r.call.route.any fun m => m.hops.any (·.relay == a)) = false := by
      cases hm : r.call.route with
      | none => rfl
      | some m =>
        rw [hm] at h3
        simp only [Option.elim, List.mem_map, not_exists, not_and] at h3
        simp only [Option.any_some, List.any_eq_false, beq_iff_eq]
        exact fun x hx e => h3 x hx e
    unfold Room.sits at hs
    show (a == r.call.host && (!true || _) || !true && _ || (Rows.get r.deposits a).isSome || false) = _
    unfold Room.needs
    rw [hs, hr, beq_eq_false_iff_ne.2 h1]
    simp
  | prune ho hd =>
    have : ∀ x : Room, x.call.ended = true → x.needs a =
        (a == x.call.host && decide (0 < x.call.openDeposits) || (Rows.get x.deposits a).isSome ||
          x.call.route.any fun m => m.hops.any (·.relay == a)) := by
      intro x hx; unfold Room.needs; rw [hx]; simp
    rw [this r ho, this (pruned r) ho]; rfl
  | hostKey => rfl
  | seatKey => rfl
  | usage => rfl
  | @route m ho =>
    simp only [List.mem_append, List.mem_cons, not_or] at ha
    obtain ⟨⟨h1, h2⟩, h3⟩ := ha
    have key : ∀ m : Option Manifest, a ∉ hopsOf m → (m.any fun m => m.hops.any (·.relay == a)) = false := by
      intro m hm
      cases m with
      | none => rfl
      | some m =>
        simp only [hopsOf, Option.elim, List.mem_map, not_exists, not_and] at hm
        simp only [Option.any_some, List.any_eq_false, beq_iff_eq]
        exact fun x hx e => hm x hx e
    unfold Room.needs
    show (_ || m.any _) = _
    rw [key m h3, key r.call.route h2]
  | tariff => rfl
  | first ho hg hp ht hn hq =>
    simp only [List.mem_cons, List.not_mem_nil, or_false, not_or] at ha
    unfold Room.needs
    show (a == r.call.host && _ || _ || (Rows.get (Rows.set r.deposits _ _) a).isSome || _) = _
    rw [Rows.get_set, if_neg ha.1, beq_eq_false_iff_ne.2 ha.2, Bool.false_and, Bool.false_and]
    rfl
  | @topUp owner d q ho hg =>
    refine needs_congr rfl rfl .rfl rfl ?_ rfl
    show (Rows.get (Rows.set r.deposits owner _) a).isSome = _
    rw [Rows.get_set]
    split
    · rename_i e; rw [e, hg]; rfl
    · rfl
  | @claim owner d t _ _ _ _ hg ht he =>
    refine needs_congr rfl rfl .rfl rfl ?_ rfl
    show (Rows.get (Rows.set r.deposits owner _) a).isSome = _
    rw [Rows.get_set]
    split
    · rename_i e; rw [e, hg]; rfl
    · rfl
  | @refund owner d hg =>
    simp only [List.mem_cons, List.not_mem_nil, or_false, not_or] at ha
    unfold Room.needs
    show (a == r.call.host && _ || _ || (Rows.get (Rows.del r.deposits owner) a).isSome || _) = _
    rw [Rows.get_del k.depositsSorted, if_neg ha.1, beq_eq_false_iff_ne.2 ha.2, Bool.false_and,
      Bool.false_and]
    rfl

end Iroha.Isi.KaigiSession
