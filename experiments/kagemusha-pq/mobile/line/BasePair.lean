import Coupling

/-!
Construct the per-column interpolation required by Coupling.masking
directly in the quadratic field with its base-fixing involution.
The mask change is a bijection on base tables for fixed challenges.
-/
namespace RankTwo.Coupled
open Setup Lean.Grind RankTwo.Rows RankTwo.Translation
variable {K : Type u} [Field K] {m n : Nat}

theorem through (s : Conj K) (z y : K) (hz : z-s.app z ≠ 0) :
    ∃ a b : K, s.app a = a ∧ s.app b = b ∧ a+z*b=y := by
  obtain ⟨e,p,q⟩ := split s z y hz
  refine ⟨even s z y, odd s z y - even s z y,p,?_,?_⟩
  · rw [s.sub,q,p]
  · grind

def cubic (n : Nat) (a b c d : K) : Table K (n+2)
  | (false,x) => linear n a c x
  | (true,x) => linear n b d x

theorem eval_cubic (n : Nat) (a b c d x : K) :
    atX (n+2) x (cubic n a b c d) = a+x*x*c+x*(b+x*x*d) := by
  rw [at_step,show face (cubic n a b c d) false = linear n a c from rfl,
     show face (cubic n a b c d) true = linear n b d from rfl,at_linear,at_linear]

theorem base_constant (s : Conj K) (n : Nat) (a : K) (ha : s.app a = a)
    (x : Bits n) : s.app (constant n a x) = constant n a x := by
  induction n generalizing a with
  | zero => exact ha
  | succ n ih =>
    obtain ⟨d,t⟩ := x
    cases d
    · exact ih a ha t
    · exact ih 0 s.zero t

theorem base_cubic (s : Conj K) (n : Nat) (a b c d : K)
    (ha : s.app a = a) (hb : s.app b = b) (hc : s.app c = c) (hd : s.app d = d)
    (i : Bits (n+2)) :
    s.app (cubic n a b c d i) = cubic n a b c d i := by
  obtain ⟨e,f,x⟩ := i
  cases e <;> cases f
  · exact base_constant s n a ha x
  · exact base_constant s n c hc x
  · exact base_constant s n b hb x
  · exact base_constant s n d hd x

/-- Fit both prescribed values with base coefficients. -/
theorem interpolate (s : Conj K) (n : Nat) (z b y w : K)
    (az : factor z b (s.app z) ≠ 0) (ab : factor z b (s.app b) ≠ 0)
    (ne : fourth (s.app b) - fourth (s.app z) ≠ 0) :
    ∃ p : Table K (n+2), (∀ i, s.app (p i) = p i) ∧
      atX (n+2) z p = y ∧ atX (n+2) b p = w := by
  have he : z ≠ b := by intro h; subst b; grind
  have hz : z-s.app z ≠ 0 := by unfold factor at az; grind
  have hb : b-s.app b ≠ 0 := by unfold factor at ab; grind
  have nf : factor z (s.app z) b ≠ 0 := by
    unfold factor at az ⊢
    grind
  obtain ⟨a,c,ha,hc,h1⟩ := through s z y hz
  obtain ⟨d,e,hd,he',h2⟩ := through s b ((w-(a+b*c))/factor z (s.app z) b) hb
  let t := z+s.app z
  let q := z*s.app z
  have ht : s.app t = t := by unfold t; rw [s.add,s.twice]; grind
  have hq : s.app q = q := by unfold q; rw [s.mul,s.twice]; grind
  let p := cubic n (a+q*d) (c+q*e-t*d) (d-t*e) e
  have f (x : K) : atX (n+2) x p = a+x*c + factor z (s.app z) x * (d+x*e) := by
    unfold p
    rw [eval_cubic]
    unfold factor q t
    grind
  refine ⟨p,?_,?_,?_⟩
  · apply base_cubic <;> simp only [s.add,s.sub,s.mul,ht,hq,ha,hc,hd,he']
  · rw [f,h1]; unfold factor; grind
  · rw [f,h2]
    have inv : factor z (s.app z) b * (factor z (s.app z) b)⁻¹ = 1 := by grind
    grind

def minusMask (M D : Source K m n) : Source K m n := fun i j => M i j - D i j

theorem reversible (s : Conj K) (D M : Source K m n) (hd : base s D) (hm : base s M) :
    base s (plusMask D M) ∧ base s (minusMask M D) ∧
    minusMask (plusMask D M) D = M ∧ plusMask D (minusMask M D) = M := by
  refine ⟨plusBase s hd hm,?_,?_,?_⟩
  · intro j i
    rw [minusMask,s.sub,hm,hd]
  · funext j i; simp only [minusMask,plusMask]; grind
  · funext j i; simp only [minusMask,plusMask]; grind

/-- Exact arities, including all 128 opposite-face masks, 32768 rows,
    the mask scalar and seven coefficient pairs, and all line coefficients. -/
theorem wallet (s : Conj K)
    (A B : Source K 7 15) (W V : Table K 7)
    (r : K) (tail : Vec K 6) (z b τ : K) (nz : τ ≠ 0)
    (nonreal : r - s.app r ≠ 0)
    (az : factor z b (s.app z) ≠ 0) (ab : factor z b (s.app b) ≠ 0)
    (ne : fourth (s.app b) - fourth (s.app z) ≠ 0)
    (same : joint 7 W V (cols 7 15 A z) (cols 7 15 A b) =
            joint 7 W V (cols 7 15 B z) (cols 7 15 B b)) :
    ∃ D : Source K 7 15, base s D ∧
      ∀ M, visible B (plusMask D M) W V (r,tail) z b τ = visible A M W V (r,tail) z b τ ∧
      ∀ k, c 15 k z b (project 7 15 B (plusMask D M) (r,tail) τ) =
           c 15 k z b (project 7 15 A M (r,tail) τ) := by
  let value := fun x => translate τ (cols 7 15 A x) (cols 7 15 B x) (fun _ => 0)
  have l (i : Bits 7) := interpolate s 13 z b (value z i) (value b i) az ab ne
  let L : Source K 7 15 := fun i => Classical.choose (l i)
  have h (i : Bits 7) := Classical.choose_spec (l i)
  apply masking s 6 12 A B L W V r tail z b τ nz nonreal az ab ne _ _ _ same
  · exact fun i => (h i).1
  · exact funext (fun i => (h i).2.1)
  · exact funext (fun i => (h i).2.2)

#print axioms interpolate
#print axioms reversible
#print axioms wallet
end RankTwo.Coupled
