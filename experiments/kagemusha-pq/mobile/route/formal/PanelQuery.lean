import Scalar
import PanelSupport

/-!
Interface of the missing opening. The predicate tested below takes the
actual inner product with the single combined table. It is not a public
verification algorithm. Both the layout and the prior fixation of the
input must be supplied by a commitment protocol. The two parents may
have unrelated scalars, even for a fixed pair of claims.
-/
namespace Gap.PanelQuery
open Lean.Grind Scalar
variable {F E K : Type} [Field F] [Field E] [Field K]

structure Claim (F E K : Type) [Field F] [Field E] [Field K] where
  p : Parent F E K
  L : Nat → K
  R : Nat → K
  vacant : Panel.vacant p.x
  size : p.d.k = 20

namespace Claim
variable (a : Claim F E K)

def source := Panel.Y a.p.x (fun i => OffsetQuery.lift a.p.f a.p.e (a.p.A i)) a.L a.R

def weight (ρ : K) :=
  let e := a.p.e
  let d := a.p.d
  Panel.W (LowRank.kernel (chi (PackedImage.r e d) d.k) 1
    ⟨e.up d.u,ρ,ρ^(2:Nat)⟩ ⟨e.up d.v,ρ^(3:Nat),ρ^(4:Nat)⟩
    ⟨Common.point e d.a d.b,ρ^(5:Nat),ρ^(6:Nat)⟩)
    (OffsetQuery.weights29 a.p.f e d a.p.seed ρ)

def pass (ρ : K) : Prop :=
  a.p.publicCheck ∧ dot a.source (a.weight ρ) (2^20) =
    Share.adjusted a.p.f a.p.e a.p.d a.p.D a.p.seed a.p.y a.p.packet ρ

theorem value (ρ : K) :
    dot a.source (a.weight ρ) (2^20) =
      OffsetQuery.functional a.p.f a.p.e a.p.d a.p.x a.p.A a.p.seed ρ := by
  unfold source weight OffsetQuery.functional PackedImage.packed
  dsimp only
  rw [Panel.packing _ _ _ _ _ _ a.vacant,a.size]

theorem equivalent (ρ : K) : a.pass ρ ↔ a.p.accepts ρ := by
  unfold pass
  rw [a.value]
  rfl

theorem correct (ok : a.p.consistent) (check : a.p.publicCheck) (ρ : K) :
    a.pass ρ := (a.equivalent ρ).mpr ⟨check,a.p.honest ok ρ⟩

theorem miss (bad : ¬a.p.complete) : AtMostSix a.pass := by
  intro rs nd ok
  exact a.p.accept_bound bad rs nd (fun t ht => (a.equivalent t).mp (ok t ht))

theorem coefficients (sep : a.p.separated) (z : Image.Triple E)
    (ref : a.p.reference z) (bad : ¬a.p.pivot ∨ a.p.packet ≠ z) :
    AtMostSix a.pass := by
  intro rs nd ok
  exact a.p.coefficients sep z ref bad rs nd (fun t ht => (a.equivalent t).mp (ok t ht))

theorem uniform (space : Quartic K) (bad : ¬a.p.complete) :
    space.probability a.pass ≤ (6 : Rat) / (quarticSize : Rat) ∧
    (6 : Rat) / (quarticSize : Rat) < (1 : Rat) / ↑(2^253 : Nat) :=
  space.bound (a.miss bad)

end Claim

/-- Even with distinct draws at the two slots, a bad pair can only pass
    in a slab of at most six exceptional values on one fixed axis. This
    implies the marginal bound under uniform draws on that axis. -/
theorem separate (a b : Claim F E K) (bad : ¬a.p.complete ∨ ¬b.p.complete) :
    ∃ rs : List K, rs.Nodup ∧ rs.length ≤ 6 ∧
      ((∀ u v, a.pass u → b.pass v → u ∈ rs) ∨
       (∀ u v, a.pass u → b.pass v → v ∈ rs)) := by
  rcases bad with h|h
  · obtain ⟨rs,nd,len,eq⟩ := support (a.miss h)
    exact ⟨rs,nd,len,Or.inl (fun u _ ok _ => (eq u).mpr ok)⟩
  · obtain ⟨rs,nd,len,eq⟩ := support (b.miss h)
    exact ⟨rs,nd,len,Or.inr (fun _ v _ ok => (eq v).mpr ok)⟩

end Gap.PanelQuery
#print axioms Gap.PanelQuery.Claim.value
#print axioms Gap.PanelQuery.Claim.equivalent
#print axioms Gap.PanelQuery.Claim.correct
#print axioms Gap.PanelQuery.Claim.miss
#print axioms Gap.PanelQuery.Claim.coefficients
#print axioms Gap.PanelQuery.Claim.uniform
#print axioms Gap.PanelQuery.separate
