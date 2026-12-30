import Iroha.Isi.KaigiSession.Removal

/-! Money of typed calls. Custody changes by exactly what the open deposits change by, with one
exception: a deposit whose payer can no longer be found leaves its rest there. Only the host and the
payer are ever paid, and the host at most for time that the member acknowledged and the ledger metered. -/

namespace Iroha.Isi.KaigiSession
open Iroha.Isi.Kaigi (CallId Hop Manifest Lineage UsageArgs)

variable {A : Type}

/-! ## Custody -/

def potKey (ctx : Ctx A) (d : AssetDefId) : AssetKey := ⟨ctx.custody, d, .global⟩

/-- Balance of the custody account in one asset. -/
def pot (ctx : Ctx A) (l : Ledger) (d : AssetDefId) : Nat := l.amount (potKey ctx d)

/-- What the open deposits of one call hold in an asset. -/
def State.owes (f : State A) (d : AssetDefId) (id : CallId) : Nat :=
  (f.calls id).elim 0 fun c =>
    if c.tariff.any (·.asset == d) = true then Rows.sum Deposit.rest (f.deposits id) else 0

/-- Maintenance charges of the asset family never debit or credit the custody account. It has no key
and is never enrolled. -/
def Kernel.Clean (ctx : Ctx A) : Prop :=
  ∀ a l m, ∀ x ∈ (ctx.kernel.settle a l m).1, x.1.account ≠ ctx.custody ∧ x.2.1.account ≠ ctx.custody

theorem replay_one {m : Move} {l l' : Ledger} (h : replay [moveEvent m] l = .ok l') :
    l.move m.1 m.2.1 m.2.2 = .ok l' := by
  simp only [replay, moveEvent, LedgerEvent.apply] at h
  cases hm : l.move m.1 m.2.1 m.2.2 with
  | error e => rw [hm] at h; cases h
  | ok x => rw [hm] at h; exact h

/-- The balance of a custody key after a movement with its charges. -/
theorem Moved.pot {ctx : Ctx A} {p : Permit} {m : Move} {w w' : World (State A)} (h : Moved ctx p m w w')
    (hk : Kernel.Clean ctx) (d : AssetDefId) :
    KaigiSession.pot ctx w'.ledger d = (if m.1 = m.2.1 then KaigiSession.pot ctx w.ledger d
      else if potKey ctx d = m.1 then KaigiSession.pot ctx w.ledger d - m.2.2
      else if potKey ctx d = m.2.1 then KaigiSession.pot ctx w.ledger d + m.2.2
      else KaigiSession.pot ctx w.ledger d) ∧
    (potKey ctx d = m.1 → m.2.2 ≤ KaigiSession.pot ctx w.ledger d) := by
  obtain ⟨_, l₁, l₂, h1, _, h2, rfl⟩ := h
  have h3 : l₁.amount (potKey ctx d) = w.ledger.amount (potKey ctx d) :=
    Game.replay_moves_frame h1 fun x hx => by
      have := hk _ _ _ x hx
      exact ⟨fun e => this.1 (by rw [e]; rfl), fun e => this.2 (by rw [e]; rfl)⟩
  obtain ⟨_, h4, _, _, _, _, _, _, h5⟩ := Ledger.move_ok (replay_one h2)
  have h6 := h5 (potKey ctx d)
  unfold KaigiSession.pot
  refine ⟨?_, fun e => ?_⟩
  · show l₂.amount (potKey ctx d) = _
    rw [h6]
    split
    · exact h3
    · split
      · rename_i e; rw [← e, h3]
      · split
        · rename_i e; rw [← e, h3]
        · exact h3
  · rw [← h3, e]; exact h4

/-! ## Deposits of a call -/

theorem owes_none {f : State A} {d : AssetDefId} {id : CallId} (h : f.calls id = none) : f.owes d id = 0 := by
  unfold State.owes; rw [h]; rfl

theorem owes_some {f : State A} {d : AssetDefId} {id : CallId} {c : Call} (h : f.calls id = some c) :
    f.owes d id = if c.tariff.any (·.asset == d) = true then Rows.sum Deposit.rest (f.deposits id) else 0 := by
  unfold State.owes; rw [h]; rfl

