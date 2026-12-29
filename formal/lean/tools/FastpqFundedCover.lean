import FastpqFundedUpdate
import FastpqFundedNeighbours

/-! A tree update represents insertion into the logical occupied map,
including maximal intervals on both sides of the inserted point. -/
namespace Fastpq.Security.FundedCover
open FundedTree FundedMerge FundedUpdate
open FundedIntervals (Table Valid top upper)
open NoritoProof (Bytes)
set_option maxHeartbeats 1800000
set_option maxRecDepth 8192

variable {t : Tree} {a : Table} {p : Nat} {k : Bytes} {charge : Nat}

theorem empty : Covers .nil FundedIntervals.empty := by
  constructor <;> simp [Ordered,items,FundedIntervals.empty]

theorem adjacent (cov : Covers t a) (ok : Valid a) (free : a.raw p = none) : Adjacent t a p :=
  ⟨FundedNeighbours.left cov ok free,FundedNeighbours.right cov ok free,
    FundedNeighbours.start cov ok free,FundedNeighbours.finish cov ok free⟩

def entry (a : Table) (x : Span) :=
  (x.lo = 0 ∨ a.raw (x.lo - 1) = none) ∧ a.raw x.lo ≠ none ∧ a.stop x.lo = x.hi

theorem combined (cov : Covers t a) (adj : Adjacent t a p) (free : a.raw p = none)
    (k : Bytes) (charge : Nat) : entry (FundedIntervals.insert a k p charge) (merged t p) := by
  have low := adj.start.1
  refine ⟨?_,?_⟩
  · rcases adj.start.2 with hz|gap
    · exact .inl hz
    by_cases hz : (merged t p).lo = 0
    · exact .inl hz
    exact .inr (by simp [FundedIntervals.insert,show (merged t p).lo - 1 ≠ p by omega,gap])
  rw [adj.finish]
  cases h : before t p with
  | none => simp [merged,h,FundedIntervals.insert]
  | some x =>
    obtain ⟨mem,side⟩ := (adj.left x).mp h
    have bound := (cov.bounds _ mem).1
    obtain ⟨raw,stop⟩ := cov.stop x mem x.lo (Nat.le_refl _) bound
    have ne : x.lo ≠ p := fun e => raw (e.symm ▸ free)
    simp [merged,h,FundedIntervals.insert,ne,raw,stop,side]

theorem unchanged (cov : Covers t a) (free : a.raw p = none)
    (k : Bytes) (charge : Nat) {x} (mem : x ∈ items t) (l : x.hi+1 ≠ p) (r : p+1 ≠ x.lo) :
    entry (FundedIntervals.insert a k p charge) x := by
  obtain ⟨raw,stop⟩ := cov.stop x mem x.lo (Nat.le_refl _) (cov.bounds _ mem).1
  have ne : x.lo ≠ p := fun e => raw (e.symm ▸ free)
  refine ⟨?_,by simp [FundedIntervals.insert,ne,raw,stop,l]⟩
  rcases cov.start x mem with hz|gap
  · exact .inl hz
  by_cases hz : x.lo = 0
  · exact .inl hz
  exact .inr (by simp [FundedIntervals.insert,show x.lo - 1 ≠ p by omega,gap])

theorem contains (cov : Covers t a) (adj : Adjacent t a p)
    (x : Span) (mem : x ∈ items t) (side : x.hi+1 = p ∨ p+1 = x.lo) :
    (merged t p).lo ≤ x.lo ∧ x.hi ≤ (merged t p).hi := by
  rcases side with l|r
  · have left := (adj.left x).mpr ⟨mem,l⟩
    have bound : p ≤ upper a p := by
      unfold upper
      split
      · exact Nat.le_refl _
      · rename_i used
        obtain ⟨y,my,lo,hi⟩ := cov.complete _ used
        have e := (cov.stop y my _ lo hi).2
        omega
    exact ⟨by simp [merged,left],by rw [adj.finish];omega⟩
  have right := (adj.right x).mpr ⟨mem,r⟩
  exact ⟨by have := adj.start.1;omega,by simp [merged,right]⟩

theorem coalesced (cov : Covers t a) (ok : Valid a) (fresh : a.path k = none)
    (free : a.raw p = none) (fit : p ≤ top) (cost : Nat) :
    Covers (coalesce t p) (FundedIntervals.insert a k p cost) := by
  let out := FundedIntervals.insert a k p cost
  have valid : Valid out := FundedIntervals.inserted ok fresh free fit
  have adj := adjacent cov ok free
  obtain ⟨ordered,rows⟩ := contents cov adj free
  have all : ∀ x ∈ items (coalesce t p), entry out x := by
    intro x hx
    rcases (rows _).mp hx with rfl|⟨old,l,r⟩
    · exact combined cov adj free _ _
    exact unchanged cov free _ _ old l r
  have limits : ∀ x ∈ items (coalesce t p), x.lo ≤ x.hi ∧ x.hi ≤ top := by
    intro x hx
    obtain ⟨_,raw,e⟩ := all x hx
    obtain ⟨v,hv⟩ := Option.ne_none_iff_exists'.mp raw
    obtain ⟨l,r,_⟩ := valid.extent _ _ hv
    exact ⟨e ▸ l,e ▸ r⟩
  refine ⟨ordered,limits,fun x hx => (all x hx).1,?_,?_⟩
  · intro x hx q lo hi
    obtain ⟨_,raw,e⟩ := all x hx
    have hit := extent valid raw lo (e.symm ▸ hi)
    exact ⟨hit.1,hit.2.trans e⟩
  intro q used
  have here : merged t p ∈ items (coalesce t p) := (rows _).mpr (.inl rfl)
  by_cases same : q = p
  · subst q
    have right : p ≤ (merged t p).hi := by
      have chosen : out.raw p = some k := by simp [out,FundedIntervals.insert]
      have lower := (valid.extent _ _ chosen).1
      rw [adj.finish]
      simpa [out,FundedIntervals.insert] using lower
    exact ⟨_,here,adj.start.1,right⟩
  have occupied : a.raw q ≠ none := by simpa [FundedIntervals.insert,same] using used
  obtain ⟨x,hx,lo,hi⟩ := cov.complete q occupied
  by_cases joined : x.hi+1 = p ∨ p+1 = x.lo
  · obtain ⟨a',b'⟩ := contains cov adj x hx joined
    exact ⟨_,here,Nat.le_trans a' lo,Nat.le_trans hi b'⟩
  exact ⟨x,(rows x).mpr (.inr ⟨hx,fun e => joined (.inl e),fun e => joined (.inr e)⟩),lo,hi⟩

end Fastpq.Security.FundedCover
