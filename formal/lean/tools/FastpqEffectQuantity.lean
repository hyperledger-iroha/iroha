import FastpqFundedBinding

/-! Recover the canonical signed little-endian mantissa width for a nonnegative
quantity. The high bit is the sign, so the unsigned byte count of twice the
mantissa is the desired width. Zero has no mantissa bytes. -/
namespace Fastpq.Security.EffectQuantity
open FundedTape (Quantity)
open NoritoProof (Bytes)
open TransferWire (Decimal)
set_option maxHeartbeats 1200000
set_option maxRecDepth 8192
set_option exponentiation.threshold 608

deriving instance DecidableEq for FundedTape.Quantity

def width : Nat → Nat → Nat
  | 0, _ => 0
  | k+1, n => if n = 0 then 0 else width k (n/256) + 1

theorem bounds {k n} (small : n < 256^k) :
    width k n ≤ k ∧ n < 256^(width k n) ∧
    ((n = 0 ∧ width k n = 0) ∨ (0 < width k n ∧ 256^(width k n - 1) ≤ n)) := by
  induction k generalizing n with
  | zero => simp [width] at *;omega
  | succ k ih =>
    rw [Nat.pow_succ] at small
    rw [width]
    split
    · subst n; simp
    · obtain ⟨lim,hi,lo⟩ := ih (n := n/256) (by omega)
      rw [Nat.pow_succ,Nat.add_sub_cancel]
      rcases lo with ⟨_,zero⟩|⟨pos,low⟩
      · rw [zero,Nat.pow_zero];omega
      · have pow : 256^(width k (n/256)) = 256^(width k (n/256)-1) * 256 := by
          rw [← Nat.pow_succ,show (width k (n/256)-1).succ = width k (n/256) by omega]
        omega

def Valid (q : Quantity) : Prop := q.magnitude < 2^511 ∧ FundedBinding.canonical q = true

def decimal (q : Quantity) : Decimal :=
  ⟨width 64 (2*q.magnitude),q.magnitude,q.scale.val⟩

theorem valid {q : Quantity} (ok : Valid q) : (decimal q).Valid := by
  have fit : 2*q.magnitude < 256^64 := by
    have h := ok.1
    rw [show (256:Nat)^64 = 2 * 2^511 by decide]
    omega
  obtain ⟨lim,hi,lo⟩ := bounds fit
  have canonical := ok.2
  simp only [FundedBinding.canonical,decide_eq_true_eq] at canonical
  exact ⟨lim,by exact Nat.le_of_lt_succ q.scale.isLt,canonical,by
    simp only [decimal];omega⟩

def body (q : Quantity) : Bytes := TransferWire.decimal (decimal q)

def restore (d : Decimal) : Quantity :=
  ⟨d.mantissa,⟨d.scale % 29,Nat.mod_lt _ (by decide)⟩⟩

def read (raw : Bytes) : Quantity := restore (TransferWire.readDecimal raw)

theorem recover {q} (ok : Valid q) : read (body q) = q := by
  rw [read,body,TransferWire.read_decimal (valid ok)]
  have h : (⟨q.scale.val % 29,Nat.mod_lt _ (by decide)⟩ : Fin 29) = q.scale :=
    Fin.ext (Nat.mod_eq_of_lt q.scale.isLt)
  exact congrArg (Quantity.mk q.magnitude) h

theorem quantity {q} (ok : Valid q) : TransferWire.quantity (body q) = some q.raw :=
  TransferWire.quantity_iff.mpr ⟨decimal q,valid ok,rfl,rfl⟩

theorem compatible {q d} (ok : Valid q) (wire : TransferWire.Decimal.Valid d)
    (same : q.raw = d.units) : body q = TransferWire.decimal d :=
  congrArg TransferWire.decimal (TransferWire.decimal_eq (valid ok) wire same)

end Fastpq.Security.EffectQuantity
