import FastpqCarriedLayout

/-! Synthetic transaction data for a direct dispatch. The borrowed key
occupies a gap between the signature descriptor and its bytes. The record
contains the account, the absent bundle and the single-key alternative. -/
namespace Fastpq.Security.CarriedNative.Fresh
open GuardSave (CPU)
open WideStack (Stack get put)
open NoritoProof (Bytes)
open DeployFlow.Digest (load)
open DecoderRefinement (writeLE)
open AuthorityNative.Route (fields)
set_option maxHeartbeats 1100000
set_option maxRecDepth 20000

variable {p : Nat} {m : Stack} {k sig : Bytes}

def extras (p : Nat) (m : Stack) (k : Bytes) : Stack :=
  let t := put m (p+324) (PaymentDigest.identity k)
  let t := put t (p+408) (writeLE 8 0xffffffffffffffff)
  let t := put t (p+432) [0,0]
  let t := put t (p+448) (writeLE 8 (p+496))
  let t := put t (p+456) (writeLE 8 32)
  put t (p+496) k

private theorem length (k : Bytes) : (PaymentDigest.identity k).length = 50 := by
  simp [PaymentDigest.identity]

theorem extraOutside (width : k.length = 32) (i : Nat) (out : i < p+324 ∨ p+528 ≤ i) :
    extras p m k i = m i := by
  simp (disch := simp only [length,width,List.length_cons,List.length_nil,CompactFields.width] <;>
    omega) only [extras,WideStack.outside]

theorem fieldsOutside (size : sig.length = 64) (i : Nat)
    (out : i < p+472 ∨ (p+488 ≤ i ∧ i < p+544) ∨ p+860 ≤ i) :
    fields p m sig i = m i := by
  simp (disch := simp only [size,List.length_append,List.length_cons,List.length_nil,
    CompactFields.width] <;> omega) only [fields,WideStack.outside]

theorem layout {tx : UInt64} (size : sig.length = 64) (width : k.length = 32)
    (room : p+8384 < 2^64) (base : tx.toNat = p+16) :
    Layout (p+4592) (fields p (extras p m k) sig) tx (p+496).toUInt64 k := by
  let t := extras p m k
  let n := fields p t sig
  have same (i j : Nat) (apart : i+j ≤ p+472 ∨ (p+488 ≤ i ∧ i+j ≤ p+544)) :
      get n i j = get t i j :=
    PayloadNative.read fun r lo hi => fieldsOutside size r (by omega)
  have eqs :
      get t (p+324) 50 = PaymentDigest.identity k ∧
      get t (p+408) 8 = writeLE 8 0xffffffffffffffff ∧
      get t (p+448) 8 = writeLE 8 (p+496) ∧
      get t (p+456) 8 = writeLE 8 32 ∧ get t (p+496) 32 = k := by
    simp only [t,extras]
    refine ⟨?_,?_,?_,?_,?_⟩
    all_goals
      repeat' first
        | exact AffineFrame.read _ _ _ _ (by simp only [length,width,CompactFields.width])
        | rw [AffineFrame.apart _ _ _ _ _ (Or.inl (by omega))]
  obtain ⟨account,bundle,ptr,len,bytes⟩ := eqs
  have zeros : t (p+432) = 0 ∧ t (p+433) = 0 := by
    simp only [t,extras]
    constructor
    all_goals
      rw [WideStack.outside _ _ _ _ (.inl (by omega)),WideStack.outside _ _ _ _ (.inl (by omega)),
        WideStack.outside _ _ _ _ (.inl (by omega))]
      simp [WideStack.put]
  have key : (p+496).toUInt64.toNat = p+496 := GuardPowerBytes.repr (by omega)
  change Layout (p+4592) n tx (p+496).toUInt64 k
  refine ⟨by omega,by omega,by omega,?_,?_,?_,?_,?_,?_,?_⟩
  · rw [base,show p+16+308 = p+324 by omega,same _ _ (by omega),account]
  · rw [base,show p+16+392 = p+408 by omega,load,same _ _ (by omega),bundle]
    rfl
  · rw [base,show p+16+416 = p+432 by omega]
    exact (fieldsOutside size _ (by omega)).trans zeros.1
  · rw [base,show p+16+417 = p+433 by omega]
    exact (fieldsOutside size _ (by omega)).trans zeros.2
  · rw [base,show p+16+432 = p+448 by omega,load,same _ _ (by omega),ptr,
      CompactFields.little_write _ _ (by omega)]
  · rw [base,show p+16+440 = p+456 by omega,load,same _ _ (by omega),len]
    rfl
  · rw [key,same _ _ (by omega),bytes]

#print axioms extraOutside
#print axioms fieldsOutside
#print axioms layout
end Fastpq.Security.CarriedNative.Fresh
