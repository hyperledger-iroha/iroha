import Iroha.Isi.SorafsMarket.Book.PlanFacts

/-! # SoraFS orderbook: matching -/

namespace Iroha.Isi.SorafsMarket.Book

structure MatchArgs where
  fills : Nat
  digest : Nat
  revision : Nat

/-- The bid escrow and the channel escrow of one fill. -/
def Fill.parent (f : Fill) (o : Opaque) : Nat := o.orderEscrow f.bid
def Fill.child (f : Fill) (o : Opaque) : Nat := o.channelEscrow f.channel.id

def Fill.lock (f : Fill) (o : Opaque) (p : Lock) : Lock :=
  ⟨f.child o, p.seller, some f.channel.seller, p.asset, f.amount, o.custody (f.child o) p.asset,
    .locked, f.amount, some f.channel.settler, some (f.channel.expires * 1000), none⟩

/-- Static conditions of `partition_orderbook_asset_lock`. -/
def Fill.partitionOk (f : Fill) (b : Block) (s : State) (l : Ledger) (p : Lock) : Bool :=
  f.amount != 0 && f.parent s.op != f.child s.op && (s.locks.get (f.child s.op)).isNone &&
  !s.channelMarks.contains (f.child s.op) && !s.orderMarks.contains (f.child s.op) &&
  s.orderMarks.contains (f.parent s.op) && !s.channelMarks.contains (f.parent s.op) &&
  p.id == f.parent s.op && p.status == .locked && p.closed.isNone && p.remaining != 0 &&
  decide (p.remaining ≤ p.amount) && p.buyer == some p.seller && p.release == some p.seller &&
  p.custody == s.op.custody p.id p.asset && l.amount p.key == p.remaining &&
  decide (f.amount ≤ p.remaining) && decide (b.nowMs < f.channel.expires * 1000) &&
  p.expires.all (fun e => decide (f.channel.expires * 1000 ≤ e)) && l.account f.channel.seller &&
  l.account f.channel.settler && (l.spec p.asset).any (·.admits f.amount) &&
  (f.lock s.op p).custody != p.custody && (f.lock s.op p).custody != p.seller &&
  (f.lock s.op p).custody != f.channel.seller

def Fill.drawn (f : Fill) (b : Block) (p : Lock) : Lock :=
  { p with
    remaining := p.remaining - f.amount
    status := if p.remaining - f.amount = 0 then .drawn else p.status
    closed := if p.remaining - f.amount = 0 then some b.nowMs else p.closed }

/-- `partition_orderbook_asset_lock`: custody to custody. -/
def partition (K : Kernel) (b : Block) (f : Fill) : Prog State Unit := do
  let w ← view
  let p ← expect (w.fam.locks.get (f.parent w.fam.op)) .notFound
  require (f.partitionOk b w.fam w.ledger p) .policy
  ensureAccount (f.lock w.fam.op p).custody
  pay K (.escrow p.id) p.key (f.lock w.fam.op p).key f.amount
  modifyFam (fun s => { s with
    locks := (s.locks.put p.id (f.drawn b p)).put (f.child s.op) (f.lock s.op p)
    channelMarks := f.child s.op :: s.channelMarks })

/-- `validate_fill_custody`. -/
def fillsBacked (s : State) (l : Ledger) (os : List Rec) (fs : List Fill) : Bool :=
  fs.all (fun f => (s.locks.get (f.child s.op)).isNone && !s.channelMarks.contains (f.child s.op) &&
    !s.orderMarks.contains (f.child s.op) &&
    (os.find? (·.req.id == f.bid)).any (fun r => r.bid.any (fun bd =>
      (s.bound l { bd with escrow := f.parent s.op } r.req.owner (r.req.expiry * 1000) false).isSome)) &&
    (s.locks.get (f.parent s.op)).any (fun p =>
      decide (((fs.filter (·.bid == f.bid)).map (·.amount)).sum ≤ p.remaining)))

