import Iroha.Isi.SorafsMarket.Book.Cancel

/-! # SoraFS orderbook: the deterministic matching plan -/

namespace Iroha.Isi.SorafsMarket.Book

/-- `load_active_orders`: every stored order decodes; active ones have distinct sequences. -/
def loadActive (s : State) : List (Nat × Rec) → Option (List Rec)
  | [] => some []
  | (id, _) :: t => do
    let r ← s.order id
    let rest ← loadActive s t
    if r.active then do
      chk (!rest.any (·.seq == r.seq))
      some (r :: rest)
    else some rest

def State.loaded (s : State) : Option (List Rec) := do
  let l ← loadActive s s.orders
  chk (l.length ≤ 4096)
  some (l.mergeSort (fun x y => decide (x.req.id ≤ y.req.id)))

/-- `validate_active_order_bindings` for one order. -/
def State.backed (s : State) (l : Ledger) (r : Rec) : Bool :=
  match r.req.side with
  | .bid => r.bid.any (fun bd => decide (r.req.expiry * 1000 ≤ u64Max) &&
      (s.bound l bd r.req.owner (r.req.expiry * 1000) false).isSome)
  | .ask => r.provider.any (fun p => s.eligible p r.req.owner)

/-- Price-time order of bids. -/
def bidBefore (x y : Rec) : Bool :=
  decide (y.req.price < x.req.price) || x.req.price == y.req.price &&
    (decide (x.seq < y.seq) || x.seq == y.seq && decide (x.req.id ≤ y.req.id))

/-- Price-time order of asks. -/
def askBefore (x y : Rec) : Bool :=
  decide (x.req.price < y.req.price) || x.req.price == y.req.price &&
    (decide (x.seq < y.seq) || x.seq == y.seq && decide (x.req.id ≤ y.req.id))

def side (os : List Rec) (now : Nat) (t : Tier) (sd : Side) : List Rec :=
  os.filter (fun r => r.req.tier == t && decide (now < r.req.expiry) && r.remaining != 0 &&
    r.req.side == sd)

def pick (first : Rec) (alt : Option Rec) : List Rec → Option (Rec × Rec)
  | [] => none
  | b :: bs =>
    if b.req.price < first.req.price then none
    else if b.req.owner = first.req.owner then
      match alt with
      | none => pick first alt bs
      | some a => if a.req.price ≤ b.req.price then some (b, a) else pick first alt bs
    else some (b, first)

def bestIn (os : List Rec) (now : Nat) (t : Tier) : Option (Rec × Rec) :=
  let bids := (side os now t .bid).mergeSort bidBefore
  match (side os now t .ask).mergeSort askBefore with
  | [] => none
  | a :: rest => pick a (rest.find? (fun r => r.req.owner != a.req.owner)) bids

/-- `best_crossing_pair`: hot, then warm, then archive. -/
def best (os : List Rec) (now : Nat) : Option (Rec × Rec) :=
  (bestIn os now .hot).orElse fun _ => (bestIn os now .warm).orElse fun _ => bestIn os now .archive

structure Fill where
  trade : Trade
  channel : Channel
  bid : Nat
  ask : Nat
  amount : Nat
  deriving DecidableEq, Repr

structure Plan where
  orders : List Rec
  status : Status
  fills : List Fill
  reserved : Table Nat Nat
  deriving DecidableEq

/-- `transition_filled_order`: the order keeps its request and loses the filled quantity. -/
def Rec.fill (r : Rec) (gib now : Nat) : Rec :=
  { r with remaining := r.remaining - gib, updated := now,
           status := if r.remaining - gib == 0 then .filled else .partial_ }

def Status.fill (c : Status) (r : Rec) (gib : Nat) : Option Status := do
  let c ← c.leave r.status
  if r.remaining - gib == 0 then (addMax u64Max c.filled 1).map (fun n => { c with filled := n })
  else (addMax u64Max c.partial_ 1).map (fun n => { c with partial_ := n })

/-- Counters of one new trade and channel. -/
def Status.trade (c : Status) : Option Status := do
  let q ← addMax u64Max c.nextTrade 1
  let t ← addMax u64Max c.trades 1
  let n ← addMax u64Max c.channels 1
  let o ← addMax u64Max c.openChannels 1
  chk (o ≤ 4096)
  some { c with nextTrade := q, trades := t, channels := n, openChannels := o }

def replaceRec (os : List Rec) (n : Rec) : List Rec :=
  os.map (fun r => if r.req.id = n.req.id then n else r)

/-- The order as the matcher sees it: with its remaining quantity. -/
def Rec.live (r : Rec) : Order := { r.req with remaining := r.remaining }

/-- `match_orders_v1`: exact price, quantity and fees of one crossing pair. -/
def matchOrders (o : Opaque) (bid ask : Rec) (now seq revision : Nat) : Option Trade := do
  let bidMaker := decide (bid.seq < ask.seq)
  let mk := if bidMaker then bid else ask
  let tk := if bidMaker then ask else bid
  chk (bid.live.valid o && ask.live.valid o)
  chk (decide (now ≤ bid.req.expiry) && decide (now ≤ ask.req.expiry) && now != 0)
  chk (bid.req.id != ask.req.id && bid.req.owner != ask.req.owner)
  chk (bid.req.tier == ask.req.tier && decide (ask.req.price ≤ bid.req.price))
  let gib := min bid.remaining ask.remaining
  let gross ← xmul mk.req.price gib
  let mf ← xratio gross mk.req.makerFee 10000
  let tf ← xratio gross tk.req.takerFee 10000
  let id := o.tradeId seq mk.live tk.live now
  chk (id != 0)
  some ⟨id, mk.req.id, tk.req.id, mk.req.price, gib, mf, tf, now, seq,
    o.channelId id mk.req.id tk.req.id now, revision⟩

