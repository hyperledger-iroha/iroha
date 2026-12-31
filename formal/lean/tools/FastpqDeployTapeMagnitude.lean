import FastpqDeployTapeNumeric
import FastpqDeployTapeDigits

/-! Construct the native Quantity objects in a byte-addressed view of
the numeric fields and external digits. Recover the caller's quantity
function and the exact signed Norito body. Placement of the allocations
is independent of their values.

TODO: obtain the digit pointers from live allocator observations and
prove lifetime and aliasing across numeric and nonnumeric storage. -/

-- Rust: crates/iroha_primitives/src/numeric/prepared_quantity.rs::fn bind_complete(digits: ChargedBuffer<NativeBigDigit>, scale: u32) -> ChargedQuantity {
-- Rust: crates/iroha_primitives/src/bigint.rs::pub(crate) fn from_prepared_quantity_digits(digits: Vec<NativeBigDigit>) -> Self {
-- Rust: vendor/num-bigint-0.5.1/src/big_digit.rs::pub(crate) fn from_vec(xs: Vec<BigDigit>) -> Self {
namespace Fastpq.Security.DeployTapeMagnitude
open DeployResult (Image)
open DeployContext (encode)
open DeployTapeStorage (Memory Region Separate bare array same store)
open DeployTapeNumeric (sign Written Prepared load)
open DeployTapeDigits (pack)
open FundedTape (Quantity Op)
open DeployTapeConcrete (layout)
open DeployTapeSlots (quantity find)
open DeployTapeHeap (regions State)
open DeployArchiveRead (Full Media)
set_option maxHeartbeats 450000
set_option maxRecDepth 8192

def header (ptr : Nat) (q : Quantity) : Image := fun i =>
  let ds := pack q
  if i < 8 then encode ds.length i
  else if i < 16 then encode ptr (i-8)
  else if i < 24 then encode ds.length (i-16)
  else if i = 24 then encode (sign ds) 0
  else if 32 ≤ i ∧ i < 36 then encode q.scale.val.toUInt32.toNat (i-32)
  else none

def limbs (ptr : Nat) (q : Quantity) :=
  array ptr 8 (pack q) (fun _ d => encode d.toNat)

def fields (a ptr : Nat) (q : Quantity) := bare a 40 (header ptr q)

theorem put {rs : List Region} {a ptr : Nat} {q : Quantity} (ok : Separate rs) (m : Memory)
    (obj : fields a ptr q ∈ rs) (vec : limbs ptr q ∈ rs) (live : ptr < 2^64) :
    Prepared (store rs m).bytes a ptr (pack q) q.scale.val.toUInt32 := by
  obtain ⟨_,al,fit,_⟩ := ok.2 _ obj
  obtain ⟨pos,aligned,extent,_⟩ := ok.2 _ vec
  have eq (i : Nat) (lt : i < 40) : (store rs m).bytes (a+i) = header ptr q i :=
    (DeployTapeStorage.stored ok.1 obj m lt).1
  refine ⟨⟨al,pos,aligned⟩,⟨fit,live,extent⟩,?_,?_,?_,?_,?_,?_⟩
  · intro i hi
    rw [eq i (by omega)]
    simp only [header,hi,↓reduceIte]
  · intro i hi
    rw [Nat.add_assoc,eq _ (by omega)]
    simp only [header,Nat.add_sub_cancel_left,show ¬8+i < 8 by omega,show 8+i < 16 by omega,
      ↓reduceIte]
  · intro i hi
    rw [Nat.add_assoc,eq _ (by omega)]
    simp only [header,Nat.add_sub_cancel_left,show ¬16+i < 8 by omega,show ¬16+i < 16 by omega,
      show 16+i < 24 by omega,↓reduceIte]
  · intro i hi
    have : i = 0 := by omega
    subst i
    rw [Nat.add_zero,eq _ (by decide)]
    rfl
  · intro i hi
    rw [Nat.add_assoc,eq _ (by omega)]
    simp only [header,Nat.add_sub_cancel_left,show ¬32+i < 8 by omega,show ¬32+i < 16 by omega,
      show ¬32+i < 24 by omega,show ¬32+i = 24 by omega,show 32 ≤ 32+i ∧ 32+i < 36 by omega,
      and_self,↓reduceIte]
  · intro i d hit j lt
    exact DeployTapeStorage.slot ok.1 m vec hit j lt

def five := [0,40,80,120,160]
def starts : Op → List Nat
  | .transfer .. => five.map (240+·)
  | .mint .. | .burn .. => five.map (128+·)
  | .retire .. => []

def active (rs : List Region) (a : Nat) : Bool :=
  match find a rs with
  | some (op,i) => decide (i ∈ starts op)
  | none => false

theorem inactive (rs : List Region) (a : Nat) (off : active rs a = false) :
    quantity layout rs a = ⟨0,0⟩ := by
  unfold active at off
  unfold quantity
  cases h : find a rs with
  | none => rfl
  | some pair =>
    rw [h] at off
    rcases pair with ⟨op,i⟩
    cases op <;> simp [layout,DeployTapeEncode.quantity,DeployTapeEncode.quantities,
      starts,five] at off ⊢ <;> simp_all

def locations (rs : List Region) :=
  (rs.flatMap fun r => (List.range r.size).map (r.base+·)).filter (active rs)

theorem found {rs : List Region} {a : Nat} {p : Op × Nat} (hit : find a rs = some p) :
    ∃ r ∈ rs, DeployTapeStorage.cover r a := by
  induction rs with
  | nil => cases hit
  | cons r rs ih =>
    rw [find] at hit
    split at hit
    · exact ⟨r,List.mem_cons_self,by assumption⟩
    · obtain ⟨s,mem,cov⟩ := ih hit
      exact ⟨s,List.mem_cons_of_mem r mem,cov⟩

theorem present {rs : List Region} {a : Nat} (on : active rs a = true) : a ∈ locations rs := by
  refine List.mem_filter.mpr ⟨?_,on⟩
  unfold active at on
  cases hit : find a rs with
  | none => simp [hit] at on
  | some p =>
    obtain ⟨r,mem,lo,hi⟩ := found hit
    exact List.mem_flatMap.mpr ⟨r,mem,List.mem_map.mpr
      ⟨a-r.base,List.mem_range.mpr (by omega),by omega⟩⟩

def allocations (rs : List Region) (ptr : Nat → Nat) : List Region :=
  (locations rs).flatMap fun a =>
    let q := quantity layout rs a
    [fields a (ptr a) q,limbs (ptr a) q]

def amount (x : Image) (a : Nat) :=
  (load x a).bind fun p => DeployTapeDigits.read p.1 p.2

def body (x : Image) (a : Nat) :=
  (load x a).map fun p => DeployTapeDigits.wire p.1 p.2

def recover (rs : List Region) (x : Image) (a : Nat) : Option Quantity :=
  if active rs a then amount x a else some ⟨0,0⟩

variable {rs : List Region} {ptr : Nat → Nat}

theorem placed (ok : Separate (allocations rs ptr)) (m : Memory) {a : Nat}
    (on : active rs a = true) (fit : ptr a < 2^64) :
    let q := quantity layout rs a
    Prepared (store (allocations rs ptr) m).bytes a (ptr a) (pack q) q.scale.val.toUInt32 :=
  put ok m (List.mem_flatMap.mpr ⟨a,present on,by simp⟩)
    (List.mem_flatMap.mpr ⟨a,present on,by simp⟩) fit

theorem exactBytes (ok : Separate (allocations rs ptr)) (m : Memory) {a : Nat}
    (on : active rs a = true) (fit : ptr a < 2^64)
    (good : EffectQuantity.Valid (quantity layout rs a)) :
    let q := quantity layout rs a
    let x := (store (allocations rs ptr) m).bytes
    amount x a = some q ∧ body x a = some (EffectQuantity.body q) := by
  have eq := DeployTapeNumeric.readback (placed ok m on fit)
  obtain ⟨value,wire⟩ := DeployTapeDigits.roundtrip good
  simp only [amount,body,eq,Option.bind_some,Option.map_some,value,wire,and_self]

#print axioms put
#print axioms inactive
#print axioms found
#print axioms present
#print axioms placed
#print axioms exactBytes
end Fastpq.Security.DeployTapeMagnitude
