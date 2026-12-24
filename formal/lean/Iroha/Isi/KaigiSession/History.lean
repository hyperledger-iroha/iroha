import Iroha.Isi.KaigiSession.Op

/-! Histories of the typed tables. What two States of one call have to do with each other, however many
instructions lie between them: the epoch, the roster it names, and the participation sequences. -/

namespace Iroha.Isi.KaigiSession
open Iroha.Isi.Kaigi (CallId Hop Manifest Lineage UsageArgs CreateArgs)

variable {A : Type}

/-! ## Participation sequences -/

/-- The first participation sequence that an account has not used in this call. -/
def Room.nextSequence (r : Room) (a : AccountId) : Nat :=
  (Rows.get r.seats a).elim 1 fun s => s.sequence + s.present

theorem nextSequence_of {r : Room} {a : AccountId} {s : Seat} (h : Rows.get r.seats a = some s) :
    r.nextSequence a = s.sequence + s.present := by unfold Room.nextSequence; rw [h]; rfl

theorem nextSequence_none {r : Room} {a : AccountId} (h : Rows.get r.seats a = none) :
    r.nextSequence a = 1 := by unfold Room.nextSequence; rw [h]; rfl

theorem present_page {s : Seat} (h : s.page = none) : s.present = 0 := by simp [Seat.present, h]

