import Iroha.Isi.KaigiSession.Change

/-! Every change of a call keeps its invariant, its constants and its account index, and the epoch
names one exact roster. -/

namespace Iroha.Isi.KaigiSession
open Iroha.Isi.Kaigi (CallId Hop Manifest Lineage UsageArgs)

/-! ## Who sits -/

/-- The account's retained row is live. -/
def Room.sits (r : Room) (a : AccountId) : Bool := (Rows.get r.seats a).any (·.page.isSome)

theorem sits_iff {r : Room} {a : AccountId} :
    r.sits a = true ↔ ∃ s, Rows.get r.seats a = some s ∧ s.page.isSome = true := by
  unfold Room.sits; rw [Option.any_eq_true]

theorem sits_of {r : Room} {a : AccountId} {s : Seat} (h : Rows.get r.seats a = some s) :
    r.sits a = s.page.isSome := by unfold Room.sits; rw [h]; rfl

theorem sits_none {r : Room} {a : AccountId} (h : Rows.get r.seats a = none) : r.sits a = false := by
  unfold Room.sits; rw [h]; rfl

theorem sits_withdrawn {r : Room} (h : Rows.Sorted r.seats) {d : Admission} {xs : Rows Seat}
    (hx : Current r.seats xs) (a : AccountId) : (withdrawn r d xs).sits a = r.sits a := by
  cases hs : r.sits a
  · cases hn : (withdrawn r d xs).sits a
    · rfl
    · obtain ⟨t, h1, h2⟩ := sits_iff.1 hn
      obtain ⟨s, h3, h4⟩ := get_clearRows_some h hx h1
      have hp : t.page = s.page := by
        rcases h4 with rfl | h4
        · rfl
        · exact (cleared_some h4).2.1
      rw [sits_of h3, ← hp, h2] at hs; cases hs
  · obtain ⟨s, h1, h2⟩ := sits_iff.1 hs
    obtain ⟨p, hp⟩ := Option.isSome_iff_exists.1 h2
    exact sits_iff.2 ⟨s, get_clearRows_live h hx h1 hp, h2⟩

theorem sits_seated {r : Room} {owner : AccountId} {s : Seat} {others : Rows Seat} {fresh : Bool}
    (ha : Arrival r owner s others fresh) (hp : s.page = none) (d : Admission) (a : AccountId) :
    (seated r owner { s with admission := d }).sits a = r.sits a := by
  have hg := Rows.get_set r.seats owner a { s with admission := d }
  by_cases e : a = owner
  · subst e
    rw [if_pos rfl] at hg
    rw [sits_of (r := seated r a { s with admission := d }) hg]
    rcases ha.facts.2.2 with h | ⟨h, _⟩
    · rw [sits_of h]
    · rw [sits_none h]; show s.page.isSome = false; rw [hp]; rfl
  · rw [if_neg e] at hg
    show (Rows.get (Rows.set r.seats owner _) a).any _ = _
    rw [hg]; rfl

theorem sits_entered {r : Room} (h : Rows.Sorted r.seats) {owner : AccountId} {s : Seat}
    {others : Rows Seat} {fresh : Bool} (ha : Arrival r owner s others fresh) (c : Option Nat) (now : Nat)
    (a : AccountId) : (entered r owner s others c now).sits a = (a == owner || r.sits a) := by
  show (Rows.get (Rows.set _ owner _) a).any _ = _
  rw [Rows.get_set]
  by_cases e : a = owner
  · subst e; rw [if_pos rfl]; simp
  · rw [if_neg e]
    have := sits_withdrawn (d := .invited) h ha.facts.1 a
    rw [beq_eq_false_iff_ne.2 e, Bool.false_or, ← this]; rfl

theorem sits_vacated {r : Room} (h : Rows.Sorted r.seats) (owner : AccountId) (s : Seat) (p : Nat)
    (d : Admission) (now : Nat) (a : AccountId) :
    (vacated r owner s p d now).sits a = (a != owner && r.sits a) := by
  show (Rows.get (keepRows _ r.seats owner (leftSeat s d)) a).any _ = _
  rw [get_keepRows h]
  by_cases e : a = owner
  · subst e
    rw [if_pos rfl, bne_self_eq_false, Bool.false_and]
    split <;> rfl
  · rw [if_neg e, bne_iff_ne.2 e, Bool.true_and]; rfl

