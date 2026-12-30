import Iroha.Isi.SorafsMarket.Kernel

/-!
# SoraFS orderbook: records and stored-record validation

Payload signatures, identifiers derived by hashing and account text are opaque. Prices, quantities,
fees, deadlines, counters, byte ranges and custody amounts are exact.
-/

namespace Iroha.Isi.SorafsMarket.Book

structure Policy where
  version : Nat
  revision : Nat
  predecessor : Option Nat
  market : Nat
  paused : Bool
  minGib : Nat
  maxGib : Nat
  tickMicro : Nat
  maxMaker : Nat
  maxTaker : Nat
  maxLifetime : Nat
  maxAge : Nat
  maxSkew : Nat
  maxBytes : Nat
  maxReceipts : Nat
  matcher : AccountId
  settler : AccountId
  deriving DecidableEq, Repr

def Policy.valid (p : Policy) : Bool :=
  p.version == 1 && p.revision != 0 &&
  (if p.revision == 1 then p.predecessor.isNone else p.predecessor.any (· != 0)) &&
  p.market != 0 && p.minGib != 0 && decide (p.minGib ≤ p.maxGib) && p.tickMicro != 0 &&
  decide (p.maxMaker ≤ 10000) && decide (p.maxTaker ≤ 10000) &&
  decide (1 ≤ p.maxLifetime ∧ p.maxLifetime ≤ 31536000) &&
  decide (1 ≤ p.maxAge ∧ p.maxAge ≤ 2592000) && decide (p.maxSkew ≤ 3600) &&
  decide (1 ≤ p.maxBytes ∧ p.maxBytes ≤ 1099511627776) &&
  decide (1 ≤ p.maxReceipts ∧ p.maxReceipts ≤ 8192)

structure PolicyRec where
  policy : Policy
  digest : Nat
  at_ : Nat
  by_ : AccountId
  deriving DecidableEq, Repr

/-- `OrderbookLedgerStatusV1`. -/
structure Status where
  open_ : Nat := 0
  partial_ : Nat := 0
  filled : Nat := 0
  cancelled : Nat := 0
  expired : Nat := 0
  revoked : Nat := 0
  trades : Nat := 0
  receipts : Nat := 0
  channels : Nat := 0
  openChannels : Nat := 0
  revision : Nat := 0
  scanned : Nat := 0
  nextOrder : Nat := 1
  nextTrade : Nat := 1
  updated : Nat
  deriving DecidableEq, Repr

def Status.valid (s : Status) : Bool :=
  s.updated != 0 && s.nextOrder != 0 && s.nextTrade != 0 && decide (s.scanned ≤ s.revision) &&
  decide (s.openChannels ≤ s.channels) && decide (s.openChannels ≤ 4096) &&
  decide (s.open_ + s.partial_ + s.filled + s.cancelled + s.expired + s.revoked ≤ u64Max)

def Status.pristine (s : Status) : Bool := s == { ({ updated := s.updated } : Status) with }

inductive Side where | bid | ask deriving DecidableEq, Repr
inductive Tier where | hot | warm | archive deriving DecidableEq, Repr

/-- `OrderRequestV1`. -/
structure Order where
  id : Nat
  owner : AccountId
  nonce : Nat
  side : Side
  tier : Tier
  provider : Option Nat
  price : Nat
  qty : Nat
  remaining : Nat
  makerFee : Nat
  takerFee : Nat
  expiry : Nat
  deriving DecidableEq, Repr

inductive OStatus where | open_ | partial_ | filled | cancelled | expired | revoked
  deriving DecidableEq, Repr

structure Binding where
  escrow : Nat
  asset : AssetDefId
  locked : Nat
  deriving DecidableEq, Repr

/-- `OrderCancelV1`, its admission time and policy. -/
structure Cancel where
  order : Nat
  nonce : Nat
  at_ : Nat
  policy : Nat
  deriving DecidableEq, Repr

structure Rec where
  req : Order
  policy : Nat
  at_ : Nat
  seq : Nat
  remaining : Nat
  bid : Option Binding
  provider : Option Nat
  status : OStatus
  updated : Nat
  cancel : Option Cancel
  deriving DecidableEq, Repr

def Rec.active (r : Rec) : Bool := r.status == .open_ || r.status == .partial_

structure Trade where
  id : Nat
  maker : Nat
  taker : Nat
  price : Nat
  gib : Nat
  makerFee : Nat
  takerFee : Nat
  at_ : Nat
  seq : Nat
  channel : Nat
  revision : Nat
  deriving DecidableEq, Repr

