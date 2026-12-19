import Iroha.Isi.SorafsMarket.Book.Maintain

/-! # SoraFS orderbook: settlement receipts -/

namespace Iroha.Isi.SorafsMarket.Book

structure ReceiptArgs where
  receipt : Receipt
  digest : Nat

/-- `SettlementReceiptV1::validate`. -/
def Receipt.valid (r : Receipt) : Bool :=
  r.id != 0 && r.channel != 0 && r.trade != 0 && decide (r.start < r.stop) &&
  r.bytes == r.stop - r.start && r.debit != 0 && r.credit + r.fee == r.debit && r.issued != 0

/-- Clock skew or age. -/
def Receipt.timely (r : Receipt) (p : Policy) (now : Nat) : Bool :=
  if now < r.issued then decide (r.issued - now ≤ p.maxSkew) else decide (now - r.issued ≤ p.maxAge)

/-- `deterministic_settlement_split_v1`. -/
def Receipt.split (r : Receipt) (c : Channel) : Option (Nat × Nat × Nat) := do
  let d ← xratio c.xor r.bytes c.remaining
  let f ← xratio c.fee r.bytes c.remaining
  let k ← xsub d f
  some (d, k, f)

/-- Everything checked against the channel. -/
def Receipt.admitted (r : Receipt) (s : State) (p : PolicyRec) (now : Nat) : Option Channel := do
  let c ← s.channel r.channel
  chk (c.status == .open_)
  chk (r.trade == c.trade)
  chk (decide (now < c.expires) && decide (r.issued < c.expires))
  chk (s.op.receiptSigned c.seller r)
  chk (r.bytes ≤ p.policy.maxBytes)
  chk (r.timely p.policy now)
  chk (s.receipts.get r.id).isNone
  chk (decide (r.stop ≤ c.total) && decide (r.bytes ≤ c.remaining))
  chk (r.split c == some (r.debit, r.credit, r.fee))
  some c

def State.indexOf (s : State) (r : Receipt) : Option Index :=
  match s.indexes.get r.channel with
  | none => some ⟨r.channel, r.trade, []⟩
  | some i => if i.valid r.channel then some i else none

def Receipt.range (r : Receipt) : Range := ⟨r.id, r.start, r.stop, r.issued⟩

def rangeLe (a b : Range) : Bool :=
  decide (a.start < b.start) || a.start == b.start && (decide (a.stop < b.stop) ||
    a.stop == b.stop && decide (a.receipt ≤ b.receipt))

def insertRange (a : Range) : List Range → List Range
  | [] => [a]
  | b :: t => if rangeLe a b then a :: b :: t else b :: insertRange a t

def Receipt.indexed (r : Receipt) (s : State) (p : PolicyRec) : Option Index := do
  let i ← s.indexOf r
  chk (i.trade == r.trade)
  chk (i.ranges.length < p.policy.maxReceipts)
  chk (i.ranges.all (fun x => !(decide (r.start < x.stop) && decide (x.start < r.stop))))
  chk ({ i with ranges := insertRange r.range i.ranges : Index }.valid r.channel)
  some { i with ranges := insertRange r.range i.ranges }

/-- Channel after the receipt. -/
def Receipt.channelAfter (r : Receipt) (c : Channel) (now : Nat) : Option Channel := do
  let n ← subNat c.remaining r.bytes
  let x ← xsub c.xor r.debit
  let f ← xsub c.fee r.fee
  chk (n != 0 || (x == 0 && f == 0))
  some { c with
    remaining := n
    xor := x
    fee := f
    updated := now
    status := if n = 0 then .closed else c.status }

def Status.closing (c : Status) (done : Bool) : Option Nat :=
  if done then subNat c.openChannels 1 else some c.openChannels

def Status.receive (c : Status) (done : Bool) (now : Nat) : Option Status := do
  let n ← addMax u64Max c.receipts 1
  let k ← c.closing done
  some { c with receipts := n, openChannels := k, updated := now }

