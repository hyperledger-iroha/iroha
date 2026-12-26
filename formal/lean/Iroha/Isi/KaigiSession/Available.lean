import Iroha.Isi.KaigiSession.Admission

/-! Instructions that must always go through: a member's departure, the host's removal, the end of a
call and the removal of its rows. And what a returning payer finds. -/

namespace Iroha.Isi.KaigiSession
open Iroha.Isi.Kaigi (CallId Hop Manifest Lineage UsageArgs RosterArgs EndArgs)

variable {A : Type}

/-- The instance of a stored call is the hash that `KaigiCallV1::check` computes. Every write checks it
and nothing changes its inputs (`SameCall`). -/
def Instanced (ctx : Ctx A) (c : Call) : Prop := c.inst = ctx.instanceOf c.id c.host c.createdAt

theorem storable_iff {ctx : Ctx A} {c : Call} : storable ctx c = true ↔ Instanced ctx c ∧ c.Bounded := by
  simp only [storable, Instanced, Bool.and_eq_true, beq_iff_eq, Call.check_iff]

theorem SameCall.instanced {ctx : Ctx A} {c d : Call} (h : SameCall c d) (hi : Instanced ctx c) :
    Instanced ctx d := by
  unfold Instanced; rw [h.inst, h.id, h.host, h.createdAt]; exact hi

/-- An accepted body over a stored call is an accepted instruction, once the new header is storable. -/
theorem edit_goes {ctx : Ctx A} {id : CallId} {body : Body A} {w : World (State A)} {c : Call} {e : Edit}
    (hl : Loaded w id c) (ha : body w (w.fam.room c) = some e)
    (hs : ∀ r, e.room = some r → storable ctx r.call = true) :
    ∃ w', (edit ctx id body).run w = .ok ((), w') ∧ w' = { w with fam := e.effect w.fam } :=
  ⟨_, edit_ok.2 ⟨c, e, hl, ha, hs, rfl⟩, rfl⟩

/-- A member can always leave. Apart from its authorization, only a saturated counter (`u64::MAX` epochs
or stays) could refuse it. No storage limit is involved. -/
theorem leave_available {ctx : Ctx A} {who : AccountId} {a : RosterArgs} {w : World (State A)} {c : Call}
    (hs : Sound w.fam ctx.now) (hl : Loaded w a.id c) (hi : Instanced ctx c) (ho : openAt ctx.now c = true)
    {lin : List AccountId} {xs : Rows Seat} {o : AccountId} {s : Seat}
    (h1 : currentLineage w.fam.base.lineage w.ledger who = some lin) (h2 : lin.contains a.participant = true)
    (h3 : lin.contains c.host = false) (h4 : seatsInLineage (w.fam.seats c.id) lin = some xs)
    (h5 : liveRow xs = some (o, s))
    (hp : ∀ e, proven ctx w.fam.base c a.artifacts o s.sequence .leave
      (standing ctx c o s.sequence e) e = true)
    (h6 : c.epoch < u64Max) (h7 : s.sequence < u64Max) :
    ∃ w', (leave ctx who a).run w = .ok ((), w') := by
  have g := hs.good _ _ hl.2
  have o1 := (open_facts ho).1
  obtain ⟨g1, _, p, g2⟩ := liveRow_some (seatsInLineage_ranked g.rows.seatsSorted h4) h5
  obtain ⟨_, e, g3, g4⟩ := (g.rows.seat o1 o s g1).live p g2
  have g5 := (g.rows.presence p o e g3).commitment
  have hd : Departs ctx w (w.fam.room c) who a lin xs o s p e
      (vacated (w.fam.room c) o s p .undecided ctx.now) :=
    ⟨h1, h2, h3, h4, h5, g2, ⟨g3, g4⟩, g5, hp e.commitment, (vacate_iff g.rows o1 g1 g2).2 ⟨h6, h7, rfl⟩⟩
  have hb := vacated_bounded g.rows g.bounded o1 g1 g2 (decision := .undecided) (by simp) (by simp) ctx.now
  obtain ⟨w', hw, _⟩ := edit_goes hl (leaveBody_eq.2 ⟨ho, .depart lin xs o s p e _ hd rfl⟩)
    (fun r hr => by
      cases hr
      exact storable_iff.2 ⟨(Change.depart ho g1 g2 h6 h7).same.instanced hi, hb⟩)
  exact ⟨w', hw⟩

