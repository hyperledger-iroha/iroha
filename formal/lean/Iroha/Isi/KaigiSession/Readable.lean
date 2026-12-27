import Iroha.Isi.KaigiSession.Backing
import Iroha.Isi.KaigiSession.Reload

/-! What an open deposit still holds has to stay inside the numeric domain (28 decimal places, 511 bits),
or no node could return it or restore the State. A top-up checks this. A claim keeps it, because the
custody balance that covers the deposit stays inside the domain too. With this, a State that the handlers
reach passes every restore check of its calls and of custody. -/

namespace Iroha.Isi.KaigiSession
open Iroha.Isi.Kaigi (CallId)

variable {A : Type}

/-! ## Canonical amounts -/

/-- Canonical quantities, by the scale that represents them. -/
theorem representable_iff {q : Nat} :
    representable q = true ↔ ∃ s, s ≤ maxScale ∧ 10 ^ (maxScale - s) ∣ q ∧ q ≤ maxMantissa * 10 ^ (maxScale - s) := by
  unfold representable fitsAt
  simp only [List.any_eq_true, List.mem_range, Bool.and_eq_true, beq_iff_eq, Nat.lt_succ_iff,
    ← Nat.dvd_iff_mod_eq_zero]
  constructor
  · rintro ⟨s, h, d, l⟩
    refine ⟨s, h, d, ?_⟩
    have := Nat.mul_le_mul_right (10 ^ (maxScale - s)) (Nat.le_of_ble_eq_true l)
    rwa [Nat.div_mul_cancel d] at this
  · rintro ⟨s, h, d, l⟩
    exact ⟨s, h, d, Nat.ble_eq_true_of_le (Nat.div_le_of_le_mul (by rwa [Nat.mul_comm] at l))⟩

theorem dvd_scale {s t q : Nat} (h : s ≤ t) (d : 10 ^ (maxScale - s) ∣ q) : 10 ^ (maxScale - t) ∣ q :=
  Nat.dvd_trans (Nat.pow_dvd_pow 10 (by omega)) d

/-- A payment out of custody keeps the rest of the deposit in the domain: the deposit held `x`, custody
held `b ≥ x`, and the asset kernel accepted the balance that is left. -/
theorem claim_keeps {b x p : Nat} (hb : representable b = true) (hr : representable (b - p) = true)
    (hx : representable x = true) (hp : p ≤ x) (hc : x ≤ b) : representable (x - p) = true := by
  obtain ⟨s, hs, ds, ls⟩ := representable_iff.1 hb
  obtain ⟨t, ht, dt, lt⟩ := representable_iff.1 hr
  obtain ⟨u, hu, du, lu⟩ := representable_iff.1 hx
  -- The finest of the three scales divides all of them, and its own bound covers the rest.
  have key : ∀ v, v ≤ maxScale → s ≤ v → t ≤ v → u ≤ v → x - p ≤ maxMantissa * 10 ^ (maxScale - v) →
      representable (x - p) = true := by
    intro v hv h1 h2 h3 h4
    refine representable_iff.2 ⟨v, hv, ?_, h4⟩
    have a := dvd_scale h1 ds
    have c := dvd_scale h2 dt
    have d := dvd_scale h3 du
    have e : x - p = x - (b - (b - p)) := by omega
    rw [e]
    exact Nat.dvd_sub d (Nat.dvd_sub a c)
  rcases Nat.le_total s t with st | st
  · rcases Nat.le_total t u with tu | tu
    · exact key u hu (Nat.le_trans st tu) tu (Nat.le_refl _) (by omega)
    · exact key t ht st (Nat.le_refl _) tu (by omega)
  · rcases Nat.le_total s u with su | su
    · exact key u hu su (Nat.le_trans st su) (Nat.le_refl _) (by omega)
    · exact key s hs (Nat.le_refl _) st su (by omega)

theorem held_isSome {d : Deposit} (h : d.paid ≤ d.funded) :
    d.held.isSome = true ↔ representable d.rest = true := by
  unfold Deposit.held checkedSub Deposit.rest
  by_cases hr : representable (d.funded - d.paid) = true <;> simp [h, hr]

