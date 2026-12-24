import Iroha.Isi.KaigiSession.Act

/-! All instructions over typed calls as one type, their effect on the typed tables, and the invariant
that they keep. -/

namespace Iroha.Isi.KaigiSession
open Iroha.Isi.Kaigi (CallId Hop Manifest Lineage UsageArgs HealthArgs RosterArgs EndArgs CreateArgs)

variable {A : Type}

/-- Every instruction that a root with the addition runs on a typed call. -/
inductive Op where
  | create (a : CreateArgs)
  | join (a : RosterArgs)
  | leave (a : RosterArgs)
  | finish (a : EndArgs)
  | usage (a : UsageArgs)
  | route (id : CallId) (m : Option Manifest)
  | health (a : HealthArgs)
  | mediaKey (id : CallId) (key : Option Nat)
  | tariff (id : CallId) (t : Tariff)
  | fund (a : FundArgs)
  | claim (id : CallId) (v : Voucher)
  | refund (id : CallId) (payer : AccountId)
  | prune (id : CallId)

def Op.exec (ctx : Ctx A) (who : AccountId) : Op → Prog (State A) Unit
  | .create a => KaigiSession.create ctx who a
  | .join a => KaigiSession.join ctx who a
  | .leave a => KaigiSession.leave ctx who a
  | .finish a => endCall ctx who a
  | .usage a => recordUsage ctx who a
  | .route id m => setRoute ctx who id m
  | .health a => reportHealth ctx who a
  | .mediaKey id key => setMediaKey ctx who id key
  | .tariff id t => setTariff ctx who id t
  | .fund a => KaigiSession.fund ctx who a
  | .claim id v => KaigiSession.claim ctx who id v
  | .refund id payer => KaigiSession.refund ctx who id payer
  | .prune id => KaigiSession.prune ctx who id

/-- `Op.exec` runs exactly the registered handler models. -/
theorem Op.within (ctx : Ctx A) (who : AccountId) (o : Op) :
    (o.exec ctx who).Within Game.custodyEffects := by
  have hsub : ∀ {p : Prog (State A) Unit}, p.Within Effects.tables → p.Within Game.custodyEffects :=
    fun h => h.mono (fun _ => rfl) (by decide) (fun e h => by cases e <;> cases h)
  cases o with
  | create a => exact hsub (create_within ctx who a)
  | join a => exact hsub (join_within ..)
  | leave a => exact hsub (leave_within ..)
  | finish a => exact hsub (endCall_within ..)
  | usage a => exact hsub (recordUsage_within ..)
  | route id m => exact hsub (setRoute_within ..)
  | health a => exact hsub (reportHealth_within ..)
  | mediaKey id key => exact hsub (setMediaKey_within ..)
  | tariff id t => exact hsub (setTariff_within ..)
  | fund a => exact fund_within ..
  | claim id v => exact claim_within ..
  | refund id payer => exact refund_within ..
  | prune id => exact hsub (prune_within ..)

/-! ## Effect on the typed tables -/

/-- The same typed calls. Every other table may differ. -/
structure SameTables (f g : State A) : Prop where
  calls : g.calls = f.calls
  roster : g.roster = f.roster
  seats : g.seats = f.seats
  deposits : g.deposits = f.deposits
  deps : g.deps = f.deps

theorem SameTables.refl (f : State A) : SameTables f f := ⟨rfl, rfl, rfl, rfl, rfl⟩

theorem SameTables.room {f g : State A} (h : SameTables f g) (c : Call) : g.room c = f.room c := by
  unfold State.room; rw [h.roster, h.seats, h.deposits]

/-- What one accepted instruction does to the typed tables. -/
inductive Touch (ctx : Ctx A) (f g : State A) : Prop
  | nothing (h : SameTables f g)
  | create (a : CreateArgs) (m : Option Manifest) (hn : f.calls a.id = none)
      (hb : (newCall ctx a m).Bounded)
      (h : SameTables ((f.save (f.room (newCall ctx a m))).sync (f.room (newCall ctx a m))
        (a.host :: hopsOf m)) g)
  | change (c : Call) (fav : List AccountId) (n : Room) (xs : List AccountId) (hc : f.calls c.id = some c)
      (hx : Change ctx.now (f.room c) fav n xs) (hb : n.call.Bounded)
      (h : SameTables ((f.save n).sync n xs) g)
  | remove (c : Call) (n : Room) (hc : f.calls c.id = some c) (hx : Change ctx.now (f.room c) [] n [])
      (he : c.ended = true) (hd : pastRetention ctx.now c = true) (hn : n = pruned (f.room c))
      (hb : n.bare) (h : SameTables (f.remove n) g)