/-! ## Rows of money -/

theorem Room.Ok.moneyRow {r : Room} (h : r.Ok) {a : AccountId} {old : Deposit} (d : Deposit)
    (hg : Rows.get r.deposits a = some old) : (withDeposit r a d).Ok := by
  refine ⟨h.seatsSorted, h.pagesSorted, Rows.sorted_set h.depositsSorted _ _, h.retained, ?_, h.counts,
    fun p a e hg => ?_, h.live, fun ho a s hs => ?_, h.owned⟩
  · show r.call.openDeposits = (Rows.set r.deposits a d).length
    rw [Rows.length_set h.depositsSorted, hg, h.opened]; rfl
  · have := h.presence p a e hg; exact ⟨this.epoch, this.sequence, this.commitment⟩
  · have k := h.seat ho a s hs; exact ⟨k.sequence, k.member, k.useful, k.invited, k.banned, k.live⟩

theorem counted_ok {r : Room} (h : r.Ok) {a : AccountId} (d : Deposit)
    (hg : Rows.get r.deposits a = none) : (counted (withDeposit r a d)).Ok := by
  refine ⟨h.seatsSorted, h.pagesSorted, Rows.sorted_set h.depositsSorted _ _, h.retained, ?_, h.counts,
    fun p a e hg => ?_, h.live, fun ho a s hs => ?_, h.owned⟩
  · show r.call.openDeposits + 1 = (Rows.set r.deposits a d).length
    rw [Rows.length_set h.depositsSorted, hg, h.opened]; rfl
  · have := h.presence p a e hg; exact ⟨this.epoch, this.sequence, this.commitment⟩
  · have k := h.seat ho a s hs; exact ⟨k.sequence, k.member, k.useful, k.invited, k.banned, k.live⟩

theorem released_ok {r : Room} (h : r.Ok) {a : AccountId} {d : Deposit}
    (hg : Rows.get r.deposits a = some d) : (released r a).Ok := by
  refine ⟨h.seatsSorted, h.pagesSorted, Rows.sorted_del h.depositsSorted _, h.retained, ?_, h.counts,
    fun p a e hg => ?_, h.live, fun ho a s hs => ?_, h.owned⟩
  · show r.call.openDeposits - 1 = (Rows.del r.deposits a).length
    rw [Rows.length_del h.depositsSorted, hg, h.opened]; rfl
  · have := h.presence p a e hg; exact ⟨this.epoch, this.sequence, this.commitment⟩
  · have k := h.seat ho a s hs; exact ⟨k.sequence, k.member, k.useful, k.invited, k.banned, k.live⟩

/-! ## The invariant after a change -/

/-- A deposit that a change does not touch stays in order. -/
theorem DepositOk.carry {r n : Room} {now : Nat} {a : AccountId} {d : Deposit} (h : DepositOk r now a d)
    (ht : n.call.tariff = r.call.tariff) (hs : r.call.nextDeposit ≤ n.call.nextDeposit)
    (hc : n.call.createdAt = r.call.createdAt) (hx : min now n.call.closes = min now r.call.closes)
    (hl : n.call.ended = false → r.call.ended = false ∧ n.sits a = r.sits a) : DepositOk n now a d := by
  refine ⟨ht ▸ h.tariff, Nat.lt_of_lt_of_le h.serial hs, h.paid, ?_, ?_, fun ho => ?_⟩
  · have := h.claimed; unfold Deposit.meteredUntil at this ⊢; rw [hx]; exact this
  · rw [hx, hc]; exact h.seen
  · rw [h.present (hl ho).1, ← sits_iff, ← sits_iff, (hl ho).2]

