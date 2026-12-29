import Std

/-! Coefficient and input registers of Graviola's 59-step update.
CMP, CSETM and CNEG separate each signed coefficient into a mask and
magnitude. The final update also XORs the mask with the sign of f.
The same initial carry is used for the signed and residue rows. -/
namespace Fastpq.Security.InvOperands
set_option maxRecDepth 8192
set_option maxHeartbeats 1100000

def mask (negative : Bool) : Nat := if negative then 2^64-1 else 0

structure Coeff where
  size : Int
  bits : Nat

def prepare (flip : Bool) (a : Int) : Coeff :=
  let word := a%2^64
  let mi := decide (2^63 ≤ word)
  ⟨if mi then (-word)%2^64 else word,mask mi ^^^ mask flip⟩

def value (c : Coeff) : Int := if c.bits = 0 then c.size else -c.size

def Valid (c : Coeff) : Prop :=
  0 ≤ c.size ∧ c.size ≤ 2^59 ∧ (c.bits = 0 ∨ c.bits = 2^64-1)

theorem prepared (flip : Bool) (a : Int) (h : a.natAbs ≤ 2^59) :
    Valid (prepare flip a) ∧ value (prepare flip a) = (if flip then -a else a) := by
  have both : (2^64-1 : Nat) ^^^ (2^64-1) = 0 := by decide
  cases flip <;> by_cases hi : 2^63 ≤ a%2^64 <;>
    simp only [prepare,Valid,value,mask,hi,decide_true,decide_false,↓reduceIte,
      Bool.false_eq_true,Nat.zero_xor,Nat.xor_zero,both,true_or,or_true,and_true,
      show (2^64-1 : Nat) ≠ 0 by decide] <;> omega

structure Words where
  w0 : Int
  w1 : Int
  w2 : Int
  w3 : Int

def Fits (w : Words) : Prop :=
  (0 ≤ w.w0 ∧ w.w0 < 2^64) ∧ (0 ≤ w.w1 ∧ w.w1 < 2^64) ∧
  (0 ≤ w.w2 ∧ w.w2 < 2^64) ∧ (0 ≤ w.w3 ∧ w.w3 < 2^64)

def unpack (w : Words) :=
  w.w0 + 2^64*(w.w1 + 2^64*(w.w2 + 2^64*w.w3))

def load (x : Int) : Words :=
  ⟨x%2^64,x/2^64%2^64,x/2^128%2^64,x/2^192%2^64⟩

def eor (w : Int) (m : Nat) : Int := (w.toNat ^^^ m : Nat)

def input (c : Coeff) (x : Int) : Words :=
  let t := load x
  ⟨eor t.w0 c.bits,eor t.w1 c.bits,eor t.w2 c.bits,eor t.w3 c.bits⟩

def select (u : Int) (m : Nat) : Int := (u.toNat &&& m : Nat)

def carry (c : Coeff) := select c.size c.bits

/-- Signed inputs use ASR #63 on the top word after EOR. For an unsigned
residue the mask itself is the sign extension of the complemented input. -/
def extension (signed : Bool) (c : Coeff) (w : Words) :=
  if signed then mask (decide (2^63 ≤ w.w3)) else c.bits

def correction (signed : Bool) (c : Coeff) (w : Words) :=
  select c.size (extension signed c w)

private theorem eor_ones (x : Int) (hx : 0 ≤ x ∧ x < 2^64) :
    eor x (2^64-1) = 2^64-1-x := by
  have h := BitVec.toNat_xor (BitVec.ofNat 64 x.toNat) (BitVec.allOnes 64)
  rw [BitVec.xor_allOnes,BitVec.toNat_not,BitVec.toNat_allOnes,BitVec.toNat_ofNat,
    Nat.mod_eq_of_lt (show x.toNat < 2^64 by omega)] at h
  rw [eor,← h]
  omega

theorem selected (c : Coeff) (hc : Valid c) (m : Nat) (hm : m = 0 ∨ m = 2^64-1) :
    select c.size m = if m = 0 then 0 else c.size := by
  obtain ⟨lo,hi,_⟩ := hc
  rcases hm with rfl|rfl
  · simp [select]
  · rw [select,Nat.and_two_pow_sub_one_eq_mod,Nat.mod_eq_of_lt (by omega)]
    split <;> omega

