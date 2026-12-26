import Base

/-! Constructive base-field interpolation at distinct fourth powers.
Each protected conjugate pair adds precisely two coefficient slots. -/
namespace FourLane
open Lean.Grind Coverage Interleave
open UniformMask (Conjugation)
variable {E : Type u} [Field E]

theorem widen (n m : Nat) (p : Coeff E) (x : E) (b : Bound n p) (le : n ≤ m) :
    eval m p x = eval n p x := by
  induction m with
  | zero =>
    rw [show n = 0 by omega]
  | succ m ih =>
    by_cases e : n = m+1
    · rw [e]
    · rw [eval, ih (by omega), b m (by omega)]
      grind

theorem eval_linear (n : Nat) (p : Coeff E) (a x : E) (b : Bound n p) :
    eval (n+1) (times 1 a p) x = (x-a) * eval n p x := by
  have hi : tail (times 1 a p) 1 = fun i => p i - a*tail p 1 i := by
    funext i
    unfold tail times
    rw [if_pos (by omega),show 1+i-1=i by omega]
  have pad := widen n (n+1) p x b (by omega)
  rw [head_eval] at pad
  rw [head_eval, hi, eval_sub_scale, times, if_neg (by omega)]
  grind

def step (a c : E) (p : Coeff E) : Coeff E :=
  fun i => if i = 0 then c + times 1 a p 0 else times 1 a p i

theorem step_eval (a c : E) (p : Coeff E) (n : Nat) (b : Bound n p) (x : E) :
    eval (n+1) (step a c p) x = c + (x-a)*eval n p x := by
  have hi : tail (step a c p) 1 = tail (times 1 a p) 1 := by
    funext i
    unfold tail step
    rw [if_neg (by omega)]
  rw [← eval_linear n p a x b, head_eval, head_eval, hi, step, if_pos rfl]
  grind

theorem step_base (s : Conjugation E) (a c : E) (p : Coeff E) (ha : s.σ a = a)
    (hc : s.σ c = c) (hp : Base s p) : Base s (step a c p) := by
  intro i
  unfold Base at hp
  unfold step times
  split <;> split <;> simp only [s.plus,sub,s.times,s.zero,ha,hc,hp]

theorem interpolate (s : Conjugation E) (rs : List E) (f : E → E)
    (base : ∀ y, y ∈ rs → s.σ y = y)
    (distinct : (rs.map (fun y => y^4)).Nodup)
    (target : ∀ y, y ∈ rs → s.σ (f y) = f y) :
    ∃ p, Bound rs.length p ∧ Base s p ∧ ∀ y, y ∈ rs → eval rs.length p (y^4) = f y := by
  induction rs generalizing f with
  | nil => exact ⟨fun _ => 0,fun _ _ => rfl, fun _ => s.zero, by simp⟩
  | cons y ys ih =>
    rw [List.map_cons, List.nodup_cons] at distinct
    have h (x : E) (hx : x ∈ ys) : x^4 ≠ y^4 := by
      intro e
      exact distinct.1 (List.mem_map.mpr ⟨x,hx,e⟩)
    have by₀ : s.σ (y^4) = y^4 := by rw [power,base y (by simp)]
    have fy := target y (by simp)
    let g := fun x => (f x-f y)/(x^4-y^4)
    have hg (x : E) (hx : x ∈ ys) : s.σ (g x) = g x := by
      have ne := h x hx
      apply base_div
      · rw [sub, target x (by simp [hx]), fy]
      · rw [sub,by₀,power,base x (by simp [hx])]
      · grind
    obtain ⟨p,bp,b,r⟩ := ih g (fun x hx => base x (by simp [hx])) distinct.2 hg
    refine ⟨step (y^4) (f y) p,?_,step_base s _ _ p by₀ fy b,?_⟩
    · intro i hi
      rw [List.length_cons] at hi
      rw [step, if_neg (by omega)]
      exact times_bound 1 ys.length _ p bp _ hi
    · intro x hx
      rw [List.length_cons,step_eval _ _ _ _ bp]
      rcases List.mem_cons.mp hx with rfl|hx
      · grind
      · rw [r x hx]
        unfold g
        have ne := h x hx
        grind