theorem withdrawn_bounded {r : Room} (h : r.Ok) (hb : r.call.Bounded) (ho : r.call.ended = false)
    {d : Admission} {xs : Rows Seat} (hx : Current r.seats xs) : (withdrawn r d xs).call.Bounded := by
  have hl := (withdrawn_ok h ho (d := d) hx).live_le ho
  have f := (clearRows_facts (p := r.call.isPrivate) (d := d) h.seatsSorted hx.distinct hx.mem).2.2.1
  have hr : (withdrawn r d xs).call.retained ≤ maxRetained :=
    Nat.le_trans f (h.retained ▸ hb.retained)
  refine ⟨hb.limit, hb.profile, hb.commitment, hb.length, hb.trailing, hb.page, hb.live, hr,
    hb.capacity, ?_, hb.duration, hb.gas, hb.route, hb.tariff, hb.deposits⟩
  rcases hb.status with hx | hx
  · exact .inl ⟨hx.1, hx.2.1, hl⟩
  · exact .inr hx

theorem withdrawn_good {r : Room} {now : Nat} (h : r.Good now) (ho : r.call.ended = false)
    {d : Admission} {xs : Rows Seat} (hx : Current r.seats xs) : (withdrawn r d xs).Good now := by
  refine ⟨withdrawn_ok h.rows ho hx, withdrawn_bounded h.rows h.bounded ho hx, h.created, h.closed,
    h.reported, fun a d hg => ?_, h.serials⟩
  exact (h.deposit a d hg).carry rfl (Nat.le_refl _) rfl rfl fun _ =>
    ⟨ho, sits_withdrawn h.rows.seatsSorted hx a⟩

theorem vacated_good {r : Room} {now : Nat} (h : r.Good now) (hn : now ≤ u64Max)
    (o1 : r.call.ended = false) {owner : AccountId} {s : Seat} {p : Nat}
    (hg : Rows.get r.seats owner = some s) (hp : s.page = some p) {d : Admission} (hi : d ≠ .invited)
    (hd : d = .banned → r.call.authenticated = false) : (vacated r owner s p d now).Good now := by
  have k := h.rows
  have hget (a : AccountId) : Rows.get (vacated r owner s p d now).deposits a =
      if a = owner then (Rows.get r.deposits owner).map (·.depart r.call.closes now)
      else Rows.get r.deposits a := Rows.get_modify ..
  refine ⟨vacated_ok k o1 hg hp hi hd now, vacated_bounded k h.bounded o1 hg hp hi hd now, h.created,
    h.closed, h.reported, fun a d hg => ?_, fun a b d e ha' hb' he => ?_⟩
  · rw [hget] at hg
    split at hg
    · rename_i e
      subst e
      obtain ⟨d, hg', rfl⟩ := Option.map_eq_some_iff.1 hg
      have q := h.deposit _ _ hg'
      have hm := q.metered_le
      have hc := created_le_closes h hn
      have hcr := h.created
      have hu : d.meteredUntil r.call.closes now ≤ u64Max := by
        unfold Deposit.meteredUntil sat; exact Nat.min_le_left _ _
      refine ⟨q.tariff, q.serial, q.paid, ?_, ⟨min now r.call.closes, ?_, Nat.le_refl _, hm,
        .inr ⟨rfl, rfl⟩⟩, fun _ => ?_⟩
      · show d.claimed ≤ sat (d.meteredUntil r.call.closes now) 0
        have := q.claimed
        unfold sat; omega
      · show r.call.createdAt ≤ _
        omega
      · rw [← sits_iff, sits_vacated k.seatsSorted]; simp [Deposit.depart]
    · rename_i e
      refine (h.deposit a d hg).carry rfl (Nat.le_refl _) rfl rfl fun _ => ⟨o1, ?_⟩
      rw [sits_vacated k.seatsSorted, bne_iff_ne.2 e, Bool.true_and]
  · rw [hget] at ha' hb'
    have key : ∀ x y, (if x = owner then (Rows.get r.deposits owner).map (·.depart r.call.closes now) else
        Rows.get r.deposits x) = some y → ∃ z, Rows.get r.deposits x = some z ∧ z.serial = y.serial := by
      intro x y hx
      split at hx
      · rename_i e; subst e
        obtain ⟨z, hz, rfl⟩ := Option.map_eq_some_iff.1 hx
        exact ⟨z, hz, rfl⟩
      · exact ⟨y, hx, rfl⟩
    obtain ⟨d', h1, h2⟩ := key a d ha'
    obtain ⟨e', h3, h4⟩ := key b e hb'
    exact h.serials a b d' e' h1 h3 (by rw [h2, h4]; exact he)