/-- The lock is the authoritative custody of the channel. -/
def Lock.backs (k : Lock) (r : Receipt) (s : State) (c c' : Channel) : Bool :=
  k.asset == s.feeAsset && decide (c.expires * 1000 ≤ u64Max) && k.id == s.op.channelEscrow c.id &&
  k.amount == c.xor0 && k.expires == some (c.expires * 1000) && k.buyer == some c.seller &&
  k.seller == c.buyer && k.release == some c.settler && k.remaining == c'.xor + r.debit &&
  s.bindingOk c.provider c.seller

/-- `settle_orderbook_asset_lock` before the batch. -/
def Lock.settles (k : Lock) (b : Block) (r : Receipt) (s : State) (l : Ledger) (c : Channel) :
    Bool :=
  r.credit + r.fee != 0 && s.channelMarks.contains k.id && k.closed.isNone && k.status == .locked &&
  k.custody == s.op.custody k.id k.asset && k.custody != k.seller && k.custody != c.seller &&
  k.custody != s.treasury && k.expires.all (fun e => decide (b.nowMs < e)) && l.account c.seller &&
  l.account s.treasury && (l.spec k.asset).any (fun sp => sp.admits k.amount &&
    sp.admits k.remaining && sp.admits r.credit && sp.admits r.fee && sp.admits (r.credit + r.fee)) &&
  k.amount != 0 && k.remaining != 0 && decide (k.remaining ≤ k.amount) &&
  decide (r.credit + r.fee ≤ k.remaining) && l.amount k.key == k.remaining

/-- Destinations in account order; equal destinations merge and zero legs vanish. -/
def Receipt.legs (r : Receipt) (seller treasury : AccountId) : List (AccountId × Nat) :=
  (if seller = treasury then [(seller, r.credit + r.fee)]
   else if seller.id ≤ treasury.id then [(seller, r.credit), (treasury, r.fee)]
   else [(treasury, r.fee), (seller, r.credit)]).filter (·.2 != 0)

def payLegs (K : Kernel) (k : Lock) : List (AccountId × Nat) → Prog State Unit
  | [] => pure ()
  | x :: t => do pay K (.escrow k.id) k.key (holding k.asset x.1) x.2; payLegs K k t

def Lock.draw (k : Lock) (b : Block) (q : Nat) : Lock :=
  { k with
    remaining := k.remaining - q
    status := if k.remaining - q = 0 then .drawn else k.status
    closed := if k.remaining - q = 0 then some b.nowMs else k.closed }

def Receipt.record (r : Receipt) (p : PolicyRec) (now : Nat) (a : AccountId) : ReceiptRec :=
  ⟨r, p.digest, now, a⟩

def Receipt.state (r : Receipt) (b : Block) (a : AccountId) (p : PolicyRec) (i : Index)
    (c : Channel) (st : Status) (k : Lock) (s : State) : State :=
  { s with
    locks := s.locks.put k.id (k.draw b (r.credit + r.fee))
    channelMarks := if k.remaining - (r.credit + r.fee) = 0 then
      s.channelMarks.filter (· != k.id) else s.channelMarks
    indexes := s.indexes.put r.channel i
    receipts := s.receipts.put r.id (r.record p b.now a)
    channels := s.channels.put r.channel c
    status := some st }

def Receipt.exec (K : Kernel) (b : Block) (a : AccountId) (x : ReceiptArgs) : Prog State Unit := do
  require x.receipt.valid .malformed
  let w ← view
  let p ← expect (active b w.fam x.digest) .policy
  let c ← expect (x.receipt.admitted w.fam p b.now) .policy
  let i ← expect (x.receipt.indexed w.fam p) .policy
  let st ← expect (w.fam.live b.now) .malformed
  let c' ← expect (x.receipt.channelAfter c b.now) .malformed
  let st' ← expect (st.receive (c'.remaining == 0) b.now) .malformed
  let k ← expect (w.fam.locks.get (w.fam.op.channelEscrow x.receipt.channel)) .notFound
  require (k.backs x.receipt w.fam c c') .policy
  require (k.settles b x.receipt w.fam w.ledger c) .policy
  payLegs K k (x.receipt.legs c.seller w.fam.treasury)
  let s ← expect ((x.receipt.state b a p i c' st' k w.fam).emit b
    { event .receipt st'.revision a with
      trade := some x.receipt.trade, channel := some x.receipt.channel
      receipt := some x.receipt.id, provider := some c.provider }) .policy
  setFam s

theorem payLegs_within {K k} : ∀ {ls}, (payLegs K k ls).Within Effects.transfers
  | [] => Prog.Within.pure _
  | _ :: _ => Prog.Within.bind (pay_within rfl _ _ _ _ _) (fun _ => payLegs_within)

theorem Receipt.ok_iff (K b a x w w') : (Receipt.exec K b a x).run w = .ok ((), w') ↔
    x.receipt.valid = true ∧ ∃ p, active b w.fam x.digest = some p ∧
    ∃ c, x.receipt.admitted w.fam p b.now = some c ∧ ∃ i, x.receipt.indexed w.fam p = some i ∧
    ∃ st, w.fam.live b.now = some st ∧ ∃ c', x.receipt.channelAfter c b.now = some c' ∧
    ∃ st', st.receive (c'.remaining == 0) b.now = some st' ∧
    ∃ k, w.fam.locks.get (w.fam.op.channelEscrow x.receipt.channel) = some k ∧
    k.backs x.receipt w.fam c c' = true ∧ k.settles b x.receipt w.fam w.ledger c = true ∧
    ∃ m, (payLegs K k (x.receipt.legs c.seller w.fam.treasury)).run w = .ok ((), m) ∧
    ∃ s, (x.receipt.state b a p i c' st' k w.fam).emit b
      { event .receipt st'.revision a with
        trade := some x.receipt.trade, channel := some x.receipt.channel
        receipt := some x.receipt.id, provider := some c.provider } = some s ∧
      w' = { m with fam := s } := by
  isi_ok [Receipt.exec, exists_unit]

