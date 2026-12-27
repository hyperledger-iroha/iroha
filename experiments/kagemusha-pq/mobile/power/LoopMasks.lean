import LoopFold
import PageRank

/-!
The fourteen rows of ten selectors in Plan.extra. Compose the two base
coordinates of each mask before comparing to the original query.
-/
namespace LoopMasks
open Lean.Grind AffinePull MergedPull
variable {K I J : Type} [Field K]

theorem sumBy (n : Nat) (a b : Nat → K) (h : ∀ i, i < n → a i = b i) :
    sum a (List.range n) = sum b (List.range n) := by
  induction n with
  | zero => rfl
  | succ n ih =>
    rw [List.range_succ,sum_append,sum_append,ih (fun i hi => h i (by omega))]
    simp only [sum,h n (by omega)]

theorem splitSum (m n : Nat) (f : Nat → K) :
    sum f (List.range (m+n)) = sum f (List.range m) +
       sum (fun i => f (m+i)) (List.range n) := by
  induction n with
  | zero => simp only [List.range_zero,sum,Semiring.add_zero]
  | succ n ih =>
    rw [← Nat.add_assoc m n 1,List.range_succ,sum_append,ih,List.range_succ (n:=n),sum_append]
    simp only [sum,Semiring.add_zero]
    grind

theorem rows (m n : Nat) (f : Nat → K) :
    sum (fun i => sum (fun j => f (m*i+j)) (List.range m)) (List.range n) =
    sum f (List.range (m*n)) := by
  induction n with
  | zero => simp only [Nat.mul_zero,List.range_zero,sum]
  | succ n ih =>
    rw [List.range_succ,sum_append,ih,Nat.mul_succ,splitSum (m*n) m]
    simp only [sum,Semiring.add_zero]

variable (q : Data I J K) (x : I → K) (c : PageRank.Core K)

def which (t : Nat) :=
  if t < 66 then
    if t%2 = 0 then q.masks.a (t/2) else q.masks.b (t/2)
  else q.masks.pad (t-66)

def coef (t : Nat) :=
  if t < 66 then
    let r := q.rho (t/2)
    if t%2 = 0 then r - (2:K)⁻¹ else r*r - (2:K)⁻¹
  else product q.rho 33 * q.mix (t-66)

/-- Positions 136 through 139 keep their original zeros on both sides. -/
def raw (j : Nat) :=
  if j < 136 then
    let p := which q (j/2)
    if j%2 = 0 then x p.lo else x p.hi
  else 0

def mult (j : Nat) :=
  if j < 136 then
    let a := coef q (j/2)
    if j%2 = 0 then a else a*q.omega
  else 0

def term (i j : Nat) :=
  raw q x (10*i+j) *
    PageRank.pairing (PageRank.row (PageRank.mask (mult q) i)) (PageRank.column c (230+j))

def cells (j : Nat) := raw q x j * mult q j

theorem storage (i j : Nat) (hj : j < 10) :
    term q x c i j = cells q x (10*i+j) := by
  rw [term,PageRank.exception _ _ j hj]
  rfl

def wide (t : Nat) := ext x q.omega (which q t) * coef q t

theorem limbs (t : Nat) (ht : t < 68) :
    cells q x (2*t) + cells q x (2*t+1) = wide q x t := by
  have h₀ : 2*t < 136 := by omega
  have h₁ : 2*t+1 < 136 := by omega
  have a : 2*t/2=t := by omega
  have b : (2*t+1)/2=t := by omega
  have d : 2*t%2=0 := by omega
  have e : (2*t+1)%2≠0 := by omega
  simp only [cells,raw,mult,h₀,h₁,if_true,if_neg e,d,a,b,wide,ext]
  grind

theorem unpad :
    sum (cells q x) (List.range 140) = sum (wide q x) (List.range 68) := by
  rw [splitSum 136 4]
  have tail : sum (fun i => cells q x (136+i)) (List.range 4) = 0 := by
    rw [← sum_zero (K:=K) (List.range 4)]
    apply sumBy
    intro i _
    rw [cells,raw,if_neg (by omega),Semiring.zero_mul]
  rw [tail,Semiring.add_zero,LoopFold.pairSum 68,← sum_plus]
  exact sumBy _ _ _ (limbs q x)

theorem original :
    sum (wide q x) (List.range 68) = maskValue q x := by
  rw [splitSum 66 2,LoopFold.pairSum 33,← sum_plus,maskValue]
  have splitAdd {a b c d : K} (h : a=b) (k : c=d) : a+c=b+d := by rw [h,k]
  apply splitAdd
  · apply sumBy
    intro i hi
    have a : 2*i < 66 := by omega
    have b : 2*i+1 < 66 := by omega
    have d : 2*i/2=i := by omega
    have e : (2*i+1)/2=i := by omega
    have f : 2*i%2=0 := by omega
    have g : (2*i+1)%2≠0 := by omega
    simp only [wide,which,coef,a,b,if_true,d,e,f,if_neg g]
  · apply sumBy
    intro i _
    have a : ¬ 66+i < 66 := by omega
    simp only [wide,which,coef,if_neg a,show 66+i-66=i by omega]
    grind

theorem reconstructed :
    sum (fun i => sum (term q x c i) (List.range 10)) (List.range 14) = maskValue q x := by
  rw [← original,← unpad,← rows 10 14]
  apply sumBy
  intro i _
  exact sumBy _ _ _ (storage q x c i)

#print axioms storage
#print axioms limbs
#print axioms reconstructed
end LoopMasks
