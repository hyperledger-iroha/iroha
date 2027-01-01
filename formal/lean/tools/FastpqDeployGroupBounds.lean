import FastpqGroupPath

/-! Range of the final coordinate blocks independently of operand normalization.
X12 comes from MUL and the other seven live words from additions. Their low
halves fit even when the abstract source limbs are arbitrary naturals. This
gives a bound on the result without equating oversized inputs to machine words. -/
namespace Fastpq.Security.DeployGroup
open GroupOps (State run)
open GroupScan (Field unpack)
open GroupWords (Fits Wide)
open GroupProduct (product chain next)
open GroupBlocks (canonical canonical_eq)
open SignatureInput (prime)
open WideLimbs (mul adcs)

private theorem addWord (x y c : Nat) : (adcs x y c).1 < 2^64 :=
  Nat.mod_lt _ (by decide)

private theorem lowWord (q : Field) (a : Nat) (b : Field) : (next q a b).1 < 2^64 :=
  addWord q.1.1 (mul a b.1.1) 0

private theorem highWords (q : Field) (x y z : Nat) : Fits (chain q x y z).1 := by
  unfold Fits chain
  exact ⟨addWord _ _ _,addWord _ _ _,addWord _ _ _,addWord _ _ _⟩

private theorem liveWords (a b : Field) :
    Fits (product a b).1 ∧ Fits (product a b).2 := by
  unfold product
  exact ⟨⟨Nat.mod_lt (a.1.1*b.1.1) (by decide),lowWord _ _ _,lowWord _ _ _,lowWord _ _ _⟩,
    highWords _ _ _ _⟩

theorem canonical_bounds (s : State) (a b : Field) :
    Fits (run canonical s a b) ∧ unpack (run canonical s a b) < prime := by
  rw [canonical_eq]
  let w := product a b
  have fit := liveWords a b
  have wide : Wide w (unpack w.1 + 2^256 * unpack w.2) := ⟨fit.1,fit.2,rfl⟩
  obtain ⟨ok,eq⟩ := GroupReduce.canonical wide
  refine ⟨ok,?_⟩
  rw [eq]
  exact Nat.mod_lt _ (by decide)

#print axioms canonical_bounds
end Fastpq.Security.DeployGroup