theorem Receipt.within (K b a x) : (Receipt.exec K b a x).Within Effects.transfers := by
  unfold Receipt.exec; effects [payLegs_within]

theorem Receipt.conserves {K b a x w w'} (h : (Receipt.exec K b a x).run w = .ok ((), w')) :
    w'.ledger.supply = w.ledger.supply := (Receipt.within K b a x).supply_eq rfl rfl rfl h

theorem admitted_spec {r : Receipt} {s p now c} (h : r.admitted s p now = some c) :
    s.channel r.channel = some c ∧ c.status = .open_ ∧ r.trade = c.trade ∧ now < c.expires ∧
    s.op.receiptSigned c.seller r = true ∧ r.bytes ≤ p.policy.maxBytes ∧
    s.receipts.get r.id = none ∧ r.stop ≤ c.total ∧ r.bytes ≤ c.remaining ∧
    r.split c = some (r.debit, r.credit, r.fee) := by
  simp only [Receipt.admitted, Option.bind_eq_bind, Option.bind_eq_some_iff, chk_some,
    Option.some.injEq, beq_iff_eq, Option.isNone_iff_eq_none, Bool.and_eq_true,
    decide_eq_true_eq] at h
  obtain ⟨c, hc, _, h1, _, h2, _, h3, _, h4, _, h5, _, _, _, h6, _, h7, _, h8, rfl⟩ := h
  exact ⟨hc, h1, h2, h3.1, h4, h5, h6, h7.1, h7.2, h8⟩