/-- The host can always remove a member, also one whose account no longer exists. -/
theorem evict_available {ctx : Ctx A} {who : AccountId} {a : RosterArgs} {w : World (State A)} {c : Call}
    (hs : Sound w.fam ctx.now) (hl : Loaded w a.id c) (hi : Instanced ctx c) (ho : openAt ctx.now c = true)
    (hne : who ≠ a.participant) (hh : isHost w who c.host = true) (hx : a.artifacts.empty = true)
    {xs : Rows Seat} {o : AccountId} {s : Seat}
    (h3 : (evictionLineage w.fam.base.lineage a.participant).contains c.host = false)
    (h4 : seatsInLineage (w.fam.seats c.id) (evictionLineage w.fam.base.lineage a.participant) = some xs)
    (h5 : liveRow xs = some (o, s)) (h6 : c.epoch < u64Max) (h7 : s.sequence < u64Max) :
    ∃ w', (leave ctx who a).run w = .ok ((), w') := by
  have g := hs.good _ _ hl.2
  have o1 := (open_facts ho).1
  have kr := seatsInLineage_ranked g.rows.seatsSorted h4
  obtain ⟨g1, _, p, g2⟩ := liveRow_some kr h5
  have hcl := clearAll_eq (d := .invited) g.rows.seatsSorted g.rows.retained kr.distinct kr.current.mem
  have hq := withdrawn_ok g.rows o1 (d := .invited) kr.current
  have g1' := get_clearRows_live (b := c.isPrivate) (d := .invited) g.rows.seatsSorted kr.current g1 g2
  have hv := (vacate_iff (r' := vacated (withdrawn (w.fam.room c) .invited xs) o s p
    (evictDecision (w.fam.room c)) ctx.now) hq o1 g1' g2).2 ⟨h6, h7, rfl⟩
  have hb := vacated_bounded hq (withdrawn_bounded g.rows g.bounded o1 kr.current) o1 g1' g2
    (evictDecision_ne (w.fam.room c)) evictDecision_banned ctx.now
  have he := (evictBody_eq (ctx := ctx) (w := w) (a := a.participant) g.rows.seatsSorted).2
    ⟨h3, xs, h4, .member o s _ _ h5 hcl hv rfl⟩
  obtain ⟨w', hw, _⟩ := edit_goes hl (leaveBody_eq.2 ⟨ho, .evict hne hh hx he⟩) (fun r hr => by
    cases hr
    exact storable_iff.2 ⟨(Change.evict ho kr.current g1 g2 h6 h7).same.instanced hi, hb⟩)
  exact ⟨w', hw⟩

/-- From the cutoff on, any registered account can close a call with its name alone. -/
theorem end_available {ctx : Ctx A} {who : AccountId} {a : EndArgs} {w : World (State A)} {c : Call}
    (hs : Sound w.fam ctx.now) (hu : ctx.now ≤ u64Max) (hl : Loaded w a.id c) (hi : Instanced ctx c)
    (ho : c.ended = false) (ht : c.expires ≤ ctx.now) (hr : w.ledger.account who = true)
    (he : a.endedAt = none) (ha : a.artifacts.empty = true) (h6 : c.epoch < u64Max) :
    ∃ w', (endCall ctx who a).run w = .ok ((), w') := by
  have g := hs.good _ _ hl.2
  have hx : c.createdAt ≤ c.expires := by
    unfold Call.expires sat
    exact Nat.le_min.2 ⟨Nat.le_trans g.created hu, Nat.le_add_right _ _⟩
  have hd : c.duration ≤ c.expires - c.createdAt := by
    have := g.bounded.duration
    rw [show (w.fam.room c).call.closes = c.expires from (g.active ho).2] at this
    exact this
  obtain ⟨w', hw, _⟩ := edit_goes hl
    (endBody_eq.2 ⟨ho, .expired _ ht hr he ha (close_iff.2 ⟨h6, rfl⟩) rfl⟩) (fun r hr => by
      cases hr
      exact storable_iff.2 ⟨hi, closed_bounded g.bounded hx (Nat.le_refl _) hd⟩)
  exact ⟨w', hw⟩

/-- The host can end its call at any time before the cutoff, whatever the call holds. -/
theorem host_end_available {ctx : Ctx A} {who : AccountId} {a : EndArgs} {w : World (State A)} {c : Call}
    (hs : Sound w.fam ctx.now) (hl : Loaded w a.id c) (hi : Instanced ctx c)
    (ho : openAt ctx.now c = true) (hh : isHost w who c.host = true)
    (he : ∀ t, a.endedAt = some t → t = ctx.now)
    (hp : proven ctx w.fam.base c a.artifacts c.host 0 .finish c.inst c.hostCommitment = true)
    (h6 : c.epoch < u64Max) : ∃ w', (endCall ctx who a).run w = .ok ((), w') := by
  have g := hs.good _ _ hl.2
  obtain ⟨o1, o2⟩ := open_facts ho
  obtain ⟨w', hw, _⟩ := edit_goes hl
    (endBody_eq.2 ⟨o1, .host _ o2 hh he hp (close_iff.2 ⟨h6, rfl⟩) rfl⟩) (fun r hr => by
      cases hr
      exact storable_iff.2 ⟨hi, closed_bounded g.bounded g.created (Nat.le_of_lt o2) g.reported⟩)
  exact ⟨w', hw⟩

/-! ## A returning payer -/

