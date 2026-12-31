import FastpqDeployTapeAmounts

/-! The two native BigDigits variants under the pinned arm64 layout.
Exact-capacity prepared quantities pass their Vec to BigDigits::Heap.
For a positive sign, BigInt changes the sign of an empty vector to NoSign
and preserves the allocation. Inline magnitudes occur in other producers.

TODO: derive these writes, their provenance and their lifetime from the
Rust constructor and allocator. -/

-- Rust: crates/iroha_primitives/src/numeric/prepared_quantity.rs::fn bind_complete(digits: ChargedBuffer<NativeBigDigit>, scale: u32) -> ChargedQuantity {
-- Rust: crates/iroha_primitives/src/bigint.rs::pub(crate) fn from_prepared_quantity_digits(digits: Vec<NativeBigDigit>) -> Self {
-- Rust: vendor/num-bigint-0.5.1/src/big_digit.rs::pub(crate) enum BigDigits {
-- Rust: vendor/num-bigint-0.5.1/src/big_digit.rs::pub(crate) fn from_vec(xs: Vec<BigDigit>) -> Self {
-- Rust: vendor/num-bigint-0.5.1/src/biguint.rs::pub fn from_native_digits(digits: Vec<u64>) -> BigUint {
-- Rust: vendor/num-bigint-0.5.1/src/bigint.rs::pub fn from_biguint(mut sign: Sign, mut data: BigUint) -> BigInt {
namespace Fastpq.Security.DeployTapeNumeric
open DeployContext (read read64 encode readWritten)
open DeployResult (Image)
open DeployPrepare (maxWord)
set_option maxHeartbeats 360000
set_option maxRecDepth 8192

structure Fields where
  capacity : Nat
  pointer : Nat
  count : Nat
  sign : Nat
  scale : Nat

def fields : Fields := ⟨0,8,16,24,32⟩
def minus : Nat := 0
def zero : Nat := 1
def plus : Nat := 2

def Written (x : Image) (a n w : Nat) := ∀ i, i < w → x (a+i) = encode n i

def digits (x : Image) (p n : Nat) :=
  (List.range n).map fun i => (read64 x (p+8*i)).toUInt64

def span (x : Image) (a : Nat) : Nat × Nat :=
  if read64 x (a+fields.capacity) = maxWord then
    (a+fields.count, if read64 x (a+fields.pointer) = 0 then 0 else 1)
  else (read64 x (a+fields.pointer), read64 x (a+fields.count))

def magnitude (x : Image) (a : Nat) := digits x (span x a).1 (span x a).2
def sign (ds : List UInt64) := if ds.isEmpty then zero else plus

def load (x : Image) (a : Nat) : Option (List UInt64 × UInt32) :=
  let ds := magnitude x a
  if read x (a+fields.sign) 1 = sign ds then
    some (ds,(read x (a+fields.scale) 4).toUInt32)
  else none

/-- Only active fields are written. Padding and empty Vec storage may
have any contents. The extent bounds include the last byte read. -/
structure Prepared (x : Image) (a ptr : Nat) (ds : List UInt64) (s : UInt32) : Prop where
  aligned : a % 8 = 0 ∧ 0 < ptr ∧ ptr % 8 = 0
  bounds : a+40 ≤ 2^64 ∧ ptr < 2^64 ∧ ptr + 8*ds.length ≤ 2^64
  capacity : Written x a ds.length 8
  pointer : Written x (a+8) ptr 8
  count : Written x (a+16) ds.length 8
  tag : Written x (a+24) (sign ds) 1
  scale : Written x (a+32) s.toNat 4
  limbs : ∀ i d, ds[i]? = some d → Written x (ptr+8*i) d.toNat 8

theorem loaded {x : Image} {ptr : Nat} {ds : List UInt64}
    (stored : ∀ i d, ds[i]? = some d → Written x (ptr+8*i) d.toNat 8) :
    digits x ptr ds.length = ds := by
  apply List.ext_getElem
  · simp [digits]
  · intro i _ h
    have eq : read64 x (ptr+8*i) = ds[i].toNat :=
      readWritten _ _ _ _ (stored i _ (List.getElem?_eq_getElem h)) ds[i].toNat_lt
    simp only [digits,List.getElem_map,List.getElem_range,eq,UInt64.ofNat_toNat]

theorem inlineEmpty {x : Image} {a : Nat} (h : read64 x a = maxWord)
    (empty : read64 x (a+8) = 0) : magnitude x a = [] := by
  simp [magnitude,span,fields,h,empty,digits]

theorem inlineOne {x : Image} {a : Nat} (h : read64 x a = maxWord)
    (full : read64 x (a+8) ≠ 0) :
    magnitude x a = [(read64 x (a+16)).toUInt64] := by
  simp [magnitude,span,fields,h,full,digits,List.range_succ]

variable {x : Image} {a ptr : Nat} {ds : List UInt64} {s : UInt32}

theorem backing (w : Prepared x a ptr ds s) : span x a = (ptr,ds.length) := by
  obtain ⟨_,fit,extent⟩ := w.bounds
  have cap : ds.length < maxWord := by unfold maxWord;omega
  have len : ds.length < 256^8 := by omega
  have c : read64 x a = ds.length := readWritten _ _ _ _ w.capacity len
  have p : read64 x (a+8) = ptr := readWritten _ _ _ _ w.pointer fit
  have n : read64 x (a+16) = ds.length := readWritten _ _ _ _ w.count len
  simp only [span,fields,Nat.add_zero,c,p,n,Nat.ne_of_lt cap,↓reduceIte]

theorem noWrap (w : Prepared x a ptr ds s) {i : Nat} (lt : i < ds.length) :
    ptr+8*i+7 < 2^64 ∧ (ptr+8*i)%8 = 0 := by
  have := w.bounds.2.2
  have := w.aligned.2.2
  omega

theorem readback (w : Prepared x a ptr ds s) : load x a = some (ds,s) := by
  have tag : read x (a+24) 1 = sign ds :=
    readWritten _ _ _ _ w.tag (by unfold sign;split <;> decide)
  have scale : read x (a+32) 4 = s.toNat := readWritten _ _ _ _ w.scale s.toNat_lt
  have dsEq : magnitude x a = ds := by
    rw [magnitude,backing w]
    exact loaded w.limbs
  simp only [load,dsEq,fields,tag,scale,↓reduceIte,UInt32.ofNat_toNat]

#print axioms loaded
#print axioms inlineEmpty
#print axioms inlineOne
#print axioms backing
#print axioms noWrap
#print axioms readback
end Fastpq.Security.DeployTapeNumeric
