import Iroha.Isi.KaigiSession.Epoch

/-! Every accepted instruction over one call is one of the listed changes, or writes nothing to the
call. -/

namespace Iroha.Isi.KaigiSession
open Iroha.Isi.Kaigi (CallId Hop Manifest Lineage UsageArgs HealthArgs RosterArgs EndArgs)

variable {A : Type}

/-- What `persisted_kaigi_rekey_graph` guarantees about a history that it could follow: the forward
chain stays inside the component, and every ID of the component sees the same history. -/
structure Forest (g : Lineage) : Prop where
  terminal : ∀ a, g.graphOk [a] = true → (component g a).contains (g.terminal a) = true
  same : ∀ a b, g.graphOk [a] = true → (component g a).contains b = true →
    g.graphOk [b] = true ∧ g.terminal b = g.terminal a ∧
      ∀ c, (component g b).contains c = (component g a).contains c

/-- What a deposit still holds for its payer. -/
def Deposit.rest (d : Deposit) : Nat := d.funded - d.paid

/-- The amounts of a deposit, without the presence that the ledger meters. -/
def Deposit.money (d : Deposit) : Nat × Nat × Nat × Nat := (d.serial, d.funded, d.paid, d.claimed)

/-- Two States of a call with the same deposits and amounts. -/
structure SameMoney (r n : Room) : Prop where
  rows : ∀ a, (Rows.get n.deposits a).map Deposit.money = (Rows.get r.deposits a).map Deposit.money
  rest : Rows.sum Deposit.rest n.deposits = Rows.sum Deposit.rest r.deposits

theorem SameMoney.of {r n : Room} (h : n.deposits = r.deposits) : SameMoney r n :=
  ⟨fun _ => by rw [h], by rw [h]⟩

theorem SameMoney.modify {r n : Room} (hs : Rows.Sorted r.deposits) {a : AccountId} {f : Deposit → Deposit}
    (hf : ∀ d, (f d).money = d.money) (h : n.deposits = Rows.modify r.deposits a f) : SameMoney r n := by
  have hr : ∀ d, (f d).rest = d.rest := fun d => by
    have := hf d; simp only [Deposit.money, Prod.mk.injEq] at this
    unfold Deposit.rest; rw [this.2.1, this.2.2.1]
  refine ⟨fun b => ?_, ?_⟩
  · rw [h, Rows.get_modify]
    split
    · rename_i e; subst e
      cases Rows.get r.deposits b with
      | none => rfl
      | some d => exact congrArg some (hf d)
    · rfl
  · rw [h]
    unfold Rows.modify
    cases hg : Rows.get r.deposits a with
    | none => rfl
    | some d =>
      have := Rows.sum_set hs Deposit.rest a (f d)
      rw [hg, Option.map_some, Option.getD_some, hr] at this
      exact Nat.add_right_cancel this

/-- The part of an edit that concerns the call. Only payments touch the amounts of a deposit. -/
def Edit.Acts (now : Nat) (r : Room) (fav : List AccountId) (e : Edit) : Prop :=
  e.room = none ∨ ∃ n, e.room = some n ∧ Change now r fav n e.touched ∧ SameMoney r n

/-! ## Rows of the signer or target -/

/-- The row that decides about a lineage, or the row it would get, belongs to an ID of that lineage. -/
theorem decisive_arrival {r : Room} (hs : Rows.Sorted r.seats) {lin : List AccountId} {a : AccountId}
    {xs : Rows Seat} (ha : lin.contains a = true) (h : seatsInLineage r.seats lin = some xs) :
    Arrival r (decisive r lin a xs).1 (decisive r lin a xs).2 xs.tail xs.isEmpty ∧
      lin.contains (decisive r lin a xs).1 = true := by
  have k := seatsInLineage_ranked hs h
  cases xs with
  | nil =>
    have hm : lin.contains (newOwner r lin a) = true := by
      unfold newOwner
      cases hf : r.deposits.find? fun d => lin.contains d.1 with
      | none => exact ha
      | some d => exact List.find?_some (p := fun d : AccountId × Deposit => lin.contains d.1) hf
    exact ⟨.first (k.empty hm) rfl rfl, hm⟩
  | cons d t =>
    obtain ⟨o, s⟩ := d
    obtain ⟨h1, h2⟩ := (k.mem o s).1 List.mem_cons_self
    exact ⟨.again h1 k.current, h2⟩

