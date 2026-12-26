import Iroha.Isi.KaigiSession.Header
import Iroha.Isi.Game.OpenSession

/-! Deposits, claims and refunds. Every movement passes `redeem`, which checks the capability of the
handler against the tables again, and then the asset kernel. The custody balance is an ordinary balance
of the shared ledger under a derived account without a key. -/

namespace Iroha.Isi.KaigiSession
open Iroha.Isi.Kaigi (CallId Lineage need need_eq)
export Iroha.Isi.Game (withCustody replay_custody withCustody_bal)

variable {A : Type}

/-! ## Price -/

theorem quantum_pos (s : Nat) : 0 < quantum s := Nat.pow_pos (by decide)

/-- A whole number of units of some decimal place is canonical up to the largest mantissa. -/
theorem representable_quantum {m s : Nat} (hm : m ≤ maxMantissa) :
    representable (m * quantum s) = true := by
  unfold representable
  rw [List.any_eq_true]
  refine ⟨min s maxScale, List.mem_range.2 (by omega), ?_⟩
  have e : 10 ^ (maxScale - min s maxScale) = quantum s := by
    unfold quantum
    congr 1
    omega
  unfold fitsAt
  rw [e, Nat.mul_mod_left, Nat.mul_div_cancel _ (quantum_pos s), Nat.ble_eq_true_of_le hm]
  rfl

/-- A whole number is canonical only up to the largest mantissa. -/
theorem whole_of_representable {n : Nat} (h : representable (n * quantum 0) = true) : n ≤ maxMantissa := by
  unfold representable at h
  rw [List.any_eq_true] at h
  obtain ⟨s, _, h⟩ := h
  unfold fitsAt at h
  rw [Bool.and_eq_true] at h
  refine Nat.le_trans ?_ (Nat.le_of_ble_eq_true h.2)
  rw [Nat.le_div_iff_mul_le (Nat.pow_pos (by decide))]
  exact Nat.mul_le_mul_left _ (Nat.pow_le_pow_right (by decide) (Nat.sub_le _ _))

/-- `check_charges` bounds every charge of a call: whatever time up to 24 hours is priced, the result
stays inside the numeric domain. -/
theorem Tariff.fits_charge {t : Tariff} {s ms : Nat} (h : t.fits s = true) (hm : ms ≤ lifetime) :
    t.charge ms s = some (priceOf t.price ms s) := by
  refine charge_eq_some.2 ⟨?_, rfl⟩
  unfold priceOf
  refine representable_quantum (Nat.le_trans ?_ (whole_of_representable h))
  calc t.price * ms / (minute * quantum s) ≤ t.price * ms / quantum s :=
        Nat.div_le_div_left (Nat.le_mul_of_pos_left _ (by decide)) (quantum_pos s)
    _ ≤ _ := Nat.div_le_div_right (Nat.mul_le_mul_left _ hm)

/-! ## Movement -/

def Tariff.key (t : Tariff) (a : AccountId) : AssetKey := ⟨a, t.asset, .global⟩

/-- `VerifiedKaigiUsageTransfer` without its movement. -/
structure Permit where
  purpose : Purpose
  submitter : AccountId
  id : CallId
  inst : Nat
  owner : AccountId
  serial : Nat

/-- `VerifiedKaigiUsageTransfer::redeem`. -/
def redeems (ctx : Ctx A) (f : State A) (l : Ledger) (p : Permit) (m : Move) : Bool :=
  let current := fun a => currentAccount f l a == some m.2.1.account
  (f.calls p.id).any fun c => c.inst == p.inst && c.tariff.any fun t =>
    m.1.definition == t.asset && m.2.1.definition == t.asset && m.2.2 != 0 &&
    match p.purpose with
    | .fund => m.1.account == p.submitter && m.2.1.account == ctx.custody && !c.ended &&
        (Rows.get (f.deposits p.id) p.owner).elim (p.serial == c.nextDeposit) (·.serial == p.serial)
    | .claim => (Rows.get (f.deposits p.id) p.owner).any fun d => d.serial == p.serial &&
        m.1.account == ctx.custody && current c.host && d.held.any fun h => decide (m.2.2 ≤ h)
    | .refund => (Rows.get (f.deposits p.id) p.owner).any fun d => d.serial == p.serial &&
        m.1.account == ctx.custody && current p.owner && d.held == some m.2.2