/-- The same amounts under the same or a first tariff. -/
theorem owes_same {f g : State A} {d : AssetDefId} {id : CallId} {c e : Call} {now : Nat}
    (hc : f.calls id = some c) (hg : (f.room c).Good now) (hid : c.id = id) (he : g.calls id = some e)
    (ht : ∀ t, c.tariff = some t → e.tariff = some t)
    (hs : Rows.sum Deposit.rest (g.deposits id) = Rows.sum Deposit.rest (f.deposits id)) :
    g.owes d id = f.owes d id := by
  rw [owes_some hc, owes_some he, hs]
  cases h : c.tariff with
  | some t => rw [ht t h]
  | none =>
    have : f.deposits id = [] := by
      have := List.eq_nil_of_length_eq_zero (l := (f.room c).deposits) (by
        rw [← hg.rows.opened]
        rcases hg.bounded.tariff with ⟨t, h1, _⟩ | h1
        · rw [show (f.room c).call.tariff = none from h] at h1; cases h1
        · exact h1.2.2)
      rw [← hid]; exact this
    rw [this]; simp [Rows.sum]

/-- What one accepted instruction moves: `left` is what a closed deposit leaves in custody. -/
structure Shift (ctx : Ctx A) (w w' : World (State A)) (id : CallId) (left : AssetDefId → Nat) : Prop where
  others : ∀ d i, i ≠ id → w'.fam.owes d i = w.fam.owes d i
  balance : ∀ d, pot ctx w'.ledger d + w.fam.owes d id = pot ctx w.ledger d + w'.fam.owes d id + left d

theorem Shift.still {ctx : Ctx A} {w w' : World (State A)} (id : CallId) (hl : w'.ledger = w.ledger)
    (h : ∀ d i, w'.fam.owes d i = w.fam.owes d i) : Shift ctx w w' id fun _ => 0 :=
  ⟨fun d i _ => h d i, fun d => by rw [hl, h d id]; rfl⟩

theorem edited_shift {ctx : Ctx A} {id : CallId} {body : Body A} {w w' : World (State A)} {c : Call}
    {e : Edit} {fav : List AccountId} (hs : Sound w.fam ctx.now) (h : Edited ctx id body w w' c e)
    (ha : e.Acts ctx.now (w.fam.room c) fav) : Shift ctx w w' id fun _ => 0 := by
  have hid := hs.keyed id c h.loaded.2
  have hc := h.loaded.2
  have hr := h.result
  subst hr
  refine .still id rfl fun d i => ?_
  show (e.effect w.fam).owes d i = _
  unfold Edit.effect
  rcases ha with hr | ⟨n, hr, hx, hm⟩
  · rw [hr]; rfl
  · rw [hr]
    show (((({ w.fam with base := e.base w.fam.base } : State A).save n).sync n e.touched).owes d i) = _
    have hni : n.call.id = id := hx.same.id.trans hid
    by_cases hi : i = id
    · subst hi
      refine owes_same (e := n.call) hc (hs.good _ _ hc) hid ?_ hx.same.tariff ?_
      · show (if i = n.call.id then _ else _) = _; rw [if_pos hni.symm]
      · show Rows.sum _ (if i = n.call.id then n.deposits else _) = _
        rw [if_pos hni.symm, hm.rest]
        show Rows.sum _ (w.fam.deposits c.id) = _
        rw [hid]
    · have hi : i ≠ n.call.id := fun x => hi (x.trans hni)
      unfold State.owes
      show ((if i = n.call.id then _ else w.fam.calls i) : Option Call).elim 0 _ = _
      rw [if_neg hi]
      show (w.fam.calls i).elim 0 (fun c => if c.tariff.any (·.asset == d) = true then
        Rows.sum Deposit.rest (if i = n.call.id then _ else w.fam.deposits i) else 0) = _
      rw [if_neg hi]

/-- Custody is an account of its own: it hosts no call, pays no deposit and has no other ID. -/
structure Keyless (ctx : Ctx A) (f : State A) : Prop where
  lineage : ∀ a, a ≠ ctx.custody → (component f.base.lineage a).contains ctx.custody = false
  host : ∀ id c, f.calls id = some c → c.host ≠ ctx.custody
  payer : ∀ id a d, Rows.get (f.deposits id) a = some d → a ≠ ctx.custody

theorem Keyless.current {ctx : Ctx A} {f : State A} (h : Keyless ctx f) (hg : Forest f.base.lineage)
    {l : Ledger} {a b : AccountId} (ha : a ≠ ctx.custody) (hc : currentAccount f l a = some b) :
    b ≠ ctx.custody := by
  unfold currentAccount at hc
  split at hc
  · rename_i hok
    unfold successor at hc
    split at hc
    · cases hc
      intro e
      have := hg.terminal a hok
      rw [e, h.lineage a ha] at this; cases this
    · cases hc
  · split at hc
    · cases hc; exact ha
    · cases hc

/-- A payment out of custody debits it by exactly the amount. -/
theorem PaidOut.pot {ctx : Ctx A} {p : Permit} {t : Tariff} {to : AccountId} {q : Nat} {w w' : World (State A)}
    (h : PaidOut ctx p t to q w w') (hk : Kernel.Clean ctx) (hy : Keyless ctx w.fam)
    (hg : Forest w.fam.base.lineage) (ht : to ≠ ctx.custody) (d : AssetDefId) :
    KaigiSession.pot ctx w'.ledger d + (if t.asset = d then q else 0) = KaigiSession.pot ctx w.ledger d := by
  rcases h with ⟨rfl, rfl⟩ | ⟨_, dst, hd, hm⟩
  · split <;> rfl
  · have hne := hy.current hg ht hd
    obtain ⟨h1, h2⟩ := hm.pot hk d
    have hk1 : t.key ctx.custody ≠ t.key dst := fun e => hne (congrArg AssetKey.account e).symm
    have hk2 : potKey ctx d ≠ t.key dst := fun e => hne (congrArg AssetKey.account e).symm
    simp only [if_neg hk1, if_neg hk2] at h1
    by_cases hd' : t.asset = d
    · subst hd'
      have e : potKey ctx t.asset = t.key ctx.custody := rfl
      rw [if_pos e] at h1
      have := h2 e
      simp only [if_true]
      simp only at h1 this
      omega
    · have e : potKey ctx d ≠ t.key ctx.custody := fun e => hd' (congrArg AssetKey.definition e).symm
      rw [if_neg e] at h1
      rw [if_neg hd', h1]; rfl

/-! ## Every instruction -/

theorem sum_rest_set {r : Rows Deposit} (hs : Rows.Sorted r) {a : AccountId} {old : Deposit} (d : Deposit)
    (hg : Rows.get r a = some old) :
    Rows.sum Deposit.rest (Rows.set r a d) + old.rest = Rows.sum Deposit.rest r + d.rest := by
  have := Rows.sum_set hs Deposit.rest a d
  rw [hg] at this; exact this

/-- Deposits of one call replaced, everything else as it was. -/
theorem owes_replaced {f g : State A} {id : CallId} {c e : Call} {ds : Rows Deposit}
    (h1 : g.calls = put f.calls id (some e)) (h2 : g.deposits = put f.deposits id ds)
    (ht : e.tariff = c.tariff) (d : AssetDefId) :
    (∀ i, i ≠ id → g.owes d i = f.owes d i) ∧
      g.owes d id = if c.tariff.any (·.asset == d) = true then Rows.sum Deposit.rest ds else 0 := by
  constructor
  · intro i hi
    unfold State.owes
    rw [h1, h2, put_other _ _ hi, put_other _ _ hi]
  · rw [owes_some (c := e) (by rw [h1, put_at]), h2, put_at, ht]

/-- Exact balance of every accepted instruction on typed calls. The rest of a deposit stays behind only
when its payer cannot be found any more. -/
theorem Op.conserves {ctx : Ctx A} {who : AccountId} {o : Op} {w w' : World (State A)} {u : Unit}
    (hs : Sound w.fam ctx.now) (hg : Forest w.fam.base.lineage) (hk : Kernel.Clean ctx)
    (hy : Keyless ctx w.fam) (hw : who ≠ ctx.custody) (h : (o.exec ctx who).run w = .ok (u, w')) :
    ∃ id left, Shift ctx w w' id left ∧ ((∃ d, left d ≠ 0) →
      ∃ payer c, o = .refund id payer ∧ w.fam.calls id = some c ∧ Abandoned ctx.now w c payer) := by
  have good : ∀ {i : CallId} {c' : Call}, Loaded w i c' → (w.fam.room c').Ok :=
    fun {i c'} hl => (hs.good i c' hl.2).rows
  have none_ : ∀ {id : CallId}, Shift ctx w w' id (fun _ => 0) → ∃ id left, Shift ctx w w' id left ∧
      ((∃ d, left d ≠ 0) → ∃ payer c, o = .refund id payer ∧ w.fam.calls id = some c ∧
        Abandoned ctx.now w c payer) := fun {id} hx => ⟨id, _, hx, fun ⟨_, h⟩ => absurd rfl h⟩
  cases o with
  | create a =>
    obtain ⟨c', _, h1, h2, rfl⟩ := create_ok.1 h
    obtain ⟨m, _, rfl⟩ := h1.route
    refine none_ (.still a.id rfl fun d i => ?_)
    by_cases hi : i = a.id
    · subst hi
      rw [owes_none h1.unused.1, owes_some (c := newCall ctx a m)]
      · rfl
      · show (if a.id = a.id then _ else _) = _; rw [if_pos rfl]; rfl
    · unfold State.owes
      show ((if i = a.id then _ else w.fam.calls i) : Option Call).elim 0 (fun c =>
        if c.tariff.any (·.asset == d) = true then
          Rows.sum Deposit.rest (if i = a.id then _ else w.fam.deposits i) else 0) = _
      rw [if_neg hi, if_neg hi]
  | join a => obtain ⟨c', e, h⟩ := join_ok.1 h
              obtain ⟨fav, hA, _⟩ := joinBody_acts (good h.loaded) h.action
              exact none_ (edited_shift hs h hA)
  | leave a => obtain ⟨c', e, h⟩ := leave_ok.1 h
               exact none_ (edited_shift hs h (leaveBody_acts (good h.loaded) hg h.action))
  | finish a => obtain ⟨c', e, h⟩ := endCall_ok.1 h
                exact none_ (edited_shift hs h (endBody_acts h.action))
  | usage a => obtain ⟨c', e, h⟩ := recordUsage_ok.1 h
               exact none_ (edited_shift hs h (usageBody_acts h.action))
  | route i m => obtain ⟨c', e, h⟩ := setRoute_ok.1 h
                 exact none_ (edited_shift hs h (routeBody_acts h.action))
  | health a => obtain ⟨c', e, h⟩ := reportHealth_ok.1 h
                exact none_ (edited_shift hs h (healthBody_acts h.action))
  | mediaKey i key => obtain ⟨c', e, h⟩ := setMediaKey_ok.1 h
                      exact none_ (edited_shift hs h (mediaKeyBody_acts (good h.loaded) h.action))
  | tariff i t => obtain ⟨c', e, h⟩ := setTariff_ok.1 h
                  exact none_ (edited_shift hs h (tariffBody_acts h.action))
  | fund a =>
    obtain ⟨c, owner, x, m, h⟩ := fund_ok.1 h
    have hc := h.loaded.2
    have hid := hs.keyed _ c hc
    have g := hs.good _ _ hc
    obtain ⟨_, ⟨y, hy'⟩, _⟩ := h.moved.frame
    have hy' : m.fam = { w.fam with asset := y } := hy'
    have htar : c.tariff = some a.tariff := h.checked.tariff
    have hpot : ∀ d, pot ctx m.ledger d = pot ctx w.ledger d + (if a.tariff.asset = d then a.amount else 0) := by
      intro d
      have h1 := (h.moved.pot hk d).1
      have hb : pot ctx (withCustody w.ledger ctx.custody) d = pot ctx w.ledger d := by
        unfold pot Ledger.amount; rw [(withCustody_bal _ _).1]
      change _ = (if a.tariff.key who = a.tariff.key ctx.custody then
        pot ctx (withCustody w.ledger ctx.custody) d
        else if potKey ctx d = a.tariff.key who then _ else if potKey ctx d = a.tariff.key ctx.custody then _
        else pot ctx (withCustody w.ledger ctx.custody) d) at h1
      rw [if_neg (fun e => hw (congrArg AssetKey.account e)),
        if_neg (fun e => hw (congrArg AssetKey.account e).symm), hb] at h1
      rw [h1]
      by_cases hd : a.tariff.asset = d
      · subst hd
        rw [if_pos rfl, if_pos (show potKey ctx a.tariff.asset = a.tariff.key ctx.custody from rfl)]
      · rw [if_neg hd, if_neg (fun e => hd (congrArg AssetKey.definition e).symm)]; rfl
    have hrow : Rows.sum Deposit.rest (Rows.set (w.fam.deposits c.id) owner x) =
        Rows.sum Deposit.rest (w.fam.deposits c.id) + a.amount := by
      rcases h.change g with ⟨h1, rfl, _⟩ | ⟨old, h1, rfl, _⟩
      · have := Rows.sum_set g.rows.depositsSorted Deposit.rest owner (firstDeposit (w.fam.room c) a ctx.now)
        rw [show Rows.get (w.fam.room c).deposits owner = none from h1] at this
        exact this
      · have h2 := sum_rest_set g.rows.depositsSorted { old with funded := old.funded + a.amount } h1
        have h3 := (g.deposit owner old h1).paid
        have h4 : Deposit.rest { old with funded := old.funded + a.amount } = old.rest + a.amount := by
          unfold Deposit.rest; show old.funded + a.amount - old.paid = _; omega
        rw [h4] at h2
        change Rows.sum _ (Rows.set (w.fam.deposits c.id) owner _) + _ = Rows.sum _ (w.fam.deposits c.id) + _ at h2
        omega
    have fin : ∀ {f : State A} {e : Call}, w' = { m with fam := f } → f.calls = put w.fam.calls c.id (some e) →
        f.deposits = put w.fam.deposits c.id (Rows.set (w.fam.deposits c.id) owner x) → e.tariff = c.tariff →
        Shift ctx w w' c.id fun _ => 0 := by
      intro f e h1 h2 h3 h4
      subst h1
      have hc' : w.fam.calls c.id = some c := by rw [hid]; exact hc
      refine ⟨fun d => (owes_replaced h2 h3 h4 d).1, fun d => ?_⟩
      show pot ctx m.ledger d + _ = pot ctx w.ledger d + f.owes d c.id + 0
      rw [(owes_replaced h2 h3 h4 d).2, owes_some hc', hpot, hrow, htar]
      simp only [Option.any_some, beq_iff_eq]
      split <;> omega
    rcases h.result with ⟨_, _, _, _, hr⟩ | ⟨_, hr⟩
    · refine none_ (fin (e := (counted (withDeposit (w.fam.room c) owner x)).call) hr ?_ ?_ rfl)
      · show put m.fam.calls c.id _ = _; rw [hy']
      · show put m.fam.deposits c.id _ = _; rw [hy']; rfl
    · refine none_ (fin (e := c) hr ?_ ?_ rfl)
      · show m.fam.calls = _
        rw [hy', put_same (by rw [hid]; exact hc)]
      · show put m.fam.deposits c.id _ = _; rw [hy']
  | claim i v =>
    obtain ⟨c, t, x, credited, owed, m, h⟩ := claim_ok.1 h
    have hc := h.loaded.2
    have hid := hs.keyed _ c hc
    have g := hs.good _ _ hc
    obtain ⟨_, ⟨y, hy'⟩, _⟩ := h.paid.frame
    have hc' : w.fam.calls c.id = some c := by rw [hid]; exact hc
    have hpot := h.paid.pot hk hy hg (hy.host _ _ hc)
    have hd := g.deposit _ _ h.credit.deposit
    obtain ⟨spec, _, he⟩ := h.credit.earned
    obtain ⟨_, he2⟩ := earned_some he
    have hrow := sum_rest_set g.rows.depositsSorted (claimedRow x credited owed) h.credit.deposit
    have h4 : (claimedRow x credited owed).rest + (owed - x.paid) = x.rest := by
      have := hd.paid
      unfold Deposit.rest claimedRow
      show x.funded - max x.paid owed + _ = _
      have : owed ≤ x.funded := by rw [he2]; exact Nat.min_le_right _ _
      omega
    have h2 : w'.fam.calls = put w.fam.calls c.id (some c) := by
      rw [h.result]; show m.fam.calls = _; rw [hy', put_same hc']
    have h3 : w'.fam.deposits = put w.fam.deposits c.id
        (Rows.set (w.fam.deposits c.id) v.payer (claimedRow x credited owed)) := by
      rw [h.result]; show put m.fam.deposits c.id _ = _; rw [hy']
    refine none_ (id := c.id) ⟨fun d => (owes_replaced (c := c) h2 h3 rfl d).1, fun d => ?_⟩
    have hl : w'.ledger = m.ledger := by rw [h.result]
    rw [(owes_replaced (c := c) h2 h3 rfl d).2, owes_some hc', hl, h.credit.tariff]
    have := hpot d
    change Rows.sum _ (Rows.set (w.fam.deposits c.id) _ _) + _ = Rows.sum _ (w.fam.deposits c.id) + _ at hrow
    simp only [Option.any_some, beq_iff_eq]
    split
    · rename_i e; rw [if_pos e] at this; omega
    · rename_i e; rw [if_neg e] at this; omega
  | refund i payer =>
    obtain ⟨c, t, x, rest, m, h⟩ := refund_ok.1 h
    have hc := h.loaded.2
    have hid := hs.keyed _ c hc
    have g := hs.good _ _ hc
    obtain ⟨_, ⟨y, hy'⟩, _⟩ := h.paid.frame
    have hc' : w.fam.calls c.id = some c := by rw [hid]; exact hc
    have hrest : rest = x.rest := (checkedSub_eq_some.1 h.due.held).2.2
    have hrow := Rows.sum_del g.rows.depositsSorted Deposit.rest payer
    rw [show Rows.get (w.fam.room c).deposits payer = some x from h.due.deposit] at hrow
    change Rows.sum _ (Rows.del (w.fam.deposits c.id) payer) + x.rest = Rows.sum _ (w.fam.deposits c.id) at hrow
    have h2 : w'.fam.calls = put w.fam.calls c.id (some (released (w.fam.room c) payer).call) := by
      rw [h.result]; show put m.fam.calls c.id _ = _; rw [hy']
    have h3 : w'.fam.deposits = put w.fam.deposits c.id (Rows.del (w.fam.deposits c.id) payer) := by
      rw [h.result]; show put m.fam.deposits c.id _ = _; rw [hy']; rfl
    have hl : w'.ledger = m.ledger := by rw [h.result]
    rcases h.paid with ⟨h5, h6, rfl⟩ | ⟨h5, h6⟩
    · refine ⟨c.id, fun d => if t.asset = d then rest else 0,
        ⟨fun d => (owes_replaced (c := c) h2 h3 rfl d).1, fun d => ?_⟩, fun _ => ⟨payer, c, by rw [hid], hc', h6⟩⟩
      rw [(owes_replaced (c := c) h2 h3 rfl d).2, owes_some hc', hl, h.due.tariff]
      simp only [Option.any_some, beq_iff_eq]
      split <;> omega
    · have hpot := h6.pot hk hy hg (hy.payer _ _ _ h.due.deposit)
      refine none_ (id := c.id) ⟨fun d => (owes_replaced (c := c) h2 h3 rfl d).1, fun d => ?_⟩
      rw [(owes_replaced (c := c) h2 h3 rfl d).2, owes_some hc', hl, h.due.tariff]
      have := hpot d
      simp only [Option.any_some, beq_iff_eq]
      split
      · rename_i e; rw [if_pos e] at this; omega
      · rename_i e; rw [if_neg e] at this; omega
  | prune i =>
    obtain ⟨c, n, h⟩ := prune_ok.1 h
    have hc := h.loaded.2
    have hid := hs.keyed _ c hc
    have g := hs.good _ _ hc
    have hc' : w.fam.calls c.id = some c := by rw [hid]; exact hc
    obtain ⟨rfl, _⟩ := h.change g.rows
    rcases h.result with ⟨hb, rfl⟩ | ⟨_, _, _, rfl⟩
    · refine none_ (.still c.id rfl fun d i => ?_)
      have hz : w.fam.deposits c.id = [] := List.eq_nil_of_length_eq_zero (g.rows.opened ▸ hb.2)
      by_cases hi : i = c.id
      · subst hi
        rw [owes_some hc', hz, owes_none (put_at ..)]; simp [Rows.sum]
      · have h1 : (w.fam.remove (pruned (w.fam.room c))).calls i = w.fam.calls i := put_other _ _ hi
        have h2 : (w.fam.remove (pruned (w.fam.room c))).deposits i = w.fam.deposits i := put_other _ _ hi
        unfold State.owes
        rw [h1, h2]
    · refine none_ (.still c.id rfl fun d i => ?_)
      obtain ⟨h1, h2⟩ := owes_replaced (g := (w.fam.save (pruned (w.fam.room c))).sync (pruned (w.fam.room c)) [])
        (e := (pruned (w.fam.room c)).call) (ds := w.fam.deposits c.id) rfl rfl rfl d
      by_cases hi : i = c.id
      · subst hi; exact h2.trans (owes_some hc').symm
      · exact h1 i hi

end Iroha.Isi.KaigiSession