theorem nextSequence_withdrawn {r : Room} (h : Rows.Sorted r.seats) (hp : r.call.isPrivate = true)
    {d : Admission} {xs : Rows Seat} (hx : Current r.seats xs) (a : AccountId) :
    (withdrawn r d xs).nextSequence a = r.nextSequence a := by
  have hg : Rows.get (withdrawn r d xs).seats a = _ := get_clearRows (b := r.call.isPrivate) (d := d) h hx a
  split at hg
  · cases hs : Rows.get r.seats a with
    | none => rw [hs] at hg; rw [nextSequence_none hs, nextSequence_none hg]
    | some s =>
      rw [hs, Option.bind_some, hp] at hg
      cases hc : cleared true d s with
      | none =>
        rw [hc] at hg
        unfold cleared at hc
        split at hc
        · rename_i hc'
          split at hc
          · rename_i hv
            have : s.sequence = 1 := by simpa [Seat.vacant, hc'.1] using hv
            rw [nextSequence_none hg, nextSequence_of hs, present_page hc'.1, this]
          · cases hc
        · cases hc
      | some t =>
        rw [hc] at hg
        obtain ⟨h1, h2, _⟩ := cleared_some hc
        rw [nextSequence_of hg, nextSequence_of hs, h1]
        unfold Seat.present; rw [h2]
  · unfold Room.nextSequence; rw [hg]

theorem nextSequence_seated {r : Room} {owner : AccountId} {s : Seat} {others : Rows Seat} {fresh : Bool}
    (ha : Arrival r owner s others fresh) (d : Admission) (hp : s.page = none) (a : AccountId) :
    (seated r owner { s with admission := d }).nextSequence a = r.nextSequence a := by
  have hg : Rows.get (seated r owner { s with admission := d }).seats a = _ := Rows.get_set ..
  split at hg
  · rename_i e; subst e
    rw [nextSequence_of hg]
    rcases ha.facts.2.2 with hs | ⟨hs, rfl⟩
    · rw [nextSequence_of hs]; rfl
    · rw [nextSequence_none hs]; rfl
  · unfold Room.nextSequence; rw [hg]

/-- In a private call an instruction leaves an account's next sequence alone, unless the account takes
a seat. The seat then has that sequence, and uses it up. -/
theorem Change.sequence {now : Nat} {r n : Room} {fav xs : List AccountId} (h : Change now r fav n xs)
    (g : r.Good now) (hp : r.call.isPrivate = true) (hn : n.call.ended = false) (a : AccountId) :
    n.nextSequence a = r.nextSequence a ∨
      (r.sits a = false ∧ n.nextSequence a = r.nextSequence a + 1 ∧
        ∃ s, Rows.get n.seats a = some s ∧ s.page.isSome = true ∧ s.sequence = r.nextSequence a) := by
  have k := g.rows
  have vac : ∀ {r : Room} {owner : AccountId} {s : Seat} {p : Nat} (d : Admission) (now : Nat), r.Ok →
      r.call.ended = false → r.call.isPrivate = true → Rows.get r.seats owner = some s → s.page = some p →
      (vacated r owner s p d now).nextSequence a = r.nextSequence a := by
    intro r owner s p d now k ho hp hg hs
    have hq := (k.seat ho owner s hg).sequence
    have hv : (leftSeat s d).vacant r.call.isPrivate = false := by
      rw [hp]
      have : s.sequence ≠ 0 := by omega
      simp [Seat.vacant, leftSeat, this]
    have hget : Rows.get (vacated r owner s p d now).seats a = _ :=
      get_keepRows (p := r.call.isPrivate) k.seatsSorted owner a (leftSeat s d)
    rw [hv] at hget
    split at hget
    · rename_i e; subst e
      rw [nextSequence_of (r := vacated r a s p d now) hget, nextSequence_of hg]
      simp [Seat.present, leftSeat, hs]
    · unfold Room.nextSequence; rw [hget]
  cases h with
  | @enter owner s others fresh commitment ho ha hpg hd hs hh hc he hno =>
    have hget : Rows.get (entered r owner s others commitment now).seats a = _ := Rows.get_set ..
    split at hget
    · rename_i e; subst e
      have hq : r.nextSequence a = s.sequence ∧ r.sits a = false := by
        rcases ha.facts.2.2 with hs | ⟨hs, rfl⟩
        · exact ⟨by rw [nextSequence_of hs, present_page hpg]; rfl, by rw [sits_of hs, hpg]; rfl⟩
        · exact ⟨nextSequence_none hs, sits_none hs⟩
      refine .inr ⟨hq.2, ?_, _, hget, rfl, hq.1.symm⟩
      rw [nextSequence_of hget, hq.1]; rfl
    · refine .inl ?_
      rw [← nextSequence_withdrawn k.seatsSorted hp (d := .invited) ha.facts.1 a]
      unfold Room.nextSequence; rw [hget]; rfl
  | invite ho ha hpg => exact .inl (nextSequence_seated ha _ hpg a)
  | lift ho hr hx => exact .inl (nextSequence_withdrawn k.seatsSorted hp hx a)
  | depart ho hg hpg => exact .inl (vac _ _ k (open_facts ho).1 hp hg hpg)
  | evict ho hx hg hpg =>
    have o1 := (open_facts ho).1
    refine .inl ((vac _ _ (withdrawn_ok k o1 hx) o1 hp (get_clearRows_live k.seatsSorted hx hg hpg) hpg).trans ?_)
    exact nextSequence_withdrawn k.seatsSorted hp hx a
  | uninvite ho hx => exact .inl (nextSequence_withdrawn k.seatsSorted hp hx a)
  | ban ho ha hpg => exact .inl (nextSequence_seated ha _ hpg a)
  | close => exact .inl rfl
  | prune ho => exact absurd (ho.symm.trans hn) (by simp)
  | hostKey => exact .inl rfl
  | seatKey => exact .inl rfl
  | usage => exact .inl rfl
  | route => exact .inl rfl
  | tariff => exact .inl rfl
  | first => exact .inl rfl
  | topUp => exact .inl rfl
  | claim => exact .inl rfl
  | refund => exact .inl rfl

/-- Only an entry seats an account, and only with the first sequence that it has not used. -/
theorem Change.seats_with {now : Nat} {r n : Room} {fav xs : List AccountId} (h : Change now r fav n xs) (k : r.Ok)
    {a : AccountId} (h1 : r.sits a = false) (h2 : n.sits a = true) :
    ∃ s, Rows.get n.seats a = some s ∧ s.page.isSome = true ∧ s.sequence = r.nextSequence a := by
  have no : ∀ {m : Room}, m.sits a = r.sits a → m.sits a = true → False := by
    intro m e h; rw [e, h1] at h; cases h
  cases h with
  | @enter owner s others fresh commitment ho ha hpg hd hs hh hc he hno =>
    have hget : Rows.get (entered r owner s others commitment now).seats a = _ := Rows.get_set ..
    split at hget
    · rename_i e; subst e
      refine ⟨_, hget, rfl, ?_⟩
      rcases ha.facts.2.2 with hs | ⟨hs, rfl⟩
      · rw [nextSequence_of hs, present_page hpg]; rfl
      · rw [nextSequence_none hs]
    · rename_i e
      rw [sits_entered k.seatsSorted ha, beq_eq_false_iff_ne.2 e, h1] at h2; cases h2
  | invite ho ha hpg => exact (no (sits_seated ha hpg _ a) h2).elim
  | lift ho hr hx => exact (no (sits_withdrawn k.seatsSorted hx a) h2).elim
  | depart ho hg hpg => rw [sits_vacated k.seatsSorted, h1, Bool.and_false] at h2; cases h2
  | evict ho hx hg hpg =>
    rw [sits_vacated (withdrawn_ok k (open_facts ho).1 hx).seatsSorted, sits_withdrawn k.seatsSorted hx,
      h1, Bool.and_false] at h2
    cases h2
  | uninvite ho hx => exact (no (sits_withdrawn k.seatsSorted hx a) h2).elim
  | ban ho ha hpg => exact (no (sits_seated ha hpg _ a) h2).elim
  | prune ho =>
    obtain ⟨s, h3, h4⟩ := sits_iff.1 h2
    rw [sits_of (Rows.get_drop k.seatsSorted h3), h4] at h1; cases h1
  | _ => exact (no rfl h2).elim

/-- In a transparent call a departure may drop the row, so that the next stay counts from one again.
No proof depends on the number there. -/
theorem transparent_sequence_restarts :
    (leftSeat ⟨1, some 0, .undecided⟩ .undecided).vacant false = true ∧
    (leftSeat ⟨1, some 0, .undecided⟩ .undecided).vacant true = false := by decide

/-! ## One call at two times -/

theorem SameCall.refl (c : Call) : SameCall c c :=
  ⟨rfl, rfl, rfl, rfl, rfl, rfl, rfl, rfl, fun _ h => h, fun h => ⟨h, rfl⟩, Nat.le_refl _⟩

theorem SameCall.trans {b c d : Call} (h : SameCall b c) (k : SameCall c d) : SameCall b d :=
  ⟨k.id.trans h.id, k.inst.trans h.inst, k.host.trans h.host, k.createdAt.trans h.createdAt,
    k.commitment.trans h.commitment, k.limit.trans h.limit, k.isPrivate.trans h.isPrivate,
    k.authenticated.trans h.authenticated, fun t e => k.tariff t (h.tariff t e),
    fun e => ⟨(k.ended (h.ended e).1).1, (k.ended (h.ended e).1).2.trans (h.ended e).2⟩,
    Nat.le_trans h.serial k.serial⟩

/-- `n` is a later State of the call `r`. -/
structure Lasts (r n : Room) : Prop where
  same : SameCall r.call n.call
  /-- Epochs only grow. -/
  epoch : r.call.epoch ≤ n.call.epoch
  /-- One epoch names one exact roster. -/
  names : n.call.epoch = r.call.epoch → SameRoster r n
  /-- No participation sequence of a private call comes back while the call is open. -/
  sequence : r.call.isPrivate = true → n.call.ended = false → ∀ a, r.nextSequence a ≤ n.nextSequence a

theorem Lasts.refl (r : Room) : Lasts r r :=
  ⟨.refl _, Nat.le_refl _, fun _ => ⟨rfl, rfl, rfl, rfl⟩, fun _ _ _ => Nat.le_refl _⟩

theorem Lasts.trans {a b c : Room} (h : Lasts a b) (k : Lasts b c) : Lasts a c := by
  refine ⟨h.same.trans k.same, Nat.le_trans h.epoch k.epoch, fun e => ?_, fun hp hc x => ?_⟩
  · have h1 := h.epoch
    have h2 := k.epoch
    have p := h.names (by omega)
    have q := k.names (by omega)
    exact ⟨q.epoch.trans p.epoch, q.pages.trans p.pages, q.hostKey.trans p.hostKey, q.ended.trans p.ended⟩
  · have hb : b.call.ended = false := by
      cases hb : b.call.ended
      · rfl
      · exact absurd ((k.same.ended hb).1.symm.trans hc) (by simp)
    exact Nat.le_trans (h.sequence hp hb x) (k.sequence (h.same.isPrivate.trans hp) hc x)

theorem Change.lasts {now : Nat} {r n : Room} {fav xs : List AccountId} (h : Change now r fav n xs)
    (g : r.Good now) : Lasts r n := by
  refine ⟨h.same, h.epoch_names.1, h.epoch_names.2, fun hp hn a => ?_⟩
  rcases h.sequence g hp hn a with e | ⟨_, e, _⟩ <;> omega

/-- The typed tables over time: accepted instructions on typed calls, and everything else, which
leaves these tables alone. Block time does not go back. -/
inductive History (f : State A) (t : Nat) : State A → Nat → Prop
  | start : History f t f t
  | act {g h : State A} {u : Nat} {ctx : Ctx A} (r : History f t g u) (hu : u ≤ ctx.now)
      (hb : ctx.now < u64Max) (ht : Touch ctx g h) : History f t h ctx.now
  | idle {g h : State A} {u v : Nat} (r : History f t g u) (hv : u ≤ v) (hs : SameTables g h) :
      History f t h v

theorem History.sound {f g : State A} {t u : Nat} (hs : Sound f t) (h : History f t g u) : Sound g u := by
  induction h with
  | start => exact hs
  | act _ hu hb ht ih => exact ht.sound (ih.later hu) (Nat.le_of_lt hb)
  | idle _ hv hs ih => exact (ih.later hv).same hs

/-- A closed call that is due for removal was created before this moment. -/
theorem due_created {c : Call} {now : Nat} (hb : c.Bounded) (he : c.ended = true)
    (hd : pastRetention now c = true) (hn : now < u64Max) : c.createdAt < now := by
  rcases hb.status with hx | ⟨_, ⟨t, h1, h2, _⟩, _⟩
  · exact absurd (he.symm.trans hx.1) (by simp)
  · unfold pastRetention at hd
    rw [h1, Option.any_some, decide_eq_true_eq] at hd
    have h3 : t + retention ≤ now := by
      unfold sat at hd
      rcases Nat.le_total u64Max (t + retention) with hx | hx
      · rw [Nat.min_eq_left hx] at hd; exact absurd hn (Nat.not_lt.2 hd)
      · rw [Nat.min_eq_right hx] at hd; exact hd
    have h4 : 0 < retention := by decide
    omega

/-- A stored call is, at any later time, still the same call with a grown epoch, or gone. The name can
then hold a younger call. -/
theorem History.call {f g : State A} {t u : Nat} (hs : Sound f t) (h : History f t g u) {id : CallId}
    {c : Call} (hc : f.calls id = some c) :
    (g.calls id).elim (c.createdAt < u) fun d => c.createdAt < d.createdAt ∨ Lasts (f.room c) (g.room d) := by
  induction h with
  | start => rw [hc]; exact .inr (.refl _)
  | @idle g h u v r hv hsame ih =>
    rw [hsame.calls]
    cases hd : g.calls id with
    | none => rw [hd] at ih; exact Nat.lt_of_lt_of_le ih hv
    | some d => rw [hd] at ih; rw [Option.elim]; rw [hsame.room]; exact ih
  | @act g h u ctx r hu hb ht ih =>
    have hg := (r.sound hs).later hu
    cases ht with
    | nothing hsame =>
      rw [hsame.calls]
      cases hd : g.calls id with
      | none => rw [hd] at ih; exact Nat.lt_of_lt_of_le ih hu
      | some d => rw [hd] at ih; rw [Option.elim]; rw [hsame.room]; exact ih
    | create a m hn hbd hsame =>
      have e : h.calls id = if id = a.id then some (newCall ctx a m) else g.calls id := by
        rw [hsame.calls]; rfl
      rw [e]
      split
      · rename_i e; subst e
        rw [hn] at ih
        exact .inl (Nat.lt_of_lt_of_le ih hu)
      · rename_i e
        cases hd : g.calls id with
        | none => rw [hd] at ih; exact Nat.lt_of_lt_of_le ih hu
        | some d =>
          rw [hd] at ih
          show _ ∨ Lasts _ (h.room d)
          rw [hsame.room, room_save, if_neg (by rw [hg.keyed id d hd]; exact e)]
          exact ih
    | change d fav n xs hd hx hbd hsame =>
      have hid := hx.same.id
      have e : h.calls id = if id = d.id then some n.call else g.calls id := by
        rw [hsame.calls]; show (if id = n.call.id then _ else _) = _; rw [hid]; rfl
      rw [e]
      split
      · rename_i e; subst e
        rw [hd] at ih
        show _ ∨ Lasts _ (h.room n.call)
        rw [hsame.room, room_save, if_pos rfl]
        rcases ih with ih | ih
        · exact .inl (Nat.lt_of_lt_of_eq ih hx.same.createdAt.symm)
        · exact .inr (ih.trans (hx.lasts (hg.good _ _ hd)))
      · rename_i e
        cases hd' : g.calls id with
        | none => rw [hd'] at ih; exact Nat.lt_of_lt_of_le ih hu
        | some d' =>
          rw [hd'] at ih
          show _ ∨ Lasts _ (h.room d')
          rw [hsame.room, room_save, if_neg (by rw [hg.keyed id d' hd', hid]; exact e)]
          exact ih
    | remove d n hd hx he hdue hn hbare hsame =>
      have hid := hx.same.id
      have e : h.calls id = if id = d.id then none else g.calls id := by
        rw [hsame.calls]; show (if id = n.call.id then _ else _) = _; rw [hid]; rfl
      rw [e]
      split
      · rename_i e; subst e
        rw [hd] at ih
        have h1 := due_created (hg.good _ _ hd).bounded he hdue hb
        have h2 : c.createdAt ≤ d.createdAt := by
          rcases ih with ih | ih
          · exact Nat.le_of_lt ih
          · exact Nat.le_of_eq ih.same.createdAt.symm
        exact Nat.lt_of_le_of_lt h2 h1
      · rename_i e
        cases hd' : g.calls id with
        | none => rw [hd'] at ih; exact Nat.lt_of_lt_of_le ih hu
        | some d' =>
          rw [hd'] at ih
          show _ ∨ Lasts _ (h.room d')
          have hr : (g.remove n).room d' = g.room d' := by
            have := room_save (f := g) (n := n) (xs := []) (c := d')
            rw [if_neg (by rw [hg.keyed id d' hd', hid]; exact e)] at this
            exact this
          rw [hsame.room, hr]
          exact ih

/-- Two States that hold the same call: the epoch grew with every change of the roster, a member's seat
or a media key, and an equal epoch means an equal roster. -/
theorem History.epoch {f g : State A} {t u : Nat} (hs : Sound f t) (h : History f t g u) {id : CallId}
    {c d : Call} (hc : f.calls id = some c) (hd : g.calls id = some d) (ht : d.createdAt = c.createdAt) :
    c.epoch ≤ d.epoch ∧ (d.epoch = c.epoch → SameRoster (f.room c) (g.room d)) := by
  have := h.call hs hc
  rw [hd] at this
  rcases this with hx | hx
  · exact absurd ht (Nat.ne_of_gt hx)
  · exact ⟨hx.epoch, hx.names⟩

/-- In one private call an account never takes a seat twice with the same participation sequence. -/
theorem History.sequence {f f' g : State A} {ctx ctx' : Ctx A} {u : Nat} {id : CallId} {c d : Call}
    {n n' : Room} {fav fav' xs xs' : List AccountId} {a : AccountId} {s s' : Seat}
    (hp : c.isPrivate = true) (hx : Change ctx.now (f.room c) fav n xs)
    (h2 : Rows.get n.seats a = some s) (h3 : s.page.isSome = true)
    (hf : Sound f' ctx.now) (hf' : f'.calls id = some n.call) (hr : f'.room n.call = n)
    (h : History f' ctx.now g u)
    (hd : g.calls id = some d) (ht : d.createdAt = c.createdAt)
    (hx' : Change ctx'.now (g.room d) fav' n' xs') (h1' : (g.room d).sits a = false)
    (h2' : Rows.get n'.seats a = some s') (h3' : s'.page.isSome = true)
    (ho : n'.call.ended = false) : s.sequence < s'.sequence := by
  have hpn : n.call.isPrivate = true := hx.same.isPrivate.trans hp
  have hl := h.call hf hf'
  rw [hd] at hl
  have hl : Lasts n (g.room d) := by
    rcases hl with hl | hl
    · rw [ht, hx.same.createdAt] at hl; exact absurd hl (Nat.lt_irrefl _)
    · rw [hr] at hl; exact hl
  have hdo : (g.room d).call.ended = false := by
    cases he : (g.room d).call.ended
    · rfl
    · exact absurd ((hx'.same.ended he).1.symm.trans ho) (by simp)
  have hno : n.call.ended = false := by
    cases he : n.call.ended
    · rfl
    · exact absurd ((hl.same.ended he).1.symm.trans hdo) (by simp)
  have e1 : n.nextSequence a = s.sequence + 1 := by
    rw [nextSequence_of h2]; unfold Seat.present; rw [if_pos h3]
  have e2 := hl.sequence hpn hdo a
  have hk := ((h.sound hf).good id d hd).rows
  obtain ⟨s2, h4, _, e3⟩ := hx'.seats_with hk h1' (sits_iff.2 ⟨s', h2', h3'⟩)
  rw [h2'] at h4; cases h4
  omega

end Iroha.Isi.KaigiSession
