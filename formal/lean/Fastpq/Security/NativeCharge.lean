import Fastpq.Security.NativeImage
import Fastpq.Security.VerifierPolicy

/-! Execute the AArch64 leaf function for verification_payload_bytes.
The program counter indexes words. The local frame consists of three
64-bit stack slots. Register inputs are unsigned, and the condition flags
are recomputed by SUBS, ADDS and ANDS before use. -/

-- Rust: crates/fastpq_prover/src/backend/deep_engine.rs::const fn verification_payload_bytes(
-- Rust: crates/fastpq_prover/src/backend/deep_engine.rs::fn preflight(
-- Rust: crates/fastpq_prover/src/backend/deep_proof.rs::const MAX_ALLOCATION_CHARGES:

namespace Fastpq.Security.Native
set_option maxRecDepth 8192
set_option maxHeartbeats 2000000

structure Leaf where
  x0 : Nat
  x1 : Nat
  x8 : Nat := 0
  x9 : Nat := 0
  stack : Nat := 0
  slot8 : Nat := 0
  slot16 : Nat := 0
  slot24 : Nat := 0
  carry : Bool := false
  zero : Bool := false

/-- The decoded operand fields here are fixed by the complete instruction
word. A missing instruction or an unrestored stack has no normal result. -/
def eval (code : List Nat) : Nat → Nat → Leaf → Option Nat
  | 0, _, _ => none
  | n+1, pc, s =>
    let next := eval code n (pc+1)
    match code[pc]? with
    | some 0xd10083ff => next {s with stack := s.stack+32}
    | some 0xf90007e0 => next {s with slot8 := s.x0}
    | some 0xf9000be1 => next {s with slot16 := s.x1}
    | some 0xf1600028 => next {s with
        x8 := (2^64 + s.x1 - 8388608) % 2^64
        carry := Nat.ble 8388608 s.x1, zero := s.x1 == 8388608}
    | some 0x540000a3 => if s.carry then next s else eval code n (pc+5) s
    | some 0x14000001 => next s
    | some 0x52a01008 => next {s with x8 := 8388608}
    | some 0xf9000fe8 => next {s with slot24 := s.x8}
    | some 0x14000004 => eval code n (pc+4) s
    | some 0xf9400be8 => next {s with x8 := s.slot16}
    | some 0xf94007e8 => next {s with x8 := s.slot8}
    | some 0xf9400fe9 => next {s with x9 := s.slot24}
    | some 0xab090108 =>
      let v := s.x8+s.x9
      next {s with x8 := v%2^64,carry := Nat.ble (2^64) v,zero := v%2^64 == 0}
    | some 0x1a9f37e9 => next {s with x9 := if s.carry then 1 else 0}
    | some 0x72000129 => next {s with x9 := s.x9%2,zero := s.x9%2 == 0,carry := false}
    | some 0xda9f0100 => next {s with x0 := if s.zero then s.x8 else 2^64-1}
    | some 0x910083ff =>
      if 32 ≤ s.stack then next {s with stack := s.stack-32} else none
    | some 0xd65f03c0 => if s.stack == 0 then some s.x0 else none
    | _ => none

def invoke (n a : Nat) := eval charge.words 20 0 {x0 := n,x1 := a}

private def finish (n : Nat) :=
  if ((if Nat.ble (2^64) n then 1 else 0) % 2 == 0) then n%2^64 else 2^64-1

private theorem finish_eq (v : Nat) : finish v = min (2^64-1) v := by
  by_cases h : 2^64 ≤ v
  · simp only [finish,show Nat.ble (2^64) v = true from Nat.ble_eq.mpr h,if_true,Nat.min_eq_left (by omega : 2^64-1 ≤ v)]
    rfl
  · rw [finish,if_neg (by simpa only [Nat.ble_eq] using h : ¬Nat.ble (2^64) v = true),
      Nat.mod_eq_of_lt (by omega : v < 2^64),Nat.min_eq_right (by omega : v ≤ 2^64-1)]
    rfl

/-- Both allocation branches rejoin at the pair of stack loads. The
carry is sampled before ANDS replaces it with the bit test's zero flag. -/
private theorem selectSum (fuel : Nat) (s : Leaf) (v : Nat) :
    eval charge.words (fuel+5) 15
      {s with stack := 32, x8 := v%2^64, carry := Nat.ble (2^64) v,
              zero := v%2^64 == 0} = some (finish v) := by
  rfl

private theorem joined (fuel n a cap : Nat) (carry : Bool) :
    eval charge.words (fuel+8) 12
      {x0 := n, x1 := a, x8 := cap, stack := 32, slot8 := n, slot16 := a, slot24 := cap,
       carry := carry, zero := a == 8388608} = some (finish (n+cap)) := by
  exact selectSum fuel
    {x0 := n, x1 := a, x9 := cap, slot8 := n, slot16 := a, slot24 := cap} (n+cap)

private def tested (n a : Nat) : Leaf :=
  {x0 := n, x1 := a, x8 := (2^64 + a - 8388608) % 2^64,
   stack := 32, slot8 := n, slot16 := a, carry := Nat.ble 8388608 a, zero := a == 8388608}

private theorem pc0 (fuel : Nat) (s : Leaf) :
    eval charge.words (fuel+1) 0 s = eval charge.words fuel 1 {s with stack := s.stack+32} := by
  rw [eval]
  rfl

private theorem pc1 (fuel : Nat) (s : Leaf) :
    eval charge.words (fuel+1) 1 s = eval charge.words fuel 2 {s with slot8 := s.x0} := by
  rw [eval]
  rfl

private theorem pc2 (fuel : Nat) (s : Leaf) :
    eval charge.words (fuel+1) 2 s = eval charge.words fuel 3 {s with slot16 := s.x1} := by
  rw [eval]
  rfl

private theorem pc3 (fuel : Nat) (s : Leaf) :
    eval charge.words (fuel+1) 3 s = eval charge.words fuel 4 {s with
      x8 := (2^64 + s.x1 - 8388608) % 2^64, carry := Nat.ble 8388608 s.x1, zero := s.x1 == 8388608} := by
  rw [eval]
  rfl

private theorem pc5 (fuel : Nat) (s : Leaf) :
    eval charge.words (fuel+1) 5 s = eval charge.words fuel 6 s := by
  rw [eval]
  rfl

private theorem pc6 (fuel : Nat) (s : Leaf) :
    eval charge.words (fuel+1) 6 s = eval charge.words fuel 7 {s with x8 := 8388608} := by
  rw [eval]
  rfl

private theorem pc7 (fuel : Nat) (s : Leaf) :
    eval charge.words (fuel+1) 7 s = eval charge.words fuel 8 {s with slot24 := s.x8} := by
  rw [eval]
  rfl

private theorem pc8 (fuel : Nat) (s : Leaf) :
    eval charge.words (fuel+1) 8 s = eval charge.words fuel 12 s := by
  rw [eval]
  rfl

private theorem pc9 (fuel : Nat) (s : Leaf) :
    eval charge.words (fuel+1) 9 s = eval charge.words fuel 10 {s with x8 := s.slot16} := by
  rw [eval]
  rfl

private theorem pc10 (fuel : Nat) (s : Leaf) :
    eval charge.words (fuel+1) 10 s = eval charge.words fuel 11 {s with slot24 := s.x8} := by
  rw [eval]
  rfl

private theorem pc11 (fuel : Nat) (s : Leaf) :
    eval charge.words (fuel+1) 11 s = eval charge.words fuel 12 s := by
  rw [eval]
  rfl

private theorem prologue (fuel n a : Nat) :
    eval charge.words (fuel+4) 0 {x0 := n,x1 := a} =
    eval charge.words fuel 4 (tested n a) := by
  rw [pc0,pc1,pc2,pc3]
  rfl

private theorem dispatch (fuel : Nat) (s : Leaf) :
    eval charge.words (fuel+1) 4 s =
    if s.carry then eval charge.words fuel 5 s else eval charge.words fuel 9 s := by rfl

private theorem capped (fuel n a : Nat) :
    eval charge.words (fuel+4) 5 (tested n a) =
      eval charge.words fuel 12
        {x0 := n, x1 := a, x8 := 8388608, stack := 32, slot8 := n, slot16 := a, slot24 := 8388608,
          carry := Nat.ble 8388608 a, zero := a == 8388608} := by
  rw [pc5,pc6,pc7,pc8]
  rfl

private theorem below (fuel n a : Nat) :
    eval charge.words (fuel+3) 9 (tested n a) =
      eval charge.words fuel 12
        {x0 := n, x1 := a, x8 := a, stack := 32, slot8 := n, slot16 := a, slot24 := a,
          carry := Nat.ble 8388608 a, zero := a == 8388608} := by
  rw [pc9,pc10,pc11]
  rfl

/-- The branch and carry paths include equality at the allocation cap
and payload overflow at the maximum machine word. -/
theorem payload (n a : Nat) :
    invoke n a = some (min (2^64-1) (n + min a 8388608)) := by
  have asm : invoke n a =
      if Nat.ble 8388608 a then some (finish (n+8388608)) else some (finish (n+a)) := by
    rw [invoke,prologue 16,dispatch 15,capped 11,below 12,joined 3,joined 4]
    rfl
  rw [asm,finish_eq,finish_eq]
  split
  · next ok => rw [Nat.min_eq_right (Nat.ble_eq.mp ok)]
  · next no => rw [Nat.min_eq_left (by rw [Nat.ble_eq] at no; omega : a ≤ 8388608)]

theorem preflight (r : VerifierPolicy.Relation) (l : VerifierPolicy.Limits) (n : Nat) :
    ((VerifierPolicy.costs 64 r l n)[3]?).map Prod.fst = invoke n l.allocation := by
  rw [payload]
  rfl

theorem boundaries :
    invoke 500084 8388608 = some 8888692 ∧
    invoke 500084 8388607 = some 8888691 ∧
    invoke (2^64-1) 1 = some (2^64-1) ∧ invoke 0 0 = some 0 := by
  simp only [payload]
  decide

end Fastpq.Security.Native
