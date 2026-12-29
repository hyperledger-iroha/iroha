import FastpqInvFinal
import FastpqInvExtract

/-! Nine spills followed by a single sign-corrected row. Only the proof
uses the unbounded divstep recurrence. Evaluation uses packed registers. -/
namespace Fastpq.Security.InvLoop
open InvMatrix InvSteps InvResidue
open SignatureInput (invert)
set_option maxHeartbeats 2400000
set_option maxRecDepth 16384
set_option exponentiation.threshold 1024

structure Frame where
  s : State
  u : Int
  v : Int

def signed (r : InvMatrix.Row) (s : State) :=
  InvExtract.extracted r.a r.b s.f s.g

def loose (r : InvMatrix.Row) (a : Frame) :=
  InvFold.loose (InvLinear.combine false r.a r.b a.u a.v)

def spill (a : Frame) (d : Int) (m : Mat) : Frame :=
  ⟨⟨d,signed m.x a.s,signed m.y a.s⟩,loose m.x a,loose m.y a⟩

def advance (a : Frame) : Frame :=
  let t := InvCombine.batch a.s
  spill a t.1 t.2

def last (a : Frame) :=
  InvFinal.value (InvCombine.batch a.s).2.x a.s a.u a.v

/-- The counter is the number of taken B.NE back edges still to run. -/
def evaluate (a : Frame) : Nat → Int
  | 0 => last a
  | k+1 => evaluate (advance a) k

def Holds (z n : Nat) (a : Frame) : Prop :=
  a.s = run (initial z) n ∧ Trace (matrix (initial z) n) a.u a.v

theorem batch (z n : Nat) (limit : n ≤ 531) :
    let s := run (initial z) n
    InvCombine.batch s = ((run s 59).d,matrix s 59) := by
  apply InvCombine.batch_eq _ (odd _ (started z).1 n)
  have d := (delta (initial z) n).1
  change _ ≤ 1+2*n at d
  omega

theorem pair (s : State) (o : Odd s) (b : Small s (2^255)) :
    let t := run s 59
    let m := matrix s 59
    (⟨t.d,signed m.x s,signed m.y s⟩ : State) = t := by
  have h := result s o 59
  have f := fit s 59
  have c := small s _ b 59
  have l := InvExtract.exact_shift (matrix s 59).x.a (matrix s 59).x.b s.f s.g f.1.1
    ⟨Int.le_of_lt b.1,b.2.1⟩ ⟨Int.le_of_lt b.2.2.1,b.2.2.2⟩ (run s 59).f h.1 ⟨Int.le_of_lt c.1,c.2.1⟩
  have r := InvExtract.exact_shift (matrix s 59).y.a (matrix s 59).y.b s.f s.g f.2.1.1
    ⟨Int.le_of_lt b.1,b.2.1⟩ ⟨Int.le_of_lt b.2.2.1,b.2.2.2⟩ (run s 59).g h.2 ⟨Int.le_of_lt c.2.2.1,c.2.2.2⟩
  dsimp only [signed]
  rw [l,r]

theorem row {m : Mat} {a : Frame} (h : Trace m a.u a.v)
    (r : InvMatrix.Row) (b : r.a.natAbs+r.b.natAbs ≤ 2^59) :
    Weight (loose r a) (times r m) := by
  unfold loose
  rw [InvLinear.exact_sum false r.a r.b a.u a.v b h.1.1 h.2.1]
  exact updated h r b

theorem step59 {z n : Nat} {a : Frame} (h : Holds z n a) (limit : n ≤ 531) :
    Holds z (n+59) (advance a) := by
  have f := fit (run (initial z) n) 59
  unfold Holds advance
  rw [h.1,batch _ _ limit,InvSteps.append,InvMatrix.append]
  refine ⟨?_,row (a := a) h.2 (matrix (run (initial z) n) 59).x f.1.1,
    row (a := a) h.2 (matrix (run (initial z) n) 59).y f.2.1.1⟩
  dsimp only [spill]
  rw [h.1]
  exact pair _ (odd _ (started z).1 n) (small _ _ (started z).2 n)

theorem remaining {z n : Nat} {a : Frame} (h : Holds z n a)
    (k : Nat) (count : n+59*(k+1) = 590) : evaluate a k = (invert z : Int) := by
  induction k generalizing a n with
  | zero =>
    rw [evaluate,last,h.1,batch _ _ (by omega)]
    exact InvFinal.completed z n (by omega) a.u a.v h.2
  | succ k ih =>
    rw [evaluate]
    exact ih (step59 h (by omega)) (by omega)

theorem reciprocal (z : Nat) :
    evaluate ⟨initial z,0,InvSetup.seed⟩ 9 = (invert z : Int) :=
  remaining (z := z) (a := ⟨initial z,0,InvSetup.seed⟩) (n := 0) ⟨rfl,start⟩ 9 rfl

end Fastpq.Security.InvLoop