theorem channelAfter_spec {r : Receipt} {c c' : Channel} {now}
    (h : r.channelAfter c now = some c') :
    c'.remaining + r.bytes = c.remaining ∧ c'.xor + r.debit = c.xor ∧ c'.fee + r.fee = c.fee ∧
    (c'.remaining = 0 → c'.xor = 0 ∧ c'.fee = 0 ∧ c'.status = .closed) ∧ c'.id = c.id := by
  simp only [Receipt.channelAfter, Option.bind_eq_bind, Option.bind_eq_some_iff, chk_some,
    Option.some.injEq, subNat_some, xsub_some, Bool.or_eq_true, bne_iff_ne, Bool.and_eq_true,
    beq_iff_eq] at h
  obtain ⟨n, ⟨h1, rfl⟩, x, ⟨h2, _, _, rfl⟩, f, ⟨h3, _, _, rfl⟩, _, h4, rfl⟩ := h
  refine ⟨Nat.sub_add_cancel h1, Nat.sub_add_cancel h2, Nat.sub_add_cancel h3, fun e => ?_, rfl⟩
  have e' : c.remaining - r.bytes = 0 := e
  rcases h4 with h4 | h4
  · exact absurd e' h4
  · exact ⟨h4.1, h4.2, if_pos e'⟩

/-- Anyone may relay a receipt, but only the channel provider's signature releases custody, and only
on the authority fixed when the channel opened. -/
theorem Receipt.authority {K b a x w w'} (h : (Receipt.exec K b a x).run w = .ok ((), w')) :
    ∃ c k, w.fam.channel x.receipt.channel = some c ∧
      w.fam.op.receiptSigned c.seller x.receipt = true ∧
      w.fam.locks.get (w.fam.op.channelEscrow x.receipt.channel) = some k ∧
      k.release = some c.settler ∧ k.buyer = some c.seller ∧ k.seller = c.buyer := by
  obtain ⟨_, p, _, c, hc, _, _, _, _, c', _, _, _, k, hk, hb, _⟩ := (Receipt.ok_iff ..).1 h
  have hs := admitted_spec hc
  simp only [Lock.backs, Bool.and_eq_true, beq_iff_eq] at hb
  exact ⟨c, k, hs.1, hs.2.2.2.2.1, hk, hb.1.1.2, hb.1.1.1.1.2, hb.1.1.1.2⟩

/-- What one receipt leaves behind. -/
theorem Receipt.post {K b a x w w'} (h : (Receipt.exec K b a x).run w = .ok ((), w')) :
    ∃ p i c c' st' k v hd, x.receipt.admitted w.fam p b.now = some c ∧
      x.receipt.channelAfter c b.now = some c' ∧
      w.fam.locks.get (w.fam.op.channelEscrow x.receipt.channel) = some k ∧
      k.backs x.receipt w.fam c c' = true ∧ k.settles b x.receipt w.fam w.ledger c = true ∧
      w'.fam = { x.receipt.state b a p i c' st' k w.fam with events := v, head := hd } := by
  obtain ⟨_, p, _, c, hc, i, _, _, _, c', hc', st', _, k, hk, hb, ht, m, _, s, hs, rfl⟩ :=
    (Receipt.ok_iff ..).1 h
  obtain ⟨n, hd, rfl, _⟩ := emit_spec hs
  exact ⟨p, i, c, c', st', k, _, _, hc, hc', hk, hb, ht, rfl⟩

