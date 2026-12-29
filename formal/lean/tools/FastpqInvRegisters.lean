import FastpqInvBlock

/-! The nine instructions repeated between the two coefficient extractions.
X5 contains the doubled numerator at the second and later TST instructions.
The interleaved matrix products leave NZCV and X1, X4, X5 alone. -/
namespace Fastpq.Security.InvRegisters
open InvSteps InvMatrix InvBlock
set_option maxHeartbeats 1400000
set_option maxRecDepth 8192

structure Regs where
  x1 : BitVec 64
  x4 : BitVec 64
  x5 : BitVec 64
  /-- Parity for the next selection. Unused after the final shift, which omits TST. -/
  ne : Bool

def capture (s : State) : Regs :=
  ⟨.ofInt 64 s.d,.ofInt 64 s.f,.ofInt 64 s.g,decide (s.g%2 = 1)⟩

def start (s : State) : Regs :=
  let a := BitVec.ofInt 64 (InvPacked.initF s.f)
  let b := BitVec.ofInt 64 (InvPacked.initG s.g)
  ⟨.ofInt 64 s.d,a,b,b.toNat.testBit 0⟩

/-- CCMP takes the false-case flags 0b1000, where GE is false. -/
def turn (r : Regs) : Regs :=
  let ge := r.ne && decide (0 ≤ r.x1.toInt)
  let t := InvPacked.update r.x4 r.x5 r.ne ge
  ⟨(if ge then -r.x1 else r.x1) + 2,t.1,t.2.sshiftRight 1,t.2.toNat.testBit 1⟩

def loop (s : State) : Nat → Regs
  | 0 => start s
  | n+1 => turn (loop s n)

def inputs (s : State) := decide (s.g%2 = 1)
def exchange (s : State) := inputs s && decide (0 ≤ s.d)

theorem selection (s : State) (o : Odd s) :
    (step s).d = (if exchange s then -s.d else s.d) + 2 ∧
    (step s).f = (if exchange s then s.g else s.f) ∧
    s.g + InvPacked.correction s.f (inputs s) (exchange s) = 2*(step s).g := by
  unfold Odd at o
  by_cases h : s.g%2 = 1
  · by_cases d : 0 ≤ s.d <;> simp [step,pick,h,d,exchange,inputs,InvPacked.correction,move] <;> omega
  · have t : s.g%2 = 0 := by omega
    simp [step,pick,t,exchange,inputs,InvPacked.correction,move]
    omega

theorem turn_eq (s : State) (o : Odd s)
    (hd : -2^63 ≤ s.d ∧ s.d < 2^63) (hg : -2^63 ≤ 2*(step s).g ∧ 2*(step s).g < 2^63) :
    turn (capture s) = capture (step s) := by
  obtain ⟨d,f,g⟩ := selection s o
  have ctrl : (BitVec.ofInt 64 s.d).toInt = s.d :=
    (BitVec.toInt_ofInt _).trans (InvPacked.signed64 _ hd)
  have num := InvPacked.numerator s.f s.g (step s).g (inputs s) (exchange s) g hg
  have a := congrArg Prod.fst (InvPacked.update_eq s.f s.g (inputs s) (exchange s))
  have b := congrArg (BitVec.ofInt 64) num.2.2
  rw [BitVec.ofInt_toInt] at b
  simp only [turn,capture,ctrl]
  simp only [exchange,inputs] at a b num d f
  rw [a,b,num.2.1,f,d,BitVec.ofInt_add]
  have transfer (z : Bool) (x : Int) :
      (if z then -BitVec.ofInt 64 x else BitVec.ofInt 64 x) = BitVec.ofInt 64 (if z then -x else x) := by
    cases z <;> simp only [Bool.false_eq_true,↓reduceIte,BitVec.ofInt_neg]
  rw [transfer]
  rfl

theorem execute (s : State) (o : Odd s) (h : s.d.natAbs ≤ 1200) (n : Nat) (hn : n ≤ 20) :
    loop s n = capture (run (init s) n) := by
  induction n with
  | zero =>
    simp only [loop,start]
    rw [InvPacked.test_first]
    rfl
  | succ n ih =>
    have b := (bounded s (n+1) hn).2.2 (by omega)
    have a := (delta (init s) n).1
    have eq : (init s).d = s.d := rfl
    rw [eq] at a
    rw [loop,ih (by omega),run]
    exact turn_eq _ (odd _ (odd_init s o) n) (by omega) b

def decode (s : State) (n : Nat) : Int × Mat :=
  let r := loop s n
  (r.x1.toInt,⟨takeRow r.x4 n, takeRow r.x5 n⟩)

theorem decoded (s : State) (o : Odd s) (h : s.d.natAbs ≤ 1200) (n : Nat)
    (hn : n = 20 ∨ n = 19) :
    decode s n = ((run s n).d,negate (matrix s n)) := by
  have limit : n ≤ 20 := by omega
  have a := (delta s n).1
  have small := size s n
  have b := fit s n
  obtain ⟨u,v,w,y⟩ := small
  have e := extract n hn _ _ ⟨u,v⟩ b.1
  have f := extract n hn _ _ ⟨w,y⟩ b.2.1
  have d := InvPacked.signed64 (run s n).d (by omega)
  simp only [decode,execute s o h n limit,encoded s n limit,capture,BitVec.toInt_ofInt,d,e,f,negate]

end Fastpq.Security.InvRegisters
