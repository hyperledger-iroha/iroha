import Iroha.Isi.KaigiSession.Available

/-! The end of a stored call: nobody removes a row before the retention time, a header goes only
without rows and deposits, and a settled call goes after a known number of runs. -/

namespace Iroha.Isi.KaigiSession
open Iroha.Isi.Kaigi (CallId Hop Manifest Lineage UsageArgs)

variable {A : Type}

/-! ## Before the retention time -/

/-- A closed call keeps every seat row until it is due for removal. -/
theorem Change.rows_kept {now : Nat} {r n : Room} {fav xs : List AccountId} (h : Change now r fav n xs)
    (he : r.call.ended = true) (hd : pastRetention now r.call = false) : n.seats = r.seats := by
  have no : ∀ {P : Prop}, openAt now r.call = true → P := fun h =>
    absurd ((open_facts h).1.symm.trans he) (by simp)
  cases h with
  | enter ho => exact no ho
  | invite ho => exact no ho
  | lift ho => exact no ho
  | depart ho => exact no ho
  | evict ho => exact no ho
  | uninvite ho => exact no ho
  | ban ho => exact no ho
  | close ho => exact absurd (ho.symm.trans he) (by simp)
  | prune _ hx => rw [hd] at hx; cases hx
  | hostKey ho => exact no ho
  | seatKey ho => exact no ho
  | usage ho => exact no ho
  | route ho => exact no ho
  | tariff ho => exact no ho
  | first ho => exact no ho
  | topUp ho => exact no ho
  | claim => rfl
  | refund => rfl

/-- No accepted instruction removes a header or a seat row of a closed call before it is due. -/
theorem Touch.rows_kept {ctx : Ctx A} {f g : State A} (hs : Sound f ctx.now) (h : Touch ctx f g)
    {id : CallId} {c : Call} (hc : f.calls id = some c) (he : c.ended = true)
    (hd : pastRetention ctx.now c = false) :
    ∃ d, g.calls id = some d ∧ d.ended = true ∧ d.endedAt = c.endedAt ∧ g.seats id = f.seats id := by
  have hid := hs.keyed id c hc
  cases h with
  | nothing h => exact ⟨c, by rw [h.calls]; exact hc, he, rfl, by rw [h.seats]⟩
  | create a m hn hb h =>
    have hne : id ≠ a.id := by rintro rfl; rw [hn] at hc; cases hc
    refine ⟨c, ?_, he, rfl, ?_⟩
    · rw [h.calls]; exact (put_other _ _ hne).trans hc
    · rw [h.seats]; exact put_other _ _ hne
  | change c' fav n xs hc' hx hb h =>
    have hni : n.call.id = c'.id := hx.same.id
    by_cases e : id = c'.id
    · subst e
      rw [hc] at hc'; cases hc'
      obtain ⟨h1, h2⟩ := hx.same.ended he
      refine ⟨n.call, ?_, h1, h2, ?_⟩
      · rw [h.calls]; show (if c.id = n.call.id then _ else _) = _; rw [if_pos hni.symm]
      · rw [h.seats]
        show (if c.id = n.call.id then n.seats else _) = _
        rw [if_pos hni.symm, hx.rows_kept he hd]; rfl
    · refine ⟨c, ?_, he, rfl, ?_⟩
      · rw [h.calls]; exact (put_other _ _ (fun x => e (x.trans hni))).trans hc
      · rw [h.seats]; exact put_other _ _ (fun x => e (x.trans hni))
  | remove c' n hc' hx he' hd' hn hb h =>
    have hni : n.call.id = c'.id := hx.same.id
    have e : id ≠ c'.id := by
      rintro rfl; rw [hc] at hc'; cases hc'; rw [hd] at hd'; cases hd'
    refine ⟨c, ?_, he, rfl, ?_⟩
    · rw [h.calls]; exact (put_other _ _ (fun x => e (x.trans hni))).trans hc
    · rw [h.seats]; exact put_other _ _ (fun x => e (x.trans hni))

/-! ## Removal of the header -/