theorem ne_host {lin : List AccountId} {a h : AccountId} (ha : lin.contains a = true)
    (hh : lin.contains h = false) : a ≠ h := by
  rintro rfl; rw [ha] at hh; cases hh

/-! ## Instructions over one call -/

theorem Enters.change {ctx : Ctx A} {w : World (State A)} {r n : Room} {who : AccountId}
    {x : Kaigi.Artifacts} {lin : List AccountId} {xs : Rows Seat} (h : Enters ctx w r who x lin xs n)
    (k : r.Ok) (ho : openAt ctx.now r.call = true) :
    Change ctx.now r [] n [(decisive r lin who xs).1] ∧ SameMoney r n := by
  have hl : lin.contains who = true := by
    rw [(currentLineage_eq.1 h.lineage).2]; exact mem_component ..
  obtain ⟨ha, hm⟩ := decisive_arrival k.seatsSorted hl h.rows
  obtain ⟨_, h2, _, _, h5, h6⟩ := (enter_iff k ha).1 h.result
  subst h6
  exact ⟨.enter ho ha h.absent h.admitted h.space (ne_host hm h.guest) (proven_commitment h.proof) h2 h5,
    .modify (f := (·.resume ctx.now)) k.depositsSorted (fun _ => rfl) rfl⟩

theorem Invites.change {w : World (State A)} {r : Room} {a : AccountId} {lin : List AccountId}
    {xs : Rows Seat} {e : Edit} {now : Nat} (h : Invites w r a lin xs e) (k : r.Ok)
    (hi : Invitee w r a lin xs) (ho : openAt now r.call = true) :
    ∃ fav, e.Acts now r fav ∧ ∀ o ∈ fav, lin.contains o = true := by
  have hl : lin.contains a = true := by
    rw [(currentLineage_eq.1 hi.lineage).2]; exact mem_component ..
  obtain ⟨ha, hm⟩ := decisive_arrival k.seatsSorted hl hi.rows
  have kr := seatsInLineage_ranked k.seatsSorted hi.rows
  cases h with
  | again _ _ _ he => subst he; exact ⟨[], .inl rfl, fun _ h => (nomatch h)⟩
  | invite n hr hp hd hn he =>
    subst he
    obtain ⟨_, rfl⟩ := (retain_keep_iff k ha (by simp [Seat.vacant])).1 hn
    exact ⟨_, .inr ⟨_, rfl, .invite ho ha hp hd hr (ne_host hm hi.guest), .of rfl⟩,
      fun o h => List.mem_singleton.1 h ▸ hm⟩
  | lift n hr hp hb hn he =>
    subst he
    rw [clearAll_eq k.seatsSorted k.retained kr.distinct kr.current.mem] at hn
    cases hn
    refine ⟨_, .inr ⟨_, rfl, .lift ho hr kr.current, .of rfl⟩, fun o h => ?_⟩
    obtain ⟨⟨o, s⟩, h1, rfl⟩ := List.mem_map.1 h
    exact ((kr.mem o s).1 h1).2

/-- A join decides in favour of nobody, or the host decides about the account that it names. -/
theorem joinBody_acts {ctx : Ctx A} {who : AccountId} {a : RosterArgs} {w : World (State A)} {r : Room}
    {e : Edit} (k : r.Ok) (h : joinBody ctx who a w r = some e) :
    ∃ fav, e.Acts ctx.now r fav ∧ (fav = [] ∨ (who ≠ a.participant ∧ isHost w who r.call.host = true ∧
      ∃ lin, currentLineage w.fam.base.lineage w.ledger a.participant = some lin ∧
        ∀ o ∈ fav, lin.contains o = true)) := by
  obtain ⟨ho, h⟩ := joinBody_eq.1 h
  cases h with
  | enter lin xs n hs hc he => subst he; exact ⟨[], .inr ⟨n, rfl, hc.change k ho⟩, .inl rfl⟩
  | invite lin xs hs hh hn hi h =>
    obtain ⟨fav, h1, h2⟩ := h.change k hi ho
    exact ⟨fav, h1, .inr ⟨hs, hh, lin, hi.lineage, h2⟩⟩

