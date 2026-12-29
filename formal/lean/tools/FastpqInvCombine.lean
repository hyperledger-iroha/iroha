import FastpqInvBatch

/-! Interleaved products at 1915–1922 and the MNEG / MSUB group at
2013–2020. The first two signed matrices already carry two minus signs.
The final four negated products remove the third. -/
namespace Fastpq.Security.InvCombine
open InvSteps InvMatrix InvBlock InvRegisters InvBatch
set_option maxRecDepth 8192
set_option maxHeartbeats 1600000

def pair (minus : Bool) (r : InvMatrix.Row) (a b : Int) : Int :=
  let p := word r.a * word a
  let q := word r.b * word b
  (if minus then -p + -q else p+q).toInt

def multiply (minus : Bool) (n m : Mat) : Mat :=
  let row := fun r => InvMatrix.Row.mk (pair minus r m.x.a m.y.a) (pair minus r m.x.b m.y.b)
  ⟨row n.x,row n.y⟩

def limit (t : Mat) := Fits t (2^40) ∨ Fits t (2^59)

private theorem half (minus : Bool) (r : InvMatrix.Row) (a b : Int)
    (h : -(2^59) ≤ dot r a b ∧ dot r a b ≤ 2^59) :
    pair minus (negative r) (if minus then a else -a) (if minus then b else -b) = dot r a b := by
  have eq := InvPacked.signed64 (dot r a b) (by omega)
  cases minus <;> simp only [pair,word,negative,← BitVec.ofInt_mul,← BitVec.ofInt_neg,
    ← BitVec.ofInt_add,Bool.false_eq_true,↓reduceIte,BitVec.toInt_ofInt]
  · rw [Int.neg_mul_neg,Int.neg_mul_neg]
    exact eq
  · rw [show -(-r.a*a) + -(-r.b*b) = dot r a b by unfold dot; grind]
    exact eq

theorem composed (minus : Bool) (n m : Mat) (h : limit (compose n m)) :
    multiply minus (negate n) (if minus then m else negate m) = compose n m := by
  have mag (r : InvMatrix.Row) (a b : Int) (e : Size ⟨a,b⟩ (2^40) ∨ Size ⟨a,b⟩ (2^59))
      (x y : Int) (eq : dot r x y = a ∨ dot r x y = b) :
      -(2^59) ≤ dot r x y ∧ dot r x y ≤ 2^59 := by
    unfold Size at e
    simp only at e
    omega
  have first := Or.imp (fun u => u.1) (fun u => u.1) h
  have second := Or.imp (fun u => u.2.1) (fun u => u.2.1) h
  have a := half minus n.x m.x.a m.y.a (mag n.x _ _ first _ _ (.inl rfl))
  have b := half minus n.x m.x.b m.y.b (mag n.x _ _ first _ _ (.inr rfl))
  have c := half minus n.y m.x.a m.y.a (mag n.y _ _ second _ _ (.inl rfl))
  have d := half minus n.y m.x.b m.y.b (mag n.y _ _ second _ _ (.inr rfl))
  cases minus <;> simp only [Bool.false_eq_true,↓reduceIte] at a b c d ⊢ <;>
    simp only [multiply,negate,compose,times,negative] at a b c d ⊢ <;> rw [a,b,c,d]

def batch (s : State) : Int × Mat :=
  let a := hop s
  let b := hop a.1
  let c := decode b.1 19
  (c.1,multiply true c.2 (multiply false b.2 a.2))

theorem batch_eq (s : State) (o : Odd s) (d : s.d.natAbs ≤ 1081) :
    batch s = ((run s 59).d,matrix s 59) := by
  obtain ⟨a,b,c⟩ := chunks s o d
  have h : matrix s 40 = compose (matrix (run s 20) 20) (matrix s 20) :=
    InvMatrix.append s 20 20
  have j : matrix s 59 = compose (matrix (run s 40) 19) (matrix s 40) :=
    InvMatrix.append s 40 19
  have x := composed false (matrix (run s 20) 20) (matrix s 20)
    (by rw [← h]; exact .inl (fit _ _))
  have y := composed true (matrix (run s 40) 19) (matrix s 40)
    (by rw [← j]; exact .inr (fit _ _))
  simp only [Bool.false_eq_true,↓reduceIte,← h,← j] at x y
  simp only [batch,a,b,c,x,y]

end Fastpq.Security.InvCombine
