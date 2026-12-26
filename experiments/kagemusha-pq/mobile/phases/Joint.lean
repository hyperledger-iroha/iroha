import Slice
import NormalizedLine

/-!
All phases are translated together. The sum of their lines supplies
the original tape. The same shift works at any admissible normalization
point and uses only the global pre-mask scalar equality.
-/
namespace RankTwo.Phases
open Setup Lean.Grind RankTwo.Coupled RankTwo.Rows RankTwo.AdaptiveLine RankTwo.Translation
variable {K : Type u} [Field K]

/-- Split the complete 23-dimensional obligation using zero extension
    outside each original phase. No local reindexing of columns occurs. -/
def pieces (A M : Matrix K) (rs : Vec K 7) (t : Vec K 15) (τ : K) (p : Phase) :=
  mle 23 (allCoeffs 7 15 (part p A) (part p M)) (query 7 15 rs t τ)

private theorem flat (A M : Matrix K) (rs : Vec K 7) (t : Vec K 15) (τ : K) :
    mle 23 (allCoeffs 7 15 A M) (query 7 15 rs t τ) =
      mle 15 (project 7 15 A M rs τ) t :=
  (project_mle 7 15 A M rs t τ).symm

theorem sum_pieces (A M : Matrix K) (rs : Vec K 7) (t : Vec K 15) (τ : K) :
    mle 23 (allCoeffs 7 15 A M) (query 7 15 rs t τ) =
    pieces A M rs t τ .wires + pieces A M rs t τ .products +
    pieces A M rs t τ .quotient := by
  simp only [pieces, flat]
  rw [rows,mle_add,mle_add]
  rfl

private theorem line_ext (u v : List K) (l : u.length = v.length)
    (all : ∀ i, coeff u i = coeff v i) : u = v := by
  induction u generalizing v with
  | nil => cases v <;> simp_all
  | cons a u ih =>
    cases v with
    | nil => simp at l
    | cons b v =>
      have eq : a = b := all 0
      rw [eq,ih v (Nat.succ.inj l) (fun k => all (k+1))]

private theorem merged (T : Phase → Matrix K) (x : K)
    (h : ∀ p, cols 7 15 (T p) x = (fun _ => 0)) :
    cols 7 15 (fun j => T (owner j) j) x = (fun _ => 0) := by
  funext j
  have v := congrFun (h (owner j)) j
  unfold cols at v ⊢
  exact v

private theorem cancel (a b c : K) (ha : a ≠ 0) (e : a*b = a*c) : b = c := by
  have unit : a*a⁻¹ = 1 := by grind
  grind

set_option maxHeartbeats 600000 in
theorem allPhase (s : Conj K) (A B : Matrix K) (w v : Table K 7)
    (r : K) (tail : Vec K 6) (z b τ : K) (nz : τ ≠ 0)
    (nr : r - s.app r ≠ 0) (ht : ready tail)
    (az : factor z b (s.app z) ≠ 0) (ab : factor z b (s.app b) ≠ 0)
    (ne : fourth (s.app b) - fourth (s.app z) ≠ 0)
    (same : joint 7 w v (cols 7 15 A z) (cols 7 15 A b) =
            joint 7 w v (cols 7 15 B z) (cols 7 15 B b)) :
    ∃ D : Matrix K, base s D ∧
      ∀ M, visible B (plusMask D M) w v (r,tail) z b τ = visible A M w v (r,tail) z b τ ∧
      (∀ k, c 15 k z b (project 7 15 B (plusMask D M) (r,tail) τ) =
            c 15 k z b (project 7 15 A M (r,tail) τ)) ∧
      (∀ p, lineCoeffs 15 (phaseRow p B (plusMask D M) (r,tail) τ) z b =
            lineCoeffs 15 (phaseRow p A M (r,tail) τ) z b) ∧
      ∀ ρ, normal 15 z b ρ ≠ 0 →
        pieces B (plusMask D M) (r,tail) (coords 15 z b ρ) τ =
        pieces A M (r,tail) (coords 15 z b ρ) τ := by
  let shift := fun x => translate τ (cols 7 15 A x) (cols 7 15 B x) (fun _ => 0)
  have fits (j : Bits 7) := interpolate s 13 z b (shift z j) (shift b j) az ab ne
  let L : Matrix K := fun j => Classical.choose (fits j)
  have hL (j : Bits 7) := Classical.choose_spec (fits j)
  have lbase : base s L := fun j => (hL j).1
  have lz : lifts A B L τ z := funext (fun j => (hL j).2.1)
  have lb : lifts A B L τ b := funext (fun j => (hL j).2.2)
  have fixes (p : Phase) := repair s p A B L r tail z b τ nz nr ht az ab ne lz lb
  let T := fun p => Classical.choose (fixes p)
  have hT (p : Phase) := Classical.choose_spec (fixes p)
  let U : Matrix K := fun j => T (owner j) j
  let D := plusMask L U
  have viewU (p : Phase) : part p U = part p (T p) := by
    funext j
    by_cases e : owner j = p
    · simp only [part, U, e]
    · simp only [part,if_neg e]
  have liftD (x : K) (l : lifts A B L τ x)
      (at0 : ∀ p, cols 7 15 (T p) x = (fun _ => 0)) :
      lifts A B D τ x := by
    have e : cols 7 15 U x = (fun _ => 0) := merged T x at0
    unfold lifts at l ⊢
    unfold D
    rw [addCols,e,l]
    funext j; grind
  have dz := liftD z lz (fun p => (hT p).2.2.1)
  have db := liftD b lb (fun p => (hT p).2.2.2.1)
  refine ⟨D,plusBase s lbase (fun j => (hT (owner j)).1 j),?_⟩
  intro M
  have hp (p : Phase) (k : Nat) :
      c 15 k z b (phaseRow p B (plusMask D M) (r,tail) τ) =
      c 15 k z b (phaseRow p A M (r,tail) τ) := by
    have e : part p (plusMask D M) = part p (plusMask (plusMask L (T p)) M) := by
      unfold D
      simp only [restrictPlus,viewU]
    unfold phaseRow
    rw [e]
    exact (hT p).2.2.2.2 M k
  have line (p : Phase) :
      lineCoeffs 15 (phaseRow p B (plusMask D M) (r,tail) τ) z b =
      lineCoeffs 15 (phaseRow p A M (r,tail) τ) z b :=
    line_ext _ _ (by rw [length_line,length_line]) (hp p)
  refine ⟨?_,?_,line,?_⟩
  · unfold visible
    rw [addLift A B _ M τ z dz,addLift A B _ M τ b db]
    exact sameMessages τ nz _ _ _ _ _ _ _ _ same _
  · intro k
    rw [coeffs,coeffs,hp,hp,hp]
  · intro ρ nn
    funext p
    have h := congrArg (horner ρ) (line p)
    rw [normalized_eval _ _ _ _ _ nn,normalized_eval _ _ _ _ _ nn] at h
    simp only [pieces, flat]
    unfold phaseRow at h
    exact cancel _ _ _ nn h

#print axioms sum_pieces
#print axioms allPhase
end RankTwo.Phases
