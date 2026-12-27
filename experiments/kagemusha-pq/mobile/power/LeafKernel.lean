import LeafQuery

/-!
Specialize separability to inverse-transform weight rows. The start
claim uses recovered coefficients of precisely the same leaf columns
that are read after the two projection rounds.
-/
namespace LeafKernel
open Setup Lean.Grind RankTwo.Rows RankTwo.Transpose FullDomain LeafPads LeafQuery

variable {F K : Type} [Field F] [Field K]

/-- Low index first. The first three probes read payload lanes 1, 2
    and 3. The fourth probe is the complete high-block degree guard. -/
def four (scale u l h : K) : Table K 2
  | (false,false,_) => (scale * l) * u
  | (true,false,_) => (scale * l) * u * u
  | (false,true,_) => (scale * l) * u * u * u
  | (true,true,_) => scale * h

theorem weighted (scale u l h : K) (v : Table K 2) :
    dot 2 v (four scale u l h) =
    scale * ((v (false,false,())*u + v (true,false,())*u^2 + v (false,true,())*u^3) * l) +
    v (true,true,()) * (scale * h) := by
  simp only [dot,total,four]
  grind

structure Parameters (K : Type) [Field K] where
  c : Coset K 23
  t : Vec K 15
  a : Vec K 17
  b : Vec K 6

def kernels (p : Parameters K) : Weights K := fun j =>
  let u := roots 23 p.c.back p.c.undo (digits 23 j)
  four p.c.scale u (product u 15 4 p.t)
    (product u 17 1 p.a * (product u 6 (2^17) p.b - zeroWeight 6 p.b))

def input (p : Parameters K) (y : Table K 23) (v : Table K 2) :=
  let f := recover p.c y
  masked 6 15 p.t (v (false,false,())) (v (true,false,())) (v (false,true,())) f +
    v (true,true,()) * high 6 17 p.a p.b f

theorem matchRow (p : Parameters K) (y : Table K 23) (v : Table K 2) :
    dot 23 y (fun i => dot 2 v (kernels p (number 23 i))) = input p y v := by
  unfold input
  rw [← joint]
  congr 1
  funext i
  simp only [kernels,digits_number,weighted]

private theorem dot_sum (n : Nat) (v : Table K 2) (z : Weights K) :
    dot 2 v (fun l => partialSum (fun j => z j l) n) =
      partialSum (fun j => dot 2 v (z j)) n := by
  induction n with
  | zero =>
    simp only [partialSum,dot,total,Semiring.mul_zero,Semiring.add_zero]
  | succ n ih =>
    simp only [partialSum]
    rw [dot_add,ih]

variable (e : Extension F K) (p : Parameters K) (w : Weights K) (x : Columns F)

def words (e : Extension F K) (x : Columns F) (g : Nat) : Table K 23 :=
  asCube 23 (fun j => e.inject (x g j))

theorem oneGroup (g : Nat) :
    dot 2 (w g) (probes e (2^23) (kernels p) x g) =
      input p (words e x g) (w g) := by
  let z := fun j l => e.inject (x g j) * kernels p j l
  change dot 2 (w g) (fun l => partialSum (fun j => z j l) (2^23)) = _
  rw [dot_sum,←matchRow]
  rw [← enumerate 23 (fun j => dot 2 (w g) (z j))]
  unfold dot
  congr 1
  funext i
  exact dot_scale 2 (w g) (kernels p (number 23 i)) (e.inject (x g (number 23 i)))

theorem start :
    FourFold.value 2 (padded w) (padded (probes e (2^23) (kernels p) x)) =
      partialSum (fun g => input p (words e x g) (w g)) 72 := by
  have eq (b : Bits 7) :
      dot 2 (padded w b) (padded (probes e (2^23) (kernels p) x) b) =
        if number 7 b < 72 then input p (words e x (number 7 b)) (w (number 7 b)) else 0 := by
    unfold padded
    split
    · exact oneGroup _ _ _ _ _
    · simp only [dot,total,Semiring.mul_zero,Semiring.add_zero]
  unfold FourFold.value
  rw [funext eq,enumerate 7 (fun g => if g < 72 then input p (words e x g) (w g) else 0)]
  exact truncate _ _ _ (by decide)

/-- Exact identity between the honest packet replay, starting from
    recovered low and high coefficient claims, and the terminal readout
    on the individual phase words. The same last column supplies pads. -/
theorem wallet (s : Vec K 2) (inv : F) (odd : (2:K) ≠ 0) :
    let v := padded (probes e (2^23) (kernels p) x)
    let t := pack e (mean inv (x 71))
    let f := phase e (2^23) (coefficient e s inv w (kernels p)) x
    replay 2 (partialSum (fun g => input p (words e x g) (w g)) 72)
      (FourFold.packet 2 (padded w) v s t 0) s =
      f 0 36 + f 36 7 + f 43 29 := by
  dsimp only
  rw [← start]
  exact LeafQuery.wallet e s inv w (kernels p) x odd

#print axioms weighted
#print axioms matchRow
#print axioms oneGroup
#print axioms start
#print axioms wallet
end LeafKernel