/-- A receipt settles exactly once, inside the channel lifetime and the remaining bytes. -/
theorem Receipt.once {K b a x w w'} (h : (Receipt.exec K b a x).run w = .ok ((), w')) :
    w.fam.receipts.get x.receipt.id = none ∧ (w'.fam.receipts.get x.receipt.id).isSome = true ∧
    ∃ c, w.fam.channel x.receipt.channel = some c ∧ c.status = .open_ ∧ b.now < c.expires ∧
      x.receipt.bytes ≤ c.remaining ∧ x.receipt.stop ≤ c.total := by
  obtain ⟨p, i, c, c', st', k, v, hd, hc, _, _, _, _, e⟩ := Receipt.post h
  have hs := admitted_spec hc
  refine ⟨hs.2.2.2.2.2.2.1, ?_, c, hs.1, hs.2.1, hs.2.2.2.1, hs.2.2.2.2.2.2.2.2.1,
    hs.2.2.2.2.2.2.2.1⟩
  rw [e]; simp [Receipt.state]

/-- The channel pays exactly the proportional debit, splits it between provider and treasury, and the
last byte releases the last unit. -/
theorem Receipt.exact {K b a x w w'} (h : (Receipt.exec K b a x).run w = .ok ((), w')) :
    ∃ c c', w.fam.channel x.receipt.channel = some c ∧
      w'.fam.channels.get x.receipt.channel = some c' ∧
      c'.remaining + x.receipt.bytes = c.remaining ∧
      c'.xor + (x.receipt.credit + x.receipt.fee) = c.xor ∧ c'.fee + x.receipt.fee = c.fee ∧
      (c'.remaining = 0 → c'.xor = 0 ∧ c'.status = .closed) := by
  obtain ⟨hv, _⟩ := (Receipt.ok_iff ..).1 h
  obtain ⟨p, i, c, c', st', k, v, hd, hc, hc', _, _, _, e⟩ := Receipt.post h
  have hs := admitted_spec hc
  obtain ⟨h1, h2, h3, h4, _⟩ := channelAfter_spec hc'
  simp only [Receipt.valid, Bool.and_eq_true, beq_iff_eq] at hv
  have hd : x.receipt.credit + x.receipt.fee = x.receipt.debit := hv.1.2
  refine ⟨c, c', hs.1, ?_, h1, by omega, h3, fun z => ⟨(h4 z).1, (h4 z).2.2⟩⟩
  rw [e]; simp [Receipt.state]

/-- The lock stays the exact counterpart of the channel. -/
theorem Receipt.lock {K b a x w w'} (h : (Receipt.exec K b a x).run w = .ok ((), w')) :
    ∃ c' k, w'.fam.channels.get x.receipt.channel = some c' ∧
      w'.fam.locks.get (w.fam.op.channelEscrow x.receipt.channel) = some k ∧
      k.remaining = c'.xor := by
  obtain ⟨hv, _⟩ := (Receipt.ok_iff ..).1 h
  obtain ⟨p, i, c, c', st', k, v, hd, hc, hc', hk, hb, _, e⟩ := Receipt.post h
  have hs := admitted_spec hc
  simp only [Receipt.valid, Bool.and_eq_true, beq_iff_eq] at hv
  have hd : x.receipt.credit + x.receipt.fee = x.receipt.debit := hv.1.2
  simp only [Lock.backs, Bool.and_eq_true, beq_iff_eq] at hb
  have hid : k.id = w.fam.op.channelEscrow c.id := hb.1.1.1.1.1.1.1.2
  have hrem : k.remaining = c'.xor + x.receipt.debit := hb.1.2
  have hcid : c.id = x.receipt.channel := by
    have := hs.1
    simp only [State.channel, Option.bind_eq_bind, Option.bind_eq_some_iff, chk_some,
      Option.some.injEq] at this
    obtain ⟨c0, _, t, _, _, hv, rfl⟩ := this
    simp only [Channel.valid, Bool.and_eq_true, beq_iff_eq] at hv
    exact hv.1.1.1.1.1.1.1.1.1.1.1.1.1.1.1.1.1
  rw [hcid] at hid
  refine ⟨c', k.draw b (x.receipt.credit + x.receipt.fee), ?_, ?_, ?_⟩
  · rw [e]; simp [Receipt.state]
  · rw [e]; simp [Receipt.state, hid]
  · show k.remaining - (x.receipt.credit + x.receipt.fee) = c'.xor
    omega

isi "iroha.instruction.v1::sorafs::RecordSorafsOrderbookSettlementReceipt" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/sorafs_orderbook.rs::impl Execute for RecordSorafsOrderbookSettlementReceipt",
    "crates/iroha_core/src/smartcontracts/isi/sorafs_orderbook.rs::fn validate_receipt_index(",
    "crates/iroha_core/src/smartcontracts/isi/escrow.rs::pub(crate) fn settle_orderbook_asset_lock(",
    "crates/sorafs_manifest/src/orderbook.rs::pub fn deterministic_settlement_split_v1("]
  model := Receipt.exec
  characterization := [Receipt.ok_iff]
  effects := [Receipt.within]
  authority := [Receipt.authority]
  conservation := [Receipt.conserves]
  invariant := [Receipt.once, Receipt.exact, Receipt.lock]

end Iroha.Isi.SorafsMarket.Book