def pair (s : Conjugation E) (z : E) (p : Coeff E) := times 1 z (times 1 (s.σ z) p)

theorem pair_base (s : Conjugation E) (z : E) (p : Coeff E) (hp : Base s p) :
    Base s (pair s z p) := by
  intro i
  unfold Base at hp
  unfold pair times
  cases i with
  | zero =>
    simp only [show ¬ 1 ≤ 0 by decide, if_false, sub, s.times, s.zero, s.twice, hp]
    grind
  | succ i =>
    simp only [show 1 ≤ i+1 by omega,if_true,Nat.add_sub_cancel]
    split <;> simp only [sub,s.times,s.zero,s.twice,hp] <;> grind

theorem pair_eval (s : Conjugation E) (z : E) (p : Coeff E) (n : Nat) (b : Bound n p)
    (x : E) :
    eval (n+2) (pair s z p) x = (x-z)*(x-s.σ z)*eval n p x := by
  rw [pair, eval_linear _ _ _ _ (times_bound 1 n _ p b), eval_linear _ _ _ _ b]
  grind

theorem pair_ne (s : Conjugation E) (z x : E) (nonbase : s.σ z ≠ z)
    (fixed : s.σ x = x) : (x-z)*(x-s.σ z) ≠ 0 := by
  have twice := s.twice z
  have low : x ≠ z := by grind
  have high : x ≠ s.σ z := by grind
  grind

/-- Starting from a Newton interpolation, multiply by conjugate factors
in pairs. The target is divided by their nonzero values on the rows. -/
theorem protected_rows (s : Conjugation E) (rs zs : List E) (f : E → E)
    (base : ∀ y, y ∈ rs → s.σ y = y)
    (distinct : (rs.map (fun y => y^4)).Nodup)
    (target : ∀ y, y ∈ rs → s.σ (f y) = f y)
    (nonbase : ∀ z, z ∈ zs → s.σ z ≠ z) :
    let n := rs.length + 2*zs.length
    ∃ p, Bound n p ∧ Base s p ∧ (∀ z, z ∈ zs → eval n p z = 0) ∧
      ∀ y, y ∈ rs → eval n p (y^4) = f y := by
  induction zs generalizing f with
  | nil => simpa using interpolate s rs f base distinct target
  | cons z zs ih =>
    let g := fun y => f y / ((y^4-z)*(y^4-s.σ z))
    have nz := nonbase z (by simp)
    have fixed (y : E) (hy : y ∈ rs) : s.σ (y^4) = y^4 := by rw [power,base y hy]
    have hg (y : E) (hy : y ∈ rs) : s.σ (g y) = g y := by
      apply base_div s _ _ (target y hy) _ (pair_ne s z _ nz (fixed y hy))
      rw [s.times,sub,sub,fixed y hy,s.twice]
      grind
    obtain ⟨p,b,hp,e,r⟩ := ih g hg (fun u hu => nonbase u (by simp [hu]))
    dsimp only
    rw [List.length_cons, show rs.length+2*(zs.length+1) = rs.length+2*zs.length+2 by omega]
    refine ⟨pair s z p, times_bound 1 _ _ _ (times_bound 1 _ _ p b),pair_base s z p hp,?_,?_⟩
    · intro x hx
      rw [pair_eval s _ _ _ b]
      rcases List.mem_cons.mp hx with rfl|hx
      · grind
      · rw [e x hx];grind
    · intro y hy
      rw [pair_eval s _ _ _ b,r y hy]
      unfold g
      have h := pair_ne s z _ nz (fixed y hy)
      grind

end FourLane
