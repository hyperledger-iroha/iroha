import Iroha.Isi.Custody.VpnQuote

/-! Relay receipt, prepaid voucher, checked tariff and settlement deadlines.
Amounts are core quantity units. Tariff components round up independently to nine decimal places. -/
namespace Iroha.Isi.Custody.Vpn

structure Voucher where
  session : Nat
  quoteId : Nat
  relay : Nat
  sequence : UInt64
  ingress : UInt64
  egress : UInt64
  activeMs : UInt64
  issued : UInt64
  key : Nat
  signature : Nat
  deriving DecidableEq, Inhabited

structure Receipt where
  session : Nat
  quoteId : Nat
  payment : Nat
  account : Nat
  relay : Nat
  ingress : UInt64
  egress : UInt64
  cover : UInt64
  uptime : UInt32
  started : UInt64
  ended : UInt64
  exitClass : Nat
  meterHash : Nat
  earned : Nat
  seqNo : UInt64
  voucherHash : Nat
  signature : Nat
  deriving DecidableEq, Inhabited

structure Crypto extends Codec where
  verifyReceipt : Receipt → Bool
  verifyVoucher : Voucher → Bool
  hashAccount : AccountId → Nat → Nat
  hashReceipt : Receipt → Nat
  hashVoucher : Voucher → Nat
  hashTariff : Tariff → Nat

inductive Status where
  | active | settled | refunded
  deriving DecidableEq, Inhabited

/-- The retained row duplicates authenticated fields; projection is checked on every write. -/
structure Record where
  lease : Nat
  session : Nat
  quoteId : Nat
  client : AccountId
  operator : AccountId
  meteringKey : Nat
  asset : AssetDefId
  fee : Nat
  custody : AccountId
  relay : Nat
  tariff : Tariff
  policy : Policy
  slot : UInt32
  signedQuote : Quote
  openTx : Nat
  status : Status
  opened : UInt64
  expires : UInt64
  grace : UInt64
  settledAt : Option UInt64
  refundedAt : Option UInt64
  highest : UInt64
  voucherHash : Option Nat
  voucher : Option Voucher
  receiptHash : Option Nat
  receipt : Option Receipt
  earned : Nat
  refunded : Nat
  deriving DecidableEq, Inhabited

def deadline (r : Record) := min (2^64-1) (r.expires.toNat + r.grace.toNat)

def tariffComponent (rate units divisor : Nat) : Option Nat := do
  if units = 0 || rate = 0 then return 0
  let quantum := 10^19
  let d := divisor * quantum
  let rounded := ((rate * units + d - 1) / d) * quantum
  guard (representable rounded)
  return rounded

def feeFor (t : Tariff) (ingress egress active : Nat) : Option Nat := do
  let a ← tariffComponent t.time active 60000
  let b ← tariffComponent t.ingress ingress 1048576
  let c ← tariffComponent t.egress egress 1048576
  let ab ← checkedAdd a b
  let sum ← checkedAdd ab c
  return min sum t.fee

def verifyEvidence (c : Crypto) (r : Record) (p : Receipt) (v : Voucher) : Option Nat := do
  guard (c.verifyReceipt p)
  guard (p.session == r.session && v.session == r.session && p.quoteId == r.quoteId && v.quoteId == r.quoteId &&
    p.relay == r.relay && v.relay == r.relay && p.payment == r.openTx && p.account == c.hashAccount r.client r.session &&
    v.key == r.meteringKey && c.edKey v.key && c.verifyVoucher v && p.voucherHash == c.hashVoucher v &&
    p.seqNo == v.sequence)
  guard (p.started ≤ p.ended)
  let ms := p.ended.toNat - p.started.toNat
  guard (p.ingress ≤ v.ingress && p.egress ≤ v.egress && ms ≤ v.activeMs.toNat)
  let seconds := (ms + 999) / 1000
  guard (seconds < 2^32 && p.uptime.toNat == seconds && v.issued ≤ p.ended)
  guard (p.exitClass == r.policy.exitClass && p.cover == 0 && p.meterHash == c.hashTariff r.tariff &&
    p.earned ≤ r.fee && r.opened ≤ p.started && p.ended ≤ r.expires && r.opened ≤ v.issued && v.issued < r.expires)
  let fee ← feeFor r.tariff p.ingress.toNat p.egress.toNat ms
  guard (p.earned == fee)
  return fee

