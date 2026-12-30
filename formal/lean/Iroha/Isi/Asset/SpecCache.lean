import Iroha.Isi.Asset.Checked

/-! Refinement for erasing the transaction-local numeric-specification cache from the native
balance guards. The specification table remains fixed through a sequence of these lookups.
A miss loads the fast slot, its next hit promotes into the map, and map hits refresh the slot. -/
namespace Iroha.Isi.Asset.SpecCache

structure Cache where
  slot : Option (AssetDefId × NumericSpec)
  map : AssetDefId → Option NumericSpec

def empty : Cache := ⟨none,fun _ => none⟩

def promote (c : Cache) (d : AssetDefId) (s : NumericSpec) : Cache :=
  if (c.map d).isSome then c else {c with map := replace c.map d (some s)}

def lower (l : Ledger) (c : Cache) (d : AssetDefId) : Option (NumericSpec × Cache) := do
  let s ← (c.map d).orElse (fun _ => l.spec d)
  return (s,{c with slot := some (d,s)})

def read (l : Ledger) (c : Cache) (d : AssetDefId) : Option (NumericSpec × Cache) :=
  match c.slot with
  | some (k,s) => if k = d then some (s,promote c d s) else lower l c d
  | none => lower l c d

structure Coherent (l : Ledger) (c : Cache) : Prop where
  map : ∀ k s, c.map k = some s → l.spec k = some s
  slot : ∀ k s, c.slot = some (k,s) → l.spec k = some s

theorem empty_coherent (l : Ledger) : Coherent l empty := by constructor <;> simp [empty]

private theorem lower_facts {l c d} (hc : Coherent l c) :
    (lower l c d).map Prod.fst = l.spec d ∧
      ∀ s t, lower l c d = some (s,t) → Coherent l t := by
  cases hm : c.map d with
  | some v =>
    have h := hc.map d v hm
    simp [lower,hm,h]
    exact ⟨hc.map,fun k s e => by cases e; exact h⟩
  | none =>
    cases hs : l.spec d with
    | none => simp [lower,hm,hs]
    | some v =>
      simp [lower,hm,hs]
      exact ⟨hc.map,fun k s e => by cases e; exact hs⟩

theorem read_facts {l c d} (hc : Coherent l c) :
    (read l c d).map Prod.fst = l.spec d ∧
      ∀ s t, read l c d = some (s,t) → Coherent l t := by
  cases h : c.slot with
  | none => simpa [read,h] using (lower_facts (d := d) hc)
  | some slot =>
    rcases slot with ⟨k,s⟩
    by_cases hk : k = d
    · subst k
      have hs := hc.slot d s h
      simp [read,h,hs]
      unfold promote
      split
      · exact hc
      · refine ⟨?_,hc.slot⟩
        intro x y v
        by_cases he : x = d
        · subst x; simp [replace] at v; rwa [← v]
        · exact hc.map x y (by simpa [replace,he] using v)
    · simpa [read,h,hk] using (lower_facts (d := d) hc)

inductive History (l : Ledger) : Cache → Prop
  | start : History l empty
  | hit {c t d s} : History l c → read l c d = some (s,t) → History l t

theorem History.coherent {l c} (h : History l c) : Coherent l c := by
  induction h with
  | start => exact empty_coherent _
  | hit _ lookup ih => exact (read_facts ih).2 _ _ lookup

end Iroha.Isi.Asset.SpecCache
