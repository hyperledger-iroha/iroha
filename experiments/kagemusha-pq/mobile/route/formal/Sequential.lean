import Composition

/-!
Count two sequential batches. The second strategy can inspect the entire
first mix and all first round coordinates. Its fresh draws enumerate the
same Cartesian product for every first history. The tensor and eligible
discrepancies remain fixed.
-/
namespace Route.Mix
open Lean.Grind Gap
open scoped Classical
variable {E J : Type} [Field E]

noncomputable def paths (js : List J) (s : List E) (send : List E → Polynomial E) :
    List (Axis J E) → List E → Data E → (J → E) → E → List (List E)
  | [], hist, d, c, incoming => if incoming = d [] * sum js c then [hist] else []
  | a :: rest, hist, d, c, incoming =>
    let p := send hist
    if 0 < a.K ∧ below p (2*(a.K-1)+1) ∧ coeff p (a.K-1) = incoming then
      s.flatMap fun t => paths js s send rest (t::hist)
        (foldData a d t) (foldCoeff a c t) (ev p t)
    else []

theorem path_count (js : List J) (s : List E) (send : List E → Polynomial E)
    (axes : List (Axis J E)) (hist : List E) (d : Data E) (c : J → E) (incoming : E) :
    (paths js s send axes hist d c incoming).length =
      accepted js s send axes hist d c incoming := by
  induction axes generalizing hist d c incoming with
  | nil =>
    simp only [paths,accepted]
    split <;> rfl
  | cons a rest ih =>
    simp only [paths,accepted]
    split
    · rw [List.length_flatMap]
      simp only [ih]
    · rfl

abbrev History (E : Type) := List E × List E

namespace Batch
variable (b : Batch J E)

noncomputable def first (d : Data E) (s : List E) : List (History E) :=
  (draws s 108).flatMap fun m =>
    (paths (b.labels m) s (b.send m) (b.axes m) [] d (b.coeffs m) (b.incoming m)).map
      (fun t => (m,t))

theorem first_count (d : Data E) (s : List E) :
    (b.first d s).length = ((draws s 108).map (b.cost d s)).sum := by
  rw [first,List.length_flatMap]
  simp only [List.length_map,path_count]
  rfl

theorem one (d : Data E) (s : List E) (hn : s.Nodup) (e : List E)
    (he : e.length = 108) (hne : ∃ a ∈ e, a ≠ 0) (h : b.valid d e) :
    (b.first d s).length * s.length ≤ 1525*s.length^114 := by
  rw [first_count]
  exact b.combined s hn e he hne d h

noncomputable def joint (next : History E → Batch J E) (d : Data E) (s : List E) :=
  pairs (b.first d s) (fun h => (next h).first d s)

omit [Field E] in
theorem sum_bound (hs : List (History E)) (next : History E → List (History E))
    (N B : Nat) (h : ∀ a ∈ hs, (next a).length*N ≤ B) :
    (pairs hs next).length*N ≤ hs.length*B := by
  induction hs with
  | nil => simp [pairs]
  | cons h0 hs ih =>
    have h1 := h h0 (by simp)
    have h2 := ih (fun a ha => h a (List.mem_cons_of_mem _ ha))
    simp only [pairs,List.flatMap_cons,List.length_append,List.length_map,List.length_cons,
      Nat.add_mul,Nat.succ_mul] at h2 ⊢
    omega

theorem sequential (next : History E → Batch J E) (d : Data E)
    (s : List E) (hn : s.Nodup) (e : List E)
    (he : e.length=108) (hne : ∃ a ∈ e, a ≠ 0)
    (h1 : b.valid d e) (h2 : ∀ h ∈ b.first d s, (next h).valid d e) :
    (b.joint next d s).length * s.length^2 ≤ 1525^2 * s.length^228 := by
  have ha := b.one d s hn e he hne h1
  have hb := sum_bound (b.first d s) (fun h => (next h).first d s) s.length
    (1525*s.length^114) (fun h hh => (next h).one d s hn e he hne (h2 h hh))
  rw [joint,Nat.pow_two,←Nat.mul_assoc]
  apply Nat.le_trans (Nat.mul_le_mul_right _ hb)
  calc
    _ = ((b.first d s).length * s.length) * (1525*s.length^114) := by
      rw [Nat.mul_assoc,Nat.mul_comm (1525*s.length^114) s.length,Nat.mul_assoc]
    _ ≤ (1525*s.length^114)^2 := by
      rw [Nat.pow_two]
      exact Nat.mul_le_mul_right _ ha
    _ = _ := by rw [Nat.mul_pow,←Nat.pow_mul]

theorem two_slots_squared (next : History E → Batch J E) (d : Data E)
    (s : List E) (hn : s.Nodup)
    (left right : Bool) (xs ys : List E) (x y : E × E)
    (hx : xs.length=52) (hy : ys.length=52) (h : nonzero left right xs ys x y)
    (h1 : b.valid d (errors left right xs ys x y))
    (h2 : ∀ hist ∈ b.first d s, (next hist).valid d (errors left right xs ys x y)) :
    (b.joint next d s).length * s.length^2 ≤ 1525^2 * s.length^228 :=
  b.sequential next d s hn _ (errors_size _ _ _ _ _ _ hx hy)
    (errors_nonzero _ _ _ _ _ _ h) h1 h2

end Batch
end Route.Mix
