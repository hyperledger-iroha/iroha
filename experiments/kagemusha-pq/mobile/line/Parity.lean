import Residual
import RowProjection

/-!
Only the first column coordinate needs to be non-real. Add one base
polynomial to every even mask, and a second one to every odd mask.
All higher column coordinates disappear from this translation.
-/
namespace RankTwo.Coupled
open Setup Lean.Grind RankTwo.Rows
variable {K : Type u} [Field K] {m n : Nat}

def parity (m n : Nat) (a b : Table K n) : Source K (m+1) n
  | (d,_) => if d then b else a

def plusMask (L M : Source K m n) : Source K m n := fun i x => L i x + M i x

def base (s : Conj K) (M : Source K m n) := ∀ j x, s.app (M j x) = M j x

theorem plusBase (s : Conj K) {M N : Source K m n} (a : base s M) (b : base s N) :
    base s (plusMask M N) := by
  intro j x
  rw [plusMask,s.add,a,b]

theorem addCols (m n : Nat) (M L : Source K m n) (x : K) :
    cols m n (plusMask M L) x =
      fun j => cols m n M x j + cols m n L x j := by
  funext j
  simp only [cols,dot,plusMask,← total_add]
  congr 1
  funext i
  grind

theorem const_mle (m : Nat) (r : Vec K m) (a : K) :
    mle m (fun _ => a) r = a := by
  induction m with
  | zero => simp only [mle,dot,total,chi]; grind
  | succ m ih =>
    obtain ⟨x,xs⟩ := r
    rw [← fold_mle, show fold m x (fun _ => a) = (fun _ => a) from by
      funext i; simp only [fold]; grind,ih]

theorem parity_mle (m n : Nat) (x : Bits n) (r : K) (rs : Vec K m) (a b : Table K n) :
    mle (m+1) (fun i => parity m n a b i x) (r,rs) = (1-r)*a x + r*b x := by
  rw [← fold_mle]
  exact const_mle m rs ((1-r)*a x + r*b x)

theorem plusProject (m n : Nat) (Y M L : Source K m n) (r : Vec K m) (τ : K) :
    project m n Y (plusMask M L) r τ = fun x =>
      project m n Y M r τ x + τ * mle m (fun i => L i x) r := by
  funext x
  simp only [project,mle,mix,blend,plusMask,dot,← total_scale,← total_add]
  congr 1
  funext i
  grind

theorem putBack (s : Conj K) (m n : Nat) (r z b : K) (rs : Vec K m)
    (nz : r - s.app r ≠ 0) (q : Table K n)
    (qz : atX n z q = 0) (qz' : atX n (s.app z) q = 0)
    (qb : atX n b q = 0) (qb' : atX n (s.app b) q = 0) :
    ∃ L : Source K (m+1) n, base s L ∧
       cols (m+1) n L z = (fun _ => 0) ∧ cols (m+1) n L b = (fun _ => 0) ∧
       ∀ x, mle (m+1) (fun i => L i x) (r,rs) = q x := by
  refine ⟨parity m n (fun x => even s r (q x)) (fun x => odd s r (q x)),?_,?_,?_,?_⟩
  · intro j x
    obtain ⟨d,i⟩ := j
    cases d
    · exact (split s r (q x) nz).2.1
    · exact (split s r (q x) nz).2.2
  · have h := parts_zero s n r z q nz qz qz'
    funext ⟨d,i⟩
    cases d
    · exact h.1
    · exact h.2
  · have h := parts_zero s n r b q nz qb qb'
    funext ⟨d,i⟩
    cases d
    · exact h.1
    · exact h.2
  · intro x
    rw [parity_mle]
    exact (split s r (q x) nz).1

#print axioms plusBase
#print axioms addCols
#print axioms parity_mle
#print axioms plusProject
#print axioms putBack
end RankTwo.Coupled