/-- A header change that leaves the rows alone. -/
theorem Room.Good.header {r : Room} {now : Nat} (h : r.Good now) {c : Call} (hb : c.Bounded)
    (hk : Room.Ok { r with call := c }) (h1 : c.createdAt = r.call.createdAt)
    (h2 : c.endedAt = r.call.endedAt) (h3 : c.ended = r.call.ended)
    (h4 : c.tariff = r.call.tariff) (h5 : c.nextDeposit = r.call.nextDeposit)
    (h6 : c.duration ≤ now - r.call.createdAt) : Room.Good { r with call := c } now := by
  have hx : c.closes = r.call.closes := by unfold Call.closes Call.expires; rw [h1, h2]
  refine ⟨hk, hb, h1 ▸ h.created, fun t ht => h.closed t (h2 ▸ ht), h1 ▸ h6, fun a d hg => ?_, h.serials⟩
  exact (h.deposit a d hg).carry h4 (Nat.le_of_eq h5.symm) h1 (by rw [hx]) fun ho => ⟨h3 ▸ ho, rfl⟩

/-- Another amount or claim in one deposit row. -/
theorem Room.Good.moneyRow {r : Room} {now : Nat} (h : r.Good now) {a : AccountId} {old d : Deposit}
    (hg : Rows.get r.deposits a = some old) (hs : d.serial = old.serial) (hd : DepositOk r now a d) :
    (withDeposit r a d).Good now := by
  have hget (b : AccountId) := Rows.get_set r.deposits a b d
  refine ⟨h.rows.moneyRow d hg, h.bounded, h.created, h.closed, h.reported, fun b e he => ?_,
    fun x y e f hx hy hz => ?_⟩
  · change Rows.get (Rows.set r.deposits a d) b = some e at he
    rw [hget] at he
    split at he
    · rename_i e1; subst e1; cases he
      exact hd.carry rfl (Nat.le_refl _) rfl rfl fun ho => ⟨ho, rfl⟩
    · exact (h.deposit b e he).carry rfl (Nat.le_refl _) rfl rfl fun ho => ⟨ho, rfl⟩
  · change Rows.get (Rows.set r.deposits a d) x = some e at hx
    change Rows.get (Rows.set r.deposits a d) y = some f at hy
    rw [hget] at hx hy
    have key : ∀ x e, (if x = a then some d else Rows.get r.deposits x) = some e →
        ∃ z, Rows.get r.deposits x = some z ∧ z.serial = e.serial := by
      intro x e hx
      split at hx
      · rename_i e1; exact ⟨old, e1 ▸ hg, by rw [← hs, Option.some.inj hx]⟩
      · exact ⟨e, hx, rfl⟩
    obtain ⟨d', h1, h2⟩ := key x e hx
    obtain ⟨e', h3, h4⟩ := key y f hy
    exact h.serials x y d' e' h1 h3 (by rw [h2, h4]; exact hz)

/-- A call without a tariff has no deposit. -/
theorem Room.Good.unfunded {r : Room} {now : Nat} (h : r.Good now) (ht : r.call.tariff = none)
    (a : AccountId) : Rows.get r.deposits a = none := by
  cases hg : Rows.get r.deposits a with
  | none => rfl
  | some d => obtain ⟨t, h1, _⟩ := (h.deposit a d hg).tariff; rw [ht] at h1; cases h1

/-- The host's share of a deposit follows from the price of the acknowledged and metered time. -/
theorem earned_some {d : Deposit} {t : Tariff} {closes cum now s credited owed : Nat}
    (h : d.earned t closes cum now s = some (credited, owed)) :
    credited = min cum (d.meteredUntil closes now) ∧ owed = min (priceOf t.price credited s) d.funded := by
  unfold Deposit.earned at h
  dsimp only at h
  obtain ⟨q, hq, h⟩ := Option.map_eq_some_iff.1 h
  obtain ⟨_, rfl⟩ := charge_eq_some.1 hq
  cases h
  exact ⟨rfl, rfl⟩