/-- Bids that the plan filled completely. -/
def filledBids (os : List Rec) (fs : List Fill) : List Rec :=
  os.filter (fun r => r.req.side == .bid && r.status == .filled &&
    fs.any (fun f => f.bid == r.req.id || f.ask == r.req.id))

def changed (os : List Rec) (fs : List Fill) : List Rec :=
  os.filter (fun r => fs.any (fun f => f.bid == r.req.id || f.ask == r.req.id))

def putAll {α : Type} (t : Table Nat α) (f : α → Nat) : List α → Table Nat α
  | [] => t
  | x :: l => putAll (t.put (f x) x) f l

def eachFill (K : Kernel) (b : Block) : List Fill → Prog State Unit
  | [] => pure ()
  | f :: t => do partition K b f; eachFill K b t

def eachFilled (K : Kernel) (b : Block) : List Rec → Prog State Unit
  | [] => pure ()
  | r :: t => do closeBid K b r .filled true; eachFilled K b t

def Plan.state (st : Plan) (c : Status) (s : State) : State :=
  { s with
    orders := putAll s.orders (·.req.id) (changed st.orders st.fills)
    trades := putAll s.trades (·.id) (st.fills.map (·.trade))
    channels := putAll s.channels (·.id) (st.fills.map (·.channel))
    status := some c }

def Plan.events (st : Plan) (rev : Nat) (a : AccountId) : List Event :=
  st.fills.map (fun f => { event .matched rev a with
    order := some f.bid, trade := some f.trade.id, channel := some f.channel.id,
    provider := some f.channel.provider })

def Plan.final (st : Plan) (rev now : Nat) (ex : Bool) : Status :=
  { st.status with revision := rev, updated := now,
                   scanned := if ex then rev else st.status.scanned }

/-- Every condition before custody moves, and the plan. -/
def MatchArgs.plan (x : MatchArgs) (b : Block) (s : State) (l : Ledger) (p : PolicyRec) :
    Option (Plan × Bool × Status × Nat) := do
  let c ← s.live b.now
  chk (x.revision == c.revision && c.scanned != x.revision)
  let rev ← addMax u64Max c.revision 1
  let os ← s.loaded
  chk (c.open_ + c.partial_ == os.length)
  chk (os.all (s.backed l))
  let r ← planFills b s p rev x.fills ⟨os, c, [], []⟩
  some (r.1, r.2, c, rev)

/-- Custody, records and events of a non-empty plan. -/
def settlePlan (K : Kernel) (b : Block) (a : AccountId) (st : Plan) (ex : Bool) (rev : Nat) :
    Prog State Unit := do
  let w ← view
  require (st.status.open_ + st.status.partial_ == (st.orders.filter Rec.active).length) .malformed
  require (fillsBacked w.fam w.ledger st.orders st.fills) .policy
  eachFill K b st.fills
  eachFilled K b (filledBids st.orders st.fills)
  let m ← view
  let s ← expect ((st.state (st.final rev b.now ex) m.fam).emits b (st.events rev a)) .policy
  setFam s

def Match.exec (K : Kernel) (b : Block) (a : AccountId) (x : MatchArgs) : Prog State Unit := do
  require (1 ≤ x.fills ∧ x.fills ≤ 64) .malformed
  let w ← view
  let p ← expect (active b w.fam x.digest) .policy
  require (a == p.policy.matcher) .unauthorized
  let r ← expect (x.plan b w.fam w.ledger p) .policy
  if r.1.fills = [] then do
    require r.2.1 .malformed
    setFam { w.fam with
      status := some { r.1.status with scanned := r.2.2.1.revision, updated := b.now } }
  else settlePlan K b a r.1 r.2.1 r.2.2.2

