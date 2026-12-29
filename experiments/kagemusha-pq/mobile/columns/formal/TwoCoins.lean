import ColumnFold

/-!
Conditional two-challenge implication for the reconstructed public
messages. The common bounded preimage and consistency of two actual
de-shifted masks are explicit hypotheses. The consistency hypothesis
is local to this pair of answers. No global injectivity is assumed.
-/
namespace ColumnFold
open Lean.Grind
variable {I J K D F E : Type} [Field F] [Field E]

structure Statement (I J K D F E : Type) [Field F] [Field E] where
  e : Lift F E
  ds : List D
  is : List I
  js : List J
  A : K → D → F
  a : D → E
  η : J → E
  α : I → E
  U : I → K → F
  y : E
  T : J → K → F
  γ : E

structure Packet (I J D F E : Type) where
  coin : E
  c : J → I → F
  z : J → D → F

variable (s : Statement I J K D F E) (x : I → D → F)
abbrev derived (p : Packet I J D F E) (j : J) :=
  remove s.is (p.c j) x (p.z j)

def Matches (bound : (D → F) → Prop) : Prop :=
  ∀ i, bound (x i) ∧ column s.ds s.A (x i) = s.U i

structure Accepts (p : Packet I J D F E) : Prop where
  digits : Digits s.e s.js s.η s.α p.c p.coin
  matrix : ∀ j, first s.ds s.A s.is s.U (p.c j) (p.z j) = s.T j
  claim : auxiliary s.e s.ds s.a s.js s.η p.z - p.coin*s.y = s.γ

theorem consistentColumn {bound : (D → F) → Prop}
    (pre : Matches s x bound) (p : Packet I J D F E)
    (acc : Accepts s p) (j : J) :
    column s.ds s.A (derived s x p j) = s.T j := by
  have U : (fun i => column s.ds s.A (x i)) = s.U := funext fun i => (pre i).2
  rw [←commitment s.ds s.A s.is (p.c j) x (derived s x p j),U]
  unfold derived
  rw [recover]
  exact acc.matrix j

theorem linearClaim (p : Packet I J D F E) (acc : Accepts s p) :
    auxiliary s.e s.ds s.a s.js s.η (derived s x p) +
      p.coin * value s.e s.ds s.a s.is s.α x - p.coin*s.y = s.γ := by
  have h : response s.is p.c x (derived s x p) = p.z := by
    funext j
    exact recover s.is (p.c j) x (p.z j)
  rw [←evaluation s.e s.ds s.a s.is s.js s.η s.α x (derived s x p) p.c p.coin acc.digits,h]
  exact acc.claim

/-- A hypothesis on just the two de-shifted masks in each response row.
    The proof below does not infer this proposition from the matrices. -/
def ConsistentAt (p q : Packet I J D F E) : Prop :=
  ∀ j, column s.ds s.A (derived s x p j) = s.T j →
       column s.ds s.A (derived s x q j) = s.T j →
       derived s x p j = derived s x q j

theorem twoCoins {bound : (D → F) → Prop}
    (pre : Matches s x bound) (p q : Packet I J D F E)
    (ap : Accepts s p) (aq : Accepts s q) (ne : p.coin ≠ q.coin)
    (consistent : ConsistentAt s x p q) :
    s.y = value s.e s.ds s.a s.is s.α x := by
  have sameMasks : derived s x p = derived s x q :=
    funext fun j => consistent j (consistentColumn s x pre p ap j)
      (consistentColumn s x pre q aq j)
  have one := linearClaim s x p ap
  have two := linearClaim s x q aq
  rw [sameMasks] at one
  have nz : p.coin-q.coin ≠ 0 := by grind
  have inv := Field.mul_inv_cancel nz
  grind

#print axioms consistentColumn
#print axioms linearClaim
#print axioms twoCoins
end ColumnFold
