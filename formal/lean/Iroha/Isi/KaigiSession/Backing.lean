import Iroha.Isi.KaigiSession.Conserve

/-! Custody covers all open deposits at any time, and the terms of every payment. -/

namespace Iroha.Isi.KaigiSession
open Iroha.Isi.Kaigi (CallId Hop Manifest Lineage UsageArgs)

variable {A : Type}

/-! ## Terms of a payment -/

/-- What one accepted claim pays. The host's total stays within the deposit, within the price of the
acknowledged time, and within the price of the time that the ledger metered. -/
theorem Claims.terms {ctx : Ctx A} {who : AccountId} {id : CallId} {v : Voucher}
    {w w' : World (State A)} {c : Call} {t : Tariff} {d : Deposit} {credited owed : Nat}
    {m : World (State A)} (h : Claims ctx who id v w w' c t d credited owed m)
    (hd : DepositOk (w.fam.room c) ctx.now v.payer d) :
    (claimedRow d credited owed).paid = d.paid + (owed - d.paid) ∧
    d.paid + (owed - d.paid) ≤ d.funded ∧
    (d.paid + (owed - d.paid)) * minute ≤ t.price * d.meteredUntil c.closes ctx.now ∧
    (owed - d.paid ≠ 0 → (d.paid + (owed - d.paid)) * minute ≤ t.price * v.cumulative) := by
  obtain ⟨spec, _, he⟩ := h.credit.earned
  obtain ⟨e1, e2⟩ := earned_some he
  have h1 : owed ≤ d.funded := by rw [e2]; exact Nat.min_le_right _ _
  have h2 : owed * minute ≤ t.price * credited :=
    Nat.le_trans (Nat.mul_le_mul_right _ (e2 ▸ Nat.min_le_left _ _)) (priceOf_le ..)
  have h3 := hd.paid
  have h4 := hd.claimed
  obtain ⟨t', h5, _, h6⟩ := hd.tariff
  have h5 : c.tariff = some t' := h5
  rw [h.credit.tariff] at h5; cases h5
  have h7 : d.meteredUntil (w.fam.room c).call.closes ctx.now = d.meteredUntil c.closes ctx.now := rfl
  rw [h7] at h4
  refine ⟨?_, by omega, ?_, fun hq => ?_⟩
  · show max d.paid owed = _; omega
  · rcases Nat.le_total owed d.paid with hx | hx
    · rw [Nat.sub_eq_zero_of_le hx, Nat.add_zero]
      exact Nat.le_trans h6 (Nat.mul_le_mul_left _ h4)
    · rw [Nat.add_sub_cancel' hx]
      exact Nat.le_trans h2 (Nat.mul_le_mul_left _ (e1 ▸ Nat.min_le_right _ _))
  · rw [Nat.add_sub_cancel' (by omega)]
    exact Nat.le_trans h2 (Nat.mul_le_mul_left _ (e1 ▸ Nat.min_le_left _ _))

/-- The price of a tariff that the ledger accepted is defined for whatever time is credited, so no
claim fails for that reason. -/
theorem claim_priced {r : Room} {now : Nat} {a : AccountId} {d : Deposit} (h : DepositOk r now a d)
    (hb : r.call.Bounded) {t : Tariff} {s : Nat} (hf : t.fits s = true) (cumulative : Nat) :
    (d.earned t r.call.closes cumulative now s).isSome = true := by
  unfold Deposit.earned
  dsimp only
  rw [Tariff.fits_charge hf (Nat.le_trans (Nat.min_le_right _ _) (h.metered_day hb))]
  rfl

/-- The same voucher again, or an older one, pays nothing once its time was metered and paid. What it can
still pay is time that the first claim could not credit yet, or money that the deposit did not hold yet. -/
theorem repeated_voucher {d e : Deposit} {t : Tariff} {closes closes' cum cum' now now' s credited owed
    credited' owed' : Nat} (h : d.earned t closes cum now s = some (credited, owed))
    (hm : cum ≤ d.meteredUntil closes now) (hp : max d.paid owed ≤ e.paid) (hf : e.funded = d.funded)
    (hc : cum' ≤ cum) (h' : e.earned t closes' cum' now' s = some (credited', owed')) :
    owed' - e.paid = 0 := by
  obtain ⟨e1, e2⟩ := earned_some h
  obtain ⟨e3, e4⟩ := earned_some h'
  have h1 : credited' ≤ credited := by rw [e1, e3, Nat.min_eq_left hm]; omega
  have h2 : priceOf t.price credited' s ≤ priceOf t.price credited s := priceOf_mono h1
  rw [e4, hf]
  rw [e2] at hp
  omega

/-- When a deposit closes, the host has received `paid` and the rest goes back: together this is what
was deposited. The row is gone. -/
theorem Refunds.closes {ctx : Ctx A} {who : AccountId} {id : CallId} {payer : AccountId}
    {w w' : World (State A)} {c : Call} {t : Tariff} {d : Deposit} {rest : Nat} {m : World (State A)}
    (h : Refunds ctx who id payer w w' c t d rest m) (hs : Rows.Sorted (w.fam.deposits c.id)) :
    d.paid + rest = d.funded ∧ Rows.get (w'.fam.deposits c.id) payer = none := by
  refine ⟨?_, ?_⟩
  · obtain ⟨h1, _, h2⟩ := checkedSub_eq_some.1 h.due.held
    rw [h2]; exact Nat.add_sub_cancel' h1
  · rw [h.result]
    show Rows.get (put m.fam.deposits c.id (Rows.del (w.fam.deposits c.id) payer) c.id) payer = none
    rw [put_at, Rows.get_del hs, if_pos rfl]

/-- Only the host may return a deposit before its claim window has passed. -/
theorem Refunds.early {ctx : Ctx A} {who : AccountId} {id : CallId} {payer : AccountId}
    {w w' : World (State A)} {c : Call} {t : Tariff} {d : Deposit} {rest : Nat} {m : World (State A)}
    (h : Refunds ctx who id payer w w' c t d rest m) (he : ctx.now < d.refundableAt c) :
    isHost w who c.host = true := h.due.early he

/-- The two ways in which money leaves custody, and the only recipients: the current ID of the host for
a claim, the current ID of the payer for a refund. Every other instruction except a deposit leaves the
ledger as it was. -/
inductive Payment (ctx : Ctx A) (who : AccountId) (w w' : World (State A)) : Op → Prop
  | nothing {o : Op} (h : w'.ledger = w.ledger) : Payment ctx who w w' o
  | deposit {a : FundArgs} {p : Permit} (m : World (State A)) (h : w'.ledger = m.ledger)
      (hm : Moved ctx p (a.tariff.key who, a.tariff.key ctx.custody, a.amount)
        { w with ledger := withCustody w.ledger ctx.custody } m) : Payment ctx who w w' (.fund a)
  | host {id : CallId} {v : Voucher} {c : Call} {t : Tariff} {p : Permit} {q : Nat} {dst : AccountId}
      (m : World (State A)) (hc : w.fam.calls id = some c) (hd : currentAccount w.fam w.ledger c.host = some dst)
      (hm : Moved ctx p (t.key ctx.custody, t.key dst, q) w m) (h : w'.ledger = m.ledger) :
      Payment ctx who w w' (.claim id v)
  | payer {id : CallId} {payer : AccountId} {c : Call} {t : Tariff} {p : Permit} {q : Nat} {dst : AccountId}
      (m : World (State A)) (hc : w.fam.calls id = some c) (hd : currentAccount w.fam w.ledger payer = some dst)
      (hm : Moved ctx p (t.key ctx.custody, t.key dst, q) w m) (h : w'.ledger = m.ledger) :
      Payment ctx who w w' (.refund id payer)

theorem Op.payment {ctx : Ctx A} {who : AccountId} {o : Op} {w w' : World (State A)} {u : Unit}
    (h : (o.exec ctx who).run w = .ok (u, w')) : Payment ctx who w w' o := by
  have edited : ∀ {id : CallId} {body : Body A} {c : Call} {e : Edit}, Edited ctx id body w w' c e →
      w'.ledger = w.ledger := fun h => by rw [h.result]
  cases o with
  | create a => obtain ⟨_, _, _, _, rfl⟩ := create_ok.1 h; exact .nothing rfl
  | join a => obtain ⟨_, _, h⟩ := join_ok.1 h; exact .nothing (edited h)
  | leave a => obtain ⟨_, _, h⟩ := leave_ok.1 h; exact .nothing (edited h)
  | finish a => obtain ⟨_, _, h⟩ := endCall_ok.1 h; exact .nothing (edited h)
  | usage a => obtain ⟨_, _, h⟩ := recordUsage_ok.1 h; exact .nothing (edited h)
  | route i m => obtain ⟨_, _, h⟩ := setRoute_ok.1 h; exact .nothing (edited h)
  | health a => obtain ⟨_, _, h⟩ := reportHealth_ok.1 h; exact .nothing (edited h)
  | mediaKey i key => obtain ⟨_, _, h⟩ := setMediaKey_ok.1 h; exact .nothing (edited h)
  | tariff i t => obtain ⟨_, _, h⟩ := setTariff_ok.1 h; exact .nothing (edited h)
  | fund a =>
    obtain ⟨c, owner, d, m, h⟩ := fund_ok.1 h
    refine .deposit m ?_ h.moved
    rcases h.result with ⟨_, _, _, _, rfl⟩ | ⟨_, rfl⟩ <;> rfl
  | claim i v =>
    obtain ⟨c, t, d, credited, owed, m, h⟩ := claim_ok.1 h
    rcases h.paid with ⟨_, rfl⟩ | ⟨_, dst, h1, h2⟩
    · exact .nothing (by rw [h.result])
    · exact .host m h.loaded.2 h1 h2 (by rw [h.result])
  | refund i payer =>
    obtain ⟨c, t, d, rest, m, h⟩ := refund_ok.1 h
    rcases h.paid with ⟨_, _, rfl⟩ | ⟨_, ⟨_, rfl⟩ | ⟨_, dst, h1, h2⟩⟩
    · exact .nothing (by rw [h.result])
    · exact .nothing (by rw [h.result])
    · exact .payer m h.loaded.2 h1 h2 (by rw [h.result])
  | prune i =>
    obtain ⟨_, _, h⟩ := prune_ok.1 h
    rcases h.result with ⟨_, rfl⟩ | ⟨_, _, _, rfl⟩ <;> exact .nothing rfl

/-! ## Which account is current -/

/-- `gone a` says that `a` was given up in a rekey. The end of a history that can be followed was not.
Only for a history that cannot be followed does `current_account` trust the registration of the named
ID, so there, and only for hosts and payers, it matters that such an ID is never registered again. -/
structure NoReturn (f : State A) (l : Ledger) (gone : AccountId → Prop) : Prop where
  followed : ∀ a, f.base.lineage.graphOk [a] = true → ¬gone (f.base.lineage.terminal a)
  fallback : ∀ id c, f.calls id = some c → ∀ a, a = c.host ∨ (Rows.get (f.deposits id) a).isSome = true →
    f.unfollowable a = true → gone a → l.account a = false

/-- Claims and refunds never pay an ID that its owner gave up. -/
theorem NoReturn.current {f : State A} {l : Ledger} {gone : AccountId → Prop} (h : NoReturn f l gone)
    {id : CallId} {c : Call} (hc : f.calls id = some c) {a b : AccountId}
    (ha : a = c.host ∨ (Rows.get (f.deposits id) a).isSome = true) (hb : currentAccount f l a = some b) :
    l.account b = true ∧ ¬gone b := by
  unfold currentAccount at hb
  split at hb
  · rename_i hok
    unfold successor at hb
    split at hb
    · rename_i hr; cases hb; exact ⟨hr, h.followed a hok⟩
    · cases hb
  · split at hb
    · rename_i hu
      cases hb
      exact ⟨hu.2, fun hg => absurd ((h.fallback id c hc a ha hu.1 hg).symm.trans hu.2) (by simp)⟩
    · cases hb

/-! ## All open deposits -/

/-- What the open deposits of the listed calls hold in one asset. -/
def owed (f : State A) (d : AssetDefId) (ids : List CallId) : Nat := (ids.map (f.owes d)).sum

/-- Custody covers the open deposits of all calls, in every asset. -/
def Backed (ctx : Ctx A) (w : World (State A)) : Prop :=
  ∀ d ids, ids.Nodup → owed w.fam d ids ≤ pot ctx w.ledger d

theorem owed_other {f g : State A} {d : AssetDefId} {id : CallId} (h : ∀ i, i ≠ id → g.owes d i = f.owes d i)
    {ids : List CallId} (hn : id ∉ ids) : owed g d ids = owed f d ids := by
  unfold owed
  congr 1
  exact List.map_congr_left fun i hi => h i fun e => hn (e ▸ hi)

theorem owed_split (f : State A) (d : AssetDefId) {id : CallId} {ids : List CallId} (hm : id ∈ ids) :
    owed f d ids = f.owes d id + owed f d (ids.erase id) := by
  unfold owed
  have := (List.perm_cons_erase hm).map (f.owes d)
  rw [this.sum_nat, List.map_cons, List.sum_cons]

/-- For any list of calls that contains the touched one, custody moves by exactly what the open deposits
move by, plus what an abandoned deposit leaves behind. -/
theorem Shift.total {ctx : Ctx A} {w w' : World (State A)} {id : CallId} {left : AssetDefId → Nat}
    (h : Shift ctx w w' id left) {ids : List CallId} (hn : ids.Nodup) (hm : id ∈ ids) (d : AssetDefId) :
    pot ctx w'.ledger d + owed w.fam d ids = pot ctx w.ledger d + owed w'.fam d ids + left d := by
  have h1 : id ∉ ids.erase id := fun hx => (List.Nodup.mem_erase_iff hn).1 hx |>.1 rfl
  rw [owed_split w.fam d hm, owed_split w'.fam d hm, owed_other (h.others d) h1]
  have := h.balance d
  omega

theorem Shift.backed {ctx : Ctx A} {w w' : World (State A)} {id : CallId} {left : AssetDefId → Nat}
    (h : Shift ctx w w' id left) (hb : Backed ctx w) : Backed ctx w' := by
  intro d ids hn
  by_cases hm : id ∈ ids
  · have h1 := h.total hn hm d
    have h2 := hb d ids hn
    omega
  · have h1 := h.total (ids := id :: ids) (List.nodup_cons.2 ⟨hm, hn⟩) List.mem_cons_self d
    have h2 := hb d (id :: ids) (List.nodup_cons.2 ⟨hm, hn⟩)
    have h3 : owed w'.fam d (id :: ids) = w'.fam.owes d id + owed w'.fam d ids := by
      unfold owed; rw [List.map_cons, List.sum_cons]
    omega

/-- Custody that holds exactly the open deposits still does after an instruction that abandons nothing. -/
theorem Shift.exact {ctx : Ctx A} {w w' : World (State A)} {id : CallId} {left : AssetDefId → Nat}
    (h : Shift ctx w w' id left) (h0 : ∀ d, left d = 0) {ids : List CallId} (hn : ids.Nodup) (hm : id ∈ ids)
    (d : AssetDefId) (he : pot ctx w.ledger d = owed w.fam d ids) :
    pot ctx w'.ledger d = owed w'.fam d ids := by
  have := h.total hn hm d
  rw [h0 d] at this
  omega

/-! ## Over a history -/

/-- The custody account is in nobody's rekey history but its own. -/
def Separate (k : AccountId) (g : Lineage) : Prop := ∀ a, a ≠ k → (component g a).contains k = false

/-- Amounts in an instruction are `Quantity` values. -/
def Op.Typed : Op → Prop
  | .fund a => representable a.amount = true
  | _ => True

/-- What the surroundings of an instruction guarantee. It runs on the network with custody account `k` and
instance identifiers `i`. A followed rekey history is consistent. The custody account is nobody's other ID,
signs nothing and is charged nothing. Stored balances are `Quantity` values. -/
structure Surroundings (ctx : Ctx A) (k : AccountId) (i : CallId → AccountId → Nat → Nat) (who : AccountId)
    (w : World (State A)) : Prop where
  custody : ctx.custody = k
  instances : ctx.instanceOf = i
  clean : Kernel.Clean ctx
  forest : Forest w.fam.base.lineage
  separate : Separate k w.fam.base.lineage
  signer : who ≠ k
  balances : ∀ d, representable (w.ledger.amount ⟨k, d, .global⟩) = true

/-- Accepted instructions on typed calls in block order. Between them, anything may happen that leaves
the typed tables alone and takes nothing from the custody account. -/
inductive Ledgered (k : AccountId) (i : CallId → AccountId → Nat → Nat) (w : World (State A)) (t : Nat) :
    World (State A) → Nat → Prop
  | start : Ledgered k i w t w t
  | act {v x : World (State A)} {u : Nat} {ctx : Ctx A} {who : AccountId} {o : Op} (r : Ledgered k i w t v u)
      (hu : u ≤ ctx.now) (hb : ctx.now < u64Max) (hs : Surroundings ctx k i who v)
      (ht : o.Typed) (h : (o.exec ctx who).run v = .ok ((), x)) : Ledgered k i w t x ctx.now
  | idle {v x : World (State A)} {u u' : Nat} (r : Ledgered k i w t v u) (hu : u ≤ u')
      (hs : SameTables v.fam x.fam) (hp : ∀ d, v.ledger.amount ⟨k, d, .global⟩ ≤ x.ledger.amount ⟨k, d, .global⟩) :
      Ledgered k i w t x u'

/-- The tables of such a history form a `History`, so that its theorems about epochs and sequences hold. -/
theorem Ledgered.history {k : AccountId} {i : CallId → AccountId → Nat → Nat} {w v : World (State A)} {t u : Nat} (hs : Sound w.fam t)
    (h : Ledgered k i w t v u) : History w.fam t v.fam u := by
  induction h with
  | start => exact .start
  | act r hu hb he _ h ih => exact .act ih hu hb (Op.touch ((ih.sound hs).later hu) he.forest h)
  | idle r hu hsame _ ih => exact .idle ih hu hsame

/-- Hosts and payers are ordinary accounts. -/
structure Ordinary (k : AccountId) (f : State A) : Prop where
  host : ∀ id c, f.calls id = some c → c.host ≠ k
  payer : ∀ id a d, Rows.get (f.deposits id) a = some d → a ≠ k

theorem Change.payers {now : Nat} {r n : Room} {fav xs : List AccountId} (h : Change now r fav n xs)
    (hm : SameMoney r n) {a : AccountId} {d : Deposit} (hg : Rows.get n.deposits a = some d) :
    ∃ e, Rows.get r.deposits a = some e := by
  have := h.same
  have := hm.rows a
  rw [hg] at this
  cases hr : Rows.get r.deposits a with
  | none => rw [hr] at this; cases this
  | some e => exact ⟨e, rfl⟩

theorem hosts_put {k : AccountId} {f g : State A} (h : ∀ i c, f.calls i = some c → c.host ≠ k) {id : CallId}
    {b : Option Call} (hg : g.calls = put f.calls id b) (hb : ∀ e, b = some e → e.host ≠ k) :
    ∀ i c, g.calls i = some c → c.host ≠ k := by
  intro i c hc
  rw [hg] at hc
  unfold put at hc
  split at hc
  · exact hb c hc
  · exact h i c hc

theorem payers_put {k : AccountId} {f g : State A}
    (h : ∀ i a d, Rows.get (f.deposits i) a = some d → a ≠ k) {id : CallId} {r : Rows Deposit}
    (hg : g.deposits = put f.deposits id r) (hr : ∀ a d, Rows.get r a = some d → a ≠ k) :
    ∀ i a d, Rows.get (g.deposits i) a = some d → a ≠ k := by
  intro i a d hd
  rw [hg] at hd
  unfold put at hd
  split at hd
  · exact hr a d hd
  · exact h i a d hd

theorem edited_ordinary {ctx : Ctx A} {k : AccountId} {id : CallId} {body : Body A} {w w' : World (State A)}
    {c : Call} {e : Edit} {fav : List AccountId} (ho : Ordinary k w.fam) (h : Edited ctx id body w w' c e)
    (ha : e.Acts ctx.now (w.fam.room c) fav) : Ordinary k w'.fam := by
  have hr := h.result
  subst hr
  show Ordinary k (e.effect w.fam)
  unfold Edit.effect
  rcases ha with hr | ⟨n, hr, hx, hm⟩
  · rw [hr]; exact ⟨ho.host, ho.payer⟩
  · rw [hr]
    refine ⟨hosts_put ho.host (id := n.call.id) (b := some n.call) rfl fun _ he => ?_,
      payers_put ho.payer (id := n.call.id) (r := n.deposits) rfl fun a d hd => ?_⟩
    · cases he; rw [hx.same.host]; exact ho.host _ _ h.loaded.2
    · obtain ⟨x, hx'⟩ := hx.payers hm hd
      exact ho.payer _ a x hx'

/-- Only an account that signed something hosts a call or has a deposit. -/
theorem Op.ordinary {ctx : Ctx A} {k who : AccountId} {o : Op} {w w' : World (State A)} {u : Unit}
    (hs : Sound w.fam ctx.now) (he : Surroundings ctx k i who w) (hk : Ordinary k w.fam)
    (h : (o.exec ctx who).run w = .ok (u, w')) : Ordinary k w'.fam := by
  have good : ∀ {i : CallId} {c' : Call}, Loaded w i c' → (w.fam.room c').Ok :=
    fun {i c'} hl => (hs.good i c' hl.2).rows
  cases o with
  | create a =>
    obtain ⟨c', _, h1, _, rfl⟩ := create_ok.1 h
    refine ⟨hosts_put hk.host (id := c'.id) (b := some c') rfl fun _ hx => ?_,
      payers_put hk.payer (id := c'.id) (r := w.fam.deposits c'.id) rfl fun a d hd => hk.payer _ a d hd⟩
    cases hx
    obtain ⟨m', _, rfl⟩ := h1.route
    show a.host ≠ k
    rw [← h1.signer.1]; exact he.signer
  | join a => obtain ⟨c', e, h⟩ := join_ok.1 h
              obtain ⟨fav, hA, _⟩ := joinBody_acts (good h.loaded) h.action
              exact edited_ordinary hk h hA
  | leave a => obtain ⟨c', e, h⟩ := leave_ok.1 h
               exact edited_ordinary hk h (leaveBody_acts (good h.loaded) he.forest h.action)
  | finish a => obtain ⟨c', e, h⟩ := endCall_ok.1 h; exact edited_ordinary hk h (endBody_acts h.action)
  | usage a => obtain ⟨c', e, h⟩ := recordUsage_ok.1 h; exact edited_ordinary hk h (usageBody_acts h.action)
  | route i m => obtain ⟨c', e, h⟩ := setRoute_ok.1 h; exact edited_ordinary hk h (routeBody_acts h.action)
  | health a => obtain ⟨c', e, h⟩ := reportHealth_ok.1 h; exact edited_ordinary hk h (healthBody_acts h.action)
  | mediaKey i key => obtain ⟨c', e, h⟩ := setMediaKey_ok.1 h
                      exact edited_ordinary hk h (mediaKeyBody_acts (good h.loaded) h.action)
  | tariff i t => obtain ⟨c', e, h⟩ := setTariff_ok.1 h; exact edited_ordinary hk h (tariffBody_acts h.action)
  | fund a =>
    obtain ⟨c, owner, x, m, h⟩ := fund_ok.1 h
    obtain ⟨_, ⟨y, hy⟩, _⟩ := h.moved.frame
    have hy : m.fam = { w.fam with asset := y } := hy
    -- the payer is an ID of the signer
    have howner : owner ≠ k := by
      obtain ⟨lin, xs, s, h1, h2, h3⟩ := h.checked.member
      have h4 := (liveRow_some (seatsInLineage_ranked (good h.loaded).seatsSorted h2) h3).2.1
      rw [(currentLineage_eq.1 h1).2] at h4
      rintro rfl
      rw [he.separate who he.signer] at h4; cases h4
    have key : ∀ b d, Rows.get (Rows.set (w.fam.deposits c.id) owner x) b = some d → b ≠ k := by
      intro b d hd
      rw [Rows.get_set] at hd
      split at hd
      · rename_i e; exact e ▸ howner
      · exact hk.payer _ b d hd
    have hh := hk.host _ _ h.loaded.2
    rcases h.result with ⟨_, _, _, _, rfl⟩ | ⟨_, rfl⟩
    · refine ⟨hosts_put hk.host (id := c.id) (b := some (counted (withDeposit (w.fam.room c) owner x)).call) ?_
        fun _ hx => ?_, payers_put hk.payer (id := c.id) (r := Rows.set (w.fam.deposits c.id) owner x) ?_ key⟩
      · show put m.fam.calls c.id _ = _; rw [hy]
      · cases hx; exact hh
      · show put m.fam.deposits c.id _ = _; rw [hy]; rfl
    · refine ⟨fun i e hx => hk.host i e ?_,
        payers_put hk.payer (id := c.id) (r := Rows.set (w.fam.deposits c.id) owner x) ?_ key⟩
      · change m.fam.calls i = _ at hx; rw [hy] at hx; exact hx
      · show put m.fam.deposits c.id _ = _; rw [hy]
  | claim i v =>
    obtain ⟨c, t, x, credited, owed, m, h⟩ := claim_ok.1 h
    obtain ⟨_, ⟨y, hy⟩, _⟩ := h.paid.frame
    refine ⟨fun i e hx => hk.host i e ?_, payers_put hk.payer (id := c.id)
      (r := Rows.set (w.fam.deposits c.id) v.payer (claimedRow x credited owed)) ?_ fun b d hd => ?_⟩
    · rw [h.result] at hx; change m.fam.calls i = _ at hx; rw [hy] at hx; exact hx
    · rw [h.result]; show put m.fam.deposits c.id _ = _; rw [hy]
    · rw [Rows.get_set] at hd
      split at hd
      · rename_i e; exact hk.payer _ b x (e ▸ h.credit.deposit)
      · exact hk.payer _ b d hd
  | refund i payer =>
    obtain ⟨c, t, x, rest, m, h⟩ := refund_ok.1 h
    obtain ⟨_, ⟨y, hy⟩, _⟩ := h.paid.frame
    refine ⟨hosts_put hk.host (id := c.id) (b := some (released (w.fam.room c) payer).call) ?_ fun _ hx => ?_,
      payers_put hk.payer (id := c.id) (r := Rows.del (w.fam.deposits c.id) payer) ?_ fun b d hd => ?_⟩
    · rw [h.result]; show put m.fam.calls c.id _ = _; rw [hy]
    · cases hx; exact hk.host _ c h.loaded.2
    · rw [h.result]; show put m.fam.deposits c.id _ = _; rw [hy]; rfl
    · rw [Rows.get_del (r := w.fam.deposits c.id) (good h.loaded).depositsSorted] at hd
      split at hd
      · cases hd
      · exact hk.payer _ b d hd
  | prune i =>
    obtain ⟨c, n, h⟩ := prune_ok.1 h
    obtain ⟨rfl, _⟩ := h.change (good h.loaded)
    have hd := payers_put (g := { w.fam with deposits := put w.fam.deposits c.id (w.fam.deposits c.id) }) hk.payer
      (id := c.id) (r := w.fam.deposits c.id) rfl fun a d hd => hk.payer _ a d hd
    rcases h.result with ⟨_, rfl⟩ | ⟨_, _, _, rfl⟩
    · exact ⟨hosts_put hk.host (id := c.id) (b := none) rfl fun _ hx => (by cases hx),
        hd⟩
    · exact ⟨hosts_put hk.host (id := c.id) (b := some (pruned (w.fam.room c)).call) rfl fun _ hx => by
        cases hx; exact hk.host _ c h.loaded.2, hd⟩

/-- **Custody covers all open deposits at every moment of a history.** -/
theorem Ledgered.backed {k : AccountId} {i : CallId → AccountId → Nat → Nat} {w v : World (State A)} {t u : Nat} {ctx : Ctx A}
    (hs : Sound w.fam t) (ho : Ordinary k w.fam) (hk : ctx.custody = k) (hb : Backed ctx w)
    (h : Ledgered k i w t v u) : Sound v.fam u ∧ Ordinary k v.fam ∧ Backed ctx v := by
  induction h with
  | start => exact ⟨hs, ho, hb⟩
  | @act v x u ctx' who o r hu hn he _ h ih =>
    obtain ⟨h1, h2, h3⟩ := ih
    have h1 := h1.later hu
    have hy : Keyless ctx' v.fam := by
      refine ⟨fun a ha => ?_, fun id c hc => ?_, fun id a d hd => ?_⟩ <;> rw [he.custody] at *
      · exact he.separate a ha
      · exact h2.host id c hc
      · exact h2.payer id a d hd
    obtain ⟨id, left, hx, _⟩ := Op.conserves h1 he.forest he.clean hy (by rw [he.custody]; exact he.signer) h
    have e : ∀ l d, pot ctx l d = pot ctx' l d := fun l d => by unfold pot potKey; rw [hk, he.custody]
    refine ⟨Op.sound h1 he.forest (Nat.le_of_lt hn) h, Op.ordinary h1 he h2 h, fun d ids hi => ?_⟩
    rw [e]
    exact hx.backed (fun d ids hi => by rw [← e]; exact h3 d ids hi) d ids hi
  | @idle v x u u' r hu hsame hp ih =>
    obtain ⟨h1, h2, h3⟩ := ih
    refine ⟨(h1.later hu).same hsame, ⟨fun id c hc => h2.host id c (hsame.calls ▸ hc), fun id a d hd =>
      h2.payer id a d (hsame.deposits ▸ hd)⟩, fun d ids hi => ?_⟩
    have h4 : owed x.fam d ids = owed v.fam d ids := by
      unfold owed State.owes; rw [hsame.calls, hsame.deposits]
    rw [h4]
    refine Nat.le_trans (h3 d ids hi) ?_
    have := hp d
    unfold pot potKey; rw [hk]; exact this

/-- A root that has just selected the addition starts with empty tables, which custody covers. -/
theorem backed_empty {ctx : Ctx A} {w : World (State A)} (h : ∀ id, w.fam.calls id = none) : Backed ctx w := by
  intro d ids hn
  clear hn
  have : owed w.fam d ids = 0 := by
    unfold owed
    induction ids with
    | nil => rfl
    | cons i ids ih => rw [List.map_cons, List.sum_cons, ih, owes_none (h i)]
  rw [this]; exact Nat.zero_le _

end Iroha.Isi.KaigiSession