theorem newOwner_deposit {r : Room} (hs : Rows.Sorted r.deposits) {lin : List AccountId} {a o : AccountId}
    {d : Deposit} (hg : Rows.get r.deposits o = some d) (hl : lin.contains o = true) :
    ∃ o' d', newOwner r lin a = o' ∧ lin.contains o' = true ∧ Rows.get r.deposits o' = some d' := by
  unfold newOwner
  cases hf : r.deposits.find? fun d => lin.contains d.1 with
  | none =>
    have := List.find?_eq_none.1 hf _ (Rows.get_mem hg)
    exact absurd hl this
  | some x =>
    obtain ⟨o', d'⟩ := x
    exact ⟨o', d', rfl, List.find?_some (p := fun d : AccountId × Deposit => lin.contains d.1) hf,
      Rows.get_of_mem hs (List.mem_of_find?_eq_some hf)⟩

/-- A member of a transparent call who comes back without a seat row, under whatever ID of its history,
sits under the ID that has the open deposit, and the ledger meters that deposit again. -/
theorem return_resumes {ctx : Ctx A} {w : World (State A)} {r n : Room} {who : AccountId}
    {x : Kaigi.Artifacts} {lin : List AccountId} {xs : Rows Seat} (h : Enters ctx w r who x lin xs n)
    (k : r.Ok) (hno : xs = []) {o : AccountId} {d : Deposit} (hg : Rows.get r.deposits o = some d)
    (hl : lin.contains o = true)
    (hone : ∀ o' d', Rows.get r.deposits o' = some d' → lin.contains o' = true → o' = o) :
    (decisive r lin who xs).1 = o ∧ n.sits o = true ∧ Rows.get n.deposits o = some (d.resume ctx.now) := by
  subst hno
  obtain ⟨o', d', h1, h2, h3⟩ := newOwner_deposit k.depositsSorted (a := who) hg hl
  have e : (decisive r lin who []).1 = o := h1.trans (hone o' d' h3 h2)
  have hw : lin.contains who = true := by
    rw [(currentLineage_eq.1 h.lineage).2]; exact mem_component ..
  obtain ⟨ha, _⟩ := decisive_arrival k.seatsSorted hw h.rows
  obtain ⟨_, _, _, _, _, rfl⟩ := (enter_iff k ha).1 h.result
  refine ⟨e, ?_, ?_⟩
  · rw [sits_entered k.seatsSorted ha, e]; simp
  · show Rows.get (Rows.modify r.deposits (decisive r lin who []).1 _) o = _
    rw [Rows.get_modify, e, if_pos rfl, hg]; rfl

/-- An entry uses up every invitation of the lineage: it admits once. -/
theorem enter_spends {ctx : Ctx A} {w : World (State A)} {r n : Room} {who : AccountId}
    {x : Kaigi.Artifacts} {lin : List AccountId} {xs : Rows Seat} (h : Enters ctx w r who x lin xs n)
    (k : r.Ok) {o : AccountId} {s : Seat} (hg : Rows.get n.seats o = some s) (hl : lin.contains o = true) :
    s.admission ≠ .invited := by
  have hw : lin.contains who = true := by
    rw [(currentLineage_eq.1 h.lineage).2]; exact mem_component ..
  have kr := seatsInLineage_ranked k.seatsSorted h.rows
  obtain ⟨ha, _⟩ := decisive_arrival k.seatsSorted hw h.rows
  obtain ⟨_, _, _, _, _, rfl⟩ := (enter_iff k ha).1 h.result
  change Rows.get (Rows.set (clearRows r.call.isPrivate .invited xs.tail r.seats) _ _) o = some s at hg
  rw [Rows.get_set] at hg
  split at hg
  · cases hg; simp
  · rename_i hne
    rw [get_clearRows k.seatsSorted ha.facts.1] at hg
    have member : ∀ s0, Rows.get r.seats o = some s0 → (o, s0) ∈ xs.tail := by
      intro s0 h0
      have hm := (kr.mem o s0).2 ⟨h0, hl⟩
      cases xs with
      | nil => cases hm
      | cons d t =>
        rcases List.mem_cons.1 hm with rfl | hm
        · exact absurd rfl hne
        · exact hm
    split at hg
    · obtain ⟨s0, h0, h1⟩ := Option.bind_eq_some_iff.1 hg
      obtain ⟨_, h2, ⟨rfl, h3⟩ | ⟨_, _, h3, _⟩⟩ := cleared_some h1
      · intro hi
        refine h3 ⟨?_, hi⟩
        -- a second live row cannot stand behind an absent decisive one
        have hm := member _ h0
        cases xs with
        | nil => cases hm
        | cons d t =>
          cases hp : s.page with
          | none => rfl
          | some p =>
            have h4 := kr.head _ (List.mem_cons_of_mem _ hm)
            rw [Seat.rank_zero.2 (show s.page.isSome = true by rw [hp]; rfl)] at h4
            have h5 := Seat.rank_zero.1 (Nat.le_zero.1 h4)
            have h6 : d.2.page = none := h.absent
            rw [h6] at h5; cases h5
      · rw [h3]; simp
    · rename_i hn
      exact absurd (List.mem_map.2 ⟨_, member s hg, rfl⟩) hn

end Iroha.Isi.KaigiSession
