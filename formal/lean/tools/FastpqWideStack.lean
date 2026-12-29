import FastpqScalarMachine
import FastpqShaGraviola

/-! Graviola's inlined digest serialization at VerifyingKey::verify+480.
The last compression leaves eight native-endian words at SP+304. The two
paired loads precede the store that reuses the low half of that buffer.
Model the three paired stores on a byte-addressed local stack. -/
namespace Fastpq.Security.WideStack
open NoritoProof (Bytes)
open DecoderRefinement (writeLE)
open ScalarMachine (Caller)
open SignatureInput.Sha (State)
set_option maxRecDepth 8192
set_option maxHeartbeats 1800000

abbrev Stack := Nat → UInt8

def put (s : Stack) (p : Nat) (bs : Bytes) : Stack := fun i =>
  if p ≤ i then bs[i-p]?.getD (s i) else s i

def get (s : Stack) (p n : Nat) : Bytes := (List.range n).map fun i => s (p+i)

theorem outside (s : Stack) (p : Nat) (bs : Bytes) (i : Nat)
    (disjoint : i < p ∨ p+bs.length ≤ i) : put s p bs i = s i := by
  unfold put
  split
  · rw [List.getElem?_eq_none (by omega)]
    rfl
  · rfl

theorem readBack (s : Stack) (p : Nat) (bs : Bytes) :
    get (put s p bs) p bs.length = bs := by
  apply List.ext_getElem
  · simp [get]
  · intro i _ hi
    simp [get,put,List.getElem?_eq_getElem hi]

def sp (a : Caller) := a.sp-80-784
def dst (a : Caller) := sp a + 304
def src (a : Caller) := sp a + 512

theorem regions (a : Caller) :
    dst a % 16 = 0 ∧ src a % 16 = 0 ∧
    sp a ≤ dst a ∧ dst a+64 ≤ src a ∧ src a+64 ≤ a.sp-80 ∧ a.sp < 2^64 := by
  have lo := a.low
  have al := a.aligned
  unfold dst src sp
  exact ⟨by omega,by omega,by omega,by omega,by omega,a.high⟩

/-- Registers Q0 through Q3 consist of pairs of 64-bit lanes. REV64.16B
reverses the bytes of each lane independently. -/
def rev (x y : UInt64) : Bytes := (writeLE 8 x.toNat).reverse ++ (writeLE 8 y.toNat).reverse

/-- The LDPs consume the eight words after feed-forward. -/
def lanes (t : State) : Bytes :=
  (rev t.a t.b ++ rev t.c t.d) ++ (rev t.e t.f ++ rev t.g t.h)

theorem serialized (t : State) :
    lanes t = [t.a,t.b,t.c,t.d,t.e,t.f,t.g,t.h].flatMap
      (fun w => (writeLE 8 w.toNat).reverse) := by
  simp only [lanes,rev,List.flatMap_cons,List.flatMap_nil,List.append_nil,List.append_assoc]

theorem width (t : State) : (lanes t).length = 64 := by
  simp [lanes,rev,writeLE]

def write (a : Caller) (s : Stack) (t : State) :=
  put (put s (dst a) (List.replicate 32 0)) (src a) (lanes t)

theorem ready (a : Caller) (s : Stack) (t : State) :
    get (write a s t) (src a) 64 = lanes t ∧
    get (write a s t) (dst a) 32 = List.replicate 32 0 := by
  constructor
  · exact (width t) ▸ readBack (put s (dst a) (List.replicate 32 0)) (src a) (lanes t)
  · have sep := (regions a).2.2.2.1
    let z := List.replicate 32 (0 : UInt8)
    have eq : get (write a s t) (dst a) 32 = get (put s (dst a) z) (dst a) 32 := by
      apply List.map_congr_left
      intro i hi
      have lt := List.mem_range.mp hi
      exact outside _ _ _ _ (Or.inl (by omega))
    rw [eq,show 32 = z.length from rfl,readBack]
    rfl

theorem unchanged (a : Caller) (s : Stack) (t : State) (i : Nat)
    (out : i < dst a ∨ dst a+32 ≤ i) (input : i < src a ∨ src a+64 ≤ i) :
    write a s t i = s i := by
  rw [write,outside _ _ _ i (by rwa [width]),outside _ _ _ i (by rwa [List.length_replicate])]

def setup (ws : List Nat) (a : Caller) (s : Stack) (t : State) : Option (List UInt64) := do
  guard (ws.take 13 = [0xad4987e0,0x4e200800,0x4e200821,0xad4a8fe2,
    0x4e200842,0x4e200863,0x6f00e404,0xad0993e4,0xad1007e0,0xad110fe2,
    0x9104c3e0,0x910803e2,0x52800101])
  return ScalarWords.load 8 (get (write a s t) (src a) 64)

end Fastpq.Security.WideStack
