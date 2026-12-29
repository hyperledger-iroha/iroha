import FastpqFundedTape
import FastpqScaleSearch

/-! Typed order for the scale census. `FastpqExecutionAssetV1` derives
`Ord` on a definition identifier followed by an incarnation. The former
wraps a 16-byte array and the latter wraps the 32-byte hash. We compare
these two fields in declaration order and project each name only after
sorting. Equal assets need no tie-breaking rule. -/
namespace Fastpq.Security.ScaleAssets
open FundedKey (Asset name readName name_recover)
open FundedTape (Tape Effect common)
open NoritoProof (Bytes)
set_option maxHeartbeats 1400000
set_option maxRecDepth 8192

def before (a b : Asset) := decide (a.definition.toList ≤ b.definition.toList ∧
  (a.definition = b.definition → a.token.toList ≤ b.token.toList))

def compareName (x y : Bytes) := before (readName x) (readName y)
def cmp (x y : Effect) := before x.asset y.asset
def arrange (t : Tape) := t.mergeSort cmp

theorem refl (x : Bytes) : compareName x x = true := by
  simp [compareName,before]

theorem trans {a b c : Asset} (ab : before a b) (bc : before b c) : before a c := by
  simp only [before,decide_eq_true_eq] at *
  refine ⟨Std.le_trans ab.1 bc.1,fun eq => ?_⟩
  have same := Vector.toList_inj.mp (Std.le_antisymm ab.1 (eq.symm ▸ bc.1))
  exact Std.le_trans (ab.2 same) (bc.2 (same.symm.trans eq))

theorem total (a b : Asset) : before a b || before b a := by
  simp only [Bool.or_eq_true,before,decide_eq_true_eq]
  by_cases eq : a.definition = b.definition
  · rw [eq]
    simp only [Std.le_refl,true_implies,true_and]
    exact Std.le_total
  simpa [eq,Ne.symm eq] using (Std.le_total (a := a.definition.toList) (b := b.definition.toList))

theorem equal {a b : Asset} (ab : before a b) (ba : before b a) : a = b := by
  simp only [before,decide_eq_true_eq] at *
  have d := Vector.toList_inj.mp (Std.le_antisymm ab.1 ba.1)
  have h := Vector.toList_inj.mp (Std.le_antisymm (ab.2 d) (ba.2 d.symm))
  cases a
  cases b
  cases d
  cases h
  rfl

theorem sorted (t : Tape) : t.Perm (arrange t) ∧
    (arrange t).Pairwise (fun x y => cmp x y = true) :=
  ⟨(List.mergeSort_perm _ _).symm,List.pairwise_mergeSort (le := cmp)
    (fun _ _ _ h k => trans h k) (fun x y => total x.asset y.asset) t⟩

theorem grouped {ys : Tape} (h : ys.Pairwise fun x y => cmp x y = true) :
    ScaleSearch.Grouped compareName (ys.map Effect.item) := by
  apply List.pairwise_map.mpr
  apply List.Pairwise.imp _ h
  intro a b ab
  simp only [Effect.item,compareName,name_recover]
  by_cases ba : before b.asset a.asset = true
  · exact Or.inl (congrArg name (equal ab ba))
  exact Or.inr ⟨ab,by simpa using ba⟩

/-- An arbitrary sorted permutation of the effect references suffices
for the cursor writes and the subsequent binary search. -/
theorem census {t ys : Tape} {e} (p : t.Perm ys)
    (h : ys.Pairwise fun x y => cmp x y = true) (hit : e ∈ t) :
    ∃ states i, ScaleCursor.run (ys.map Effect.item) = some states ∧
      ScaleSearch.run compareName states (name e.asset) = some (.ok i) ∧
      states[i]? = some (name e.asset,common t e.asset) :=
  ScaleSearch.census refl (grouped h) (p.map Effect.item) (s := e.op.values.peak)
    (List.mem_map.mpr ⟨e,hit,rfl⟩)

/-- A single census serves every original effect, including retirements. -/
theorem lookup (t : Tape) :
    ∃ states, ScaleCursor.run ((arrange t).map Effect.item) = some states ∧
      ∀ e ∈ t, ∃ i, ScaleSearch.run compareName states (name e.asset) = some (.ok i) ∧
        states[i]? = some (name e.asset,common t e.asset) := by
  refine ⟨_,ScaleCursor.compacted _,fun e hit => ?_⟩
  obtain ⟨ys,i,run,found,atIndex⟩ := census (sorted t).1 (sorted t).2 hit
  rw [ScaleCursor.compacted] at run
  cases run
  exact ⟨i,found,atIndex⟩

end Fastpq.Security.ScaleAssets