/-- `execute_verified_kaigi_usage_transfer`. -/
def transfer (ctx : Ctx A) (p : Permit) (m : Move) : Prog (State A) Unit := do
  let w ← view
  require (redeems ctx w.fam w.ledger p m) .policy
  let fees := ctx.kernel.settle w.fam.asset w.ledger m
  ledgers (fees.1.map moveEvent)
  let v ← view
  require (ctx.kernel.admit p.purpose fees.2 v.ledger m) .policy
  ledgers [moveEvent m]
  setFam { w.fam with asset := ctx.kernel.apply p.purpose fees.2 m }

/-- Exact result of one movement. -/
def Moved (ctx : Ctx A) (p : Permit) (m : Move) (w w' : World (State A)) : Prop :=
  let fees := ctx.kernel.settle w.fam.asset w.ledger m
  redeems ctx w.fam w.ledger p m = true ∧ ∃ l₁ l₂, replay (fees.1.map moveEvent) w.ledger = .ok l₁ ∧
    ctx.kernel.admit p.purpose fees.2 l₁ m = true ∧ replay [moveEvent m] l₁ = .ok l₂ ∧
    w' = ⟨l₂, w.authz, { w.fam with asset := ctx.kernel.apply p.purpose fees.2 m }⟩

theorem transfer_ok {ctx : Ctx A} {p : Permit} {m : Move} {w w' : World (State A)} {u : Unit} :
    (transfer ctx p m).run w = .ok (u, w') ↔ Moved ctx p m w w' := by
  unfold transfer Moved
  simp only [bind_ok_iff, view_ok_iff, require_ok_iff, Game.ledgers_ok, setFam_ok_iff]
  constructor
  · rintro ⟨_, _, ⟨rfl, rfl⟩, _, _, ⟨h1, rfl⟩, _, _, ⟨l₁, h2, rfl⟩, _, _, ⟨rfl, rfl⟩, _, _, ⟨h3, rfl⟩,
      _, _, ⟨l₂, h4, rfl⟩, rfl⟩
    exact ⟨h1, l₁, l₂, h2, h3, h4, rfl⟩
  · rintro ⟨h1, l₁, l₂, h2, h3, h4, rfl⟩
    exact ⟨w, w, ⟨rfl, rfl⟩, (), w, ⟨h1, rfl⟩, (), _, ⟨l₁, h2, rfl⟩, _, _, ⟨rfl, rfl⟩, (), _, ⟨h3, rfl⟩,
      (), _, ⟨l₂, h4, rfl⟩, rfl⟩

theorem transfer_within (ctx : Ctx A) (p : Permit) (m : Move) :
    (transfer ctx p m).Within Game.custodyEffects :=
  .bind .view fun _ => .bind (.require _ _) fun _ =>
    .bind (Game.ledgers_within (Game.moveEvents_allowed rfl _)) fun _ => .bind .view fun _ =>
      .bind (.require _ _) fun _ => .bind (Game.ledgers_within (Game.moveEvents_allowed rfl [m])) fun _ =>
        .setFam rfl _

attribute [irreducible] transfer

/-- A payment out of custody to the current ID of an account. Nothing happens for zero. -/
def payOut (ctx : Ctx A) (p : Permit) (t : Tariff) (to : AccountId) (q : Nat) : Prog (State A) Unit :=
  if q = 0 then pure () else do
    let w ← view
    let dst ← expect (currentAccount w.fam w.ledger to) .notFound
    transfer ctx p (t.key ctx.custody, t.key dst, q)

def PaidOut (ctx : Ctx A) (p : Permit) (t : Tariff) (to : AccountId) (q : Nat) (w w' : World (State A)) :
    Prop :=
  (q = 0 ∧ w' = w) ∨ (q ≠ 0 ∧ ∃ dst, currentAccount w.fam w.ledger to = some dst ∧
    Moved ctx p (t.key ctx.custody, t.key dst, q) w w')

theorem payOut_ok {ctx : Ctx A} {p : Permit} {t : Tariff} {to : AccountId} {q : Nat}
    {w w' : World (State A)} {u : Unit} :
    (payOut ctx p t to q).run w = .ok (u, w') ↔ PaidOut ctx p t to q w w' := by
  unfold payOut PaidOut
  simp only [ite_ok_iff, bind_ok_iff, view_ok_iff, expect_ok_iff, transfer_ok, pure_ok_iff]
  constructor
  · rintro (⟨h, _, rfl⟩ | ⟨h, _, _, ⟨rfl, rfl⟩, d, _, ⟨h1, rfl⟩, h2⟩)
    · exact .inl ⟨h, rfl⟩
    · exact .inr ⟨h, d, h1, h2⟩
  · rintro (⟨h, rfl⟩ | ⟨h, d, h1, h2⟩)
    · exact .inl ⟨h, trivial, rfl⟩
    · exact .inr ⟨h, w, w, ⟨rfl, rfl⟩, d, w, ⟨h1, rfl⟩, h2⟩

theorem payOut_within (ctx : Ctx A) (p : Permit) (t : Tariff) (to : AccountId) (q : Nat) :
    (payOut ctx p t to q).Within Game.custodyEffects := by
  unfold payOut
  split
  · exact .pure _
  · exact .bind .view fun _ => .bind (.expect _ _) fun _ => transfer_within ..

attribute [irreducible] payOut

/-- A movement changes balances and the tables of the asset family, and nothing else. -/
theorem Moved.frame {ctx : Ctx A} {p : Permit} {m : Move} {w w' : World (State A)}
    (h : Moved ctx p m w w') : w'.authz = w.authz ∧ (∃ a, w'.fam = { w.fam with asset := a }) ∧
      w'.ledger.account = w.ledger.account ∧ w'.ledger.spec = w.ledger.spec := by
  obtain ⟨_, l₁, l₂, h1, _, h2, rfl⟩ := h
  have a := Game.replay_moves_static h1
  have b := Game.replay_moves_static (ms := [m]) h2
  exact ⟨rfl, ⟨_, rfl⟩, b.1.trans a.1, b.2.trans a.2⟩

theorem PaidOut.frame {ctx : Ctx A} {p : Permit} {t : Tariff} {to : AccountId} {q : Nat}
    {w w' : World (State A)} (h : PaidOut ctx p t to q w w') :
    w'.authz = w.authz ∧ (∃ a, w'.fam = { w.fam with asset := a }) ∧
      w'.ledger.account = w.ledger.account ∧ w'.ledger.spec = w.ledger.spec := by
  rcases h with ⟨_, rfl⟩ | ⟨_, _, _, h⟩
  · exact ⟨rfl, ⟨_, rfl⟩, rfl, rfl⟩
  · exact h.frame

/-! ## Deposit rows -/

/-- Write one call's deposit rows. -/
def State.setDeposits (f : State A) (id : CallId) (ds : Rows Deposit) : State A :=
  { f with deposits := put f.deposits id ds }

/-! ## Fund -/

structure FundArgs where
  id : CallId
  inst : Nat
  tariff : Tariff
  voucherKey : Nat
  amount : Nat
  deriving DecidableEq, Repr

def firstDeposit (r : Room) (a : FundArgs) (now : Nat) : Deposit :=
  ⟨r.call.nextDeposit, a.voucherKey, a.amount, 0, 0, 0, some now, none⟩

/-- The deposit row after the payment: a new one, or the open one with more money, if what it then holds
is a valid amount. -/
def fundedRow (ctx : Ctx A) (r : Room) (a : FundArgs) : Option Deposit → Option Deposit
  | some d =>
    if d.voucherKey = a.voucherKey then
      ((checkedAdd d.funded a.amount).map fun f => { d with funded := f }).filter (·.held.isSome)
    else none
  | none => if a.tariff.price ≤ a.amount then some (firstDeposit r a ctx.now) else none

/-- The checks of `FundKaigiUsageV1` before the money moves. The result is the member's seat owner. -/
def fundable (ctx : Ctx A) (w : World (State A)) (who : AccountId) (a : FundArgs) (r : Room) :
    Option (AccountId × Deposit) := do
  need (openAt ctx.now r.call && a.inst == r.call.inst && r.call.tariff == some a.tariff &&
    ctx.voucherKeyOk a.voucherKey)
  let spec ← w.ledger.spec a.tariff.asset
  need (spec.admits a.amount && a.amount != 0)
  let lin ← currentLineage w.fam.base.lineage w.ledger who
  let xs ← seatsInLineage r.seats lin
  let o ← liveRow xs
  let d ← fundedRow ctx r a (Rows.get r.deposits o.1)
  pure (o.1, d)

structure Fundable (ctx : Ctx A) (w : World (State A)) (who : AccountId) (a : FundArgs) (r : Room)
    (owner : AccountId) (d : Deposit) : Prop where
  opened : openAt ctx.now r.call = true
  inst : a.inst = r.call.inst
  tariff : r.call.tariff = some a.tariff
  key : ctx.voucherKeyOk a.voucherKey = true
  amount : ∃ spec, w.ledger.spec a.tariff.asset = some spec ∧ spec.admits a.amount = true ∧ a.amount ≠ 0
  member : ∃ lin xs s, currentLineage w.fam.base.lineage w.ledger who = some lin ∧
    seatsInLineage r.seats lin = some xs ∧ liveRow xs = some (owner, s)
  row : fundedRow ctx r a (Rows.get r.deposits owner) = some d

theorem fundable_eq {ctx : Ctx A} {w : World (State A)} {who : AccountId} {a : FundArgs} {r : Room}
    {x : AccountId × Deposit} : fundable ctx w who a r = some x ↔ Fundable ctx w who a r x.1 x.2 := by
  simp only [fundable, Option.bind_eq_bind, Option.bind_eq_some_iff, need_eq, Bool.and_eq_true,
    beq_iff_eq, bne_iff_ne, Option.pure_def, Option.some.injEq]
  constructor
  · rintro ⟨_, ⟨⟨⟨h1, h2⟩, h3⟩, h4⟩, spec, h5, _, h6, lin, h7, xs, h8, ⟨o, s⟩, h9, d, h10, rfl⟩
    exact ⟨h1, h2, h3, h4, ⟨spec, h5, h6⟩, ⟨lin, xs, s, h7, h8, h9⟩, h10⟩
  · rintro ⟨h1, h2, h3, h4, ⟨spec, h5, h6⟩, ⟨lin, xs, s, h7, h8, h9⟩, h10⟩
    exact ⟨(), ⟨⟨⟨h1, h2⟩, h3⟩, h4⟩, spec, h5, (), h6, lin, h7, xs, h8, (x.1, s), h9, x.2, h10, rfl⟩

/-- The call after a deposit row was written. -/
def withDeposit (r : Room) (owner : AccountId) (d : Deposit) : Room :=
  { r with deposits := Rows.set r.deposits owner d }

/-- The header counts a new deposit and uses up its serial number. -/
def counted (r : Room) : Room :=
  { r with call := { r.call with
      nextDeposit := r.call.nextDeposit + 1, openDeposits := r.call.openDeposits + 1 } }

/-- `FundKaigiUsageV1`. A row whose serial is the next one is new. The handler counts it
(`count_deposit`) before the movement, which no accepted deposit can tell from counting it after. -/
def fund (ctx : Ctx A) (who : AccountId) (a : FundArgs) : Prog (State A) Unit := do
  let r ← load a.id
  let w ← view
  let d ← expect (fundable ctx w who a r) .policy
  ledgers (if w.ledger.account ctx.custody then [] else [.account ctx.custody true])
  transfer ctx ⟨.fund, who, r.call.id, r.call.inst, d.1, d.2.serial⟩
    (a.tariff.key who, a.tariff.key ctx.custody, a.amount)
  if d.2.serial = r.call.nextDeposit then do
    require (decide (r.call.nextDeposit < u64Max ∧ r.call.openDeposits < maxDeposits)) .arithmetic
    storeRoom ctx (counted (withDeposit r d.1 d.2)) [d.1, r.call.host]
  else modifyFam fun f => f.setDeposits r.call.id (Rows.set r.deposits d.1 d.2)

/-- Complete result of an accepted deposit. `m` is the state right after the movement. -/
structure Funds (ctx : Ctx A) (who : AccountId) (a : FundArgs) (w w' : World (State A)) (c : Call)
    (owner : AccountId) (d : Deposit) (m : World (State A)) : Prop where
  loaded : Loaded w a.id c
  checked : Fundable ctx w who a (w.fam.room c) owner d
  moved : Moved ctx ⟨.fund, who, c.id, c.inst, owner, d.serial⟩
    (a.tariff.key who, a.tariff.key ctx.custody, a.amount)
    { w with ledger := withCustody w.ledger ctx.custody } m
  result : (d.serial = c.nextDeposit ∧ c.nextDeposit < u64Max ∧ c.openDeposits < maxDeposits ∧
      storable ctx (counted (withDeposit (w.fam.room c) owner d)).call = true ∧
      w' = { m with fam := ((m.fam.save (counted (withDeposit (w.fam.room c) owner d))).sync
        (counted (withDeposit (w.fam.room c) owner d)) [owner, c.host]) }) ∨
    (d.serial ≠ c.nextDeposit ∧
      w' = { m with fam := m.fam.setDeposits c.id (Rows.set (w.fam.deposits c.id) owner d) })

theorem fund_ok {ctx : Ctx A} {who : AccountId} {a : FundArgs} {w w' : World (State A)} {u : Unit} :
    (fund ctx who a).run w = .ok (u, w') ↔ ∃ c owner d m, Funds ctx who a w w' c owner d m := by
  unfold fund
  simp only [bind_ok_iff, load_ok, view_ok_iff, expect_ok_iff, fundable_eq, Game.ledgers_ok,
    transfer_ok, ite_ok_iff, require_ok_iff, storeRoom_ok, modifyFam_ok_iff, decide_eq_true_eq]
  constructor
  · rintro ⟨_, _, ⟨c, h1, rfl, rfl⟩, _, _, ⟨rfl, rfl⟩, ⟨o, d⟩, _, ⟨h2, rfl⟩, _, _, ⟨l, h3, rfl⟩, _, m, h4, h5⟩
    rw [replay_custody] at h3
    cases h3
    refine ⟨c, o, d, m, h1, h2, h4, ?_⟩
    rcases h5 with ⟨h5, _, _, ⟨h6, rfl⟩, h7, h8⟩ | ⟨h5, h8⟩
    · exact .inl ⟨h5, h6.1, h6.2, h7, h8⟩
    · exact .inr ⟨h5, h8⟩
  · rintro ⟨c, o, d, m, h1, h2, h4, h5⟩
    refine ⟨_, w, ⟨c, h1, rfl, rfl⟩, w, w, ⟨rfl, rfl⟩, (o, d), w, ⟨h2, rfl⟩, (), _, ⟨_, replay_custody _ _, rfl⟩, (), m, h4, ?_⟩
    rcases h5 with ⟨h5, h6, h7, h8, h9⟩ | ⟨h5, h8⟩
    · exact .inl ⟨h5, (), m, ⟨⟨h6, h7⟩, rfl⟩, h8, h9⟩
    · exact .inr ⟨h5, h8⟩

theorem fund_within (ctx : Ctx A) (who : AccountId) (a : FundArgs) :
    (fund ctx who a).Within Game.custodyEffects := by
  unfold fund
  refine .bind (load_within _) fun _ => .bind .view fun _ => .bind (.expect _ _) fun _ =>
    .bind (Game.ledgers_within ?_) fun _ => .bind (transfer_within ..) fun _ => ?_
  · intro e he
    split at he
    · cases he
    · rw [List.mem_singleton.1 he]; rfl
  · split
    · exact .bind (.require _ _) fun _ => storeRoom_within rfl ..
    · exact .modifyFam rfl _

/-! ## Claim -/

/-- What a voucher is worth now: the tariff, the deposit, the credited time and the total earned. -/
structure Credit (ctx : Ctx A) (w : World (State A)) (c : Call) (v : Voucher) (t : Tariff) (d : Deposit)
    (credited owed : Nat) : Prop where
  scope : v.network = ctx.base.network ∧ v.inst = c.inst
  deposit : Rows.get (w.fam.deposits c.id) v.payer = some d
  tariff : c.tariff = some t
  serial : v.serial = d.serial
  signed : ctx.voucherOk d.voucherKey v = true
  earned : ∃ spec, w.ledger.spec t.asset = some spec ∧
    d.earned t c.closes v.cumulative ctx.now (chargeScale spec) = some (credited, owed)
  /-- `owed.checked_sub(paid)`. It is only evaluated when something is owed. -/
  exact_ : representable (owed - d.paid) = true

def creditOf (ctx : Ctx A) (w : World (State A)) (c : Call) (v : Voucher) :
    Option (Tariff × Deposit × Nat × Nat) := do
  need (v.network == ctx.base.network && v.inst == c.inst)
  let d ← Rows.get (w.fam.deposits c.id) v.payer
  let t ← c.tariff
  need (v.serial == d.serial && ctx.voucherOk d.voucherKey v)
  let spec ← w.ledger.spec t.asset
  let e ← d.earned t c.closes v.cumulative ctx.now (chargeScale spec)
  need (representable (e.2 - d.paid))
  pure (t, d, e.1, e.2)

theorem creditOf_eq {ctx : Ctx A} {w : World (State A)} {c : Call} {v : Voucher}
    {x : Tariff × Deposit × Nat × Nat} :
    creditOf ctx w c v = some x ↔ Credit ctx w c v x.1 x.2.1 x.2.2.1 x.2.2.2 := by
  simp only [creditOf, Option.bind_eq_bind, Option.bind_eq_some_iff, need_eq, Bool.and_eq_true, beq_iff_eq,
    Option.pure_def, Option.some.injEq]
  constructor
  · rintro ⟨_, h1, d, h2, t, h3, _, ⟨h4, h5⟩, spec, h6, ⟨e1, e2⟩, h7, _, h8, rfl⟩
    exact ⟨h1, h2, h3, h4, h5, ⟨spec, h6, h7⟩, h8⟩
  · rintro ⟨h1, h2, h3, h4, h5, ⟨spec, h6, h7⟩, h8⟩
    exact ⟨(), h1, _, h2, _, h3, (), ⟨h4, h5⟩, spec, h6, _, h7, (), h8, rfl⟩

/-- The deposit after a claim. -/
def claimedRow (d : Deposit) (credited owed : Nat) : Deposit :=
  { d with claimed := max d.claimed credited, paid := max d.paid owed }

/-- `ClaimKaigiUsageV1`. Anyone registered may submit the voucher. The host receives the money. -/
def claim (ctx : Ctx A) (who : AccountId) (id : CallId) (v : Voucher) : Prog (State A) Unit := do
  let r ← load id
  let w ← view
  require (w.ledger.account who) .notFound
  let e ← expect (creditOf ctx w r.call v) .policy
  payOut ctx ⟨.claim, who, r.call.id, r.call.inst, v.payer, e.2.1.serial⟩ e.1 r.call.host (e.2.2.2 - e.2.1.paid)
  modifyFam fun f => f.setDeposits r.call.id
    (Rows.set r.deposits v.payer (claimedRow e.2.1 e.2.2.1 e.2.2.2))

structure Claims (ctx : Ctx A) (who : AccountId) (id : CallId) (v : Voucher) (w w' : World (State A))
    (c : Call) (t : Tariff) (d : Deposit) (credited owed : Nat) (m : World (State A)) : Prop where
  loaded : Loaded w id c
  signer : w.ledger.account who = true
  credit : Credit ctx w c v t d credited owed
  paid : PaidOut ctx ⟨.claim, who, c.id, c.inst, v.payer, d.serial⟩ t c.host (owed - d.paid) w m
  result : w' = { m with fam := (m.fam.setDeposits c.id
    (Rows.set (w.fam.deposits c.id) v.payer (claimedRow d credited owed))) }

theorem claim_ok {ctx : Ctx A} {who : AccountId} {id : CallId} {v : Voucher} {w w' : World (State A)}
    {u : Unit} : (claim ctx who id v).run w = .ok (u, w') ↔
      ∃ c t d credited owed m, Claims ctx who id v w w' c t d credited owed m := by
  unfold claim
  simp only [bind_ok_iff, load_ok, view_ok_iff, require_ok_iff, expect_ok_iff, creditOf_eq, payOut_ok,
    modifyFam_ok_iff]
  constructor
  · rintro ⟨_, _, ⟨c, h1, rfl, rfl⟩, _, _, ⟨rfl, rfl⟩, _, _, ⟨h2, rfl⟩, ⟨t, d, e, o⟩, _, ⟨h3, rfl⟩, _, m, h4, h5⟩
    exact ⟨c, t, d, e, o, m, h1, h2, h3, h4, h5⟩
  · rintro ⟨c, t, d, e, o, m, h1, h2, h3, h4, h5⟩
    exact ⟨_, w, ⟨c, h1, rfl, rfl⟩, w, w, ⟨rfl, rfl⟩, (), w, ⟨h2, rfl⟩, (t, d, e, o), w, ⟨h3, rfl⟩, (), m, h4, h5⟩

theorem claim_within (ctx : Ctx A) (who : AccountId) (id : CallId) (v : Voucher) :
    (claim ctx who id v).Within Game.custodyEffects :=
  .bind (load_within _) fun _ => .bind .view fun _ => .bind (.require _ _) fun _ =>
    .bind (.expect _ _) fun _ => .bind (payOut_within ..) fun _ => .modifyFam rfl _

/-! ## Refund -/

/-- The checks of `RefundKaigiUsageV1` before the money moves: only the host returns a deposit early. -/
structure Due (ctx : Ctx A) (w : World (State A)) (who : AccountId) (payer : AccountId) (c : Call)
    (t : Tariff) (d : Deposit) (rest : Nat) : Prop where
  deposit : Rows.get (w.fam.deposits c.id) payer = some d
  tariff : c.tariff = some t
  early : ctx.now < d.refundableAt c → isHost w who c.host = true
  held : d.held = some rest

def dueOf (ctx : Ctx A) (w : World (State A)) (who payer : AccountId) (c : Call) :
    Option (Tariff × Deposit × Nat) := do
  let d ← Rows.get (w.fam.deposits c.id) payer
  let t ← c.tariff
  need (decide (d.refundableAt c ≤ ctx.now) || isHost w who c.host)
  let q ← d.held
  pure (t, d, q)

theorem dueOf_eq {ctx : Ctx A} {w : World (State A)} {who payer : AccountId} {c : Call}
    {x : Tariff × Deposit × Nat} : dueOf ctx w who payer c = some x ↔ Due ctx w who payer c x.1 x.2.1 x.2.2 := by
  simp only [dueOf, Option.bind_eq_bind, Option.bind_eq_some_iff, need_eq, Bool.or_eq_true,
    decide_eq_true_eq, Option.pure_def, Option.some.injEq]
  constructor
  · rintro ⟨d, h1, t, h2, _, h3, q, h4, rfl⟩
    exact ⟨h1, h2, fun h => h3.resolve_left (Nat.not_le.2 h), h4⟩
  · rintro ⟨h1, h2, h3, h4⟩
    refine ⟨_, h1, _, h2, (), ?_, _, h4, rfl⟩
    rcases Nat.lt_or_ge ctx.now (x.2.1.refundableAt c) with h | h
    · exact .inr (h3 h)
    · exact .inl h

/-- The call after a deposit was returned. -/
def released (r : Room) (payer : AccountId) : Room :=
  { r with
    deposits := Rows.del r.deposits payer
    call := { r.call with openDeposits := r.call.openDeposits - 1 } }

/-- `is_past_retention`. -/
def pastRetention (now : Nat) (c : Call) : Bool := c.endedAt.any fun t => decide (sat t retention ≤ now)

/-- `refund_account` returns nothing: the ID that paid is no longer registered, its history cannot be
followed, and the closed call is due for removal. The rest of such a deposit stays in custody. -/
def Abandoned (now : Nat) (w : World (State A)) (c : Call) (payer : AccountId) : Prop :=
  w.ledger.account payer = false ∧ pastRetention now c = true ∧ w.fam.unfollowable payer = true

instance (now : Nat) (w : World (State A)) (c : Call) (payer : AccountId) :
    Decidable (Abandoned now w c payer) := by unfold Abandoned; infer_instance

/-- Pay the rest of a deposit back, or leave it in custody when nobody can receive it any more. -/
def payBack (ctx : Ctx A) (p : Permit) (c : Call) (t : Tariff) (rest : Nat) : Prog (State A) Unit := do
  let w ← view
  if rest ≠ 0 ∧ Abandoned ctx.now w c p.owner then pure () else payOut ctx p t p.owner rest

def PaidBack (ctx : Ctx A) (p : Permit) (c : Call) (t : Tariff) (rest : Nat) (w w' : World (State A)) :
    Prop :=
  (rest ≠ 0 ∧ Abandoned ctx.now w c p.owner ∧ w' = w) ∨
    (¬(rest ≠ 0 ∧ Abandoned ctx.now w c p.owner) ∧ PaidOut ctx p t p.owner rest w w')

theorem payBack_ok {ctx : Ctx A} {p : Permit} {c : Call} {t : Tariff} {rest : Nat} {w w' : World (State A)}
    {u : Unit} : (payBack ctx p c t rest).run w = .ok (u, w') ↔ PaidBack ctx p c t rest w w' := by
  unfold payBack PaidBack
  simp only [ite_ok_iff, bind_ok_iff, view_ok_iff, payOut_ok, pure_ok_iff]
  constructor
  · rintro ⟨_, _, ⟨rfl, rfl⟩, ⟨h, _, rfl⟩ | h⟩
    · exact .inl ⟨h.1, h.2, rfl⟩
    · exact .inr h
  · rintro (⟨h1, h2, rfl⟩ | h)
    · exact ⟨_, _, ⟨rfl, rfl⟩, .inl ⟨⟨h1, h2⟩, trivial, rfl⟩⟩
    · exact ⟨w, w, ⟨rfl, rfl⟩, .inr h⟩

theorem payBack_within (ctx : Ctx A) (p : Permit) (c : Call) (t : Tariff) (rest : Nat) :
    (payBack ctx p c t rest).Within Game.custodyEffects := by
  refine .bind .view fun _ => ?_
  split
  · exact .pure _
  · exact payOut_within ..

attribute [irreducible] payBack

theorem PaidBack.frame {ctx : Ctx A} {p : Permit} {c : Call} {t : Tariff} {rest : Nat}
    {w w' : World (State A)} (h : PaidBack ctx p c t rest w w') :
    w'.authz = w.authz ∧ (∃ a, w'.fam = { w.fam with asset := a }) ∧
      w'.ledger.account = w.ledger.account ∧ w'.ledger.spec = w.ledger.spec := by
  rcases h with ⟨_, _, rfl⟩ | ⟨_, h⟩
  · exact ⟨rfl, ⟨_, rfl⟩, rfl, rfl⟩
  · exact h.frame

/-- `RefundKaigiUsageV1`. The payer receives the rest and the deposit closes. -/
def refund (ctx : Ctx A) (who : AccountId) (id : CallId) (payer : AccountId) : Prog (State A) Unit := do
  let r ← load id
  let w ← view
  require (w.ledger.account who) .notFound
  let e ← expect (dueOf ctx w who payer r.call) .policy
  payBack ctx ⟨.refund, who, r.call.id, r.call.inst, payer, e.2.1.serial⟩ r.call e.1 e.2.2
  require (r.call.openDeposits != 0) .arithmetic
  storeRoom ctx (released r payer) [payer, r.call.host]

structure Refunds (ctx : Ctx A) (who : AccountId) (id : CallId) (payer : AccountId)
    (w w' : World (State A)) (c : Call) (t : Tariff) (d : Deposit) (rest : Nat) (m : World (State A)) :
    Prop where
  loaded : Loaded w id c
  signer : w.ledger.account who = true
  due : Due ctx w who payer c t d rest
  paid : PaidBack ctx ⟨.refund, who, c.id, c.inst, payer, d.serial⟩ c t rest w m
  counted : c.openDeposits ≠ 0
  stored : storable ctx (released (w.fam.room c) payer).call = true
  result : w' = { m with fam := ((m.fam.save (released (w.fam.room c) payer)).sync
    (released (w.fam.room c) payer) [payer, c.host]) }

theorem refund_ok {ctx : Ctx A} {who : AccountId} {id : CallId} {payer : AccountId}
    {w w' : World (State A)} {u : Unit} : (refund ctx who id payer).run w = .ok (u, w') ↔
      ∃ c t d rest m, Refunds ctx who id payer w w' c t d rest m := by
  unfold refund
  simp only [bind_ok_iff, load_ok, view_ok_iff, require_ok_iff, expect_ok_iff, dueOf_eq, payBack_ok,
    storeRoom_ok, bne_iff_ne]
  constructor
  · rintro ⟨_, _, ⟨c, h1, rfl, rfl⟩, _, _, ⟨rfl, rfl⟩, _, _, ⟨h2, rfl⟩, ⟨t, d, q⟩, _, ⟨h3, rfl⟩, _, m, h4,
      _, _, ⟨h5, rfl⟩, h6, h7⟩
    exact ⟨c, t, d, q, _, h1, h2, h3, h4, h5, h6, h7⟩
  · rintro ⟨c, t, d, q, m, h1, h2, h3, h4, h5, h6, h7⟩
    exact ⟨_, w, ⟨c, h1, rfl, rfl⟩, w, w, ⟨rfl, rfl⟩, (), w, ⟨h2, rfl⟩, (t, d, q), w, ⟨h3, rfl⟩, (), m, h4,
      (), m, ⟨h5, rfl⟩, h6, h7⟩

theorem refund_within (ctx : Ctx A) (who : AccountId) (id : CallId) (payer : AccountId) :
    (refund ctx who id payer).Within Game.custodyEffects :=
  .bind (load_within _) fun _ => .bind .view fun _ => .bind (.require _ _) fun _ =>
    .bind (.expect _ _) fun _ => .bind (payBack_within ..) fun _ => .bind (.require _ _) fun _ =>
      storeRoom_within rfl ..

end Iroha.Isi.KaigiSession