theorem claimed_ok {r : Room} {now : Nat} {a : AccountId} {d : Deposit} (h : DepositOk r now a d)
    {t : Tariff} (ht : r.call.tariff = some t) {cum s credited owed : Nat}
    (he : d.earned t r.call.closes cum now s = some (credited, owed)) :
    DepositOk r now a (claimedRow d credited owed) := by
  obtain ⟨e1, e2⟩ := earned_some he
  obtain ⟨t', h1, h2, h3⟩ := h.tariff
  rw [ht] at h1; cases h1
  have hp := h.paid
  have hc := h.claimed
  refine ⟨⟨t, ht, h2, ?_⟩, h.serial, ?_, ?_, h.seen, h.present⟩
  · show max d.paid owed * minute ≤ t.price * max d.claimed credited
    have h4 : owed * minute ≤ t.price * credited :=
      Nat.le_trans (Nat.mul_le_mul_right _ (e2 ▸ Nat.min_le_left _ _)) (priceOf_le ..)
    rcases Nat.le_total d.paid owed with hx | hx
    · rw [Nat.max_eq_right hx]
      exact Nat.le_trans h4 (Nat.mul_le_mul_left _ (Nat.le_max_right _ _))
    · rw [Nat.max_eq_left hx]
      exact Nat.le_trans h3 (Nat.mul_le_mul_left _ (Nat.le_max_left _ _))
  · show max d.paid owed ≤ d.funded
    omega
  · show max d.claimed credited ≤ d.meteredUntil r.call.closes now
    omega