theorem Departs.change {ctx : Ctx A} {w : World (State A)} {r n : Room} {who : AccountId} {a : RosterArgs}
    {lin : List AccountId} {xs : Rows Seat} {o : AccountId} {s : Seat} {p : Nat} {e : Presence}
    (h : Departs ctx w r who a lin xs o s p e n) (k : r.Ok) (ho : openAt ctx.now r.call = true) :
    Change ctx.now r [] n [o] ∧ SameMoney r n := by
  obtain ⟨hg, _, _⟩ := liveRow_some (seatsInLineage_ranked k.seatsSorted h.rows) h.live
  obtain ⟨h1, h2, rfl⟩ := (vacate_iff k (open_facts ho).1 hg h.page).1 h.result
  exact ⟨.depart ho hg h.page h1 h2,
    .modify (f := (·.depart r.call.closes ctx.now)) k.depositsSorted (fun _ => rfl) rfl⟩

/-- The IDs of a removal contain the named one, and the one that a new ban names. -/
theorem evictionLineage_named (g : Lineage) (a : AccountId) : (evictionLineage g a).contains a = true := by
  unfold evictionLineage
  split
  · exact mem_component ..
  · simp

theorem evictionLineage_current {f : State A} {l : Ledger} {a b : AccountId}
    (hg : Forest f.base.lineage) (h : currentAccount f l a = some b) :
    (evictionLineage f.base.lineage a).contains b = true := by
  unfold currentAccount at h
  unfold evictionLineage
  split at h
  · rename_i hok
    rw [if_pos hok]
    unfold successor at h
    split at h
    · cases h; exact hg.terminal a hok
    · cases h
  · rename_i hok
    rw [if_neg hok]
    split at h
    · cases h; simp
    · cases h

theorem evictBody_acts {ctx : Ctx A} {a : AccountId} {w : World (State A)} {r : Room} {e : Edit}
    (k : r.Ok) (hg : Forest w.fam.base.lineage) (ho : openAt ctx.now r.call = true)
    (h : evictBody ctx a w r = some e) : e.Acts ctx.now r [] := by
  obtain ⟨hh, xs, hx, h⟩ := (evictBody_eq k.seatsSorted).1 h
  have o1 := (open_facts ho).1
  have kr := seatsInLineage_ranked k.seatsSorted hx
  have hc := clearAll_eq (d := .invited) k.seatsSorted k.retained kr.distinct kr.current.mem
  cases h with
  | member o s q n hl hq hn he =>
    subst he
    rw [hc] at hq; cases hq
    obtain ⟨h1, _, p, h3⟩ := liveRow_some kr hl
    obtain ⟨h4, h5, rfl⟩ := (vacate_iff (withdrawn_ok k o1 kr.current) o1
      (get_clearRows_live k.seatsSorted kr.current h1 h3) h3).1 hn
    exact .inr ⟨_, rfl, .evict ho kr.current h1 h3 h4 h5,
      .modify (f := (·.depart r.call.closes ctx.now)) k.depositsSorted (fun _ => rfl) rfl⟩
  | invitation q hl hi hq he =>
    subst he
    rw [hc] at hq; cases hq
    exact .inr ⟨_, rfl, .uninvite ho kr.current, .of rfl⟩
  | banned hr hl d hd hb he => subst he; exact .inl rfl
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
    exact .inr ⟨_, rfl, .ban ho ha hp hr (ne_host hm hh), .of rfl⟩

