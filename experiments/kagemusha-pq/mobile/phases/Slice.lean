import Pivot

/-!
The mask scalar is global. For every transmitted endpoint pair and
every column challenge, one mask translation makes the three restricted
lines agree simultaneously. No separate unmasked phase answer is required.
-/
namespace RankTwo.Phases
open Setup Lean.Grind RankTwo.Coupled RankTwo.Rows RankTwo.AdaptiveLine RankTwo.Translation
variable {K : Type u} [Field K]

theorem restrictLift (p : Phase) (A B L : Matrix K) (τ x : K)
    (h : lifts A B L τ x) :
    lifts (part p A) (part p B) (part p L) τ x := by
  funext j
  have atJ (T : Matrix K) :
      cols 7 15 (part p T) x j = if owner j = p then cols 7 15 T x j else 0 := by
    change atX 15 x (part p T j) = _
    by_cases e : owner j = p
    · rw [part,if_pos e,if_pos e]; rfl
    · rw [part,if_neg e,if_neg e,Reference.at_zero]
  simp only [translate,atJ]
  split
  · exact congrFun h j
  · grind

theorem restrictPlus (p : Phase) (A B : Matrix K) :
    part p (plusMask A B) = plusMask (part p A) (part p B) := by
  funext j x
  by_cases e : owner j = p
  · simp [part,plusMask,e]
  · simp only [part,plusMask,if_neg e]; grind

def phaseRow (p : Phase) (A M : Matrix K) (rs : Vec K 7) (τ : K) :=
  project 7 15 (part p A) (part p M) rs τ

theorem rows (A M : Matrix K) (rs : Vec K 7) (τ : K) :
    project 7 15 A M rs τ = fun x =>
      phaseRow .wires A M rs τ x + phaseRow .products A M rs τ x +
      phaseRow .quotient A M rs τ x := by
  funext x
  simp only [phaseRow, project, ← mle_add]
  congr 1
  funext j
  cases e : owner j <;> simp only [mix,blend,part,e,if_true,reduceCtorEq,if_false] <;> grind

private theorem addC (p q : Table K 15) (k : Nat) (z b : K) :
    c 15 k z b (fun i => p i+q i) = c 15 k z b p + c 15 k z b q := by
  have one (a : K) : 1*a = a := by grind
  simpa only [one] using c_linear 15 k z b 1 p q

theorem coeffs (A M : Matrix K) (rs : Vec K 7) (τ z b : K) (k : Nat) :
    c 15 k z b (project 7 15 A M rs τ) =
      c 15 k z b (phaseRow .wires A M rs τ) +
      c 15 k z b (phaseRow .products A M rs τ) +
      c 15 k z b (phaseRow .quotient A M rs τ) := by
  rw [rows, addC, addC]

/-- Each phase gets its own correction at the same global column point.
    The first two exclusions are the usual interpolation requirements. -/
theorem repair (s : Conj K) (p : Phase) (A B L : Matrix K)
    (r : K) (tail : Vec K 6) (z b τ : K) (nz : τ ≠ 0)
    (nr : r - s.app r ≠ 0) (ht : ready tail)
    (az : factor z b (s.app z) ≠ 0) (ab : factor z b (s.app b) ≠ 0)
    (ne : fourth (s.app b) - fourth (s.app z) ≠ 0)
    (lz : lifts A B L τ z) (lb : lifts A B L τ b) :
    ∃ T : Matrix K, base s T ∧ part p T = T ∧
      cols 7 15 T z = (fun _ => 0) ∧ cols 7 15 T b = (fun _ => 0) ∧
      ∀ M k, c 15 k z b (phaseRow p B (plusMask (plusMask L T) M) (r,tail) τ) =
             c 15 k z b (phaseRow p A M (r,tail) τ) := by
  let rs : Vec K 7 := (r,tail)
  let R := residual (part p A) (part p B) (part p L) rs τ
  have vz : atX 15 z R = 0 :=
    residual_zero _ _ _ rs τ z (restrictLift p A B L τ z lz) nz
  have vb : atX 15 b R = 0 :=
    residual_zero _ _ _ rs τ b (restrictLift p A B L τ b lb) nz
  obtain ⟨q,qz,qz',qb,qb',hq⟩ := correct s 12 R z b vz vb az ab ne
  obtain ⟨T,bt,pt,tz,tb,projected⟩ := localize s p r z b tail nr ht q qz qz' qb qb'
  refine ⟨T,bt,pt,tz,tb,?_⟩
  intro M k
  have comm : plusMask (plusMask (part p L) T) (part p M) =
      plusMask (plusMask (part p L) (part p M)) T := by
    funext j x; unfold plusMask; grind
  unfold phaseRow
  rw [restrictPlus, restrictPlus, pt, comm, unchanged _ _ (part p L) (part p M) rs τ nz,
      plusProject _ _ _ (plusMask (part p L) (part p M)) T]
  simp only [projected,c_linear,hq]
  rfl

#print axioms restrictLift
#print axioms restrictPlus
#print axioms rows
#print axioms coeffs
#print axioms repair
end RankTwo.Phases
