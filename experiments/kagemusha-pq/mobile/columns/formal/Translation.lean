import Std

/-!
Fiber translation for the linear part of the byte-tail model.
All matrix entries are unrestricted. No sampler is modeled here.
-/
namespace Translation
open Lean.Grind

abbrev q : Nat := 2^64 - 2^32 + 1
abbrev Byte := Fin 256

theorem distinct_mod (a b : Byte) (h : a ≠ b) : a.val % q ≠ b.val % q := by
  have big : 256 < q := by decide
  rw [Nat.mod_eq_of_lt (Nat.lt_trans a.isLt big), Nat.mod_eq_of_lt (Nat.lt_trans b.isLt big)]
  exact fun e => h (Fin.ext e)

variable {F : Type} [Field F] {m n : Nat}
abbrev Matrix (F : Type) (m n : Nat) := Fin m → Fin n → F

def eval (d : Fin n → F) (A : Matrix F m n) (i : Fin m) : F :=
  ((List.finRange n).map fun k => A i k * d k).sum

def Fiber (d : Fin n → F) (y : Fin m → F) := {A : Matrix F m n // eval d A = y}

private theorem noDup (n : Nat) : (List.finRange n).Nodup := by
  rw [List.Nodup, List.pairwise_iff_getElem]
  intro i j hi hj hij
  rw [List.getElem_finRange, List.getElem_finRange]
  exact fun h => Nat.ne_of_lt hij (congrArg Fin.val h)

/-- A single changed summand changes the sum by its increment. -/
private theorem update_sum (f g : Fin n → F) (j : Fin n) (z : F)
    (atJ : g j = f j + z) (away : ∀ k, k ≠ j → g k = f k)
    (l : List (Fin n)) (nd : l.Nodup) (mem : j ∈ l) :
    (l.map g).sum = (l.map f).sum + z := by
  induction l with
  | nil => contradiction
  | cons a l ih =>
    obtain ⟨absent, tail⟩ := List.nodup_cons.mp nd
    rw [List.map_cons, List.map_cons, List.sum_cons, List.sum_cons]
    by_cases aj : a = j
    · subst a
      have rest : l.map g = l.map f := List.map_congr_left fun k hk =>
        away k (fun e => absent (e ▸ hk))
      rw [atJ, rest]
      grind
    · rw [away a aj, ih tail ((List.mem_cons.mp mem).resolve_left (Ne.symm aj))]
      grind

/-- Translate just column j by (t - s) / d[j]. -/
def move (d : Fin n → F) (j : Fin n) (s t : Fin m → F) (A : Matrix F m n)
    (i : Fin m) (k : Fin n) : F :=
  if k = j then A i k + (t i - s i) * (d j)⁻¹ else A i k

def transport (d : Fin n → F) (j : Fin n) (nz : d j ≠ 0) (s t : Fin m → F)
    (A : Fiber d s) : Fiber d t :=
  ⟨move d j s t A.val, by
    funext i
    have step : eval d (move d j s t A.val) i = eval d A.val i + (t i - s i) := by
      apply update_sum _ _ j _ _ _ _ (noDup n) (List.mem_finRange j)
      · simp only [move, if_true]
        rw [Semiring.right_distrib, Semiring.mul_assoc, Field.inv_mul_cancel nz, Semiring.mul_one]
      · intro k h
        simp only [move, if_neg h]
    rw [step, A.property]
    grind⟩

theorem undo (d : Fin n → F) (j : Fin n) (nz : d j ≠ 0) (s t : Fin m → F) :
    Function.LeftInverse (transport d j nz t s) (transport d j nz s t) := by
  intro A
  apply Subtype.ext
  funext i k
  change move d j t s (move d j s t A.val) i k = A.val i k
  unfold move
  split <;> grind

/-- The two directions are explicitly inverse on matrices in the fibers. -/
theorem equal_fibers (u v : Fin n → F) (ne : u ≠ v) (s t : Fin m → F) :
    let d := fun k => u k - v k
    ∃ f : Fiber d s → Fiber d t, ∃ g : Fiber d t → Fiber d s,
      Function.LeftInverse g f ∧ Function.LeftInverse f g := by
  let d := fun k => u k - v k
  have pivot : ∃ j, d j ≠ 0 := by
    apply Classical.byContradiction
    intro h
    apply ne
    funext j
    have eq : u j - v j = 0 := Classical.byContradiction fun hj => h ⟨j, hj⟩
    grind
  obtain ⟨j, nz⟩ := pivot
  exact ⟨_, _, undo d j nz s t, undo d j nz t s⟩

def embed (F : Type) [Field F] (a : Fin n → Byte) (k : Fin n) : F :=
  OfNat.ofNat (a k).val

theorem byte_fibers [IsCharP F q] (u v : Fin n → Byte) (ne : u ≠ v) (s t : Fin m → F) :
    let d := fun k => embed F u k - embed F v k
    ∃ f : Fiber d s → Fiber d t, ∃ g : Fiber d t → Fiber d s,
      Function.LeftInverse g f ∧ Function.LeftInverse f g := by
  apply equal_fibers (embed F u) (embed F v) _ s t
  intro h
  apply ne
  funext k
  have eq := congrFun h k
  unfold embed at eq
  exact Classical.byContradiction fun hj =>
    distinct_mod _ _ hj ((IsCharP.ofNat_ext_iff q).mp eq)

#print axioms distinct_mod
#print axioms equal_fibers
#print axioms byte_fibers
end Translation
