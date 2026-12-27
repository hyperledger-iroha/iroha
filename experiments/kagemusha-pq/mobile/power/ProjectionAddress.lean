import GramPacket
import FullDomain

/-!
Low address bits index a page's substitution and the lane within a
tile. The projection splits the high 23 coordinates into 11 + 12.
-/
namespace ProjectionAddress
open Setup Lean.Grind GramFold RankTwo.Transpose.FullDomain
variable {K : Type} [Field K]

theorem weight (m n : Nat) (a : Vec K n) (b : Vec K m) (i : Bits n) (j : Bits m) :
    chi (m+n) (plus m n a b) (plus m n i j) = chi n a i * chi m b j := by
  induction n with
  | zero => simp only [plus,chi,Semiring.one_mul]; rfl
  | succ n ih =>
    obtain ⟨x,xs⟩ := a
    obtain ⟨p,ps⟩ := i
    simp only [plus,chi,Semiring.mul_assoc]
    exact congrArg ((if p then x else 1-x) * ·) (ih xs ps)

theorem allOnes (n : Nat) (r : Vec K n) : chi n r (ones n) = mass n r := by
  induction n with
  | zero => rfl
  | succ n ih =>
    obtain ⟨x,xs⟩ := r
    simp only [ones,chi,if_true,mass,ih]

theorem projected (m n : Nat) (r : Vec K n) (f : Table K (m+n)) (j : Bits m) :
    advance m n r f j = mle n (fun i => f (plus m n i j)) r := by
  induction n with
  | zero => simp only [advance,plus,mle,dot,total,chi,Semiring.mul_one]
  | succ n ih =>
    obtain ⟨x,xs⟩ := r
    rw [advance,ih,←fold_mle]
    rfl

theorem complete (m n : Nat) (r : Vec K n) (s : Vec K m) (f : Table K (m+n)) :
    mle m (advance m n r f) s = mle (m+n) f (plus m n r s) := by
  induction n with
  | zero => rfl
  | succ n ih =>
    obtain ⟨x,xs⟩ := r
    rw [advance,ih,fold_mle]
    rfl

theorem coordinates (a : Vec K 11) (b : Vec K 11) (c : Vec K 12)
    (i : Bits 11) (j : Bits 11) (k : Bits 12) :
    chi 34 (plus 23 11 a (plus 12 11 b c)) (plus 23 11 i (plus 12 11 j k)) =
    chi 11 a i * (chi 11 b j * chi 12 c k) := by
  exact (weight 23 11 a (plus 12 11 b c) i (plus 12 11 j k)).trans
    (congrArg (chi 11 a i * ·) (weight 12 11 b c j k))

theorem layout (box : Bits 7) (lane : Bits 4) (j : Bits 19) (classBits : Bits 4) :
    number 34 (plus 23 11 (plus 4 7 box lane) (plus 4 19 j classBits)) =
      number 7 box + 128*(number 4 lane + 16*number 19 j + 8388608*number 4 classBits) := by
  exact (index_number 23 11 (plus 4 7 box lane) (plus 4 19 j classBits)).trans (by
    have lo := index_number 4 7 box lane
    have hi := index_number 4 19 j classBits
    change number 11 (plus 4 7 box lane) = number 7 box + 128*number 4 lane at lo
    change number 23 (plus 4 19 j classBits) = number 19 j + 524288*number 4 classBits at hi
    rw [lo,hi]
    omega)

#print axioms allOnes
#print axioms projected
#print axioms complete
#print axioms coordinates
#print axioms layout
end ProjectionAddress