def openRecord (q : Quote) (custody : AccountId) (tx : Nat) (now : UInt64) : Record :=
  ⟨q.lease,q.session,q.quoteId,q.client,q.operator,q.key,q.asset,q.tariff.fee,custody,q.policy.relay,q.tariff,
   q.policy,q.slot,q,tx,.active,now,q.expires,q.grace,none,none,0,none,none,none,none,0,0⟩

def settleRecord (c : Crypto) (r : Record) (p : Receipt) (v : Voucher) (earned refund : Nat)
    (now : UInt64) : Record :=
  {r with status := .settled, settledAt := some now, highest := v.sequence, voucherHash := some (c.hashVoucher v),
          voucher := some v, receiptHash := some (c.hashReceipt p), receipt := some p, earned := earned, refunded := refund}

def refundRecord (r : Record) (now : UInt64) : Record :=
  {r with status := .refunded, refundedAt := some now, refunded := r.fee}

def quoteProjection (c : Crypto) (r : Record) : Bool :=
  let q := r.signedQuote
  staticOK c.toCodec q && verifyQuote c.toCodec q && q.starts ≤ r.opened && r.opened < q.expires &&
    q.grace != 0 && q.expires.toNat + q.grace.toNat < 2^64 &&
    r.lease == q.lease && r.session == q.session && r.quoteId == q.quoteId && r.client == q.client &&
    r.operator == q.operator && r.meteringKey == q.key && r.asset == q.asset && r.fee == q.tariff.fee &&
    r.custody == q.policy.escrow && r.relay == q.policy.relay && r.tariff == q.tariff &&
    r.policy == q.policy && r.slot == q.slot && r.expires == q.expires && r.grace == q.grace

def noEvidence (r : Record) : Bool :=
  r.highest == 0 && r.voucherHash.isNone && r.voucher.isNone && r.receiptHash.isNone && r.receipt.isNone

def statusProjection (c : Crypto) (r : Record) : Bool :=
  match r.status with
  | .active => r.settledAt.isNone && r.refundedAt.isNone && noEvidence r && r.earned == 0 && r.refunded == 0
  | .refunded => r.refundedAt.any (fun t => deadline r ≤ t.toNat) && r.settledAt.isNone &&
      noEvidence r && r.earned == 0 && r.refunded == r.fee
  | .settled => Id.run do
    let some t := r.settledAt | return false
    let some p := r.receipt | return false
    let some v := r.voucher | return false
    let some e := verifyEvidence c r p v | return false
    return r.refundedAt.isNone && r.receiptHash == some (c.hashReceipt p) &&
      r.voucherHash == some (c.hashVoucher v) && r.highest == v.sequence && r.earned == e &&
      p.ended ≤ t && t.toNat < deadline r && checkedAdd r.earned r.refunded == some r.fee

/-- A retained terminal decision cannot change, including its receipts and close time. -/
def transition (old new : Record) : Bool :=
  old.signedQuote == new.signedQuote && old.openTx == new.openTx && old.opened == new.opened &&
    ((old.status == .active && new.status != .active) || old == new)

theorem terminal_transition {old new : Record} (h : transition old new = true) (ht : old.status ≠ .active) :
    old = new := by simp [transition, ht] at h; exact h.2

theorem fee_split {locked earned refund : Nat} (h : checkedSub locked earned = some refund) :
    earned + refund = locked := by obtain ⟨_,_,rfl⟩ := checkedSub_eq_some.1 h; omega

end Iroha.Isi.Custody.Vpn