/-- An exhaustive scan without a crossing pair records only the scan. -/
def Match.Done (K : Kernel) (b : Block) (a : AccountId) (r : Plan × Bool × Status × Nat)
    (w w' : World State) : Prop :=
  if r.1.fills = [] then r.2.1 = true ∧ w' = { w with fam := { w.fam with
      status := some { r.1.status with scanned := r.2.2.1.revision, updated := b.now } } }
  else (settlePlan K b a r.1 r.2.1 r.2.2.2).run w = .ok ((), w')

theorem Match.ok_iff (K b a x w w') : (Match.exec K b a x).run w = .ok ((), w') ↔
    (1 ≤ x.fills ∧ x.fills ≤ 64) ∧
    ∃ p, active b w.fam x.digest = some p ∧ a = p.policy.matcher ∧
    ∃ r, x.plan b w.fam w.ledger p = some r ∧ Match.Done K b a r w w' := by
  isi_ok [Match.exec]
  refine and_congr_right fun _ => and_congr_right fun _ => exists_congr fun p =>
    and_congr_right fun _ => and_congr_right fun _ => exists_congr fun r =>
    and_congr_right fun _ => ?_
  unfold Match.Done
  by_cases h : r.1.fills = []
  · simp only [h, if_true]; isi_ok [and_self]
  · simp only [h, if_false]

theorem partition_within {K b f} : (partition K b f).Within market := by
  unfold partition ensureAccount; effects [pay_within rfl]

theorem eachFill_within {K b} : ∀ {fs}, (eachFill K b fs).Within market
  | [] => Prog.Within.pure _
  | _ :: _ => Prog.Within.bind partition_within (fun _ => eachFill_within)

theorem transfers_market {σ α : Type} {p : Prog σ α} (h : p.Within Effects.transfers) :
    p.Within market :=
  h.mono (fun _ => rfl) (fun h => by cases h) (fun e he => by cases e <;> simp_all [Effects.allows,
    Effects.transfers, market])

theorem eachFilled_within {K b} : ∀ {rs}, (eachFilled K b rs).Within market
  | [] => Prog.Within.pure _
  | _ :: _ => Prog.Within.bind (transfers_market closeBid_within) (fun _ => eachFilled_within)

theorem Match.within (K b a x) : (Match.exec K b a x).Within market := by
  unfold Match.exec settlePlan; effects [eachFill_within, eachFilled_within]

theorem Match.conserves {K b a x w w'} (h : (Match.exec K b a x).run w = .ok ((), w')) :
    w'.ledger.supply = w.ledger.supply := (Match.within K b a x).supply_eq rfl rfl rfl h

/-- Only the exact governed matcher account matches. -/
theorem Match.authority {K b a x w w'} (h : (Match.exec K b a x).run w = .ok ((), w')) :
    ∃ p, active b w.fam x.digest = some p ∧ a = p.policy.matcher := by
  obtain ⟨_, p, hp, ha, _⟩ := (Match.ok_iff ..).1 h
  exact ⟨p, hp, ha⟩

/-- Fills never exceed size: every order of the executed plan is a loaded order with the same signed
request and at most its remaining quantity. -/
theorem Match.no_overfill {K b a x w w'} (h : (Match.exec K b a x).run w = .ok ((), w')) :
    ∃ p st ex c rev os, x.plan b w.fam w.ledger p = some (st, ex, c, rev) ∧
      w.fam.loaded = some os ∧ Shrinks os st.orders := by
  obtain ⟨_, p, _, _, ⟨st, ex, c, rev⟩, hr, _⟩ := (Match.ok_iff ..).1 h
  have hr' := hr
  simp only [MatchArgs.plan, Option.bind_eq_bind, Option.bind_eq_some_iff, chk_some,
    Option.some.injEq, Prod.mk.injEq] at hr'
  obtain ⟨c0, _, _, _, rev0, _, os, hos, _, _, _, _, ⟨st0, ex0⟩, hpl, rfl, rfl, rfl, rfl⟩ := hr'
  exact ⟨p, st0, ex0, c0, rev0, os, hr, hos, planFills_shrinks hpl⟩

end Iroha.Isi.SorafsMarket.Book