inductive ChStatus where | open_ | closed | expired deriving DecidableEq, Repr

structure Channel where
  id : Nat
  trade : Nat
  buyer : AccountId
  seller : AccountId
  provider : Nat
  settler : AccountId
  total : Nat
  remaining : Nat
  xor0 : Nat
  xor : Nat
  fee0 : Nat
  fee : Nat
  status : ChStatus
  opened : Nat
  expires : Nat
  updated : Nat
  deriving DecidableEq, Repr

structure Range where
  receipt : Nat
  start : Nat
  stop : Nat
  issued : Nat
  deriving DecidableEq, Repr

structure Index where
  channel : Nat
  trade : Nat
  ranges : List Range
  deriving DecidableEq, Repr

/-- `SettlementReceiptV1`. -/
structure Receipt where
  id : Nat
  channel : Nat
  trade : Nat
  start : Nat
  stop : Nat
  bytes : Nat
  debit : Nat
  credit : Nat
  fee : Nat
  issued : Nat
  deriving DecidableEq, Repr

structure ReceiptRec where
  receipt : Receipt
  policy : Nat
  at_ : Nat
  by_ : AccountId
  deriving DecidableEq, Repr

inductive LStatus where | locked | drawn | cancelled | expired deriving DecidableEq, Repr

/-- Native asset lock (`AssetEscrowRecord` of kind `Lock`). -/
structure Lock where
  id : Nat
  seller : AccountId
  buyer : Option AccountId
  asset : AssetDefId
  amount : Nat
  custody : AccountId
  status : LStatus
  remaining : Nat
  release : Option AccountId
  expires : Option Nat
  closed : Option Nat
  deriving DecidableEq, Repr

def Lock.key (r : Lock) : AssetKey := ⟨r.custody, r.asset, .global⟩
def holding (d : AssetDefId) (a : AccountId) : AssetKey := ⟨a, d, .global⟩

inductive EKind where
  | policy | admitted | cancelled | matched | expired | revoked | channelExpired | receipt
  deriving DecidableEq, Repr

structure Event where
  seq : Nat
  height : Nat
  index : Nat
  kind : EKind
  order : Option Nat
  trade : Option Nat
  channel : Option Nat
  receipt : Option Nat
  provider : Option Nat
  revision : Nat
  by_ : AccountId
  atMs : Nat
  deriving DecidableEq, Repr

structure Head where
  seq : Nat
  height : Nat
  index : Nat
  deriving DecidableEq, Repr

/-- Opaque hashing and signatures. -/
structure Opaque where
  policy : Policy → Nat
  /-- `derive_orderbook_order_id_v1`. -/
  orderId : AccountId → Nat → Nat
  /-- `verify_order_request_signature_v1` by the account's single Ed25519 key. -/
  signed : Order → Bool
  /-- Cancellation signature by the owner. -/
  cancelSigned : AccountId → Nat → Nat → Bool
  /-- Receipt signature by the channel provider. -/
  receiptSigned : AccountId → Receipt → Bool
  orderEscrow : Nat → Nat
  channelEscrow : Nat → Nat
  /-- `escrow_custody_account_id`. -/
  custody : Nat → AssetDefId → AccountId
  /-- `derive_orderbook_trade_id_v1`. -/
  tradeId : Nat → Order → Order → Nat → Nat
  /-- `derive_orderbook_settlement_channel_id_v1`. -/
  channelId : Nat → Nat → Nat → Nat → Nat

structure State where
  op : Opaque
  feeAsset : AssetDefId
  treasury : AccountId
  policy : Option PolicyRec
  status : Option Status
  orders : Table Nat Rec
  nonces : Table AccountId Nat
  trades : Table Nat Trade
  channels : Table Nat Channel
  indexes : Table Nat Index
  receipts : Table Nat ReceiptRec
  events : Table Nat Event
  head : Option Head
  locks : Table Nat Lock
  orderMarks : List Nat
  channelMarks : List Nat
  /-- `provider_owners`. -/
  owners : Table Nat AccountId
  /-- Reserve account owner, and whether the reserve stage is `Default`. -/
  reserve : Table Nat (AccountId × Bool)

/-- Fee rate bound. -/
def bpsOk (n : Nat) : Bool := decide (n ≤ 10000)