/-- A header that an instruction removed had no open deposit, and at most the seat rows that the same
run removed. No row of the call is left. -/
theorem Touch.header_last {ctx : Ctx A} {f g : State A} (hs : Sound f ctx.now) (hu : ctx.now ≤ u64Max)
    (h : Touch ctx f g) {id : CallId} {c : Call} (hc : f.calls id = some c) (hg : g.calls id = none) :
    c.ended = true ∧ pastRetention ctx.now c = true ∧ f.deposits id = [] ∧
      (f.seats id).length ≤ pruneSeats ∧ g.seats id = [] ∧ g.deposits id = [] ∧ ∀ p, g.roster id p = [] := by
  have hgone := (h.sound hs hu).owned id hg
  cases h with
  | nothing h => rw [h.calls, hc] at hg; cases hg
  | create a m hn hb h =>
    rw [h.calls] at hg
    change (if id = a.id then _ else f.calls id) = none at hg
    split at hg
    · cases hg
    · rw [hc] at hg; cases hg
  | change c' fav n xs hc' hx hb h =>
    rw [h.calls] at hg
    change (if id = n.call.id then _ else f.calls id) = none at hg
    split at hg
    · cases hg
    · rw [hc] at hg; cases hg
  | remove c' n hc' hx he hd hn hb h =>
    have hni : n.call.id = c'.id := hx.same.id
    have e : id = c'.id := by
      rw [h.calls] at hg
      change (if id = n.call.id then _ else f.calls id) = none at hg
      split at hg
      · rename_i e; exact e.trans hni
      · rw [hc] at hg; cases hg
    subst e
    rw [hc] at hc'; cases hc'
    have k := (hs.good _ _ hc).rows
    subst hn
    have h1 : c.openDeposits = 0 := hb.2
    have h2 : ((f.room c).seats.drop pruneSeats).length = 0 := hb.1
    refine ⟨he, hd, List.eq_nil_of_length_eq_zero (k.opened ▸ h1), ?_, hgone⟩
    rw [List.length_drop] at h2
    show (f.room c).seats.length ≤ pruneSeats
    omega

/-- A run without a seat row to remove is refused while a deposit is open. -/
theorem prune_blocked {ctx : Ctx A} {who : AccountId} {id : CallId} {w : World (State A)} {c : Call}
    (hs : Sound w.fam ctx.now) (hc : w.fam.calls id = some c) (hr : w.fam.seats id = [])
    (hd : w.fam.deposits id ≠ []) : ¬∃ w', (prune ctx who id).run w = .ok ((), w') := by
  rintro ⟨w', h⟩
  obtain ⟨c', n, h⟩ := prune_ok.1 h
  have hl := h.loaded.2
  rw [hc] at hl; cases hl
  have hid := hs.keyed id c hc
  have k := (hs.good _ _ hc).rows
  obtain ⟨rfl, _⟩ := h.change k
  rcases h.result with ⟨hb, _⟩ | ⟨_, hx, _⟩
  · refine hd (hid ▸ List.eq_nil_of_length_eq_zero (k.opened.symm.trans hb.2))
  · exact hx (hid ▸ hr)

/-! ## How many runs -/

theorem pruned_bounded {r : Room} (k : r.Ok) (hb : r.call.Bounded) (he : r.call.ended = true) :
    (pruned r).call.Bounded := by
  have hr : (pruned r).call.retained ≤ maxRetained := by
    refine Nat.le_trans ?_ hb.retained
    rw [k.retained]
    exact Nat.le_trans (Nat.le_of_eq List.length_drop) (Nat.sub_le _ _)
  refine ⟨hb.limit, hb.profile, hb.commitment, hb.length, hb.trailing, hb.page, hb.live, hr, hb.capacity, ?_,
    hb.duration, hb.gas, hb.route, hb.tariff, hb.deposits⟩
  rcases hb.status with hx | hx
  · exact absurd (he.symm.trans hx.1) (by simp)
  · exact .inr hx

/-- A closed call that is due and has no open deposit, with `rows` seat rows. -/
structure Settled (ctx : Ctx A) (id : CallId) (rows : Nat) (w : World (State A)) : Prop where
  sound : Sound w.fam ctx.now
  selected : w.fam.selected = true
  call : ∃ c, w.fam.calls id = some c ∧ Instanced ctx c ∧ c.ended = true ∧ pastRetention ctx.now c = true ∧
    c.openDeposits = 0
  rows : (w.fam.seats id).length = rows