/-- The typed tables of a State at ledger time `now`. -/
structure Sound (f : State A) (now : Nat) : Prop where
  keyed : ∀ id c, f.calls id = some c → c.id = id
  /-- No row outlives its header. -/
  owned : ∀ id, f.calls id = none → f.seats id = [] ∧ f.deposits id = [] ∧ ∀ p, f.roster id p = []
  good : ∀ id c, f.calls id = some c → (f.room c).Good now
  /-- The account index lists exactly the accounts with a duty or a claim. -/
  index : ∀ id c, f.calls id = some c → ∀ a, f.deps a id = (f.room c).needs a
  unindexed : ∀ id, f.calls id = none → ∀ a, f.deps a id = false

theorem Sound.later {f : State A} {now t : Nat} (h : Sound f now) (ht : now ≤ t) : Sound f t :=
  ⟨h.keyed, h.owned, fun id c hc => (h.good id c hc).later ht, h.index, h.unindexed⟩

theorem Sound.same {f g : State A} {now : Nat} (h : Sound f now) (k : SameTables f g) : Sound g now := by
  refine ⟨fun id c hc => h.keyed id c (k.calls ▸ hc), fun id hc => ?_, fun id c hc => ?_,
    fun id c hc a => ?_, fun id hc a => ?_⟩
  · rw [k.seats, k.deposits, k.roster]; exact h.owned id (k.calls ▸ hc)
  · rw [k.room]; exact h.good id c (k.calls ▸ hc)
  · rw [k.room, k.deps]; exact h.index id c (k.calls ▸ hc) a
  · rw [k.deps]; exact h.unindexed id (k.calls ▸ hc) a

theorem put_same {α β : Type} [DecidableEq α] {f : α → β} {a : α} {b : β} (h : f a = b) : put f a b = f := by
  funext x
  unfold put
  split
  · rename_i e; rw [e, h]
  · rfl

/-- The tables after a deposit row alone was written. -/
theorem same_setDeposits {f g : State A} {c : Call} (hc : f.calls c.id = some c) (hg : SameTables f g)
    (owner : AccountId) (d : Deposit) :
    SameTables ((f.save (withDeposit (f.room c) owner d)).sync (withDeposit (f.room c) owner d) [])
      (g.setDeposits c.id (Rows.set (f.deposits c.id) owner d)) := by
  refine ⟨?_, ?_, ?_, ?_, ?_⟩
  · exact hg.calls.trans (put_same hc).symm
  · exact hg.roster.trans (put_same rfl).symm
  · exact hg.seats.trans (put_same rfl).symm
  · show put g.deposits c.id _ = put f.deposits c.id _
    rw [hg.deposits]; rfl
  · refine hg.deps.trans ?_
    funext a i
    simp [State.sync, State.save]