/-- The settlement channel of one trade. -/
def channelOf (bid ask : Rec) (pid : Nat) (p : PolicyRec) (t : Trade) (xor fee now : Nat) : Channel :=
  let exp := min bid.req.expiry ask.req.expiry
  ⟨t.channel, t.id, bid.req.owner, ask.req.owner, pid, p.policy.settler, t.gib * gibBytes,
    t.gib * gibBytes, xor, xor, fee, fee, .open_, now, exp, now⟩

/-- One planned fill, or any refusal of the matcher. -/
def fillOne (b : Block) (s : State) (p : PolicyRec) (rev : Nat) (bid ask : Rec) (st : Plan) :
    Option Plan := do
  let t ← matchOrders s.op bid ask b.now st.status.nextTrade rev
  chk (s.trades.get t.id).isNone
  chk (s.channels.get t.channel).isNone
  let pid ← ask.provider
  chk (s.eligible pid ask.req.owner)
  chk (t.gib * gibBytes ≤ u64Max)
  let xor ← t.escrow
  let fee ← t.fee
  let exp ← addMax u64Max (min bid.req.expiry ask.req.expiry * 1000) 0
  chk (b.nowMs < exp)
  let next ← checkedAdd ((st.reserved.get (s.op.orderEscrow bid.req.id)).getD 0) xor
  let parent ← s.locks.get (s.op.orderEscrow bid.req.id)
  chk (next ≤ parent.remaining)
  let c1 ← st.status.fill bid t.gib
  let c2 ← c1.fill ask t.gib
  let c3 ← c2.trade
  some { orders := replaceRec (replaceRec st.orders (bid.fill t.gib b.now)) (ask.fill t.gib b.now)
         status := c3
         fills := st.fills ++ [⟨t, channelOf bid ask pid p t xor fee b.now, bid.req.id, ask.req.id,
           xor⟩]
         reserved := st.reserved.put (s.op.orderEscrow bid.req.id) next }

/-- Up to `n` fills; the flag reports that the scan found no further crossing pair. -/
def planFills (b : Block) (s : State) (p : PolicyRec) (rev : Nat) :
    Nat → Plan → Option (Plan × Bool)
  | 0, st => some (st, false)
  | n + 1, st =>
    match best st.orders b.now with
    | none => some (st, true)
    | some (bid, ask) => do
      let st' ← fillOne b s p rev bid ask st
      planFills b s p rev n st'

/-! ## Fills never exceed size -/

theorem matchOrders_gib {o bid ask now seq rev t} (h : matchOrders o bid ask now seq rev = some t) :
    t.gib = min bid.remaining ask.remaining ∧ ask.req.price ≤ bid.req.price ∧
    bid.req.owner ≠ ask.req.owner := by
  simp only [matchOrders, Option.bind_eq_bind, Option.bind_eq_some_iff, chk_some,
    Option.some.injEq, Bool.and_eq_true, decide_eq_true_eq, bne_iff_ne, ne_eq] at h
  obtain ⟨_, _, _, _, _, ⟨_, ho⟩, _, ⟨_, hp⟩, _, _, _, _, _, _, _, _, rfl⟩ := h
  exact ⟨rfl, hp, ho⟩

/-- A fill takes exactly the traded quantity from both sides and never more than either has. -/
theorem fill_exact {o bid ask now seq rev t} (h : matchOrders o bid ask now seq rev = some t)
    (n : Nat) : (bid.fill t.gib n).remaining + t.gib = bid.remaining ∧
      (ask.fill t.gib n).remaining + t.gib = ask.remaining := by
  obtain ⟨hg, _, _⟩ := matchOrders_gib h
  constructor <;> simp only [Rec.fill] <;> omega

/-- Every order of the plan is an earlier order with the same request and at most its remainder. -/
def Shrinks (os os' : List Rec) : Prop :=
  ∀ r ∈ os', ∃ r0 ∈ os, r.req = r0.req ∧ r.remaining ≤ r0.remaining ∧ r.seq = r0.seq

theorem Shrinks.refl (os) : Shrinks os os := fun r h => ⟨r, h, rfl, Nat.le_refl _, rfl⟩

theorem Shrinks.trans {a b c} (h1 : Shrinks a b) (h2 : Shrinks b c) : Shrinks a c := by
  intro r hr
  obtain ⟨r1, h, e1, l1, s1⟩ := h2 r hr
  obtain ⟨r0, h', e0, l0, s0⟩ := h1 r1 h
  exact ⟨r0, h', e1.trans e0, Nat.le_trans l1 l0, s1.trans s0⟩

theorem Shrinks.replace {os : List Rec} {r : Rec} (hr : r ∈ os) (g n : Nat) :
    Shrinks os (replaceRec os (r.fill g n)) := by
  intro x hx
  simp only [replaceRec, List.mem_map] at hx
  obtain ⟨y, hy, rfl⟩ := hx
  split
  · exact ⟨r, hr, rfl, Nat.sub_le _ _, rfl⟩
  · exact ⟨y, hy, rfl, Nat.le_refl _, rfl⟩

end Iroha.Isi.SorafsMarket.Book
