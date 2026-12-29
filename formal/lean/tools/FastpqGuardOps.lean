import FastpqGuardRound
import FastpqGuardText

/-! Instructions 6–86 of square_n. The encoded instructions also drive
the register interpreter. CINC HS consumes C from the previous ADDS,
even when other arithmetic and shifts intervene. -/
namespace Fastpq.Security.GuardOps
open StrictField (Limbs Tight)
open GuardRound (ALU arm)
set_option maxRecDepth 32000
set_option maxHeartbeats 2400000

inductive Op where
  | mul (d n m : Nat)
  | umulh (d n m : Nat)
  | lsl (d n : Nat)
  | adds (d n m : Nat)
  | adc (d n m : Nat)
  | cinc (d n : Nat)
  | extr (d n m : Nat)
  | mask (d n : Nat)
  | madd (d n m a : Nat)
  | shifted (d n m : Nat)

def reg (op d n m : Nat) := op + m*65536 + n*32 + d

def encode : Op → Nat
  | .mul d n m => reg 0x9b007c00 d n m
  | .umulh d n m => reg 0x9bc07c00 d n m
  | .lsl d n => reg 0xd37ff800 d n 0
  | .adds d n m => reg 0xab000000 d n m
  | .adc d n m => reg 0x9a000000 d n m
  | .cinc d n => reg 0x9a803400 d n n
  | .extr d n m => reg (0x93c00000+51*1024) d n m
  | .mask d n => reg (0x92400000+50*1024) d n 0
  | .madd d n m a => reg 0x9b000000 d n m + a*1024
  | .shifted d n m => reg (0x8b400000+51*1024) d n m

def body : List Op := [
  .mul 16 10 9,.lsl 3 10,.mul 4 13 8,.mul 17 13 9,
  .lsl 15 13,.lsl 5 12,.umulh 6 17 14,.mul 17 17 14,
  .umulh 7 14 14,.mul 19 14 14,.mul 20 11 11,.adds 17 17 20,
  .umulh 20 11 11,.adc 6 6 20,.mul 20 16 12,.adds 17 17 20,
  .umulh 20 16 12,.adc 6 6 20,.mul 20 15 12,.adds 19 20 19,
  .umulh 20 15 12,.adc 7 20 7,.mul 20 3 11,.adds 19 19 20,
  .mul 20 4 13,.umulh 3 3 11,.adc 3 7 3,.mul 7 5 11,
  .adds 7 20 7,.umulh 20 16 13,.umulh 4 4 13,.mul 13 16 13,
  .umulh 5 5 11,.adc 4 4 5,.umulh 5 16 14,.mul 16 16 14,
  .lsl 14 14,.adds 16 7 16,.umulh 7 14 12,.adc 4 4 5,
  .mul 5 12 12,.extr 6 6 17,.adds 16 16 6,.mul 6 14 11,
  .cinc 4 4,.adds 5 6 5,.umulh 6 15 11,.mul 15 15 11,
  .umulh 11 14 11,.mul 14 14 12,.umulh 12 12 12,.adc 11 11 12,
  .adds 12 5 13,.adc 11 11 20,.extr 13 4 16,.adds 12 12 13,
  .cinc 11 11,.adds 13 15 14,.mul 14 10 8,.adc 15 6 7,
  .mul 4 14 10,.adds 13 13 4,.umulh 10 14 10,.adc 10 15 10,
  .extr 11 11 12,.adds 11 13 11,.cinc 10 10,.extr 10 10 11,
  .adds 10 19 10,.mask 13 17,.cinc 14 3,.extr 14 14 10,
  .madd 14 14 8 13,.mask 15 16,.mask 12 12,.mask 13 11,
  .mask 10 10,.shifted 15 15 14,.mask 11 14,.shifted 14 12 15,
  .mask 12 15]

theorem sites : (GuardText.squareN.drop 6).take 81 = body.map encode ∧ body.length = 81 := by
  decide +kernel

structure CPU where
  r : Nat → Nat
  c : Nat

def put (s : CPU) (d x : Nat) : CPU :=
  { s with r := fun i => if i = d then x else s.r i }

def step (u : ALU) (s : CPU) : Op → CPU
  | .mul d n m => put s d (u.mul (s.r n) (s.r m))
  | .umulh d n m => put s d (u.high (s.r n) (s.r m))
  | .lsl d n => put s d (u.twice (s.r n))
  | .adds d n m =>
    let z := u.adds (s.r n) (s.r m)
    { put s d z.1 with c := z.2 }
  | .adc d n m => put s d (u.adc (s.r n) (s.r m) s.c)
  | .cinc d n => put s d (u.adc (s.r n) 0 s.c)
  | .extr d n m => put s d (u.extr (s.r n) (s.r m))
  | .mask d n => put s d (u.mask (s.r n))
  | .madd d n m a => put s d (u.madd (s.r n) (s.r m) (s.r a))
  | .shifted d n m => put s d (u.shifted (s.r n) (s.r m))

def view (s : CPU) : Limbs := ⟨s.r 11,s.r 12,s.r 14,s.r 13,s.r 10⟩

def execute (u : ALU) (s : CPU) := body.foldl (step u) s

/-- The first ADDS overwrites the incoming carry before any ADC.
The result therefore depends only on the five input limbs and constants. -/
theorem data (u : ALU) (s : CPU) :
    view (execute u s) = GuardRound.square u (view s) (s.r 8) (s.r 9) := by rfl

theorem preserved (u : ALU) (s : CPU) :
    let t := execute u s
    t.r 0 = s.r 0 ∧ t.r 1 = s.r 1 ∧ t.r 2 = s.r 2 ∧ t.r 8 = s.r 8 ∧ t.r 9 = s.r 9 :=
  ⟨rfl,rfl,rfl,rfl,rfl⟩

theorem correct (s : CPU) (m : s.r 8 = 19) (n : s.r 9 = 38) (h : Tight (view s)) :
    view (execute arm s) = StrictField.sq (view s) := by
  rw [data,m,n,GuardRound.correct _ h]

end Fastpq.Security.GuardOps