/-! ## Every deposit stays readable -/

/-- `held` succeeds for every open deposit. -/
def Readable (f : State A) : Prop := ∀ id a d, Rows.get (f.deposits id) a = some d → d.held.isSome = true

theorem readable_put {f g : State A} (h : Readable f) {id : CallId} {r : Rows Deposit}
    (hg : g.deposits = put f.deposits id r) (hr : ∀ a d, Rows.get r a = some d → d.held.isSome = true) :
    Readable g := by
  intro i a d hd
  rw [hg] at hd
  unfold put at hd
  split at hd
  · exact hr a d hd
  · exact h i a d hd

theorem SameMoney.held {r n : Room} (hm : SameMoney r n) (h : ∀ a d, Rows.get r.deposits a = some d → d.held.isSome = true)
    {a : AccountId} {d : Deposit} (hd : Rows.get n.deposits a = some d) : d.held.isSome = true := by
  have h1 := hm.rows a
  rw [hd] at h1
  cases hr : Rows.get r.deposits a with
  | none => rw [hr] at h1; cases h1
  | some e =>
    rw [hr] at h1
    simp only [Option.map_some, Option.some.injEq, Deposit.money, Prod.mk.injEq] at h1
    have h2 := h a e hr
    unfold Deposit.held at *
    rw [h1.2.1, h1.2.2.1]; exact h2