theorem good_change {now : Nat} {r n : Room} {fav xs : List AccountId} (h : r.Good now)
    (hn : now ≤ u64Max) (hb : n.call.Bounded) (hc : Change now r fav n xs) : n.Good now := by
  have k := h.rows
  cases hc with
  | @enter owner s others fresh commitment ho ha hp hd hs hh hcm he hnone =>
    obtain ⟨o1, o2⟩ := open_facts ho
    obtain ⟨_, ocl⟩ := h.active o1
    have hget (a : AccountId) : Rows.get (entered r owner s others commitment now).deposits a =
        if a = owner then (Rows.get r.deposits owner).map (·.resume now) else Rows.get r.deposits a :=
      Rows.get_modify ..
    refine ⟨entered_ok k o1 ha hp hh hcm hnone now, hb, h.created, h.closed, h.reported, fun a d hg => ?_,
      fun a b d e ha' hb' => ?_⟩
    · rw [hget] at hg
      split at hg
      · rename_i e
        subst e
        obtain ⟨d, hg', rfl⟩ := Option.map_eq_some_iff.1 hg
        have q := h.deposit _ _ hg'
        obtain ⟨t, h1, h2, h3, h4⟩ := q.seen
        have hns : d.since = none := by
          have hx : r.sits a = false := by
            rcases ha.facts.2.2 with hx | ⟨hx, _⟩
            · rw [sits_of hx, hp]; rfl
            · exact sits_none hx
          have := q.present o1
          rw [← sits_iff, hx] at this
          cases hd : d.since with
          | none => rfl
          | some t => rw [hd] at this; exact absurd (this.1 rfl) Bool.false_ne_true
        refine ⟨q.tariff, q.serial, q.paid, ?_, ⟨now, h.created, ?_, ?_, .inl ⟨rfl, rfl⟩⟩, fun _ => ?_⟩
        · have q1 := q.claimed
          unfold Deposit.meteredUntil at q1 ⊢
          rw [hns] at q1
          exact Nat.le_trans q1 (sat_mono (Nat.zero_le _))
        · show now ≤ min now r.call.closes
          rw [ocl]; omega
        · show d.metered ≤ now - r.call.createdAt
          omega
        · rw [← sits_iff, sits_entered k.seatsSorted ha]; simp [Deposit.resume]
      · rename_i e
        refine (h.deposit a d hg).carry rfl (Nat.le_refl _) rfl rfl fun _ => ⟨o1, ?_⟩
        rw [sits_entered k.seatsSorted ha, beq_eq_false_iff_ne.2 e, Bool.false_or]
    · rw [hget] at ha' hb'
      intro he
      have key : ∀ x y, (if x = owner then (Rows.get r.deposits owner).map (·.resume now) else
          Rows.get r.deposits x) = some y → ∃ z, Rows.get r.deposits x = some z ∧ z.serial = y.serial := by
        intro x y hx
        split at hx
        · rename_i e; subst e
          obtain ⟨z, hz, rfl⟩ := Option.map_eq_some_iff.1 hx
          exact ⟨z, hz, rfl⟩
        · exact ⟨y, hx, rfl⟩
      obtain ⟨d', h1, h2⟩ := key a d ha'
      obtain ⟨e', h3, h4⟩ := key b e hb'
      exact h.serials a b d' e' h1 h3 (by rw [h2, h4]; exact he)
  | @invite owner s others fresh ho ha hp hd hr hh =>
    obtain ⟨o1, _⟩ := open_facts ho
    refine ⟨seated_ok k ha hp hh (by simp) (fun _ => hr) (by simp), hb, h.created, h.closed, h.reported,
      fun a d hg => ?_, h.serials⟩
    exact (h.deposit a d hg).carry rfl (Nat.le_refl _) rfl rfl fun _ => ⟨o1, sits_seated ha hp _ a⟩
  | lift ho hr hx =>
    obtain ⟨o1, _⟩ := open_facts ho
    refine ⟨withdrawn_ok k o1 hx, hb, h.created, h.closed, h.reported, fun a d hg => ?_, h.serials⟩
    exact (h.deposit a d hg).carry rfl (Nat.le_refl _) rfl rfl fun _ =>
      ⟨o1, sits_withdrawn k.seatsSorted hx a⟩
  | @depart owner s p ho hg hp he hq =>
    exact vacated_good h hn (open_facts ho).1 hg hp (by simp) (by simp)
  | @evict owner s p xs ho hx hg hp he hq =>
    have o1 := (open_facts ho).1
    exact vacated_good (withdrawn_good h o1 hx) hn o1 (get_clearRows_live k.seatsSorted hx hg hp) hp
      (evictDecision_ne r) evictDecision_banned
  | uninvite ho hx =>
    obtain ⟨o1, _⟩ := open_facts ho
    refine ⟨withdrawn_ok k o1 hx, hb, h.created, h.closed, h.reported, fun a d hg => ?_, h.serials⟩
    exact (h.deposit a d hg).carry rfl (Nat.le_refl _) rfl rfl fun _ =>
      ⟨o1, sits_withdrawn k.seatsSorted hx a⟩
  | @ban owner s others fresh ho ha hp hr hh =>
    obtain ⟨o1, _⟩ := open_facts ho
    refine ⟨seated_ok k ha hp hh (by simp) (by simp) (fun _ => hr), hb, h.created, h.closed, h.reported,
      fun a d hg => ?_, h.serials⟩
    exact (h.deposit a d hg).carry rfl (Nat.le_refl _) rfl rfl fun _ => ⟨o1, sits_seated ha hp _ a⟩
  | @close t ho ht he =>
    obtain ⟨_, ocl⟩ := h.active ho
    have hx : min now (closed r t).call.closes = min now r.call.closes := by
      rw [ocl, closes_ended (c := (closed r t).call) rfl]; omega
    refine ⟨closed_ok k t, hb, h.created, fun x hx => ?_, h.reported, fun a d hg => ?_, h.serials⟩
    · cases hx; omega
    · exact (h.deposit a d hg).carry rfl (Nat.le_refl _) rfl hx fun ho => absurd ho (by simp [closed])
  | prune ho hd =>
    refine ⟨pruned_ok k ho, hb, h.created, h.closed, h.reported, fun a d hg => ?_, h.serials⟩
    refine (h.deposit a d hg).carry rfl (Nat.le_refl _) rfl rfl fun hx => ?_
    exact absurd (ho.symm.trans hx) (by simp)
  | hostKey ho hk he =>
    exact h.header hb (k.header rfl rfl rfl rfl rfl rfl rfl (Nat.le_succ _)) rfl rfl rfl rfl rfl h.reported
  | @seatKey owner p e key ho hg hk he =>
    refine ⟨setSeatKey_ok k owner p key, hb, h.created, h.closed, h.reported, fun a d hg => ?_, h.serials⟩
    exact (h.deposit a d hg).carry rfl (Nat.le_refl _) rfl rfl fun ho => ⟨ho, rfl⟩
  | usage ho hd =>
    exact h.header hb (k.header rfl rfl rfl rfl rfl rfl rfl (Nat.le_refl _)) rfl rfl rfl rfl rfl hd
  | route ho =>
    exact h.header hb (k.header rfl rfl rfl rfl rfl rfl rfl (Nat.le_refl _)) rfl rfl rfl rfl rfl h.reported
  | tariff ho ht =>
    have hno := h.unfunded ht
    refine ⟨k.header rfl rfl rfl rfl rfl rfl rfl (Nat.le_refl _), hb, h.created, h.closed, h.reported,
      fun a d hg => ?_, h.serials⟩
    exact absurd ((hno a).symm.trans hg) (by simp)
  | @first owner s t key q ho hg hp ht hno hq =>
    obtain ⟨o1, o2⟩ := open_facts ho
    obtain ⟨_, ocl⟩ := h.active o1
    have hget (a : AccountId) := Rows.get_set r.deposits owner a
      (⟨r.call.nextDeposit, key, q, 0, 0, 0, some now, none⟩ : Deposit)
    refine ⟨counted_ok k _ hno, hb, h.created, h.closed, h.reported, fun a d hd => ?_,
      fun a b d e ha hb' he => ?_⟩
    · change Rows.get (Rows.set r.deposits owner _) a = some d at hd
      rw [hget] at hd
      split at hd
      · rename_i e; subst e; cases hd
        refine ⟨⟨t, ht, hq, Nat.le_of_eq (by simp)⟩, Nat.lt_succ_self _, Nat.zero_le _, Nat.zero_le _,
          ⟨now, h.created, ?_, Nat.zero_le _, .inl ⟨rfl, rfl⟩⟩, fun _ => ?_⟩
        · show now ≤ min now r.call.closes
          rw [ocl]; omega
        · exact ⟨fun _ => ⟨s, hg, hp⟩, fun _ => rfl⟩
      · exact (h.deposit a d hd).carry rfl (Nat.le_succ _) rfl rfl fun ho => ⟨ho, rfl⟩
    · change Rows.get (Rows.set r.deposits owner _) a = some d at ha
      change Rows.get (Rows.set r.deposits owner _) b = some e at hb'
      rw [hget] at ha hb'
      split at ha
      · rename_i e1; cases ha
        split at hb'
        · rename_i e2; rw [e1, e2]
        · have := (h.deposit b e hb').serial
          rw [← he] at this; exact absurd this (Nat.lt_irrefl _)
      · split at hb'
        · cases hb'
          have := (h.deposit a d ha).serial
          rw [he] at this; exact absurd this (Nat.lt_irrefl _)
        · exact h.serials a b d e ha hb' he
  | @topUp owner d q ho hg =>
    refine h.moneyRow hg rfl ?_
    have x := h.deposit _ _ hg
    obtain ⟨t, h1, h2, h3⟩ := x.tariff
    exact ⟨⟨t, h1, Nat.le_trans h2 (Nat.le_add_right _ _), h3⟩, x.serial,
      Nat.le_trans x.paid (Nat.le_add_right _ _), x.claimed, x.seen, x.present⟩
  | claim hg ht he => exact h.moneyRow hg rfl (claimed_ok (h.deposit _ _ hg) ht he)
  | @refund owner d hg =>
    have hget (a : AccountId) := Rows.get_del k.depositsSorted owner a
    have key : ∀ x e, Rows.get (released r owner).deposits x = some e → Rows.get r.deposits x = some e := by
      intro x e hx
      change Rows.get (Rows.del r.deposits owner) x = some e at hx
      rw [hget] at hx
      split at hx
      · cases hx
      · exact hx
    refine ⟨released_ok k hg, hb, h.created, h.closed, h.reported, fun a d hd => ?_,
      fun a b d e ha hb' he => h.serials a b d e (key _ _ ha) (key _ _ hb') he⟩
    exact (h.deposit a d (key _ _ hd)).carry rfl (Nat.le_refl _) rfl rfl fun ho => ⟨ho, rfl⟩

end Iroha.Isi.KaigiSession