theorem loaded (x : Int) : Fits (load x) ∧ unpack (load x) = x%2^256 := by
  simp only [load,Fits,unpack]
  omega

theorem masked (c : Coeff) (hc : Valid c) (x : Int) :
    Fits (input c x) ∧ unpack (input c x) =
      (if c.bits = 0 then x%2^256 else 2^256-1-x%2^256) := by
  obtain ⟨fit,eq⟩ := loaded x
  rcases hc.2.2 with clear|ones
  · have same : input c x = load x := by
      obtain ⟨a,b,d,e⟩ := fit
      simp only [input,clear,eor,Nat.xor_zero,
        Int.toNat_of_nonneg a.1,Int.toNat_of_nonneg b.1,
        Int.toNat_of_nonneg d.1,Int.toNat_of_nonneg e.1]
    simp only [same,clear,↓reduceIte]
    exact ⟨fit,eq⟩
  · obtain ⟨a,b,d,e⟩ := fit
    simp only [input,Fits,unpack,ones,eor_ones _ a,eor_ones _ b,eor_ones _ d,eor_ones _ e] at eq ⊢
    split <;> omega

def Range (signed : Bool) (x : Int) : Prop :=
  if signed then -2^255 ≤ x ∧ x < 2^255 else 0 ≤ x ∧ x < 2^256

theorem ext_mask (signed : Bool) (c : Coeff) (hc : Valid c) (w : Words) :
    extension signed c w = 0 ∨ extension signed c w = 2^64-1 := by
  cases signed
  · exact hc.2.2
  · simp only [extension,↓reduceIte]
    cases decide (2^63 ≤ w.w3) <;> decide

theorem sign_bit (w : Words) (hw : Fits w) : 2^63 ≤ w.w3 ↔ 2^255 ≤ unpack w := by
  unfold Fits at hw
  unfold unpack
  omega

theorem extended (signed : Bool) (c : Coeff) (hc : Valid c) (x : Int) (hx : Range signed x) :
    unpack (input c x) = (if c.bits = 0 then x else -x-1) +
      (if extension signed c (input c x) = 0 then 0 else 2^256) := by
  obtain ⟨fit,eq⟩ := masked c hc x
  have s := sign_bit _ fit
  cases signed
  · change 0 ≤ x ∧ x < 2^256 at hx
    simp only [extension,Bool.false_eq_true,↓reduceIte]
    split <;> rename_i h <;> simp only [h,↓reduceIte] at eq <;> omega
  · change -2^255 ≤ x ∧ x < 2^255 at hx
    by_cases hi : 2^63 ≤ (input c x).w3 <;>
      simp only [extension,mask,hi,decide_true,decide_false,Bool.false_eq_true,↓reduceIte,
        show (2^64-1 : Nat) ≠ 0 by decide]
    all_goals split <;> rename_i h <;> simp only [h,↓reduceIte] at eq <;> omega

theorem carry_bound (c : Coeff) (hc : Valid c) : 0 ≤ carry c ∧ carry c ≤ 2^59 := by
  rw [carry,selected _ hc _ hc.2.2]
  unfold Valid at hc
  split <;> omega

theorem correction_bound (signed : Bool) (c : Coeff) (hc : Valid c) (w : Words) :
    0 ≤ correction signed c w ∧ correction signed c w ≤ 2^59 := by
  rw [correction,selected _ hc _ (ext_mask signed c hc w)]
  unfold Valid at hc
  split <;> omega

/-- A negative coefficient complements the operand and contributes one
copy of the magnitude to the starting carry. The top correction removes
the sign extension at weight 2^256. -/
theorem contribution (signed : Bool) (c : Coeff) (hc : Valid c) (x : Int)
    (hx : Range signed x) :
    carry c + c.size*unpack (input c x) - 2^256*correction signed c (input c x) =
      value c * x := by
  rw [carry,selected _ hc _ hc.2.2,correction,selected _ hc _ (ext_mask signed c hc _),
    extended signed c hc x hx,value]
  split <;> split <;> grind

end Fastpq.Security.InvOperands