/-- `OrderRequestV1::validate`. -/
def Order.valid (o : Opaque) (r : Order) : Bool :=
  r.id != 0 && r.nonce != 0 && r.id == o.orderId r.owner r.nonce &&
  (match r.side, r.provider with
   | .bid, none => true
   | .ask, some p => p != 0
   | _, _ => false) &&
  r.price != 0 && r.qty != 0 && r.remaining != 0 && decide (r.remaining ≤ r.qty) && r.expiry != 0 &&
  bpsOk r.makerFee && bpsOk r.takerFee

/-- `read_order` consistency. -/
def Rec.valid (o : Opaque) (r : Rec) (id : Nat) : Bool :=
  r.req.id == id && id != 0 && r.policy != 0 && r.at_ != 0 && r.seq != 0 &&
  decide (r.at_ ≤ r.updated) && r.req.valid o && o.signed r.req && decide (r.at_ < r.req.expiry) &&
  (match r.req.side, r.bid, r.provider with
   | .bid, some b, none => b.escrow == o.orderEscrow id && b.locked != 0
   | .ask, none, some p => r.req.provider == some p
   | _, _, _ => false) &&
  (match r.status with
   | .open_ => r.cancel.isNone && r.remaining == r.req.qty
   | .partial_ => r.cancel.isNone && decide (0 < r.remaining ∧ r.remaining < r.req.qty)
   | .filled => r.cancel.isNone && r.remaining == 0
   | .cancelled => decide (0 < r.remaining ∧ r.remaining ≤ r.req.qty) && r.cancel.isSome
   | .expired => r.cancel.isNone && decide (0 < r.remaining ∧ r.remaining ≤ r.req.qty) &&
     decide (r.req.expiry ≤ r.updated)
   | .revoked => r.cancel.isNone && r.req.side == .ask &&
     decide (0 < r.remaining ∧ r.remaining ≤ r.req.qty)) &&
  r.cancel.all (fun c => c.order == id && decide (r.req.nonce < c.nonce) && decide (r.at_ ≤ c.at_) &&
    c.policy != 0 && o.cancelSigned r.req.owner c.order c.nonce)

def State.order (s : State) (id : Nat) : Option Rec := do
  let r ← s.orders.get id
  chk (r.valid s.op id)
  some r

def gibBytes : Nat := 1073741824

/-- `trade_escrow_requirement_v1` and `trade_fee_requirement_v1`. -/
def Trade.escrow (t : Trade) : Option Nat := do
  let g ← xmul t.price t.gib
  let a ← xadd g t.makerFee
  xadd a t.takerFee

def Trade.fee (t : Trade) : Option Nat := xadd t.makerFee t.takerFee

/-- `read_channel` consistency. -/
def Channel.valid (c : Channel) (id : Nat) (t : Trade) : Bool :=
  c.id == id && id != 0 && c.trade == t.id && t.channel == id && c.total != 0 &&
  decide (c.remaining ≤ c.total) && c.xor0 != 0 && decide (c.xor ≤ c.xor0) &&
  decide (c.fee0 ≤ c.xor0) && decide (c.fee ≤ c.fee0) && decide (c.fee ≤ c.xor) && c.opened != 0 &&
  decide (c.opened < c.expires) && decide (c.opened ≤ c.updated) &&
  (match c.status with
   | .open_ => c.remaining != 0 && c.xor != 0
   | .closed => c.remaining == 0 && c.xor == 0 && c.fee == 0
   | .expired => c.remaining != 0 && c.xor == 0 && c.fee == 0) &&
  c.total == t.gib * gibBytes && some c.xor0 == t.escrow && some c.fee0 == t.fee

def State.channel (s : State) (id : Nat) : Option Channel := do
  let c ← s.channels.get id
  let t ← s.trades.get c.trade
  chk (c.valid id t)
  some c

/-- `validate_receipt_index`. -/
def rangesOk : List Range → Bool
  | [] => true
  | [a] => a.receipt != 0 && decide (a.start < a.stop) && a.issued != 0
  | a :: b :: t => a.receipt != 0 && decide (a.start < a.stop) && a.issued != 0 &&
    decide (a.stop ≤ b.start) && rangesOk (b :: t)

def Index.valid (i : Index) (ch : Nat) : Bool :=
  i.channel == ch && ch != 0 && i.trade != 0 && !i.ranges.isEmpty &&
  decide (i.ranges.length ≤ 8192) && rangesOk i.ranges && decide (i.ranges.map (·.receipt)).Nodup

end Iroha.Isi.SorafsMarket.Book