theorem leaveBody_acts {ctx : Ctx A} {who : AccountId} {a : RosterArgs} {w : World (State A)} {r : Room}
    {e : Edit} (k : r.Ok) (hg : Forest w.fam.base.lineage) (h : leaveBody ctx who a w r = some e) :
    e.Acts ctx.now r [] := by
  obtain ⟨ho, h⟩ := leaveBody_eq.1 h
  cases h with
  | depart lin xs o s p e n hc hx => subst hx; exact .inr ⟨n, rfl, hc.change k ho⟩
  | evict hs hh hn hx => exact evictBody_acts k hg ho hx

theorem endBody_acts {ctx : Ctx A} {who : AccountId} {a : EndArgs} {w : World (State A)} {r : Room}
    {e : Edit} (h : endBody ctx who a w r = some e) : e.Acts ctx.now r [] := by
  obtain ⟨ho, h⟩ := endBody_eq.1 h
  cases h with
  | expired n ht hr he ha hn hx =>
    subst hx
    obtain ⟨h1, rfl⟩ := close_iff.1 hn
    exact .inr ⟨_, rfl, .close ho (Nat.min_eq_right ht).symm h1, .of rfl⟩
  | host n ht hh he hp hn hx =>
    subst hx
    obtain ⟨h1, rfl⟩ := close_iff.1 hn
    exact .inr ⟨_, rfl, .close ho (Nat.min_eq_left (Nat.le_of_lt ht)).symm h1, .of rfl⟩

theorem mediaKeyBody_acts {ctx : Ctx A} {who : AccountId} {key : Option Nat} {w : World (State A)}
    {r : Room} {e : Edit} (k : r.Ok) (h : mediaKeyBody ctx who key w r = some e) : e.Acts ctx.now r [] := by
  obtain ⟨ho, h1, lin, _, h⟩ := mediaKeyBody_some k.seatsSorted h
  cases h with
  | same _ hx => subst hx; exact .inl rfl
  | host hh hk hx => subst hx; exact .inr ⟨_, rfl, .hostKey ho hk h1, .of rfl⟩
  | member o s p e hh hs hp ho' he hk hx => subst hx; exact .inr ⟨_, rfl, .seatKey ho he hk h1, .of rfl⟩

theorem usageBody_acts {ctx : Ctx A} {who : AccountId} {a : UsageArgs} {w : World (State A)} {r : Room}
    {e : Edit} (h : usageBody ctx who a w r = some e) : e.Acts ctx.now r [] := by
  obtain ⟨⟨_, ho, _, _, _, _, hd, _, _⟩, rfl⟩ := usageBody_eq.1 h
  exact .inr ⟨_, rfl, .usage ho hd, .of rfl⟩

theorem routeBody_acts {ctx : Ctx A} {who : AccountId} {m : Option Manifest} {w : World (State A)}
    {r : Room} {e : Edit} (h : routeBody ctx who m w r = some e) : e.Acts ctx.now r [] := by
  obtain ⟨ho, _, n, _, ⟨_, rfl⟩ | ⟨_, rfl⟩⟩ := routeBody_eq.1 h
  · exact .inl rfl
  · exact .inr ⟨_, rfl, .route ho, .of rfl⟩

theorem healthBody_acts {ctx : Ctx A} {who : AccountId} {a : HealthArgs} {w : World (State A)} {r : Room}
    {e : Edit} (h : healthBody ctx who a w r = some e) : e.Acts ctx.now r [] := by
  obtain ⟨_, _, _, _, _, _, _, _, rfl⟩ := healthBody_eq.1 h
  exact .inl rfl

theorem tariffBody_acts {ctx : Ctx A} {who : AccountId} {t : Tariff} {w : World (State A)} {r : Room}
    {e : Edit} (h : tariffBody ctx who t w r = some e) : e.Acts ctx.now r [] := by
  obtain ⟨ho, _, ⟨_, rfl⟩ | ⟨h1, _, rfl⟩⟩ := tariffBody_eq.1 h
  · exact .inl rfl
  · exact .inr ⟨_, rfl, .tariff ho h1, .of rfl⟩

