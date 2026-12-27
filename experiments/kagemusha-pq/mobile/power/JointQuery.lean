import PowerFold

/-!
Count matches of the joint equation after the packet and both U claims
are fixed. The coins are sampled independently over the full field.
The count includes any matches subsequently discarded by the guards.
-/
namespace JointQuery
open Setup Lean.Grind RankTwo.Transpose.DegreeCount
open scoped Classical
variable {K : Type} [Field K]

def linear : (n : Nat) → Vec K n → Vec K n → K
  | 0, _, _ => 0
  | n+1, (a,t), (x,r) => a*x + linear n t r

/-- One field draw per discrepancy. The unweighted residual is fixed. -/
def equation (n : Nat) (z : K) (read target r : Vec K n) : Prop :=
  z + linear n read r = linear n target r

variable (d : Alphabet K)

noncomputable def matchesAt (n : Nat) (z : K) (a b : Vec K n) :=
  (grid d n).countP (fun r => decide (equation n z a b r))

private theorem once (x y s t : K) (h : x ≠ y) (l : List K) (nd : l.Nodup) :
    l.countP (fun a => decide (x*a+s = y*a+t)) ≤ 1 := by
  induction l with
  | nil => simp
  | cons a l ih =>
    obtain ⟨ha,hl⟩ := List.nodup_cons.mp nd
    rw [List.countP_cons]
    by_cases eq : x*a+s = y*a+t
    · have rest : l.countP (fun b => decide (x*b+s = y*b+t)) = 0 := by
        apply List.countP_eq_zero.mpr
        intro b hb eb
        have hv := _root_.of_decide_eq_true eb
        have inv := Field.mul_inv_cancel (show x-y ≠ 0 by grind)
        have same : b=a := by grind
        exact ha (same ▸ hb)
      simp [rest,eq]
    · simpa [eq] using ih hl

/-- At most one field value works when the first coordinate differs. -/
theorem sparse (n : Nat) (z x y : K) (a b : Vec K n) (ne : x ≠ y) :
    matchesAt d (n+1) z (x,a) (y,b) ≤ q d ^ n := by
  let p : K × Vec K n → Bool := fun r => decide (equation (n+1) z (x,a) (y,b) r)
  have per (r : Vec K n) :
      (d.elems.map (fun u => (u,r))).countP p ≤ 1 := by
    rw [List.countP_map]
    have h := once x y (z + linear n a r) (linear n b r) ne d.elems d.once
    have f : p ∘ (fun u => (u,r)) =
        fun u => decide (x*u+(z+linear n a r) = y*u+linear n b r) := by
      funext u
      simp only [p, Function.comp_apply,equation,linear]
      grind
    rw [f]
    exact h
  have over (l : List (Vec K n)) :
      (l.flatMap (fun r => d.elems.map (fun u => (u,r)))).countP p ≤ l.length := by
    induction l with
    | nil => simp
    | cons r rs ih =>
      rw [List.flatMap_cons,List.countP_append,List.length_cons]
      have bound := per r
      omega
  rw [matchesAt,grid,← grid_size]
  exact over _

theorem equalHead (n : Nat) (z x : K) (a b : Vec K n) :
    matchesAt d (n+1) z (x,a) (x,b) = matchesAt d n z a b * q d := by
  let p : K × Vec K n → Bool := fun r => decide (equation (n+1) z (x,a) (x,b) r)
  let t := fun r => decide (equation n z a b r)
  have per (r : Vec K n) :
      (d.elems.map (fun u => (u,r))).countP p = if t r then q d else 0 := by
    rw [List.countP_map]
    have f : p ∘ (fun u => (u,r)) = fun _ => t r := by
      funext u
      simp only [p,t,Function.comp_apply,equation,linear]
      grind
    rw [f]
    cases e : t r <;> simp [q]
  have over (l : List (Vec K n)) :
      (l.flatMap (fun r => d.elems.map (fun u => (u,r)))).countP p =
      l.countP t * q d := by
    induction l with
    | nil => simp
    | cons r rs ih =>
      rw [List.flatMap_cons,List.countP_append,List.countP_cons,ih,per,Nat.add_mul]
      cases e : t r <;> simp [Nat.add_comm]
  rw [matchesAt,grid]
  exact over _