theorem edited_touch {ctx : Ctx A} {id : CallId} {body : Body A} {w w' : World (State A)} {c : Call}
    {e : Edit} (hs : Sound w.fam ctx.now) (h : Edited ctx id body w w' c e)
    {fav : List AccountId} (ha : e.Acts ctx.now (w.fam.room c) fav) : Touch ctx w.fam w'.fam := by
  have hid := hs.keyed id c h.loaded.2
  have hc : w.fam.calls c.id = some c := hid ▸ h.loaded.2
  rw [h.result]
  show Touch ctx w.fam (e.effect w.fam)
  unfold Edit.effect
  rcases ha with hr | ⟨n, hr, hx, _⟩
  · rw [hr]; exact .nothing ⟨rfl, rfl, rfl, rfl, rfl⟩
  · have hb := h.stored n hr
    rw [hr]
    simp only [storable, Bool.and_eq_true] at hb
    exact .change c _ n e.touched hc hx (Call.check_iff.1 hb.2) ⟨rfl, rfl, rfl, rfl, rfl⟩

/-- Every accepted instruction is one of the listed changes to one call. -/
theorem Op.touch {ctx : Ctx A} {who : AccountId} {o : Op} {w w' : World (State A)} {u : Unit}
    (hs : Sound w.fam ctx.now) (hg : Forest w.fam.base.lineage)
    (h : (o.exec ctx who).run w = .ok (u, w')) : Touch ctx w.fam w'.fam := by
  have good : ∀ {id : CallId} {c : Call}, Loaded w id c → (w.fam.room c).Good ctx.now ∧
      w.fam.calls c.id = some c := fun {id c} hl => ⟨hs.good id c hl.2, hs.keyed id c hl.2 ▸ hl.2⟩
  cases o with
  | create a =>
    obtain ⟨c, _, h1, h2, rfl⟩ := create_ok.1 h
    obtain ⟨m, _, rfl⟩ := h1.route
    simp only [storable, Bool.and_eq_true] at h2
    exact .create a m h1.unused.1 (Call.check_iff.1 h2.2) ⟨rfl, rfl, rfl, rfl, rfl⟩
  | join a => obtain ⟨c, e, h⟩ := join_ok.1 h
              obtain ⟨fav, hj, _⟩ := joinBody_acts (good h.loaded).1.rows h.action
              exact edited_touch hs h hj
  | leave a => obtain ⟨c, e, h⟩ := leave_ok.1 h
               exact edited_touch hs h (leaveBody_acts (good h.loaded).1.rows hg h.action)
  | finish a => obtain ⟨c, e, h⟩ := endCall_ok.1 h; exact edited_touch hs h (endBody_acts h.action)
  | usage a => obtain ⟨c, e, h⟩ := recordUsage_ok.1 h; exact edited_touch hs h (usageBody_acts h.action)
  | route id m => obtain ⟨c, e, h⟩ := setRoute_ok.1 h; exact edited_touch hs h (routeBody_acts h.action)
  | health a => obtain ⟨c, e, h⟩ := reportHealth_ok.1 h; exact edited_touch hs h (healthBody_acts h.action)
  | mediaKey id key => obtain ⟨c, e, h⟩ := setMediaKey_ok.1 h
                       exact edited_touch hs h (mediaKeyBody_acts (good h.loaded).1.rows h.action)
  | tariff id t => obtain ⟨c, e, h⟩ := setTariff_ok.1 h; exact edited_touch hs h (tariffBody_acts h.action)
  | fund a =>
    obtain ⟨c, owner, d, m, h⟩ := fund_ok.1 h
    obtain ⟨g1, g2⟩ := good h.loaded
    obtain ⟨_, ⟨x, hx⟩, _⟩ := h.moved.frame
    have hm : SameTables w.fam m.fam := by rw [hx]; exact ⟨rfl, rfl, rfl, rfl, rfl⟩
    rcases h.change g1 with ⟨_, _, hd, hc⟩ | ⟨old, _, _, hd, hc⟩
    · rcases h.result with ⟨_, _, _, hb, rfl⟩ | ⟨hd', _⟩
      · simp only [storable, Bool.and_eq_true] at hb
        refine .change c _ _ _ g2 hc (Call.check_iff.1 hb.2) ?_
        rw [hx]; exact ⟨rfl, rfl, rfl, rfl, rfl⟩
      · exact absurd hd hd'
    · rcases h.result with ⟨hd', _⟩ | ⟨_, rfl⟩
      · exact absurd hd' hd
      · exact .change c _ _ _ g2 hc g1.bounded (same_setDeposits g2 hm owner d)
  | claim id v =>
    obtain ⟨c, t, d, credited, owed, m, h⟩ := claim_ok.1 h
    obtain ⟨g1, g2⟩ := good h.loaded
    obtain ⟨_, ⟨x, hx⟩, _⟩ := h.paid.frame
    have hm : SameTables w.fam m.fam := by rw [hx]; exact ⟨rfl, rfl, rfl, rfl, rfl⟩
    rw [h.result]
    exact .change c _ _ _ g2 h.change g1.bounded (same_setDeposits g2 hm v.payer _)
  | refund id payer =>
    obtain ⟨c, t, d, rest, m, h⟩ := refund_ok.1 h
    obtain ⟨g1, g2⟩ := good h.loaded
    obtain ⟨_, ⟨x, hx⟩, _⟩ := h.paid.frame
    have hb := h.stored
    simp only [storable, Bool.and_eq_true] at hb
    rw [h.result]
    refine .change c _ _ _ g2 h.change (Call.check_iff.1 hb.2) ?_
    rw [hx]; exact ⟨rfl, rfl, rfl, rfl, rfl⟩
  | prune id =>
    obtain ⟨c, n, h⟩ := prune_ok.1 h
    obtain ⟨g1, g2⟩ := good h.loaded
    obtain ⟨hn, hc⟩ := h.change g1.rows
    rcases h.result with ⟨hb, rfl⟩ | ⟨_, _, hb, rfl⟩
    · exact .remove c n g2 hc h.ended h.due hn hb (.refl _)
    · simp only [storable, Bool.and_eq_true] at hb
      exact .change c _ n [] g2 hc (Call.check_iff.1 hb.2) ⟨rfl, rfl, rfl, rfl, rfl⟩

/-! ## The invariant after an instruction -/

theorem room_save {f : State A} {n : Room} {xs : List AccountId} {c : Call} :
    ((f.save n).sync n xs).room c = if c.id = n.call.id then ⟨c, n.pages, n.seats, n.deposits⟩ else f.room c := by
  unfold State.room State.sync State.save put
  by_cases h : c.id = n.call.id <;> simp [h]

/-- A new header has no row and no index entry before it is written. -/
theorem newCall_good {ctx : Ctx A} {f : State A} (hs : Sound f ctx.now) {a : CreateArgs} {m : Option Manifest}
    (hn : f.calls a.id = none) (hb : (newCall ctx a m).Bounded) : (f.room (newCall ctx a m)).Good ctx.now := by
  obtain ⟨h1, h2, h3⟩ := hs.owned a.id hn
  have e1 : (f.room (newCall ctx a m)).seats = [] := h1
  have e2 : (f.room (newCall ctx a m)).deposits = [] := h2
  have e3 : ∀ p, (f.room (newCall ctx a m)).pages p = [] := h3
  refine ⟨⟨?_, fun p => ?_, ?_, ?_, ?_, fun p => ?_, fun p x e hg => ?_, fun _ => ?_, fun _ x s hg => ?_,
    fun _ p x e hg => ?_⟩, hb, Nat.le_refl _, fun t ht => ?_, Nat.zero_le _, fun x d hg => ?_,
    fun x y d e hg => ?_⟩
  · rw [e1]; exact Rows.sorted_nil
  · rw [e3]; exact Rows.sorted_nil
  · rw [e2]; exact Rows.sorted_nil
  · rw [e1]; rfl
  · rw [e2]; rfl
  · rw [e3]; rfl
  · rw [e3] at hg; cases hg
  · rw [e1]; rfl
  · rw [e1] at hg; cases hg
  · rw [e3] at hg; cases hg
  · cases ht
  · rw [e2] at hg; cases hg
  · rw [e2] at hg; cases hg

theorem Touch.sound {ctx : Ctx A} {f g : State A} (hs : Sound f ctx.now) (hu : ctx.now ≤ u64Max)
    (h : Touch ctx f g) : Sound g ctx.now := by
  cases h with
  | nothing h => exact hs.same h
  | create a m hn hb h =>
    refine Sound.same ?_ h
    have hg := newCall_good hs hn hb
    obtain ⟨o1, o2, o3⟩ := hs.owned a.id hn
    have hcalls : ∀ i, ((f.save (f.room (newCall ctx a m))).sync (f.room (newCall ctx a m))
        (a.host :: hopsOf m)).calls i = if i = a.id then some (newCall ctx a m) else f.calls i := fun i => rfl
    have hroom : ∀ c, ((f.save (f.room (newCall ctx a m))).sync (f.room (newCall ctx a m))
        (a.host :: hopsOf m)).room c = f.room c := by
      intro c; rw [room_save]; split
      · rename_i e; unfold State.room; rw [e]; rfl
      · rfl
    refine ⟨fun id c hc => ?_, fun id hc => ?_, fun id c hc => ?_, fun id c hc x => ?_, fun id hc x => ?_⟩
    · rw [hcalls] at hc
      split at hc
      · rename_i e; cases hc; exact e.symm
      · exact hs.keyed id c hc
    · rw [hcalls] at hc
      split at hc
      · cases hc
      · rename_i e
        have := hs.owned id hc
        exact ⟨(put_other _ _ e).trans this.1, (put_other _ _ e).trans this.2.1,
          fun p => (congrFun (put_other _ _ e) p).trans (this.2.2 p)⟩
    · rw [hroom]
      rw [hcalls] at hc
      split at hc
      · cases hc; exact hg
      · exact hs.good id c hc
    · rw [hroom]
      rw [hcalls] at hc
      show (if id = a.id ∧ x ∈ a.host :: hopsOf m then _ else f.deps x id) = _
      split at hc
      · rename_i e; cases hc
        split
        · rfl
        · rename_i hx
          have hx : x ∉ a.host :: hopsOf m := fun h => hx ⟨e, h⟩
          rw [e, hs.unindexed a.id hn x]
          simp only [List.mem_cons, not_or] at hx
          unfold Room.needs
          have e1 : (f.room (newCall ctx a m)).seats = [] := o1
          have e2 : (f.room (newCall ctx a m)).deposits = [] := o2
          have e3 : (m.any fun m => m.hops.any (·.relay == x)) = false := by
            cases m with
            | none => rfl
            | some m =>
              simp only [hopsOf, Option.elim, List.mem_map, not_exists, not_and] at hx
              simp only [Option.any_some, List.any_eq_false, beq_iff_eq]
              exact fun y hy e => hx.2 y hy e
          rw [e1, e2]
          show false = (x == a.host && _ || _ || _ || m.any _)
          rw [e3, beq_eq_false_iff_ne.2 hx.1]; rfl
      · rename_i e
        rw [if_neg (fun h => e h.1)]
        exact hs.index id c hc x
    · rw [hcalls] at hc
      split at hc
      · cases hc
      · rename_i e
        show (if id = a.id ∧ x ∈ a.host :: hopsOf m then _ else f.deps x id) = _
        rw [if_neg (fun h => e h.1)]
        exact hs.unindexed id hc x
  | change c fav n xs hc hx hb h =>
    refine Sound.same ?_ h
    have hid : n.call.id = c.id := hx.same.id
    have hg := good_change (hs.good _ _ hc) hu hb hx
    have hcalls : ∀ i, ((f.save n).sync n xs).calls i = if i = c.id then some n.call else f.calls i := by
      intro i; show (if i = n.call.id then _ else _) = _; rw [hid]
    refine ⟨fun id d hd => ?_, fun id hd => ?_, fun id d hd => ?_, fun id d hd x => ?_, fun id hd x => ?_⟩
    · rw [hcalls] at hd
      split at hd
      · rename_i e; cases hd; rw [e, hid]
      · exact hs.keyed id d hd
    · rw [hcalls] at hd
      split at hd
      · cases hd
      · rename_i e
        have e : id ≠ n.call.id := hid ▸ e
        have := hs.owned id hd
        exact ⟨(put_other _ _ e).trans this.1, (put_other _ _ e).trans this.2.1,
          fun p => (congrFun (put_other _ _ e) p).trans (this.2.2 p)⟩
    · rw [hcalls] at hd
      split at hd
      · cases hd; rw [room_save, if_pos rfl]; exact hg
      · rename_i e
        rw [room_save, if_neg (by rw [hs.keyed id d hd, hid]; exact e)]
        exact hs.good id d hd
    · rw [hcalls] at hd
      show (if id = n.call.id ∧ x ∈ xs then n.needs x else f.deps x id) = _
      split at hd
      · rename_i e; cases hd
        rw [room_save, if_pos rfl]
        split
        · rfl
        · rename_i hy
          rw [e, hs.index _ _ hc x]
          exact (hx.index (hs.good _ _ hc) (fun h => hy ⟨e.trans hid.symm, h⟩)).symm
      · rename_i e
        rw [if_neg (fun h => e (h.1.trans hid)), room_save,
          if_neg (by rw [hs.keyed id d hd, hid]; exact e)]
        exact hs.index id d hd x
    · rw [hcalls] at hd
      split at hd
      · cases hd
      · rename_i e
        show (if id = n.call.id ∧ x ∈ xs then n.needs x else f.deps x id) = _
        rw [if_neg (fun h => e (h.1.trans hid))]
        exact hs.unindexed id hd x
  | remove c n hc hx he hd hn hb h =>
    refine Sound.same ?_ h
    have hid : n.call.id = c.id := hx.same.id
    have g0 := hs.good _ _ hc
    have hnb : n.call.Bounded := by
      subst hn
      have b := g0.bounded
      have hr : (pruned (f.room c)).call.retained ≤ maxRetained := by rw [hb.1]; exact Nat.zero_le _
      refine ⟨b.limit, b.profile, b.commitment, b.length, b.trailing, b.page, b.live, hr, b.capacity, ?_,
        b.duration, b.gas, b.route, b.tariff, b.deposits⟩
      rcases b.status with hx | hx
      · exact absurd (he.symm.trans hx.1) (by simp)
      · exact .inr hx
    have hg := good_change g0 hu hnb hx
    have hen : n.call.ended = true := (hx.same.ended he).1
    have hseats : n.seats = [] := List.eq_nil_of_length_eq_zero (hg.rows.retained ▸ hb.1)
    have hdeps : n.deposits = [] := List.eq_nil_of_length_eq_zero (hg.rows.opened ▸ hb.2)
    have hp : n.call.pages = [] ∧ n.call.route = none := by
      rcases hnb.status with hx | hx
      · exact absurd (hen.symm.trans hx.1) (by simp)
      · exact hx.2.2
    have hpages : ∀ p, n.pages p = [] := by
      intro p
      refine List.eq_nil_of_length_eq_zero ?_
      rw [hg.rows.counts p, hp.1]; rfl
    have hcalls : ∀ i, (f.remove n).calls i = if i = c.id then none else f.calls i := by
      intro i
      show (if i = n.call.id then none else f.calls i) = _
      rw [hid]
    have hroom : ∀ d : Call, d.id ≠ c.id → (f.remove n).room d = f.room d := by
      intro d hd
      have := room_save (f := f) (n := n) (xs := []) (c := d)
      rw [if_neg (by rw [hid]; exact hd)] at this
      exact this
    have hno : ∀ x, n.needs x = false := by
      intro x
      unfold Room.needs
      rw [hen, hb.2, hdeps, hp.2]; simp
    refine ⟨fun id d hd => ?_, fun id hd => ?_, fun id d hd => ?_, fun id d hd x => ?_, fun id hd x => ?_⟩
    · rw [hcalls] at hd
      split at hd
      · cases hd
      · exact hs.keyed id d hd
    · by_cases e : id = c.id
      · have e : id = n.call.id := e.trans hid.symm
        subst e
        exact ⟨(put_at ..).trans hseats, (put_at ..).trans hdeps,
          fun p => (congrFun (put_at ..) p).trans (hpages p)⟩
      · rw [hcalls, if_neg e] at hd
        have e : id ≠ n.call.id := hid ▸ e
        have := hs.owned id hd
        exact ⟨(put_other _ _ e).trans this.1, (put_other _ _ e).trans this.2.1,
          fun p => (congrFun (put_other _ _ e) p).trans (this.2.2 p)⟩
    · rw [hcalls] at hd
      split at hd
      · cases hd
      · rename_i e
        rw [hroom d (by rw [hs.keyed id d hd]; exact e)]
        exact hs.good id d hd
    · rw [hcalls] at hd
      split at hd
      · cases hd
      · rename_i e
        rw [hroom d (by rw [hs.keyed id d hd]; exact e)]
        exact hs.index id d hd x
    · by_cases e : id = c.id
      · subst e
        show f.deps x c.id = false
        rw [hs.index _ _ hc x, ← hx.index g0 List.not_mem_nil]
        exact hno x
      · rw [hcalls, if_neg e] at hd
        exact hs.unindexed id hd x

/-- Every accepted instruction keeps the invariant. -/
theorem Op.sound {ctx : Ctx A} {who : AccountId} {o : Op} {w w' : World (State A)} {u : Unit}
    (hs : Sound w.fam ctx.now) (hg : Forest w.fam.base.lineage) (hu : ctx.now ≤ u64Max)
    (h : (o.exec ctx who).run w = .ok (u, w')) : Sound w'.fam ctx.now :=
  (Op.touch hs hg h).sound hs hu

/-- The empty tables of a root that has just selected the addition. -/
theorem sound_empty {f : State A} (now : Nat) (h1 : ∀ id, f.calls id = none)
    (h2 : ∀ id, f.seats id = [] ∧ f.deposits id = [] ∧ ∀ p, f.roster id p = [])
    (h3 : ∀ a id, f.deps a id = false) : Sound f now := by
  have hno : ∀ {id c}, f.calls id = some c → False := fun {id c} hc => by rw [h1 id] at hc; cases hc
  exact ⟨fun _ _ hc => (hno hc).elim, fun id _ => h2 id, fun _ _ hc => (hno hc).elim,
    fun _ _ hc => (hno hc).elim, fun id _ a => h3 a id⟩

end Iroha.Isi.KaigiSession