/-! ## Payments -/

/-- An accepted deposit is a first one for its owner, or more money in an open one. -/
theorem Funds.change {ctx : Ctx A} {who : AccountId} {a : FundArgs} {w w' : World (State A)} {c : Call}
    {owner : AccountId} {d : Deposit} {m : World (State A)} (h : Funds ctx who a w w' c owner d m)
    (g : (w.fam.room c).Good ctx.now) :
    (Rows.get (w.fam.deposits c.id) owner = none ∧ d = firstDeposit (w.fam.room c) a ctx.now ∧
      d.serial = c.nextDeposit ∧
      Change ctx.now (w.fam.room c) [] (counted (withDeposit (w.fam.room c) owner d)) [owner, c.host]) ∨
    (∃ old, Rows.get (w.fam.deposits c.id) owner = some old ∧
      d = { old with funded := old.funded + a.amount } ∧ d.serial ≠ c.nextDeposit ∧
      Change ctx.now (w.fam.room c) [] (withDeposit (w.fam.room c) owner d) []) := by
  have hc := h.checked
  obtain ⟨lin, xs, s, _, h2, h3⟩ := hc.member
  obtain ⟨hs, _, p, hp⟩ := liveRow_some (seatsInLineage_ranked g.rows.seatsSorted h2) h3
  have hr := hc.row
  cases hd : Rows.get (w.fam.deposits c.id) owner with
  | none =>
    change fundedRow ctx _ a (Rows.get (w.fam.deposits c.id) owner) = _ at hr
    rw [hd] at hr
    simp only [fundedRow] at hr
    split at hr
    · rename_i hq; cases hr
      exact .inl ⟨rfl, rfl, rfl, .first hc.opened hs (by rw [hp]; rfl) hc.tariff hd hq⟩
    · cases hr
  | some old =>
    change fundedRow ctx _ a (Rows.get (w.fam.deposits c.id) owner) = _ at hr
    rw [hd] at hr
    simp only [fundedRow] at hr
    split at hr
    · obtain ⟨hr, _⟩ := Option.filter_eq_some_iff.1 hr
      obtain ⟨f, hf, rfl⟩ := Option.map_eq_some_iff.1 hr
      obtain ⟨_, rfl⟩ := checkedAdd_eq_some.1 hf
      exact .inr ⟨old, rfl, rfl, Nat.ne_of_lt (g.deposit owner old hd).serial, .topUp hc.opened hd⟩
    · cases hr

theorem Claims.change {ctx : Ctx A} {who : AccountId} {id : CallId} {v : Voucher}
    {w w' : World (State A)} {c : Call} {t : Tariff} {d : Deposit} {credited owed : Nat}
    {m : World (State A)} (h : Claims ctx who id v w w' c t d credited owed m) :
    Change ctx.now (w.fam.room c) [] (withDeposit (w.fam.room c) v.payer (claimedRow d credited owed)) [] := by
  obtain ⟨_, _, he⟩ := h.credit.earned
  exact .claim h.credit.deposit h.credit.tariff he

theorem Refunds.change {ctx : Ctx A} {who : AccountId} {id : CallId} {payer : AccountId}
    {w w' : World (State A)} {c : Call} {t : Tariff} {d : Deposit} {rest : Nat} {m : World (State A)}
    (h : Refunds ctx who id payer w w' c t d rest m) :
    Change ctx.now (w.fam.room c) [] (released (w.fam.room c) payer) [payer, c.host] :=
  .refund h.due.deposit

theorem Prunes.change {ctx : Ctx A} {who : AccountId} {id : CallId} {w w' : World (State A)} {c : Call}
    {n : Room} (h : Prunes ctx who id w w' c n) (k : (w.fam.room c).Ok) :
    n = pruned (w.fam.room c) ∧ Change ctx.now (w.fam.room c) [] n [] := by
  have hr := h.rows
  rw [prune_eq k.retained] at hr
  cases hr
  exact ⟨rfl, .prune h.ended h.due⟩

end Iroha.Isi.KaigiSession
