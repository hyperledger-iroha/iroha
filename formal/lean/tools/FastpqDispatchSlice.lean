import FastpqDispatchCapture
import FastpqDispatchCopy
import FastpqDispatchProviderWords

/-! Ordinary signed InstructionBox lookup. The four-word Deref reads the
fat pointer. slice::get permutes the three argument registers and calls
the SliceIndex implementation. Its unsigned comparison branches before
the shifted address calculation, so an out-of-range index never reaches
the address adder. The private scratch and saved frame pair are disjoint.
TODO: prove the live fat-pointer layout and these frame preconditions
from allocation and the loaded caller. -/

-- Rust: crates/iroha_primitives/src/const_vec.rs::fn deref(
-- Rust: crates/iroha_core/src/state/trigger_lifecycle.rs::pub(crate) fn direct_trigger_lifecycle_origin(
namespace Fastpq.Security.DispatchSlice
open DispatchProviderWords
open DispatchCopy (Bytes word)
open DispatchNative (Data put destination)
set_option maxHeartbeats 450000
set_option maxRecDepth 8192

def Vec (m : Bytes) (vec data len : Nat) : Prop :=
  word m vec = data ∧ word m (vec+8) = len

def deref (m : Bytes) (vec : Nat) : Option (Nat × Nat) := do
  let r : Data := ⟨fun i => if i = 0 then vec else 0,fun _ => 0⟩
  guard (constDeref[0]? = some 0xaa0003e8 ∧ constDeref.drop 3 = [0xd65f03c0])
  let t ← DispatchCapture.exec 0 (word m) ((constDeref.drop 1).take 2) (put r 8 (r.reg 0))
  return (t.reg 0,t.reg 1)

theorem deref_ok {m vec data len} (h : Vec m vec data len) : deref m vec = some (data,len) := by
  change some (word m vec,word m (vec+8)) = _
  rw [h.1,h.2]

/-- B.LO consumes the borrow flag of SUBS X8,X0,X2. Its B.cond
immediate is a positive count of words relative to the branch itself. -/
def index (x0 x1 x2 : Nat) : Option Nat := do
  guard (sliceIndex == [0xd10083ff,0xf90007e0,0xf9000be1,0xeb020008,
    0x54000083,0x14000001,0xf9000fff,0x14000006,0xf9400be8,0xf94007e9,
    0x8b091108,0xf9000fe8,0x14000001,0xf9400fe0,0x910083ff,0xd65f03c0])
  let w ← sliceIndex[4]?
  let offset := w / 32 % 2^19
  guard (offset < 2^18)
  let slot8 := x0
  let slot16 := x1
  let pc := if x0 < x2 then 4 + offset else destination (4*5) sliceIndex[5]! / 4
  let (next,slot24) ← if pc = 8 then
      pure (destination (4*12) sliceIndex[12]!, (slot16 + slot8 * 2^(sliceIndex[10]! / 1024 % 64)) % 2^64)
    else if pc = 6 then pure (destination (4*7) sliceIndex[7]!,0)
    else none
  guard (next = 4*13)
  return slot24

def args (x0 x1 x2 : Nat) : Option (Nat × Nat × Nat) := do
  guard (sliceGet == [0xd10083ff,0xa9017bfd,0x910043fd,0xf90003e0,
    0xaa0103e0,0xf94003e1,0xf90007e0,0xaa0203e0,0xf94007e2,0x94000000,
    0xa9417bfd,0x910083ff,0xd65f03c0])
  let slot0 := x0
  let a := x1
  let b := slot0
  let slot8 := a
  let c := x2
  guard (DispatchCapture.target sliceGetPC sliceGet 9 sliceIndexPC = some sliceIndexPC)
  return (c,b,slot8)

def get (data len i : Nat) : Option Nat := do
  let (x0,x1,x2) ← args (data % 2^64) (len % 2^64) (i % 2^64)
  index x0 x1 x2

theorem lookup (data len i : Nat) :
    get data len i = some (if i % 2^64 < len % 2^64 then (data % 2^64 + i % 2^64 * 16) % 2^64 else 0) := by
  change index (i % 2^64) (data % 2^64) (len % 2^64) = _
  unfold index
  split <;> rfl

theorem checked (data len i : Nat) (ptr : data ≠ 0) (limit : data+16*len < 2^64)
    (width : i < 2^64) :
    get data len i = some (if i < len then data + 16*i else 0) ∧
    (get data len i = some 0 ↔ len ≤ i) := by
  rw [lookup,Nat.mod_eq_of_lt width,Nat.mod_eq_of_lt (by omega : len < 2^64),
    Nat.mod_eq_of_lt (by omega : data < 2^64)]
  split
  · rw [Nat.mul_comm i, Nat.mod_eq_of_lt (by omega : data + 16*i < 2^64)]
    exact ⟨rfl,iff_of_false (fun eq => by have := Option.some.inj eq; omega) (by omega)⟩
  · exact ⟨rfl,iff_of_true rfl (by omega)⟩

theorem get_ok (data len i : Nat) (ptr : data ≠ 0) (limit : data+16*len < 2^64)
    (width : i < 2^64) :
    get data len i = some (if i < len then data + 16*i else 0) :=
  (checked data len i ptr limit width).1

#print axioms deref_ok
#print axioms lookup
#print axioms checked
#print axioms get_ok
end Fastpq.Security.DispatchSlice
