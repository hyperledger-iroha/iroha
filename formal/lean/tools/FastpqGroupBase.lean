import FastpqGroupText
import FastpqSignatureInput

/-! Graviola 0.4.5, low/aarch64/edwards25519_scalarmuldouble.rs.
Read every four-word element from the fixed table in little-endian order.
The three elements of row i are the affine fields Y-X, X+Y and 2dXY
for the multiple (i+1)B. Check the affine coordinates by cross multiplication
against the extended coordinates in the signing equation. -/
namespace Fastpq.Security.GroupBase
open SignatureInput (prime d sub mul Point basePoint scale scaleBits add affine)
set_option maxRecDepth 8192
set_option maxHeartbeats 200000

def field (offset : Nat) : Nat :=
  let w := fun i => GroupText.constants[i]?.getD 0
  w offset + 2^64 * (w (offset+1) + 2^64 * (w (offset+2) + 2^64 * w (offset+3)))

structure Triple where
  minus : Nat
  plus : Nat
  product : Nat

def row (i : Nat) : Triple := ⟨field (12*i),field (12*i+4),field (12*i+8)⟩

/-- Recover both affine coordinates from the first two stored field elements.
The last equality checks the T coordinate used in extended addition. -/
def Represents (t : Triple) (p : Point) : Prop :=
  let x := mul (sub t.plus t.minus) ((prime+1)/2)
  let y := mul (t.plus+t.minus) ((prime+1)/2)
  0 < p.z ∧ p.z < prime ∧
  t.minus = sub y x ∧ t.plus = (x+y)%prime ∧ t.product = mul (2*d) (mul x y) ∧
  mul x p.z = p.x ∧ mul y p.z = p.y ∧ mul (mul x y) p.z = p.t
  deriving Decidable

theorem exhausted (n : Nat) (p acc : Point) : scaleBits n 0 p acc = acc := by
  induction n generalizing p with
  | zero => rfl
  | succ n ih =>
    rw [scaleBits]
    simp only [Nat.zero_div,Nat.zero_mod,Nat.zero_ne_one,↓reduceIte]
    exact ih (add p p)

theorem prefixBits (n k s : Nat) (p acc : Point) (small : s < 2^k) :
    scaleBits (n+k) s p acc = scaleBits k s p acc := by
  induction k generalizing s p acc with
  | zero =>
    have zero : s = 0 := by omega
    rw [zero]
    exact exhausted n p acc
  | succ k ih =>
    rw [Nat.pow_succ] at small
    rw [Nat.add_succ,scaleBits,scaleBits]
    exact ih _ _ _ (by omega)

def Checked : Prop :=
  GroupText.constants.length = 96 ∧
  (∀ w ∈ GroupText.constants, w < 2^64) ∧
  ∀ i : Nat, i < 8 → Represents (row i) (scale (i+1) basePoint)

theorem triples : ∀ i : Fin 8,
    Represents (row i.val) (scaleBits 4 (i.val+1) basePoint (affine 0 1)) := by
  decide +kernel

theorem checked : Checked := by
  refine ⟨rfl,?_,?_⟩
  · have all : GroupText.constants.all (fun w => decide (w < 2^64)) = true := by decide +kernel
    exact fun w hw => of_decide_eq_true (List.all_eq_true.mp all w hw)
  · intro i h
    have small : i+1 < 2^4 := by omega
    rw [scale,prefixBits 249 4 _ _ _ small]
    exact triples ⟨i,h⟩

end Fastpq.Security.GroupBase
