import Iroha.Isi.KaigiSession.History

/-! Who can take a seat. An account that the host removed has no seat and gets none until the host
decides in its favour. Departures, removals and the end of a call are never refused for lack of room. -/

namespace Iroha.Isi.KaigiSession
open Iroha.Isi.Kaigi (CallId Hop Manifest Lineage UsageArgs RosterArgs EndArgs)

variable {A : Type}

/-! ## Rows of one lineage -/

theorem Rows.sum_perm {β : Type} {f : β → Nat} {x y : Rows β} (h : x.Perm y) : Rows.sum f x = Rows.sum f y := by
  induction h with
  | nil => rfl
  | cons a _ ih => obtain ⟨_, v⟩ := a; simp only [Rows.sum, ih]
  | swap a b _ => obtain ⟨_, v⟩ := a; obtain ⟨_, u⟩ := b; simp only [Rows.sum]; omega
  | trans _ _ h1 h2 => exact h1.trans h2

/-- A lineage has at most one live row. -/
theorem seatsInLineage_single {seats : Rows Seat} (hs : Rows.Sorted seats) {lin : List AccountId}
    {xs : Rows Seat} (h : seatsInLineage seats lin = some xs) {a b : AccountId} {s t : Seat}
    (ha : (a, s) ∈ xs) (hb : (b, t) ∈ xs) (hp : s.page.isSome = true) (hq : t.page.isSome = true) :
    a = b := by
  have k := seatsInLineage_ranked hs h
  unfold seatsInLineage at h
  dsimp only at h
  split at h
  · rename_i hle
    cases h
    have hm : Rows.Sorted (seats.filter fun x => lin.contains x.1) := hs.sublist List.filter_sublist
    have hp' := rankSort_perm (seats.filter fun x => lin.contains x.1)
    have g1 := Rows.get_of_mem hm (hp'.mem_iff.1 ha)
    have g2 := Rows.get_of_mem hm (hp'.mem_iff.1 hb)
    rcases Decidable.em (a = b) with e | e
    · exact e
    · have h1 := Rows.sum_del hm Seat.present a
      have h2 : Rows.get (Rows.del (seats.filter fun x => lin.contains x.1) a) b = some t := by
        rw [Rows.get_del hm, if_neg (Ne.symm e), g2]
      have h3 := Rows.le_sum (f := Seat.present) h2
      rw [g1, Option.map_some, Option.getD_some] at h1
      unfold Seat.present at h1 h3
      rw [if_pos hp] at h1
      rw [if_pos hq] at h3
      unfold Seat.present at hle
      omega
  · cases h

/-! ## Removed accounts -/

/-- No ID of the lineage can take a seat: an authenticated room holds no invitation and no seat for it,
or a public room bans it. -/
def Barred (r : Room) (lin : List AccountId) : Prop :=
  (r.call.authenticated = true → ∀ o s, Rows.get r.seats o = some s → lin.contains o = true →
    s.page = none ∧ s.admission ≠ .invited) ∧
  (r.call.authenticated = false → ∃ o s, Rows.get r.seats o = some s ∧ lin.contains o = true ∧
    s.admission = .banned)

/-- A barred lineage cannot enter. -/
theorem Enters.not_barred {ctx : Ctx A} {w : World (State A)} {r n : Room} {who : AccountId}
    {x : Kaigi.Artifacts} {lin : List AccountId} {xs : Rows Seat} (h : Enters ctx w r who x lin xs n)
    (k : r.Ok) : ¬Barred r lin := by
  rintro ⟨h1, h2⟩
  have kr := seatsInLineage_ranked k.seatsSorted h.rows
  have ha := h.admitted
  have hp := h.absent
  cases hr : r.call.authenticated
  · obtain ⟨o, s, h3, h4, h5⟩ := h2 hr
    have hm := (kr.mem o s).2 ⟨h3, h4⟩
    cases xs with
    | nil => cases hm
    | cons d t =>
      have hd := kr.head _ hm
      change admits _ d.2.admission = true at ha
      change d.2.page = none at hp
      have hs : s.rank ≤ 1 := by
        unfold Seat.rank; split
        · exact Nat.zero_le _
        · rw [h5]; exact Nat.le_refl _
      have hle : d.2.rank ≤ 1 := Nat.le_trans hd hs
      rw [hr] at ha
      unfold Seat.rank at hle
      rw [hp] at hle
      unfold admits at ha
      cases hda : d.2.admission <;> rw [hda] at hle ha
      · exact absurd hle (by decide)
      · exact absurd hle (by decide)
      · exact absurd ha (by decide)
  · rw [hr] at ha
    cases xs with
    | nil => exact absurd ha (by simp [decisive, admits])
    | cons d t =>
      obtain ⟨o, s⟩ := d
      obtain ⟨h3, h4⟩ := (kr.mem o s).1 List.mem_cons_self
      exact (h1 hr o s h3 h4).2 (by simpa [decisive, admits] using ha)

/-- `JoinKaigi` for the signer itself is refused while its lineage is barred. -/
theorem barred_refused {ctx : Ctx A} {who : AccountId} {a : RosterArgs} {w : World (State A)} {r : Room}
    {lin : List AccountId} (k : r.Ok) (hs : who = a.participant)
    (hl : currentLineage w.fam.base.lineage w.ledger who = some lin) (hb : Barred r lin) :
    joinBody ctx who a w r = none := by
  cases h : joinBody ctx who a w r with
  | none => rfl
  | some e =>
    obtain ⟨_, h⟩ := joinBody_eq.1 h
    cases h with
    | enter lin' xs n _ hc _ =>
      have := hc.lineage; rw [hl] at this; cases this
      exact absurd hb (hc.not_barred k)
    | invite _ _ hn => exact absurd hs hn

/-- After an accepted removal no ID of the lineage has a seat, and the lineage is barred. It does not
matter whether the account was a member, invited or absent at that moment. -/
theorem evict_bars {ctx : Ctx A} {a : AccountId} {w : World (State A)} {r : Room} {e : Edit}
    (k : r.Ok) (hg : Forest w.fam.base.lineage) (ho : openAt ctx.now r.call = true)
    (h : evictBody ctx a w r = some e) :
    Barred (e.room.getD r) (evictionLineage w.fam.base.lineage a) ∧
      ∀ o, (evictionLineage w.fam.base.lineage a).contains o = true → (e.room.getD r).sits o = false := by
  obtain ⟨hh, xs, hx, h⟩ := (evictBody_eq k.seatsSorted).1 h
  have o1 := (open_facts ho).1
  have kr := seatsInLineage_ranked k.seatsSorted hx
  have hcl := clearAll_eq (d := .invited) k.seatsSorted k.retained kr.distinct kr.current.mem
  have clear : ∀ o s, (evictionLineage w.fam.base.lineage a).contains o = true →
      Rows.get (withdrawn r .invited xs).seats o = some s → (s.page = none → s.admission ≠ .invited) := by
    intro o s ho hs hp
    have hw := get_clearRows (b := r.call.isPrivate) (d := .invited) k.seatsSorted kr.current o
    change Rows.get (clearRows _ _ xs r.seats) o = some s at hs
    rw [hs] at hw
    split at hw
    · cases hs0 : Rows.get r.seats o with
      | none => rw [hs0] at hw; cases hw
      | some s0 =>
        rw [hs0, Option.bind_some] at hw
        obtain ⟨_, h2, ⟨rfl, h3⟩ | ⟨_, _, h3, _⟩⟩ := cleared_some hw.symm
        · exact fun h => h3 ⟨hp, h⟩
        · rw [h3]; simp
    · rename_i hn
      exact absurd (List.mem_map.2 ⟨_, (kr.mem o s).2 ⟨hw.symm, ho⟩, rfl⟩) hn
  cases h with
  | member o s q n hl hq hn he =>
    subst he
    rw [hcl] at hq; cases hq
    obtain ⟨h1, hoin, p, h3⟩ := liveRow_some kr hl
    have hm : (o, s) ∈ xs := (kr.mem o s).2 ⟨h1, hoin⟩
    have hq := withdrawn_ok k o1 (d := .invited) kr.current
    have h1' := get_clearRows_live (b := r.call.isPrivate) (d := .invited) k.seatsSorted kr.current h1 h3
    obtain ⟨_, _, rfl⟩ := (vacate_iff hq o1 h1' h3).1 hn
    have off : ∀ b, (evictionLineage w.fam.base.lineage a).contains b = true →
        (vacated (withdrawn r .invited xs) o s p (evictDecision r) ctx.now).sits b = false := by
      intro b hb
      rw [sits_vacated hq.seatsSorted]
      by_cases e : b = o
      · subst e; simp
      · rw [bne_iff_ne.2 e, Bool.true_and, sits_withdrawn k.seatsSorted kr.current]
        cases hs : r.sits b
        · rfl
        · obtain ⟨t, h4, h5⟩ := sits_iff.1 hs
          exact absurd (seatsInLineage_single k.seatsSorted hx ((kr.mem b t).2 ⟨h4, hb⟩) hm h5
            (by rw [h3]; rfl)) e
    refine ⟨⟨fun hr b t hb hbl => ?_, fun hr => ?_⟩, off⟩
    · have hp : t.page = none := by
        have := (sits_of hb).symm.trans (off b hbl)
        simpa using this
      refine ⟨hp, ?_⟩
      change Rows.get (keepRows _ (withdrawn r .invited xs).seats o _) b = some t at hb
      rw [get_keepRows hq.seatsSorted] at hb
      split at hb
      · split at hb
        · cases hb
        · cases hb; exact evictDecision_ne r
      · exact clear b t hbl hb hp
    · have hr' : r.call.authenticated = false := hr
      have hd : evictDecision r = .banned := by unfold evictDecision; rw [hr']; rfl
      refine ⟨o, leftSeat s .banned, ?_, hoin, rfl⟩
      show Rows.get (keepRows _ (withdrawn r .invited xs).seats o _) o = _
      rw [get_keepRows hq.seatsSorted, if_pos rfl, hd, if_neg (by simp [leftSeat, Seat.vacant])]
  | invitation q hl hi hq he =>
    subst he
    rw [hcl] at hq; cases hq
    have off : ∀ b, (evictionLineage w.fam.base.lineage a).contains b = true →
        (withdrawn r .invited xs).sits b = false := by
      intro b hb
      rw [sits_withdrawn k.seatsSorted kr.current]
      cases hs : r.sits b
      · rfl
      · obtain ⟨t, h4, h5⟩ := sits_iff.1 hs
        rw [hl _ ((kr.mem b t).2 ⟨h4, hb⟩)] at h5; cases h5
    refine ⟨⟨fun hr b t hb hbl => ?_, fun hr => ?_⟩, off⟩
    · have hp : t.page = none := by
        have := (sits_of hb).symm.trans (off b hbl)
        simpa using this
      exact ⟨hp, clear b t hbl hb hp⟩
    · obtain ⟨⟨b, t⟩, hy, hi⟩ := hi
      have := (k.seat o1 b t ((kr.mem b t).1 hy).1).invited hi
      rw [show r.call.authenticated = false from hr] at this; cases this
  | banned hr hl d hd hb he =>
    subst he
    obtain ⟨o, s⟩ := d
    have hm := List.mem_of_mem_head? hd
    obtain ⟨h1, h2⟩ := (kr.mem o s).1 hm
    refine ⟨⟨fun hr' => absurd (hr.symm.trans hr') (by simp), fun _ => ⟨o, s, h1, h2, hb⟩⟩, fun b hb => ?_⟩
    show r.sits b = false
    cases hs : r.sits b
    · rfl
    · obtain ⟨t, h4, h5⟩ := sits_iff.1 hs
      rw [(hl _ ((kr.mem b t).2 ⟨h4, hb⟩)).1] at h5; cases h5
  | ban hr hl d hd hb n hn he =>
    subst he
    have key : ∃ b, (evictionLineage w.fam.base.lineage a).contains b = true ∧
        d = decisive r (evictionLineage w.fam.base.lineage a) b xs := by
      rcases hd with hd | ⟨rfl, b, hb', rfl⟩
      · exact ⟨a, evictionLineage_named .., by unfold decisive; rw [hd]; rfl⟩
      · exact ⟨b, evictionLineage_current hg hb', rfl⟩
    obtain ⟨b, hb', rfl⟩ := key
    obtain ⟨ha, hm⟩ := decisive_arrival k.seatsSorted hb' hx
    have hp : (decisive r (evictionLineage w.fam.base.lineage a) b xs).2.page = none := by
      cases xs with
      | nil => rfl
      | cons d t => exact (hl d List.mem_cons_self).1
    obtain ⟨_, rfl⟩ := (retain_keep_iff k ha (by simp [Seat.vacant])).1 hn
    refine ⟨⟨fun hr' => absurd (hr.symm.trans hr') (by simp), fun _ => ⟨_,
      { (decisive r (evictionLineage w.fam.base.lineage a) b xs).2 with admission := .banned }, ?_, hm, rfl⟩⟩,
      fun b hb => ?_⟩
    · show Rows.get (Rows.set r.seats _ _) _ = _
      rw [Rows.get_set, if_pos rfl]
    · show (seated r _ _).sits b = false
      rw [sits_seated ha hp]
      cases hs : r.sits b
      · rfl
      · obtain ⟨t, h4, h5⟩ := sits_iff.1 hs
        rw [(hl _ ((kr.mem b t).2 ⟨h4, hb⟩)).1] at h5; cases h5

/-! ## Only the host lifts it -/

/-- Rows after some decisions were withdrawn say no more than before. -/
theorem withdrawn_row {r : Room} (k : r.Ok) {d : Admission} {xs : Rows Seat} (hx : Current r.seats xs)
    {o : AccountId} {t : Seat} (h : Rows.get (withdrawn r d xs).seats o = some t) :
    ∃ s, Rows.get r.seats o = some s ∧ t.page = s.page ∧ (t.admission = s.admission ∨ t.admission = .undecided) := by
  obtain ⟨s, h1, h2⟩ := get_clearRows_some k.seatsSorted hx h
  rcases h2 with rfl | h2
  · exact ⟨t, h1, rfl, .inl rfl⟩
  · obtain ⟨_, h3, ⟨rfl, _⟩ | ⟨_, _, h4, _⟩⟩ := cleared_some h2
    · exact ⟨t, h1, rfl, .inl rfl⟩
    · exact ⟨s, h1, h3, .inr h4⟩

theorem withdrawn_other {r : Room} (k : r.Ok) {d : Admission} {xs : Rows Seat} (hx : Current r.seats xs)
    {o : AccountId} {s : Seat} (h : Rows.get r.seats o = some s) (hd : s.admission ≠ d ∨ o ∉ xs.map (·.1)) :
    Rows.get (withdrawn r d xs).seats o = some s := by
  show Rows.get (clearRows _ _ xs r.seats) o = _
  rw [get_clearRows k.seatsSorted hx]
  split
  · rename_i hm
    rcases hd with hd | hd
    · rw [h, Option.bind_some]; unfold cleared; rw [if_neg (fun e => hd e.2)]
    · exact absurd hm hd
  · exact h

/-- While the call is open, a barred lineage stays barred through every instruction that does not decide
in favour of one of its IDs. -/
theorem Change.barred {now : Nat} {r n : Room} {fav xs : List AccountId} (h : Change now r fav n xs)
    (g : r.Good now) (hn : n.call.ended = false) {lin : List AccountId}
    (hf : ∀ o ∈ fav, lin.contains o = false) (hb : Barred r lin) : Barred n lin := by
  have k := g.rows
  have hauth := h.same.authenticated
  obtain ⟨b1, b2⟩ := hb
  -- one row at a time
  suffices hrow : ∀ o, lin.contains o = true →
      (∀ t, Rows.get n.seats o = some t → r.call.authenticated = true → t.page = none ∧ t.admission ≠ .invited) ∧
      (∀ s, Rows.get r.seats o = some s → s.admission = .banned → r.call.authenticated = false →
        ∃ t, Rows.get n.seats o = some t ∧ t.admission = .banned) by
    refine ⟨fun ha o t ht ho => (hrow o ho).1 t ht (hauth ▸ ha), fun ha => ?_⟩
    obtain ⟨o, s, h1, h2, h3⟩ := b2 (hauth ▸ ha)
    obtain ⟨t, h4, h5⟩ := (hrow o h2).2 s h1 h3 (hauth ▸ ha)
    exact ⟨o, t, h4, h2, h5⟩
  intro o hol
  have wd : ∀ {d : Admission} {ys : Rows Seat}, Current r.seats ys → (d ≠ .banned ∨ o ∉ ys.map (·.1)) →
      (∀ t, Rows.get (withdrawn r d ys).seats o = some t → r.call.authenticated = true →
        t.page = none ∧ t.admission ≠ .invited) ∧
      (∀ s, Rows.get r.seats o = some s → s.admission = .banned → r.call.authenticated = false →
        ∃ t, Rows.get (withdrawn r d ys).seats o = some t ∧ t.admission = .banned) := by
    intro d ys hy hd
    refine ⟨fun t ht ha => ?_, fun s hs hsb _ => ⟨s, withdrawn_other k hy hs ?_, hsb⟩⟩
    · obtain ⟨s, h1, h2, h3⟩ := withdrawn_row k hy ht
      have := b1 ha o s h1 hol
      refine ⟨h2.trans this.1, ?_⟩
      rcases h3 with h3 | h3 <;> rw [h3]
      · exact this.2
      · simp
    · rcases hd with hd | hd
      · exact .inl (by rw [hsb]; exact Ne.symm hd)
      · exact .inr hd
  have same : ∀ {m : Room}, m.seats = r.seats →
      (∀ t, Rows.get m.seats o = some t → r.call.authenticated = true → t.page = none ∧ t.admission ≠ .invited) ∧
      (∀ s, Rows.get r.seats o = some s → s.admission = .banned → r.call.authenticated = false →
        ∃ t, Rows.get m.seats o = some t ∧ t.admission = .banned) := by
    intro m e; rw [e]; exact ⟨fun t ht ha => b1 ha o t ht hol, fun s hs hb _ => ⟨s, hs, hb⟩⟩
  -- writing another row, or a ban, over a room whose rows are in order
  have set : ∀ {owner : AccountId} {s : Seat} {others : Rows Seat} {fresh : Bool} {d : Admission},
      Arrival r owner s others fresh → s.page = none → (o ≠ owner ∨ d = .banned ∧ r.call.authenticated = false) →
      (∀ t, Rows.get (seated r owner { s with admission := d }).seats o = some t → r.call.authenticated = true →
        t.page = none ∧ t.admission ≠ .invited) ∧
      (∀ s', Rows.get r.seats o = some s' → s'.admission = .banned → r.call.authenticated = false →
        ∃ t, Rows.get (seated r owner { s with admission := d }).seats o = some t ∧ t.admission = .banned) := by
    intro owner s others fresh d ha hp hd
    have hget : Rows.get (seated r owner { s with admission := d }).seats o = _ := Rows.get_set ..
    rw [hget]
    split
    · rename_i e
      obtain ⟨rfl, hr⟩ := hd.resolve_left (fun h => h e)
      exact ⟨fun t _ ha => absurd (hr.symm.trans ha) (by simp), fun _ _ _ _ => ⟨_, rfl, rfl⟩⟩
    · exact ⟨fun t ht ha => b1 ha o t ht hol, fun s' hs hb _ => ⟨s', hs, hb⟩⟩
  have vac : ∀ {q : Room} {owner : AccountId} {s : Seat} {p : Nat} {d : Admission}, q.Ok →
      q.call.ended = false → q.call.authenticated = r.call.authenticated → Rows.get q.seats owner = some s →
      s.page = some p → d ≠ .invited →
      ((∀ t, Rows.get q.seats o = some t → r.call.authenticated = true → t.page = none ∧ t.admission ≠ .invited) ∧
        (∀ s, Rows.get r.seats o = some s → s.admission = .banned → r.call.authenticated = false →
          ∃ t, Rows.get q.seats o = some t ∧ t.admission = .banned)) →
      (∀ t, Rows.get (vacated q owner s p d now).seats o = some t → r.call.authenticated = true →
        t.page = none ∧ t.admission ≠ .invited) ∧
      (∀ s', Rows.get r.seats o = some s' → s'.admission = .banned → r.call.authenticated = false →
        ∃ t, Rows.get (vacated q owner s p d now).seats o = some t ∧ t.admission = .banned) := by
    intro q owner s p d kq hq _ hg hp hd h0
    have hget : Rows.get (vacated q owner s p d now).seats o = _ :=
      get_keepRows (p := q.call.isPrivate) kq.seatsSorted owner o (leftSeat s d)
    rw [hget]
    split
    · rename_i e; subst e
      refine ⟨fun t ht _ => ?_, fun s' hs hb ha => ?_⟩
      · split at ht
        · cases ht
        · cases ht; exact ⟨rfl, hd⟩
      · obtain ⟨t, h1, h2⟩ := h0.2 s' hs hb ha
        rw [hg] at h1; cases h1
        have := ((kq.seat hq o s hg).live p hp).1
        rw [h2] at this; cases this
    · exact h0
  cases h with
  | @enter owner s others fresh commitment ho ha hpg hd hs hh hc he hno =>
    have hget : Rows.get (entered r owner s others commitment now).seats o = _ := Rows.get_set ..
    rw [hget]
    split
    · rename_i e; subst e
      refine ⟨fun _ _ hr => ?_, fun s' hs' hb' hr => ?_⟩
      · rw [hr] at hd
        have hi : s.admission = .invited := by simpa [admits] using hd
        rcases ha.facts.2.2 with h1 | ⟨_, rfl⟩
        · exact absurd hi (b1 hr o s h1 hol).2
        · cases hi
      · rw [hr] at hd
        rcases ha.facts.2.2 with h1 | ⟨h1, _⟩
        · rw [h1] at hs'; cases hs'
          rw [hb'] at hd; cases hd
        · rw [h1] at hs'; cases hs'
    · exact wd ha.facts.1 (.inl (by simp))
  | @invite owner s others fresh ho ha hpg hd hr hh =>
    refine set ha hpg (.inl ?_)
    rintro rfl
    rw [hf o (List.mem_singleton_self _)] at hol; cases hol
  | @lift ys ho hr hx =>
    refine wd hx (.inr fun hm => ?_)
    rw [hf o hm] at hol; cases hol
  | depart ho hg hpg => exact vac k (open_facts ho).1 rfl hg hpg (by simp) (same (m := r) rfl)
  | evict ho hx hg hpg =>
    have o1 := (open_facts ho).1
    exact vac (withdrawn_ok k o1 hx) o1 rfl (get_clearRows_live k.seatsSorted hx hg hpg) hpg
      (evictDecision_ne r) (wd hx (.inl (by simp)))
  | uninvite ho hx => exact wd hx (.inl (by simp))
  | ban ho ha hpg hr => exact set ha hpg (.inr ⟨rfl, hr⟩)
  | close => cases hn
  | prune ho => exact absurd (ho.symm.trans hn) (by simp)
  | _ => exact same rfl

/-- An accepted instruction on a call that stays open either keeps a lineage barred, or it is a
`JoinKaigi` by which the host names an account of that lineage. -/
theorem Op.barred {ctx : Ctx A} {who : AccountId} {o : Op} {w w' : World (State A)} {u : Unit}
    (hs : Sound w.fam ctx.now) (hg : Forest w.fam.base.lineage) (h : (o.exec ctx who).run w = .ok (u, w'))
    {id : CallId} {c d : Call} (hc : w.fam.calls id = some c) (hd : w'.fam.calls id = some d)
    (ho : d.ended = false) {lin : List AccountId} (hb : Barred (w.fam.room c) lin) :
    Barred (w'.fam.room d) lin ∨ ∃ a, o = .join a ∧ who ≠ a.participant ∧ isHost w who c.host = true ∧
      ∃ lin', currentLineage w.fam.base.lineage w.ledger a.participant = some lin' ∧
        ∃ x, lin.contains x = true ∧ lin'.contains x = true := by
  -- the row that the instruction favours, if it favours any
  by_cases hj : ∃ a, o = .join a ∧ who ≠ a.participant ∧ isHost w who c.host = true ∧
      ∃ lin', currentLineage w.fam.base.lineage w.ledger a.participant = some lin' ∧
        ∃ x, lin.contains x = true ∧ lin'.contains x = true
  · exact .inr hj
  refine .inl ?_
  have hid := hs.keyed id c hc
  -- an edit that favours nobody of the lineage
  have edited : ∀ {i : CallId} {body : Body A} {c' : Call} {e : Edit} {fav : List AccountId},
      Edited ctx i body w w' c' e → e.Acts ctx.now (w.fam.room c') fav →
      (i = id → ∀ y ∈ fav, lin.contains y = false) → Barred (w'.fam.room d) lin := by
    intro i body c' e fav hE hA hf
    have hid' := hs.keyed i c' hE.loaded.2
    have hr := hE.result
    subst hr
    change (e.effect w.fam).calls id = some d at hd
    show Barred ((e.effect w.fam).room d) lin
    unfold Edit.effect at hd ⊢
    rcases hA with hr | ⟨n, hr, hx, _⟩
    · rw [hr] at hd ⊢
      change w.fam.calls id = some d at hd
      rw [hc] at hd; cases hd; exact hb
    · rw [hr] at hd ⊢
      change (if id = n.call.id then some n.call else w.fam.calls id) = some d at hd
      show Barred (((({ w.fam with base := e.base w.fam.base } : State A).save n).sync n e.touched).room d) lin
      rw [room_save]
      have hni : n.call.id = i := hx.same.id.trans hid'
      by_cases hi : id = i
      · subst hi
        rw [if_pos hni.symm] at hd; cases hd
        rw [if_pos rfl]
        have : c' = c := by have := hE.loaded.2; rw [hc] at this; exact (Option.some.inj this).symm
        subst this
        exact hx.barred (hs.good _ _ hc) ho (hf rfl) hb
      · rw [if_neg (fun h => hi (h.trans hni))] at hd
        rw [hc] at hd; cases hd
        rw [if_neg (fun h => hi (hid.symm.trans (h.trans hni)))]
        exact hb
  have good : ∀ {i : CallId} {c' : Call}, Loaded w i c' → (w.fam.room c').Ok :=
    fun {i c'} hl => (hs.good i c' hl.2).rows
  -- a change that leaves every seat row alone
  have rest : ∀ {f : State A}, w'.fam = f → (∀ i, f.seats i = w.fam.seats i) →
      (∀ d, f.calls id = some d → d.authenticated = c.authenticated ∧ d.id = c.id) →
      Barred (w'.fam.room d) lin := by
    intro f hf h1 h2
    rw [hf] at hd ⊢
    obtain ⟨h3, h4⟩ := h2 d hd
    have : (f.room d).seats = (w.fam.room c).seats := by
      show f.seats d.id = w.fam.seats c.id
      rw [h1, h4]
    exact ⟨fun ha o s hs => hb.1 (h3 ▸ ha) o s (this ▸ hs), fun ha => by
      obtain ⟨o, s, hs, hr⟩ := hb.2 (h3 ▸ ha)
      exact ⟨o, s, this ▸ hs, hr⟩⟩
  cases o with
  | create a =>
    obtain ⟨c', _, h1, h2, rfl⟩ := create_ok.1 h
    obtain ⟨m, _, rfl⟩ := h1.route
    have hne : id ≠ a.id := by rintro rfl; rw [h1.unused.1] at hc; cases hc
    refine rest rfl (fun i => ?_) fun d hd => ?_
    · show put w.fam.seats a.id (w.fam.seats a.id) i = _
      rw [put_same rfl]
    · change (if id = a.id then _ else w.fam.calls id) = some d at hd
      rw [if_neg hne, hc] at hd; cases hd; exact ⟨rfl, rfl⟩
  | join a =>
    obtain ⟨c', e, h⟩ := join_ok.1 h
    obtain ⟨fav, hA, hf⟩ := joinBody_acts (good h.loaded) h.action
    refine edited h hA fun hi y hy => ?_
    cases hl : lin.contains y
    · rfl
    · exfalso
      rcases hf with rfl | ⟨h1, h2, lin', h3, h4⟩
      · cases hy
      · have : c' = c := by
          have := h.loaded.2; rw [hi, hc] at this; exact (Option.some.inj this).symm
        subst this
        exact hj ⟨a, rfl, h1, h2, lin', h3, y, hl, h4 y hy⟩
  | leave a => obtain ⟨c', e, h⟩ := leave_ok.1 h
               exact edited h (leaveBody_acts (good h.loaded) hg h.action) (fun _ _ h => (nomatch h))
  | finish a => obtain ⟨c', e, h⟩ := endCall_ok.1 h
                exact edited h (endBody_acts h.action) (fun _ _ h => (nomatch h))
  | usage a => obtain ⟨c', e, h⟩ := recordUsage_ok.1 h
               exact edited h (usageBody_acts h.action) (fun _ _ h => (nomatch h))
  | route i m => obtain ⟨c', e, h⟩ := setRoute_ok.1 h
                 exact edited h (routeBody_acts h.action) (fun _ _ h => (nomatch h))
  | health a => obtain ⟨c', e, h⟩ := reportHealth_ok.1 h
                exact edited h (healthBody_acts h.action) (fun _ _ h => (nomatch h))
  | mediaKey i key => obtain ⟨c', e, h⟩ := setMediaKey_ok.1 h
                      exact edited h (mediaKeyBody_acts (good h.loaded) h.action) (fun _ _ h => (nomatch h))
  | tariff i t => obtain ⟨c', e, h⟩ := setTariff_ok.1 h
                  exact edited h (tariffBody_acts h.action) (fun _ _ h => (nomatch h))
  | fund a =>
    obtain ⟨c', owner, x, m, h⟩ := fund_ok.1 h
    have hid' := hs.keyed _ c' h.loaded.2
    obtain ⟨_, ⟨y, hy⟩, _⟩ := h.moved.frame
    rcases h.result with ⟨_, _, _, _, rfl⟩ | ⟨_, rfl⟩
    · refine rest rfl (fun i => ?_) fun d hd => ?_
      · show put m.fam.seats c'.id (w.fam.seats c'.id) i = _
        rw [hy]; exact congrFun (put_same rfl) i
      · change (if id = c'.id then some _ else m.fam.calls id) = some d at hd
        rw [hy] at hd
        split at hd
        · rename_i e
          cases hd
          have hl := h.loaded.2
          rw [← hid', ← e, hc] at hl; cases hl; exact ⟨rfl, rfl⟩
        · change w.fam.calls id = some d at hd
          rw [hc] at hd; cases hd; exact ⟨rfl, rfl⟩
    · refine rest rfl (fun i => ?_) fun d hd => ?_
      · show m.fam.seats i = _
        rw [hy]
      · change m.fam.calls id = some d at hd
        rw [hy] at hd
        change w.fam.calls id = some d at hd
        rw [hc] at hd; cases hd; exact ⟨rfl, rfl⟩
  | claim i v =>
    obtain ⟨c', t, x, credited, owed, m, h⟩ := claim_ok.1 h
    obtain ⟨_, ⟨y, hy⟩, _⟩ := h.paid.frame
    refine rest (congrArg World.fam h.result) (fun i => ?_) fun d hd => ?_
    · show m.fam.seats i = _
      rw [hy]
    · change m.fam.calls id = some d at hd
      rw [hy] at hd
      change w.fam.calls id = some d at hd
      rw [hc] at hd; cases hd; exact ⟨rfl, rfl⟩
  | refund i payer =>
    obtain ⟨c', t, x, left, m, h⟩ := refund_ok.1 h
    have hid' := hs.keyed _ c' h.loaded.2
    obtain ⟨_, ⟨y, hy⟩, _⟩ := h.paid.frame
    refine rest (congrArg World.fam h.result) (fun i => ?_) fun d hd => ?_
    · show put m.fam.seats c'.id (w.fam.seats c'.id) i = _
      rw [hy]; exact congrFun (put_same rfl) i
    · change (if id = c'.id then some _ else m.fam.calls id) = some d at hd
      rw [hy] at hd
      split at hd
      · rename_i e
        cases hd
        have hl := h.loaded.2
        rw [← hid', ← e, hc] at hl; cases hl; exact ⟨rfl, rfl⟩
      · change w.fam.calls id = some d at hd
        rw [hc] at hd; cases hd; exact ⟨rfl, rfl⟩
  | prune i =>
    obtain ⟨c', n, h⟩ := prune_ok.1 h
    have hid' := hs.keyed _ c' h.loaded.2
    obtain ⟨hn, hx⟩ := h.change (good h.loaded)
    have hni : n.call.id = i := hx.same.id.trans hid'
    have hne : id ≠ i := by
      rintro rfl
      have hl := h.loaded.2
      rw [hc] at hl; cases hl
      rcases h.result with ⟨_, rfl⟩ | ⟨_, _, _, rfl⟩
      · change (if id = n.call.id then none else w.fam.calls id) = some d at hd
        rw [if_pos hni.symm] at hd; cases hd
      · change (if id = n.call.id then some n.call else w.fam.calls id) = some d at hd
        rw [if_pos hni.symm] at hd; cases hd
        exact absurd ((hx.same.ended h.ended).1.symm.trans ho) (by simp)
    have key : ∀ {f : State A} (b : Option Call), w'.fam = f →
        f.calls = put w.fam.calls n.call.id b → f.seats = put w.fam.seats n.call.id n.seats →
        Barred (w'.fam.room d) lin := by
      intro f b h1 h2 h3
      rw [h1] at hd ⊢
      rw [h2, put_other _ _ (fun h => hne (h.trans hni)), hc] at hd
      cases hd
      have : (f.room c).seats = (w.fam.room c).seats := by
        show f.seats c.id = w.fam.seats c.id
        rw [h3, put_other _ _ (fun h => hne (hid.symm.trans (h.trans hni)))]
      exact ⟨fun ha o s hs => hb.1 ha o s (this ▸ hs), fun ha => by
        obtain ⟨o, s, hs, hr⟩ := hb.2 ha
        exact ⟨o, s, this ▸ hs, hr⟩⟩
    rcases h.result with ⟨_, rfl⟩ | ⟨_, _, _, rfl⟩
    · exact key none rfl rfl rfl
    · exact key (some n.call) rfl rfl rfl

end Iroha.Isi.KaigiSession
