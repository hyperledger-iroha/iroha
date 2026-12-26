import Fastpq.Security.PrivacyEntropy

/-! Counting the exceptional batching scalars, including shorter orbits and
both square roots. All lists represent exact finite sets or explicit covers. -/

-- Rust: crates/fastpq_prover/src/backend/deep_composition.rs::fn for_challenge(&self, lambda:
-- Rust: crates/fastpq_prover/src/backend/deep_composition.rs::fn base_value_at(&self, point:
-- Rust: crates/fastpq_prover/src/field.rs::const FP4_NON_RESIDUE_V1:

namespace Fastpq.Security
open Lean.Grind Fastpq.OpeningPrivacy
variable {B K : Type} [Field B] [Field K]
noncomputable section
open scoped Classical

def orbitList (σ : Map K K) (x : K) : List K :=
  if σ.apply x = x then [x]
  else if σ.apply (σ.apply x) = x then [x,σ.apply x]
  else [x, σ.apply x, σ.apply (σ.apply x), σ.apply (σ.apply (σ.apply x))]

theorem orbitConjugates (σ : Map K K) (x y : K) (hy : y ∈ orbitList σ x) :
    y = x ∨ y = σ.apply x ∨ y = σ.apply (σ.apply x) ∨
      y = σ.apply (σ.apply (σ.apply x)) := by
  unfold orbitList at hy
  split at hy
  · exact .inl (List.mem_singleton.mp hy)
  split at hy
  · simp only [List.mem_cons, List.not_mem_nil, or_false] at hy
    exact hy.elim Or.inl (fun h => .inr (.inl h))
  · simpa only [List.mem_cons, List.not_mem_nil, or_false] using hy

def frobeniusBlock (σ : Map K K)
    (period : ∀ x, σ.apply (σ.apply (σ.apply (σ.apply x))) = x)
    (x : K) : OrbitBlock σ where
  marked := x
  points := orbitList σ x
  inside := by unfold orbitList; split; simp; split <;> simp

  unique := by
    unfold orbitList
    split
    · simp
    rename_i h
    split
    · simp [Ne.symm h]
    rename_i h2
    have h3 : σ.apply (σ.apply (σ.apply x)) ≠ x := by
      intro eq
      exact h ((congrArg σ.apply eq).symm.trans (period x))
    have inj := @Map.injective _ _ _ _ σ
    simp only [List.nodup_cons, List.mem_cons, List.not_mem_nil, or_false, List.nodup_nil]
    grind only
  bound := by unfold orbitList; split; simp; split <;> simp

  closed := by
    intro y hy
    by_cases h : σ.apply x = x
    · simp [orbitList, h] at hy ⊢
      exact hy.symm ▸ h
    by_cases h2 : σ.apply (σ.apply x) = x
    · simp only [orbitList, if_neg h, if_pos h2, List.mem_cons, List.not_mem_nil, or_false] at hy ⊢
      grind only
    · simp only [orbitList, if_neg h, if_neg h2, List.mem_cons, List.not_mem_nil, or_false] at hy ⊢
      grind only
  previous := by
    intro y hy
    refine ⟨_, ?_, period y⟩
    by_cases h : σ.apply x = x
    · simp only [orbitList, if_pos h, List.mem_singleton] at hy ⊢
      grind only
    by_cases h2 : σ.apply (σ.apply x) = x
    · simp only [orbitList, if_neg h, if_pos h2, List.mem_cons, List.not_mem_nil, or_false] at hy ⊢
      grind only
    · simp only [orbitList, if_neg h, if_neg h2, List.mem_cons, List.not_mem_nil, or_false] at hy ⊢
      grind only

theorem coverBad (m : Map B K) (σ : Map K K)
    (period : ∀ x, σ.apply (σ.apply (σ.apply (σ.apply x))) = x)
    (c : RowCheck m) (xs : List K) :
    ∃ blocks : List (OrbitBlock σ), blocks.Pairwise Apart ∧
      (∀ b ∈ blocks, BadPoint m c b.marked) ∧
      ∀ x ∈ xs, BadPoint m c x → x ∈ blocks.flatMap OrbitBlock.points := by
  induction xs with
  | nil => exact ⟨[], .nil, by simp⟩
  | cons x xs ih =>
    obtain ⟨bs,disj,bad,covers⟩ := ih
    by_cases present : BadPoint m c x ∧ x ∉ bs.flatMap OrbitBlock.points
    · let a := frobeniusBlock σ period x
      refine ⟨a :: bs, List.pairwise_cons.mpr ⟨?_,disj⟩, ?_, ?_⟩
      · intro b hb y hy hyb
        apply present.2
        refine List.mem_flatMap.mpr ⟨b,hb,?_⟩
        have step := b.closed
        rcases orbitConjugates σ x y hy with eq | eq | eq | eq
        · exact eq ▸ hyb
        · rw [eq] at hyb
          simpa only [period] using step _ (step _ (step _ hyb))
        · rw [eq] at hyb
          simpa only [period] using step _ (step _ hyb)
        · rw [eq] at hyb
          simpa only [period] using step _ hyb
      · intro b hb
        rcases List.mem_cons.mp hb with rfl | h
        · exact present.1
        · exact bad b h
      · intro y hy h
        rw [List.flatMap_cons]
        rcases List.mem_cons.mp hy with rfl | hy
        · exact List.mem_append_left _ a.inside
        · exact List.mem_append_right _ (covers y hy h)
    · refine ⟨bs,disj,bad,?_⟩
      intro y hy h
      rcases List.mem_cons.mp hy with rfl | hy
      · exact Classical.byContradiction fun hn => present ⟨h,hn⟩
      · exact covers _ hy h

theorem squarePreimages (xs ys : List K) (unique : xs.Nodup)
    (cover : ∀ x ∈ xs, x*x ∈ ys) : xs.length ≤ 2 * ys.length := by
  let rep := fun y => if h : ∃ x : K, x*x = y then Classical.choose h else 0
  let code := fun x : K => (decide (x = rep (x*x)), x*x)
  have eq (x : K) : rep (x*x) * rep (x*x) = x*x := by
    have h : ∃ a : K, a*a = x*x := ⟨x,rfl⟩
    simp only [rep, dif_pos h]
    exact Classical.choose_spec h
  have neg (x : K) (ne : x ≠ rep (x*x)) : x = -rep (x*x) := by
    have := eq x
    have zero : (x - rep (x*x))*(x + rep (x*x)) = 0 := by grind only
    rcases Field.of_mul_eq_zero zero with a | a
    · exact False.elim (ne (AddCommGroup.sub_eq_zero_iff.mp a))
    · grind only
  have inj (x y : K) (h : code x = code y) : x = y := by
    have same : x*x = y*y := congrArg Prod.snd h
    have bit : decide (x = rep (x*x)) = decide (y = rep (y*y)) := congrArg Prod.fst h
    by_cases hx : x = rep (x*x)
    · have hy : y = rep (y*y) := of_decide_eq_true (bit.symm.trans (_root_.decide_eq_true hx))
      exact hx.trans ((congrArg rep same).trans hy.symm)
    · have hy : y ≠ rep (y*y) := fun e => hx (of_decide_eq_true (bit.trans (_root_.decide_eq_true e)))
      exact (neg x hx).trans ((congrArg (fun q => -rep q) same).trans (neg y hy).symm)
  have bound := countInjection unique code (ys := pairs [true,false] ys)
    (fun x _ y _ => inj x y) (fun x hx => inPairs.mpr ⟨by cases (code x).1 <;> simp, cover x hx⟩)
  rw [pairCount] at bound
  exact bound

theorem badScalarCount (m : Map B K) (σ : Map K K) (sizes : FieldSizes B K)
    (fixed : ∀ x, σ.apply x = x ↔ ∃ b, m.apply b = x)
    (period : ∀ x, σ.apply (σ.apply (σ.apply (σ.apply x))) = x)
    (c : RowCheck m) (xs : List K) (unique : xs.Nodup)
    (bad : ∀ x ∈ xs, BadPoint m c (x*x)) : xs.length ≤ 32 := by
  obtain ⟨bs,sep,allBad,cover⟩ := coverBad m σ period c (xs.map (fun x => x*x))
  have count := badBlockCount m σ sizes fixed c bs sep allBad
  have len (l : List (OrbitBlock σ)) : (l.flatMap OrbitBlock.points).length ≤ 4*l.length := by
    induction l with
    | nil => simp
    | cons b l ih =>
      rw [List.flatMap_cons, List.length_append, List.length_cons]
      have := b.bound
      omega
  have width := len bs
  have bound := squarePreimages xs (bs.flatMap OrbitBlock.points) unique
    fun x hx => cover _ (List.mem_map.mpr ⟨x,hx,rfl⟩) (bad x hx)
  omega

end
end Fastpq.Security
