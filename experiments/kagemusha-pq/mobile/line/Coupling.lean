import Parity
import Translation

/-!
A single additive translation on the base-field masks, independent of
the original masks, preserves all messages of the fixed-challenge
reduction. The two-point interpolation for each column is a hypothesis.
No binding, Fiat-Shamir distribution or recursive soundness is inferred.
-/
namespace RankTwo.Coupled
open Setup Lean.Grind RankTwo.Rows RankTwo.Translation
variable {K : Type u} [Field K] {m n : Nat}

/-- Prescribe the translation at one point, without fixing any mask. -/
def lifts (A B L : Source K m n) (τ x : K) :=
  cols m n L x = translate τ (cols m n A x) (cols m n B x) (fun _ => 0)

theorem addLift (A B L M : Source K m n) (τ x : K) (h : lifts A B L τ x) :
    cols m n (plusMask L M) x =
      translate τ (cols m n A x) (cols m n B x) (cols m n M x) := by
  unfold lifts at h
  rw [addCols,h]
  funext i
  unfold translate
  grind

theorem sameAt (A B L M : Source K m n) (τ x : K) (rs : Vec K m)
    (h : lifts A B L τ x) (nz : τ ≠ 0) :
    atX n x (project m n B (plusMask L M) rs τ) =
    atX n x (project m n A M rs τ) := by
  rw [atX,atX,← transpose,← transpose,addLift _ _ _ _ _ _ h,sameFace τ nz]

def zeros (K : Type u) [Field K] (m n : Nat) : Source K m n := fun _ _ => 0

def residual (A B L : Source K m n) (rs : Vec K m) (τ : K) : Table K n :=
  fun x => (project m n A (zeros K m n) rs τ x -
    project m n B L rs τ x)/τ

theorem orig (A B L : Source K m n) (rs : Vec K m) (τ : K) (nz : τ ≠ 0) :
    project m n A (zeros K m n) rs τ =
    fun x => project m n B L rs τ x + τ*residual A B L rs τ x := by
  have t : τ * τ⁻¹ = 1 := by grind
  funext x
  unfold residual
  grind

theorem plusZero (L : Source K m n) :
    plusMask L (zeros K m n) = L ∧ plusMask (zeros K m n) L = L := by
  constructor <;> funext j x <;> simp only [plusMask,zeros] <;> grind

theorem residual_zero (A B L : Source K m n) (rs : Vec K m) (τ x : K)
    (h : lifts A B L τ x) (nz : τ ≠ 0) :
    atX n x (residual A B L rs τ) = 0 := by
  have e := sameAt A B L (zeros K m n) τ x rs h nz
  rw [(plusZero L).1,orig A B L rs τ nz,at_add] at e
  have t : τ * τ⁻¹ = 1 := by grind
  grind

theorem unchanged (A B L M : Source K m n) (rs : Vec K m)
    (τ : K) (nz : τ ≠ 0) :
    project m n A M rs τ = fun x =>
      project m n B (plusMask L M) rs τ x + τ*residual A B L rs τ x := by
  have e := plusProject m n A (zeros K m n) M rs τ
  rw [(plusZero M).2,orig A B L rs τ nz] at e
  rw [e,plusProject]
  funext i
  grind

def visible (A M : Source K m n) (W V : Table K m) (rs : Vec K m) (z b τ : K) :=
  view τ W V (cols m n A z) (cols m n A b)
    (cols m n M z) (cols m n M b) rs

/-- The same base translation works for every prior mask. -/
theorem masking (s : Conj K) (m n : Nat)
    (A B L : Source K (m+1) (n+3)) (W V : Table K (m+1))
    (r : K) (tail : Vec K m) (z b τ : K) (nz : τ ≠ 0)
    (nonreal : r - s.app r ≠ 0)
    (az : factor z b (s.app z) ≠ 0) (ab : factor z b (s.app b) ≠ 0)
    (ne : fourth (s.app b) - fourth (s.app z) ≠ 0)
    (lbase : base s L) (lz : lifts A B L τ z) (lb : lifts A B L τ b)
    (same : joint (m+1) W V (cols (m+1) (n+3) A z) (cols (m+1) (n+3) A b) =
            joint (m+1) W V (cols (m+1) (n+3) B z) (cols (m+1) (n+3) B b)) :
    ∃ D : Source K (m+1) (n+3), base s D ∧
      ∀ M, visible B (plusMask D M) W V (r,tail) z b τ = visible A M W V (r,tail) z b τ ∧
      ∀ k, c (n+3) k z b (project (m+1) (n+3) B (plusMask D M) (r,tail) τ) =
           c (n+3) k z b (project (m+1) (n+3) A M (r,tail) τ) := by
  let rs : Vec K (m+1) := (r,tail)
  obtain ⟨q,qz,qz',qb,qb',hq⟩ :=
    correct s n (residual A B L rs τ) z b
      (residual_zero A B L rs τ z lz nz) (residual_zero A B L rs τ b lb nz) az ab ne
  obtain ⟨T,tbase,tz,tb,hT⟩ := putBack s m (n+3) r z b tail nonreal q qz qz' qb qb'
  refine ⟨plusMask L T, plusBase s lbase tbase,?_⟩
  intro M
  constructor
  · have vanish (x : K) (e : cols (m+1) (n+3) T x = (fun _ => 0))
        (l : lifts A B L τ x) : lifts A B (plusMask L T) τ x := by
      unfold lifts at *
      rw [addCols,e,l]
      funext i
      grind
    unfold visible
    rw [addLift A B _ M τ z (vanish z tz lz),addLift A B _ M τ b (vanish b tb lb)]
    exact sameMessages τ nz _ _ _ _ _ _ _ _ same _
  · intro k
    have comm : plusMask (plusMask L T) M = plusMask (plusMask L M) T := by
      funext j i
      unfold plusMask
      grind
    rw [comm,unchanged A B L M rs τ nz,plusProject _ _ B (plusMask L M) T]
    simp only [hT,c_linear]
    rw [hq]

#print axioms addLift
#print axioms sameAt
#print axioms residual_zero
#print axioms unchanged
#print axioms masking
end RankTwo.Coupled