theorem edited_readable {ctx : Ctx A} {id : CallId} {body : Body A} {w w' : World (State A)}
    {c : Call} {e : Edit} {fav : List AccountId} (hq : Readable w.fam) (h : Edited ctx id body w w' c e)
    (ha : e.Acts ctx.now (w.fam.room c) fav) : Readable w'.fam := by
  have hr := h.result
  subst hr
  show Readable (e.effect w.fam)
  unfold Edit.effect
  rcases ha with hr | ⟨n, hr, _, hm⟩
  · rw [hr]; exact hq
  · rw [hr]
    exact readable_put hq (id := n.call.id) (r := n.deposits) rfl fun a d hd => hm.held (hq _) hd

/-- The balance that a movement leaves at its source is a valid amount. -/
theorem move_left {l l' : Ledger} {src dst : AssetKey} {q : Nat} (h : l.move src dst q = .ok l') :
    representable (l.amount src - q) = true := by
  unfold Ledger.move at h
  split at h
  · cases h
  split at h
  · cases h
  split at h
  · cases h
  split at h
  · cases h
  rename_i b hb
  split at h
  · cases h
  split at h
  · cases h
  rename_i r hr
  unfold Ledger.amount
  rw [hb]
  exact (checkedSub_eq_some.1 hr).2.1

/-- What a payment leaves in custody is a valid amount. -/
theorem PaidOut.left {ctx : Ctx A} {p : Permit} {t : Tariff} {to : AccountId} {q : Nat} {w w' : World (State A)}
    (h : PaidOut ctx p t to q w w') (hk : Kernel.Clean ctx) (hq : q ≠ 0) :
    representable (KaigiSession.pot ctx w.ledger t.asset - q) = true := by
  rcases h with ⟨h, _⟩ | ⟨_, dst, _, _, l₁, l₂, h1, _, h2, _⟩
  · exact absurd h hq
  · have h3 : l₁.amount (t.key ctx.custody) = w.ledger.amount (t.key ctx.custody) :=
      Game.replay_moves_frame h1 fun x hx => by
        have := hk _ _ _ x hx
        exact ⟨fun e => this.1 (by rw [e]; rfl), fun e => this.2 (by rw [e]; rfl)⟩
    have h4 := move_left (replay_one h2)
    simp only [h3] at h4
    exact h4

/-- Custody holds at least what one deposit still holds. -/
theorem Backed.covers {ctx : Ctx A} {w : World (State A)} (h : Backed ctx w) {id : CallId} {c : Call}
    {t : Tariff} (hc : w.fam.calls id = some c) (ht : c.tariff = some t) {a : AccountId} {d : Deposit}
    (hd : Rows.get (w.fam.deposits id) a = some d) : d.rest ≤ pot ctx w.ledger t.asset := by
  have h1 := h t.asset [id] (by simp)
  have h2 : owed w.fam t.asset [id] = Rows.sum Deposit.rest (w.fam.deposits id) := by
    unfold owed State.owes
    simp [hc, ht]
  rw [h2] at h1
  exact Nat.le_trans (Rows.le_sum (f := Deposit.rest) hd) h1

/-- **An accepted instruction leaves every open deposit readable.** -/
theorem Op.readable {ctx : Ctx A} {who : AccountId} {o : Op} {w w' : World (State A)} {u : Unit}
    (hs : Sound w.fam ctx.now) (he : Surroundings ctx ctx.custody ctx.instanceOf who w) (hb : Backed ctx w) (ho : o.Typed)
    (hq : Readable w.fam) (h : (o.exec ctx who).run w = .ok (u, w')) : Readable w'.fam := by
  have good : ∀ {i : CallId} {c' : Call}, Loaded w i c' → (w.fam.room c').Ok :=
    fun {i c'} hl => (hs.good i c' hl.2).rows
  cases o with
  | create a =>
    obtain ⟨c', _, h1, _, rfl⟩ := create_ok.1 h
    exact readable_put hq (id := c'.id) (r := w.fam.deposits c'.id) rfl (hq _)
  | join a => obtain ⟨c', e, h⟩ := join_ok.1 h
              obtain ⟨fav, hA, _⟩ := joinBody_acts (good h.loaded) h.action
              exact edited_readable hq h hA
  | leave a => obtain ⟨c', e, h⟩ := leave_ok.1 h
               exact edited_readable hq h (leaveBody_acts (good h.loaded) he.forest h.action)
  | finish a => obtain ⟨c', e, h⟩ := endCall_ok.1 h; exact edited_readable hq h (endBody_acts h.action)
  | usage a => obtain ⟨c', e, h⟩ := recordUsage_ok.1 h; exact edited_readable hq h (usageBody_acts h.action)
  | route i m => obtain ⟨c', e, h⟩ := setRoute_ok.1 h; exact edited_readable hq h (routeBody_acts h.action)
  | health a => obtain ⟨c', e, h⟩ := reportHealth_ok.1 h; exact edited_readable hq h (healthBody_acts h.action)
  | mediaKey i key => obtain ⟨c', e, h⟩ := setMediaKey_ok.1 h
                      exact edited_readable hq h (mediaKeyBody_acts (good h.loaded) h.action)
  | tariff i t => obtain ⟨c', e, h⟩ := setTariff_ok.1 h; exact edited_readable hq h (tariffBody_acts h.action)
  | fund a =>
    obtain ⟨c, owner, x, m, h⟩ := fund_ok.1 h
    obtain ⟨_, ⟨y, hy⟩, _⟩ := h.moved.frame
    have hy : m.fam = { w.fam with asset := y } := hy
    have hx : x.held.isSome = true := by
      have hr := h.checked.row
      cases hd : Rows.get (w.fam.deposits c.id) owner with
      | none =>
        change fundedRow ctx _ a (Rows.get (w.fam.deposits c.id) owner) = _ at hr
        rw [hd] at hr
        simp only [fundedRow] at hr
        split at hr
        · cases hr
          exact (held_isSome (Nat.zero_le _)).2 ho
        · cases hr
      | some old =>
        change fundedRow ctx _ a (Rows.get (w.fam.deposits c.id) owner) = _ at hr
        rw [hd] at hr
        simp only [fundedRow] at hr
        split at hr
        · exact (Option.filter_eq_some_iff.1 hr).2
        · cases hr
    have key : ∀ b d, Rows.get (Rows.set (w.fam.deposits c.id) owner x) b = some d → d.held.isSome = true := by
      intro b d hd
      rw [Rows.get_set] at hd
      split at hd
      · cases hd; exact hx
      · exact hq _ b d hd
    rcases h.result with ⟨_, _, _, _, rfl⟩ | ⟨_, rfl⟩ <;>
      refine readable_put hq (id := c.id) (r := Rows.set (w.fam.deposits c.id) owner x) ?_ key <;>
      (show put m.fam.deposits c.id _ = _; rw [hy]) <;> rfl
  | claim i v =>
    obtain ⟨c, t, x, credited, owed, m, h⟩ := claim_ok.1 h
    obtain ⟨_, ⟨y, hy⟩, _⟩ := h.paid.frame
    have hc := h.loaded.2
    have hid := hs.keyed _ c hc
    have g := hs.good _ _ hc
    have hd := g.deposit _ _ h.credit.deposit
    have hpaid : x.paid ≤ x.funded := hd.paid
    obtain ⟨spec, _, he1⟩ := h.credit.earned
    obtain ⟨_, he2⟩ := earned_some he1
    have howed : owed ≤ x.funded := by rw [he2]; exact Nat.min_le_right _ _
    have hold := hq _ _ _ h.credit.deposit
    have hnew : (claimedRow x credited owed).held.isSome = true := by
      refine (held_isSome (show max x.paid owed ≤ x.funded by omega)).2 ?_
      show representable (x.funded - max x.paid owed) = true
      by_cases hz : owed - x.paid = 0
      · rw [show max x.paid owed = x.paid by omega]
        exact (held_isSome hpaid).1 hold
      · have h5 : x.funded - max x.paid owed = x.rest - (owed - x.paid) := by unfold Deposit.rest; omega
        rw [h5]
        exact claim_keeps (he.balances t.asset) (PaidOut.left h.paid he.clean hz) ((held_isSome hpaid).1 hold)
          (by unfold Deposit.rest; omega) (hb.covers (by rw [hid]; exact hc) h.credit.tariff h.credit.deposit)
    refine readable_put hq (id := c.id)
      (r := Rows.set (w.fam.deposits c.id) v.payer (claimedRow x credited owed)) ?_ fun b d hd => ?_
    · rw [h.result]; show put m.fam.deposits c.id _ = _; rw [hy]
    · rw [Rows.get_set] at hd
      split at hd
      · cases hd; exact hnew
      · exact hq _ b d hd
  | refund i payer =>
    obtain ⟨c, t, x, rest, m, h⟩ := refund_ok.1 h
    obtain ⟨_, ⟨y, hy⟩, _⟩ := h.paid.frame
    refine readable_put hq (id := c.id) (r := Rows.del (w.fam.deposits c.id) payer) ?_ fun b d hd => ?_
    · rw [h.result]; show put m.fam.deposits c.id _ = _; rw [hy]; rfl
    · rw [Rows.get_del (r := w.fam.deposits c.id) (good h.loaded).depositsSorted] at hd
      split at hd
      · cases hd
      · exact hq _ b d hd
  | prune i =>
    obtain ⟨c, n, h⟩ := prune_ok.1 h
    obtain ⟨rfl, _⟩ := h.change (good h.loaded)
    have hd : Readable { w.fam with deposits := put w.fam.deposits c.id (w.fam.deposits c.id) } :=
      readable_put hq (id := c.id) (r := w.fam.deposits c.id) rfl (hq _)
    rcases h.result with ⟨_, rfl⟩ | ⟨_, _, _, rfl⟩ <;> exact hd

theorem readable_empty {f : State A} {now : Nat} (hs : Sound f now) (h : ∀ id, f.calls id = none) :
    Readable f := by
  intro id a d hd
  rw [(hs.owned id (h id)).2.1] at hd
  cases hd

/-- **Every open deposit is readable at every moment of a history.** -/
theorem Ledgered.readable {k : AccountId} {i : CallId → AccountId → Nat → Nat} {w v : World (State A)} {t u : Nat} {ctx : Ctx A}
    (hs : Sound w.fam t) (ho : Ordinary k w.fam) (hk : ctx.custody = k) (hb : Backed ctx w)
    (hq : Readable w.fam) (h : Ledgered k i w t v u) : Readable v.fam := by
  induction h with
  | start => exact hq
  | @act v x u ctx' who o r hu hn he ht h ih =>
    obtain ⟨h1, _, h3⟩ := r.backed hs ho hk hb
    have hc := he.custody
    have hi := he.instances
    subst hc hi
    refine Op.readable (h1.later hu) he (fun d ids hi => ?_) ht ih h
    have := h3 d ids hi
    unfold pot potKey at *; rw [hk] at this; exact this
  | idle _ _ hsame _ ih => exact fun id a d hd => ih id a d (hsame.deposits ▸ hd)

/-! ## The instance names the call -/

/-- Every call carries the instance that belongs to its network, ID, host and creation time. -/
def Sealed (i : CallId → AccountId → Nat → Nat) (f : State A) : Prop :=
  ∀ id c, f.calls id = some c → c.inst = i c.id c.host c.createdAt

theorem sealed_put {i : CallId → AccountId → Nat → Nat} {f g : State A} (h : Sealed i f) {id : CallId}
    {b : Option Call} (hg : g.calls = put f.calls id b) (hb : ∀ e, b = some e → e.inst = i e.id e.host e.createdAt) :
    Sealed i g := by
  intro j c hc
  rw [hg] at hc
  unfold put at hc
  split at hc
  · exact hb c hc
  · exact h j c hc

theorem Touch.sealed {ctx : Ctx A} {f g : State A} (h : Touch ctx f g) (hi : Sealed ctx.instanceOf f) :
    Sealed ctx.instanceOf g := by
  cases h with
  | nothing h => intro id c hc; exact hi id c (h.calls ▸ hc)
  | create a m _ _ h => exact sealed_put hi h.calls fun e he => by cases he; rfl
  | change c fav n xs hc hx _ h =>
    refine sealed_put hi h.calls fun e he => ?_
    cases he
    have k := hx.same
    rw [k.inst, k.id, k.host, k.createdAt]
    exact hi _ c hc
  | remove c n _ _ _ _ _ _ h => exact sealed_put hi h.calls fun e he => by cases he

theorem Ledgered.sealed {k : AccountId} {i : CallId → AccountId → Nat → Nat} {w v : World (State A)} {t u : Nat}
    (hs : Sound w.fam t) (hi : Sealed i w.fam) (h : Ledgered k i w t v u) : Sealed i v.fam := by
  have hh := hs
  induction h with
  | start => exact hi
  | @act v x u ctx who o r hu _ he _ h ih =>
    have e := he.instances
    subst e
    exact (Op.touch (((r.history hs).sound hs).later hu) he.forest h).sealed ih
  | idle _ _ hsame _ ih => intro id c hc; exact ih id c (hsame.calls ▸ hc)

/-! ## The restore check of custody -/

/-- One unit of an asset, counted in the finest amount. -/
def whole : Nat := 10 ^ maxScale

/-- The largest amount. -/
def most : Nat := maxMantissa * whole

/-- Whole units and the fraction of an amount, `Owed::new`. Both are amounts themselves. -/
def units (q : Nat) : Nat := q / whole * whole
def fine (q : Nat) : Nat := q % whole

/-- `Owed::add`. -/
def Owed.add (o : Nat × Nat) (q : Nat) : Option (Nat × Nat) :=
  (checkedAdd o.2 (fine q)).bind fun f => (checkedAdd o.1 (units q)).bind fun n =>
    (checkedAdd n (units f)).map fun n => (n, fine f)

/-- `validate_restored_kaigi_custody` for one asset: the exact sum of the amounts, compared with the
balance. -/
def coversAll (amounts : List Nat) (balance : Nat) : Bool :=
  (amounts.foldlM Owed.add ((0, 0) : Nat × Nat)).any fun o =>
    decide (o.1 < units balance) || (o.1 == units balance && decide (o.2 ≤ fine balance))

theorem representable_whole {q : Nat} (hd : whole ∣ q) (h : q ≤ most) : representable q = true :=
  representable_iff.2 ⟨0, Nat.zero_le _, hd, h⟩

theorem representable_fine {q : Nat} (h : q ≤ maxMantissa) : representable q = true :=
  representable_iff.2 ⟨maxScale, Nat.le_refl _, by simp, by simpa using h⟩

theorem representable_bound {q : Nat} (h : representable q = true) : q ≤ most := by
  obtain ⟨s, _, _, l⟩ := representable_iff.1 h
  exact Nat.le_trans l (Nat.mul_le_mul_left _ (Nat.pow_le_pow_right (by decide) (Nat.sub_le _ _)))

theorem two_wholes : 2 * whole ≤ maxMantissa := by decide +kernel

theorem whole_pos : 0 < whole := by decide +kernel

theorem units_dvd (q : Nat) : whole ∣ units q := Nat.dvd_mul_left _ _
theorem fine_lt (q : Nat) : fine q < whole := Nat.mod_lt _ whole_pos
theorem units_fine (q : Nat) : units q + fine q = q := by
  unfold units fine; rw [Nat.mul_comm]; exact Nat.div_add_mod _ _

attribute [irreducible] whole most units fine

theorem add_some {a b : Nat} (h : representable (a + b) = true) : checkedAdd a b = some (a + b) :=
  checkedAdd_eq_some.2 ⟨h, rfl⟩

/-- What `Owed` keeps: whole units, and less than one unit besides. -/
def Owed.Split (o : Nat × Nat) (n : Nat) : Prop := whole ∣ o.1 ∧ o.2 < whole ∧ o.1 + o.2 = n

theorem Owed.add_spec {o : Nat × Nat} {n q : Nat} (h : Owed.Split o n) :
    (∀ o', Owed.add o q = some o' → Owed.Split o' (n + q)) ∧
      (n + q ≤ most → (Owed.add o q).isSome = true) := by
  obtain ⟨h1, h2, h3⟩ := h
  have a1 := units_fine q
  have a2 := fine_lt q
  have b1 := units_fine (o.2 + fine q)
  have b2 := fine_lt (o.2 + fine q)
  have d1 := Nat.dvd_add h1 (units_dvd q)
  have d2 := Nat.dvd_add d1 (units_dvd (o.2 + fine q))
  have e1 := add_some (representable_fine (Nat.le_trans
    (by clear d1 d2 h1; omega : o.2 + fine q ≤ 2 * whole) two_wholes))
  have hs : o.1 + units q + units (o.2 + fine q) + fine (o.2 + fine q) = n + q := by
    clear d1 d2 h1 e1; omega
  constructor
  · intro o' h'
    unfold Owed.add at h'
    rw [e1, Option.bind_some] at h'
    obtain ⟨m, h4, h5⟩ := Option.bind_eq_some_iff.1 h'
    obtain ⟨m', h6, h7⟩ := Option.map_eq_some_iff.1 h5
    rw [(checkedAdd_eq_some.1 h4).2] at h6
    rw [(checkedAdd_eq_some.1 h6).2] at h7
    rw [← h7]
    exact ⟨d2, b2, hs⟩
  · intro hb
    have hb := Nat.le_trans (Nat.le_of_eq hs) hb
    have hb := Nat.le_trans (Nat.le_add_right _ _) hb
    unfold Owed.add
    rw [e1, Option.bind_some, add_some (representable_whole d1 (Nat.le_trans (Nat.le_add_right _ _) hb)),
      Option.bind_some, add_some (representable_whole d2 hb)]
    rfl

theorem Owed.fold_spec (qs : List Nat) : ∀ {o : Nat × Nat} {n : Nat}, Owed.Split o n →
    (∀ o', qs.foldlM Owed.add o = some o' → Owed.Split o' (n + qs.sum)) ∧
      (n + qs.sum ≤ most → (qs.foldlM Owed.add o).isSome = true) := by
  induction qs with
  | nil => intro o n h; exact ⟨fun o' e => by cases e; simpa using h, fun _ => rfl⟩
  | cons q qs ih =>
    intro o n h
    obtain ⟨h1, h2⟩ := Owed.add_spec (q := q) h
    rw [List.sum_cons, List.foldlM_cons, ← Nat.add_assoc]
    constructor
    · intro o' e
      obtain ⟨p, e1, e2⟩ := Option.bind_eq_some_iff.1 e
      exact (ih (h1 p e1)).1 o' e2
    · intro hb
      obtain ⟨p, e1⟩ := Option.isSome_iff_exists.1 (h2 (by omega))
      rw [e1]
      exact (ih (h1 p e1)).2 hb

/-- Comparing whole units first and fractions second compares the amounts. -/
theorem lex_le {W a b x y : Nat} (ha : W ∣ a) (hb : W ∣ b) (hx : x < W) (hy : y < W) :
    (a < b ∨ a = b ∧ x ≤ y) ↔ a + x ≤ b + y := by
  obtain ⟨m, rfl⟩ := ha
  obtain ⟨n, rfl⟩ := hb
  constructor
  · rintro (h | ⟨h, k⟩)
    · have : m + 1 ≤ n := Nat.lt_of_mul_lt_mul_left h
      have := Nat.mul_le_mul_left W this
      rw [Nat.mul_add, Nat.mul_one] at this
      omega
    · omega
  · intro h
    rcases Nat.lt_trichotomy m n with k | k | k
    · exact .inl (Nat.mul_lt_mul_of_pos_left k (by omega))
    · subst k; exact .inr ⟨rfl, by omega⟩
    · have := Nat.mul_le_mul_left W (show n + 1 ≤ m from k)
      rw [Nat.mul_add, Nat.mul_one] at this
      omega

/-- The restore check accepts exactly a balance that covers the sum, however the amounts differ in size. -/
theorem coversAll_iff {qs : List Nat} {b : Nat} (hb : representable b = true) :
    coversAll qs b = true ↔ qs.sum ≤ b := by
  have h0 : Owed.Split (0, 0) 0 := ⟨Nat.dvd_zero _, whole_pos, rfl⟩
  obtain ⟨h1, h2⟩ := Owed.fold_spec qs h0
  rw [Nat.zero_add] at h1 h2
  have key : ∀ o, qs.foldlM Owed.add (0, 0) = some o → (coversAll qs b = true ↔ qs.sum ≤ b) := by
    intro o e
    obtain ⟨g1, g2, g3⟩ := h1 o e
    have k1 := units_dvd b
    have k2 := units_fine b
    have k3 := fine_lt b
    unfold coversAll
    rw [e, Option.any_some]
    simp only [Bool.or_eq_true, Bool.and_eq_true, decide_eq_true_eq, beq_iff_eq]
    have k4 := lex_le g1 k1 g2 k3
    rw [g3, k2] at k4
    exact k4
  cases e : qs.foldlM Owed.add (0, 0) with
  | some o => exact key o e
  | none =>
    refine ⟨fun h => ?_, fun h => ?_⟩
    · unfold coversAll at h; rw [e] at h; cases h
    · have := h2 (Nat.le_trans h (representable_bound hb))
      rw [e] at this; cases this

/-- What the open deposits of the listed calls hold in one asset, row by row. -/
def rests (f : State A) (d : AssetDefId) (ids : List CallId) : List Nat :=
  ids.flatMap fun id => (f.calls id).elim [] fun c =>
    if c.tariff.any (·.asset == d) = true then (f.deposits id).map (·.2.rest) else []

theorem rests_sum (f : State A) (d : AssetDefId) (ids : List CallId) : (rests f d ids).sum = owed f d ids := by
  have h : ∀ r : Rows Deposit, (r.map (·.2.rest)).sum = Rows.sum Deposit.rest r := by
    intro r
    induction r with
    | nil => rfl
    | cons x r ih => rw [List.map_cons, List.sum_cons, ih]; rfl
  unfold rests owed
  induction ids with
  | nil => rfl
  | cons i ids ih =>
    rw [List.flatMap_cons, List.sum_append, ih, List.map_cons, List.sum_cons]
    congr 1
    unfold State.owes
    cases f.calls i with
    | none => rfl
    | some c =>
      simp only [Option.elim]
      split
      · exact h _
      · rfl

/-- What a node checks of the typed tables and of custody when it restores a State, at the ledger time
`now` or without knowing it (`u64::MAX`). -/
structure Restores (ctx : Ctx A) (w : World (State A)) (now : Nat) : Prop where
  calls : ∀ id c, w.fam.calls id = some c → c.id = id ∧ (w.fam.room c).Reloads now
  network : Sealed ctx.instanceOf w.fam
  owned : ∀ id, w.fam.calls id = none →
    w.fam.seats id = [] ∧ w.fam.deposits id = [] ∧ ∀ p, w.fam.roster id p = []
  custody : ∀ d ids, ids.Nodup → coversAll (rests w.fam d ids) (pot ctx w.ledger d) = true

/-- **A State that the handlers reach passes the restore checks** from then on. -/
theorem Ledgered.restores {k : AccountId} {i : CallId → AccountId → Nat → Nat} {w v : World (State A)} {t u : Nat} {ctx : Ctx A}
    (hs : Sound w.fam t) (ho : Ordinary k w.fam) (hk : ctx.custody = k) (hi : ctx.instanceOf = i)
    (hb : Backed ctx w) (hq : Readable w.fam) (hl : Sealed i w.fam) (h : Ledgered k i w t v u)
    (hv : ∀ d, representable (pot ctx v.ledger d) = true) {now : Nat} (hn : u ≤ now) :
    Restores ctx v now := by
  obtain ⟨h1, _, h3⟩ := h.backed hs ho hk hb
  have h4 := (h1.later hn).reloads (h.readable hs ho hk hb hq)
  exact ⟨h4.1, hi ▸ h.sealed hs hl, h4.2, fun d ids hn => (coversAll_iff (hv d)).2 (by rw [rests_sum]; exact h3 d ids hn)⟩

/-- **From the selection of the addition on, every State passes the restore checks**, because the typed
tables start empty. -/
theorem Ledgered.restores_from_empty {k : AccountId} {i : CallId → AccountId → Nat → Nat}
    {w v : World (State A)} {t u : Nat} {ctx : Ctx A} (hs : Sound w.fam t) (he : ∀ id, w.fam.calls id = none)
    (hk : ctx.custody = k) (hi : ctx.instanceOf = i) (h : Ledgered k i w t v u)
    (hv : ∀ d, representable (pot ctx v.ledger d) = true) {now : Nat} (hn : u ≤ now) : Restores ctx v now :=
  h.restores hs
    ⟨fun id c hc => (nomatch (he id).symm.trans hc), fun id a d hd => by
      rw [(hs.owned id (he id)).2.1] at hd; cases hd⟩
    hk hi (backed_empty he) (readable_empty hs he) (fun id c hc => (nomatch (he id).symm.trans hc)) hv hn

/-- One instruction keeps a State restorable. -/
theorem Op.restores {ctx : Ctx A} {who : AccountId} {o : Op} {w w' : World (State A)}
    (hs : Sound w.fam ctx.now) (hu : ctx.now < u64Max) (ho : Ordinary ctx.custody w.fam)
    (he : Surroundings ctx ctx.custody ctx.instanceOf who w) (hb : Backed ctx w) (hq : Readable w.fam)
    (hl : Sealed ctx.instanceOf w.fam) (ht : o.Typed) (h : (o.exec ctx who).run w = .ok ((), w')) (hv : ∀ d, representable (pot ctx w'.ledger d) = true) :
    Restores ctx w' ctx.now :=
  Ledgered.restores hs ho rfl rfl hb hq hl (.act .start (Nat.le_refl _) hu he ht h) hv (Nat.le_refl _)

end Iroha.Isi.KaigiSession