/-- One run removes 256 rows, or the rest with the header. -/
theorem prune_step {ctx : Ctx A} {who : AccountId} {id : CallId} {w : World (State A)} {rows : Nat}
    (hu : ctx.now ≤ u64Max) (hw : w.ledger.account who = true) (h : Settled ctx id rows w) :
    ∃ w', (prune ctx who id).run w = .ok ((), w') ∧ w'.ledger = w.ledger ∧
      ((rows ≤ pruneSeats ∧ w'.fam.calls id = none) ∨
        (pruneSeats < rows ∧ Settled ctx id (rows - pruneSeats) w')) := by
  obtain ⟨c, hc, hi, he, hd, ho⟩ := h.call
  have hid := h.sound.keyed id c hc
  have g := h.sound.good _ _ hc
  have hp := prune_eq g.rows.retained
  have hlen : ((w.fam.room c).seats.drop pruneSeats).length = rows - pruneSeats := by
    rw [List.length_drop]
    show (w.fam.seats c.id).length - _ = _
    rw [hid, h.rows]
  have hcalls : ∀ b : Option Call, put w.fam.calls (pruned (w.fam.room c)).call.id b id = b := by
    intro b
    show (if id = c.id then b else _) = b
    rw [if_pos hid.symm]
  rcases Nat.lt_or_ge pruneSeats rows with hr | hr
  · have hnb : ¬(pruned (w.fam.room c)).bare := fun hb => by
      have : ((w.fam.room c).seats.drop pruneSeats).length = 0 := hb.1
      omega
    have hne : w.fam.seats c.id ≠ [] := by
      intro hx
      have := h.rows
      rw [← hid, hx] at this
      simp at this; omega
    have hst : storable ctx (pruned (w.fam.room c)).call = true :=
      storable_iff.2 ⟨hi, pruned_bounded g.rows g.bounded he⟩
    have hP : Prunes ctx who id w _ c _ := ⟨⟨h.selected, hc⟩, hw, he, hd, hp, .inr ⟨hnb, hne, hst, rfl⟩⟩
    refine ⟨_, prune_ok.2 ⟨c, _, hP⟩, rfl, .inr ⟨hr, ?_, h.selected, ⟨(pruned (w.fam.room c)).call,
      hcalls _, hi, he, hd, ho⟩, ?_⟩⟩
    · have ht : Touch ctx w.fam ((w.fam.save (pruned (w.fam.room c))).sync (pruned (w.fam.room c)) []) :=
        .change c [] _ [] (by rw [hid]; exact hc) (.prune he hd) (storable_iff.1 hst).2 (.refl _)
      exact ht.sound h.sound hu
    · show (put w.fam.seats (pruned (w.fam.room c)).call.id _ id).length = _
      rw [← hlen]
      show (if id = c.id then _ else _ : Rows Seat).length = _
      rw [if_pos hid.symm]; rfl
  · have hb : (pruned (w.fam.room c)).bare := by
      refine ⟨?_, ho⟩
      show ((w.fam.room c).seats.drop pruneSeats).length = 0
      omega
    exact ⟨_, prune_ok.2 ⟨c, _, ⟨h.selected, hc⟩, hw, he, hd, hp, .inl ⟨hb, rfl⟩⟩, rfl, .inl ⟨hr, hcalls none⟩⟩

/-- `k` accepted runs, by whoever is registered. -/
inductive PruneRuns (ctx : Ctx A) (id : CallId) : Nat → World (State A) → World (State A) → Prop
  | none (w : World (State A)) : PruneRuns ctx id 0 w w
  | next {k : Nat} {w v x : World (State A)} {who : AccountId} (h : (prune ctx who id).run w = .ok ((), v))
      (r : PruneRuns ctx id k v x) : PruneRuns ctx id (k + 1) w x

/-- `ceil(rows / 256)`, and at least one for the header. -/
def runsFor (rows : Nat) : Nat := max 1 ((rows + 255) / 256)

/-- A settled call with `rows` seat rows is removed by exactly `runsFor rows` accepted runs: that many
are enough, and after fewer the header is still there. -/
theorem prune_runs {ctx : Ctx A} {who : AccountId} {id : CallId} (hu : ctx.now ≤ u64Max) (rows : Nat) :
    ∀ w : World (State A), w.ledger.account who = true → Settled ctx id rows w →
      (∃ w', PruneRuns ctx id (runsFor rows) w w' ∧ w'.fam.calls id = none) ∧
      ∀ k w', PruneRuns ctx id k w w' → w'.fam.calls id = none → runsFor rows ≤ k := by
  induction rows using Nat.strongRecOn with
  | _ rows ih =>
    intro w hw h
    have hp : pruneSeats = 256 := rfl
    constructor
    · obtain ⟨v, hv, hl, ⟨hr, hn⟩ | ⟨hr, hs⟩⟩ := prune_step hu hw h
      · have : runsFor rows = 1 := by unfold runsFor; omega
        rw [this]
        exact ⟨v, .next hv (.none v), hn⟩
      · obtain ⟨⟨x, hx, hn⟩, _⟩ := ih (rows - pruneSeats) (by omega) v (by rw [hl]; exact hw) hs
        have : runsFor rows = runsFor (rows - pruneSeats) + 1 := by unfold runsFor; omega
        rw [this]
        exact ⟨x, .next hv hx, hn⟩
    · intro k w' hk hn
      cases hk with
      | none => obtain ⟨c, hc, _⟩ := h.call; rw [hc] at hn; cases hn
      | @next k _ v _ who' h1 r =>
        -- the result of a run does not depend on who submits it
        have hw' : w.ledger.account who' = true := by
          obtain ⟨_, _, hP⟩ := prune_ok.1 h1; exact hP.signer
        obtain ⟨v', hv', hl, hres⟩ := prune_step hu hw' h
        rw [h1] at hv'; cases hv'
        rcases hres with ⟨hr, _⟩ | ⟨hr, hs⟩
        · unfold runsFor; omega
        · have := (ih (rows - pruneSeats) (by omega) v (by rw [hl]; exact hw) hs).2 k w' r hn
          unfold runsFor at this ⊢
          omega

end Iroha.Isi.KaigiSession
