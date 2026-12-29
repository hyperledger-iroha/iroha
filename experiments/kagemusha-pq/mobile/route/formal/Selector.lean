import Gap

/-!
Each selector is constant on blocks of 256 rows. Interpolating inside
a block leaves that selector unchanged. The degree bound on each
unselected gate line is an explicit hypothesis.
-/
namespace Route.Selector
open Lean.Grind Gap
variable {E I : Type} [Field E]

def pair (f : Nat → E) (r : E) (j : Nat) :=
  f (2*j) + r * (f (2*j+1) - f (2*j))

def collapse (f : Nat → E) : List E → Nat → E
  | [] => f
  | x :: xs => collapse (pair f x) xs

theorem constant_block (g : Nat → E) (xs : List E) (n : Nat) :
    collapse (fun j => g (j / (2^xs.length * n))) xs =
      (fun j => g (j/n)) := by
  induction xs with
  | nil => simp [collapse]
  | cons x xs ih =>
    rw [collapse]
    have step : pair (fun j => g (j / (2^(x::xs).length * n))) x =
        (fun j => g (j / (2^xs.length * n))) := by
      funext j
      simp only [List.length_cons, Nat.pow_succ, Nat.mul_comm _ 2,
        Nat.mul_assoc, ← Nat.div_div_eq_div_mul, pair]
      have a : 2*j/2=j := by omega
      have b : (2*j+1)/2=j := by omega
      rw [a,b]
      grind
    rw [step,ih]

theorem eight (g : Nat → E) (xs : List E) (h : xs.length = 8) :
    collapse (fun j => g (j / 256)) xs = g := by
  have t := constant_block g xs 1
  simpa [h] using t

theorem no_eighth (indices : List I) (weight : I → E) (gate : I → Polynomial E)
    (h : ∀ i, below (gate i) 8) :
    coeff (indices.flatMap (fun i => product [(0, weight i)] (gate i))) 8 = 0 := by
  apply coeff_absent
  intro term ht
  obtain ⟨i,_,hi⟩ := List.mem_flatMap.mp ht
  have hw : below [(0, weight i)] 1 := by simp [below]
  exact below_product hw (h i) (by decide) term hi

theorem mask_update (q a b r beta : E) :
    (q+(a+b))*(r-beta) = q*(r-beta) + (a*(r-beta)+b*(r-beta)) := by
  grind

theorem mask_fiber (q b m : E) : ∃ a, q+(a+b)=m ∧ ∀ c, q+(c+b)=m → c=a := by
  refine ⟨m-q-b, ?_, ?_⟩
  · grind
  · intro c hc
    grind
end Route.Selector
