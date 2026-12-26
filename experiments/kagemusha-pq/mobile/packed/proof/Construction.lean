import Cancellation

/-!
End-to-end algebra at fixed sampled rows, fixed linear weights and fixed
evaluation points. A shifted group contributes the same corrected table
to both quotient terms. All outputs are differences of polynomials.
-/
namespace FourLane
open Lean.Grind Coverage Interleave
open UniformMask (Conjugation)
variable {E : Type u} [Field E]

structure Input (E : Type u) where
  columns : Columns E
  weight : E
  shifted : Bool
  extraWeight : E

def points (z w : E) (g : Input E) := if g.shifted then [z,w] else [z]

structure Admissible (s : Conjugation E) (rs : List E) (n : Nat) (z w : E)
    (g : Input E) : Prop where
  capacity : rs.length+2*(points z w g).length ≤ n+1
  lengths : Narrow 4 (n+1) g.columns
  coefficients : ∀ j, j < 4 → Base s (g.columns j)
  equalClaims : ∀ x, x ∈ points z w g → ∀ j, 0 < j → j < 4 → eval (n+1) (g.columns j) x = 0

structure Corrected (s : Conjugation E) (rs : List E) (n : Nat) (z w : E)
    (g : Input E) (p : Coeff E) : Prop where
  bound : Bound (4*(n+1)) p
  fixed : Base s p
  rows : Rows (n+1) p rs
  lanes : ∀ x, x ∈ points z w g → Lanes (n+1) p x
  intact : ∀ j, 0 < j → j < 4 → slice 4 p j = g.columns j

def contribution (n : Nat) (z w : E) (g : Input E) (p : Coeff E) :=
  if g.shifted then combine g.weight g.extraWeight (divide n p z) (divide n p w)
  else combine g.weight 0 (divide n p z) (divide n p z)

def total (n : Nat) (z w : E) : List (Input E × Coeff E) → Coeff E
  | [] => fun _ => 0
  | (g,p)::rest => combine 1 1 (contribution n z w g p) (total n z w rest)

/-- Distinct fourth powers are stronger than distinct sample positions. -/
structure Setting (s : Conjugation E) (rs : List E) (z w : E) : Prop where
  base : ∀ y, y ∈ rs → s.σ y = y
  distinct : (rs.map (fun y => y^4)).Nodup
  primary : s.σ z ≠ z
  secondary : s.σ w ≠ w
  separate : w ≠ s.σ z

theorem prepare_one (s : Conjugation E) (rs : List E) (n : Nat) (z w : E)
    (setting : Setting s rs z w) (g : Input E) (ok : Admissible s rs n z w g) :
    ∃ p, Corrected s rs n z w g p ∧ Vanish rs n (s.σ z) (contribution n z w g p) := by
  have nz (x : E) (hx : x ∈ points z w g) : s.σ x ≠ x := by
    have h : x = z ∨ x = w := by
      unfold points at hx
      split at hx <;> simp at hx <;> grind
    rcases h with rfl|rfl
    · exact setting.primary
    · exact setting.secondary
  obtain ⟨u,_,_,bp,hp,hr,hl,hi⟩ := payload s rs _ _ g.columns ok.capacity
    setting.base setting.distinct nz ok.lengths ok.coefficients ok.equalClaims
  let p := pack 4 (replaceZero g.columns u)
  have zclaim : Lanes (n+1) p z := hl z (by unfold points;split <;> simp)
  have vz : Vanish rs n (s.σ z) (divide n p z) :=
    term_vanish s rs n z setting.base
      ⟨g.weight,z,p,bp,hp,hr,zclaim,zclaim,setting.primary,Ne.symm setting.primary⟩
  refine ⟨p,⟨bp,hp,hr,hl,hi⟩,?_⟩
  unfold contribution
  split
  · next h =>
    have wc : Lanes (n+1) p w := hl w (by simp [points,h])
    have vw : Vanish rs n (s.σ z) (divide n p w) :=
      term_vanish s rs n z setting.base
        ⟨g.extraWeight,w,p,bp,hp,hr,zclaim,wc,setting.secondary,setting.separate⟩
    exact vanish_mix _ _ _ _ _ _ _ vz vw
  · exact vanish_mix _ _ _ _ _ _ _ vz vz

theorem prepare_all (s : Conjugation E) (rs : List E) (n : Nat) (z w : E)
    (setting : Setting s rs z w) (inputs : List (Input E))
    (ok : ∀ g, g ∈ inputs → Admissible s rs n z w g) :
    ∃ data : List (Input E × Coeff E), data.map Prod.fst = inputs ∧
      (∀ item, item ∈ data → Corrected s rs n z w item.1 item.2) ∧
      Vanish rs n (s.σ z) (total n z w data) := by
  induction inputs with
  | nil =>
    exact ⟨[],rfl,by simp,fun _ _ => rfl,fun _ _ => eval_zero _ _,fun _ _ => eval_zero _ _⟩
  | cons g gs ih =>
    obtain ⟨p,c,h⟩ := prepare_one s rs n z w setting g (ok g (by simp))
    obtain ⟨rest,order,cr,hr⟩ := ih (fun t ht => ok t (by simp [ht]))
    refine ⟨(g,p)::rest,?_,?_,vanish_mix _ _ _ _ _ _ _ h hr⟩
    · rw [List.map_cons,order]
    · intro item hi
      rcases List.mem_cons.mp hi with rfl|hi
      · exact c
      · exact cr item hi

/-- The full list of corrected groups preserves its order and every
payload lane. Both additional masks are base-field polynomials with
unchanged samples and unchanged lane evaluations at z. The last equality
quantifies over every coefficient of the aggregate, not only samples. -/
theorem fixed_view (s : Conjugation E) (rs : List E) (n : Nat) (z w a b : E)
    (setting : Setting s rs z w) (det : a*s.σ b-b*s.σ a ≠ 0) (inputs : List (Input E))
    (ok : ∀ g, g ∈ inputs → Admissible s rs n z w g) :
    ∃ data : List (Input E × Coeff E), ∃ u v,
      data.map Prod.fst = inputs ∧
      (∀ item, item ∈ data → Corrected s rs n z w item.1 item.2) ∧
      Mask s rs (n+1) z u ∧ Mask s rs (n+1) z v ∧
      times 4 z (fun i => -total n z w data i) = combine a b u v ∧
      ∀ i, total n z w data i + a * divide n u z i + b * divide n v z i = 0 := by
  obtain ⟨data,order,correct,vanish⟩ := prepare_all s rs n z w setting inputs ok
  obtain ⟨u,v,hu,hv,parts,cancel⟩ := compensate s rs n z a b det setting.base _ vanish
  exact ⟨data,u,v,order,correct,hu,hv,parts,cancel⟩

end FourLane
