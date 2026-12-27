import Fastpq.Security.CompactFields
import Fastpq.Security.TransferWire

/-! Authority-paid charges retain the definition UUID and canonical decimal
until signature verification. The policy sees their injective projection
to a definition number and units of 10⁻²⁸. -/

-- Rust: crates/iroha_data_model/src/transaction/signed.rs::pub enum FeeChargeKind {
-- Rust: crates/iroha_data_model/src/transaction/signed.rs::pub struct FeeChargeLimit {
-- Rust: crates/iroha_data_model/src/transaction/signed.rs::pub struct AuthorityFeePayment {
-- Rust: crates/iroha_data_model/src/transaction/signed.rs::pub enum FeePaymentIntent {

namespace Fastpq.Security.FeeWire
open NoritoProof (Bytes)
open DecoderRefinement (writeLE)
open CompactFields
open TransferWire (Decimal Definition uuid definition decimal)
set_option maxHeartbeats 1000000

structure Charge where
  kind : Fin 2
  asset : Definition
  amount : Decimal
  deriving DecidableEq

def Charge.Valid (c : Charge) := uuid c.asset ∧ c.amount.Valid

instance (c : Charge) : Decidable c.Valid := by unfold Charge.Valid; infer_instance

def Charge.limit (c : Charge) : TransactionAuth.Limit :=
  ⟨c.kind,StatementBinding.name c.asset.toList,c.amount.units⟩

def Charge.encode (c : Charge) :=
  pack [writeLE 4 c.kind.val, definition c.asset, decimal c.amount]

def charge (raw : Bytes) : Option Charge := do
  let [k,a,q] ← read 3 raw | none
  let i ← fixed 4 k
  if h : i < 2 then
    let c : Charge := ⟨⟨i,h⟩,TransferWire.readDefinition a,TransferWire.readDecimal q⟩
    if c.Valid ∧ raw = c.encode then some c else none
  else none

theorem limit_eq {a b : Charge} (ha : a.Valid) (hb : b.Valid)
    (eq : a.limit = b.limit) : a = b := by
  obtain ⟨hk,hu,hq⟩ := TransactionAuth.Limit.mk.inj eq
  have asset := Vector.toList_inj.mp (StatementBinding.name_eq hu)
  have amount := TransferWire.decimal_eq ha.2 hb.2 hq
  cases a; cases b; simp_all only

theorem limits_eq {xs ys : List Charge} (hx : ∀ c ∈ xs, c.Valid)
    (hy : ∀ c ∈ ys, c.Valid) (eq : xs.map Charge.limit = ys.map Charge.limit) : xs = ys := by
  induction xs generalizing ys with
  | nil => simpa using eq
  | cons c cs ih =>
    cases ys with
    | nil => simp at eq
    | cons d ds =>
      simp only [List.map_cons,List.cons.injEq] at eq
      simp only [List.forall_mem_cons] at hx hy
      rw [limit_eq hx.1 hy.1 eq.1, ih hx.2 hy.2 eq.2]

def optionBytes (n : Nat) : Option Nat → Bytes
  | none => [0]
  | some v => 1 :: wrap (writeLE n v)

structure Fees where
  limits : List Charge
  gas : Option UInt64
  deriving DecidableEq

def Fees.Valid (f : Fees) := (∀ c ∈ f.limits, c.Valid) ∧ f.gas ≠ some 0

instance (f : Fees) : Decidable f.Valid := by unfold Fees.Valid; infer_instance

def encode (f : Fees) : Bytes :=
  [0,0,0,0] ++ wrap (pack [sequence (f.limits.map Charge.encode),
    optionBytes 8 (f.gas.map UInt64.toNat)])

def inspect (raw : Bytes) : Option Fees := do
  let body ← one (raw.drop 4)
  let [cs,g] ← read 2 body | none
  let xs ← elements cs
  let limits ← xs.mapM charge
  let gas ← optional 8 g
  return ⟨limits,gas.map UInt64.ofNat⟩

def decode (raw : Bytes) : Option Fees := do
  let f ← inspect raw
  if f.Valid ∧ raw = encode f then some f else none

theorem decode_iff {raw f} : decode raw = some f ↔
    inspect raw = some f ∧ f.Valid ∧ raw = encode f := by
  constructor
  · intro h
    obtain ⟨v,hv,r⟩ := Option.bind_eq_some_iff.mp h
    split at r
    · next good =>
      obtain rfl := Option.some.inj r
      exact ⟨hv,good⟩
    · contradiction
  · rintro ⟨hv,good⟩
    exact Option.bind_eq_some_iff.mpr ⟨f,hv,if_pos good⟩

theorem unique {x y a b} (hx : decode x = some a) (hy : decode y = some b)
    (same : a.limits.map Charge.limit = b.limits.map Charge.limit) (gas : a.gas = b.gas) :
    x = y := by
  obtain ⟨_,ha,rfl⟩ := decode_iff.mp hx
  obtain ⟨_,hb,rfl⟩ := decode_iff.mp hy
  rw [encode,encode,limits_eq ha.1 hb.1 same,gas]

end Fastpq.Security.FeeWire
