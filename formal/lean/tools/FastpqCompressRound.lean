import FastpqCompressCode

/-! The straight-line part of the Graviola compression loop, from the
first ROR of Σ1 through the move of the next loop index. The immutable
table load reads the current round constant. Only live register values
cross the back edge at word 91. -/
namespace Fastpq.Security.CompressRound
open SignatureInput
open ShaSoft (rotateRight)
open CompressCode (text)
set_option maxRecDepth 8192
set_option maxHeartbeats 1800000

abbrev Regs := Nat → UInt64

def move (r : Regs) (d : Nat) (v : UInt64) : Regs := fun i => if i = d then v else r i

/-- Decode 64-bit register operations, including EXTR with equal sources.
The single scaled load at word 70 is specialized to the selected K word. -/
def issue (k : UInt64) (r : Regs) (op : Nat) : Option Regs :=
  let d := op%32
  let n := op/32%32
  let m := op/65536%32
  let shift := op/1024%64
  let x := r n
  let y := r m
  let put := fun v => some (move r d v)
  match op/2^21 with
  | 0x49e => if n = m then put (rotateRight y shift) else none
  | 0x656 => put (x ^^^ rotateRight y shift)
  | 0x652 => put (x ^^^ (y >>> shift.toUInt64))
  | 0x650 => if shift = 0 then put (x ^^^ y) else none
  | 0x450 => if shift = 0 then put (x &&& y) else none
  | 0x451 => if shift = 0 then put (x &&& ~~~y) else none
  | 0x550 => if shift = 0 then put (if n = 31 then y else x ||| y) else none
  | 0x458 => if shift = 0 then put (x + y) else none
  | _ => if op = 0xf8657845 then put k else none

/-- Register assignment at the jump to word 92. On exit the code still
has the prior A, C, E and G in X20, X21, X6 and X7 respectively. -/
def pack (s : Sha.State) (t : Nat) : Regs
  | 26 => s.a
  | 24 => s.b
  | 3 => s.c
  | 19 => s.d
  | 25 => s.e
  | 27 => s.f
  | 4 => s.g
  | 23 => s.h
  | 5 => t.toUInt64
  | _ => 0

def unpack (r : Regs) : Sha.State := ⟨r 26,r 24,r 3,r 19,r 25,r 27,r 4,r 23⟩

def exitRegs (r : Regs) : Sha.State := ⟨r 26,r 20,r 3,r 21,r 25,r 6,r 4,r 7⟩

def execute (ws : List Nat) (s : Sha.State) (t : Nat) (k w : UInt64) : Option (Sha.State × UInt64) := do
  let r ← ((ws.drop 92).take 6).foldlM (issue k) (pack s t)
  let r := move (move r 22 (r 5+1)) 24 w
  let out ← ((ws.drop 64).take 26).foldlM (issue k) r
  return (if out 5 = 80 then exitRegs out else unpack out,out 5)

def arithmetic (s : Sha.State) (k w : UInt64) : Sha.State :=
  let x := ((s.e &&& s.f) ||| (s.g &&& ~~~s.e)) + s.h + ShaGraviola.bsig1 s.e + k + w
  let y := (s.a &&& (s.c ^^^ s.b)) ^^^ (s.c &&& s.b)
  ⟨(ShaGraviola.bsig0 s.a + y) + x,s.a,s.b,s.c,x+s.d,s.e,s.f,s.g⟩

theorem registers (s : Sha.State) (t : Nat) (k w : UInt64) :
    execute text s t k w = some (arithmetic s k w,t.toUInt64+1) := by
  change some (if t.toUInt64+1 = 80 then arithmetic s k w else arithmetic s k w,t.toUInt64+1) = _
  rw [ite_self]

theorem choice (e f g : UInt64) : (e &&& f) ||| (g &&& ~~~e) = ShaGraviola.ch e f g := by
  unfold ShaGraviola.ch
  apply UInt64.toBitVec_inj.mp
  apply BitVec.eq_of_getLsbD_eq
  intro i hi
  simp [hi]
  cases e.toBitVec[i] <;> cases f.toBitVec[i] <;> cases g.toBitVec[i] <;> rfl

theorem majority (a b c : UInt64) :
    (a &&& (c ^^^ b)) ^^^ (c &&& b) = ShaGraviola.maj a b c := by
  unfold ShaGraviola.maj
  apply UInt64.toBitVec_inj.mp
  apply BitVec.eq_of_getLsbD_eq
  intro i hi
  simp [hi]
  cases a.toBitVec[i] <;> cases b.toBitVec[i] <;> cases c.toBitVec[i] <;> rfl

theorem round (s : Sha.State) (t : Nat) (k w : UInt64) :
    execute text s t k w = some (ShaGraviola.step s k w,t.toUInt64+1) := by
  rw [registers]
  simp only [arithmetic,choice,majority,ShaGraviola.step,ShaSoft.add_eq]
  congr 3 <;> ac_rfl

end Fastpq.Security.CompressRound