theorem bound (n : Nat) (z : K) (a b : Vec K n) (bad : z ≠ 0 ∨ a ≠ b) :
    matchesAt d n z a b * q d ≤ q d ^ n := by
  induction n with
  | zero =>
    obtain ⟨⟩ := a
    obtain ⟨⟩ := b
    have h : z ≠ 0 := by grind
    simp [matchesAt,grid,equation,linear,Semiring.add_zero,h]
  | succ n ih =>
    obtain ⟨x,a⟩ := a
    obtain ⟨y,b⟩ := b
    rw [Nat.pow_succ]
    by_cases e : x=y
    · subst y
      rw [equalHead]
      exact Nat.mul_le_mul_right _ (ih a b (by grind))
    · exact Nat.mul_le_mul_right _ (sparse d n z x y a b e)

#print axioms bound

/-- Two U values, the twelve base-field root coordinates after embedding,
and the leaf readout. The last 13 slots are ordered as in transcript::read. -/
def entries (x y : K) (r : Vec K 13) : Vec K 15 := (x,y,r)

/-- The left side is affine in the committed coordinates after the two
U claims and all 15 mixing coordinates have been fixed. -/
def left (x y a b v w t m : K) (rootsAndLeaf : Vec K 13) (r : Vec K 15) :=
  m - t + a*v + b*w + linear 15 (entries x y rootsAndLeaf) r

def right (a b next : K) (targets : Vec K 13) (r : Vec K 15) :=
  next + linear 15 (entries a b targets) r

theorem correspondence (x y a b v w t m next : K)
    (seen claimed : Vec K 13) (r : Vec K 15) :
    left x y a b v w t m seen r = right a b next claimed r ↔
    equation 15 (m - t + a*v + b*w - next)
      (entries x y seen) (entries a b claimed) r := by
  unfold left right equation
  grind

/-- One bound for all 15 coordinates and the constant. Counts are
unconditional over fresh draws before any 0/1 guard. -/
theorem joint (x y a b v w t m next : K) (seen claimed : Vec K 13)
    (bad : x ≠ a ∨ y ≠ b ∨ seen ≠ claimed ∨ x*v + y*w - t + m ≠ next) :
    (grid d 15).countP (fun r =>
      decide (left x y a b v w t m seen r = right a b next claimed r)) * q d
        ≤ q d ^ 15 := by
  have f : (fun r => decide (left x y a b v w t m seen r = right a b next claimed r)) =
      fun r => decide (equation 15 (m - t + a*v + b*w - next)
        (entries x y seen) (entries a b claimed) r) := by
    funext r
    exact Bool.eq_iff_iff.mpr (by simp only [decide_eq_true_eq,correspondence])
  rw [f]
  apply bound d 15
  by_cases h : entries x y seen = entries a b claimed
  · have same : x = a ∧ y = b ∧ seen = claimed := by
      change (x,y,seen) = (a,b,claimed) at h
      exact Prod.mk.inj h |>.imp_right Prod.mk.inj
    left
    grind
  · exact Or.inr h

/-- Complete honest replay including the endpoint and all common roots. -/
theorem honest (odd : (2:K) ≠ 0)
    (u v : PowerFold.Lanes K 1 33) (z : Table K 33)
    (r : Vec K 33) (pads : Vec (K × K) 33) (targets : Vec K 13)
    (mix : Vec K 15) (ok : PowerFold.value 1 33 u v z = 0) :
    let x := mle 33 (u (false,())) r
    let y := mle 33 (u (true,())) r
    let next := Setup.replay 33 0 (PowerFold.packet 1 33 u v z r pads 0) r
    left x y x y (mle 33 (v (false,())) r) (mle 33 (v (true,())) r)
      (mle 33 z r) (PowerFold.carry 33 r pads 0) targets mix =
    right x y next targets mix := by
  have replay := PowerFold.check odd 1 33 u v z r pads 0
  rw [ok,Semiring.mul_zero,Semiring.add_zero] at replay
  dsimp only
  rw [replay]
  simp only [left,right,PowerFold.terminal,total]
  grind

#print axioms correspondence
#print axioms joint
#print axioms honest
end JointQuery
