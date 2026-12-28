import FastpqFundedMerge
import FastpqFundedBalance

/-! In-order effects of the two deletions and one insertion. The left
and right neighbours, when both present, have different search keys.
In particular the second deletion still has a live target even when
deleting the first neighbour copied its successor over it. -/
namespace Fastpq.Security.FundedUpdate
open FundedTree FundedMerge FundedBalance
open FundedIntervals (Table Valid top upper)
set_option maxHeartbeats 1400000
set_option maxRecDepth 8192

theorem cut_avl {t} (h : AVL t) (x) : AVL (cut t x) := by
  cases x with
  | none => exact h
  | some v => exact (erased t v.lo h).1

theorem avl {t} (h : AVL t) (p : Nat) : AVL (coalesce t p) :=
  (added _ _ (cut_avl (cut_avl h _) _)).1

theorem trimmed {t : Tree} (ord : Ordered t) (x : Option Span)
    (present : ∀ z, x = some z → z ∈ items t) :
    Ordered (cut t x) ∧ ∀ z, z ∈ items (cut t x) ↔ z ∈ items t ∧ x ≠ some z := by
  cases x with
  | none => exact ⟨ord,by simp [cut]⟩
  | some v =>
    obtain ⟨o,h⟩ := FundedContents.erased ord v.lo
    refine ⟨o,fun z => ?_⟩
    rw [cut,h]
    constructor
    · rintro ⟨ne,m⟩
      exact ⟨m,fun eq => ne (congrArg Span.lo (Option.some.inj eq.symm))⟩
    · rintro ⟨m,ne⟩
      exact ⟨fun eq => ne (congrArg some (FundedContents.key ord (present _ rfl) m eq.symm)),m⟩

theorem extent {a : Table} (ok : Valid a) {p q} (used : a.raw p ≠ none)
    (lo : p ≤ q) (hi : q ≤ a.stop p) :
    a.raw q ≠ none ∧ a.stop q = a.stop p := by
  obtain ⟨x,hx⟩ := Option.ne_none_iff_exists'.mp used
  obtain ⟨_,_,gap,range⟩ := ok.extent _ _ hx
  have taken := range q lo hi
  obtain ⟨y,hy⟩ := Option.ne_none_iff_exists'.mp taken
  obtain ⟨_,_,gap',range'⟩ := ok.extent _ _ hy
  refine ⟨taken,?_⟩
  by_cases short : a.stop q < a.stop p
  · exact False.elim (range _ (by omega) (by omega) gap')
  by_cases long : a.stop p < a.stop q
  · exact False.elim (range' _ (by omega) (by omega) gap)
  omega

structure Adjacent (t : Tree) (a : Table) (p : Nat) : Prop where
  left : ∀ x, before t p = some x ↔ x ∈ items t ∧ x.hi+1 = p
  right : ∀ x, after t p = some x ↔ x ∈ items t ∧ p+1 = x.lo
  start : (merged t p).lo ≤ p ∧ ((merged t p).lo = 0 ∨ a.raw ((merged t p).lo - 1) = none)
  finish : (merged t p).hi = upper a p

variable {t : Tree} {a : Table} {p : Nat}

theorem second (cov : Covers t a) (adj : Adjacent t a p) {x} (hit : after t p = some x) :
    x ∈ items (cut t (before t p)) := by
  obtain ⟨mem,side⟩ := (adj.right _).mp hit
  have h := trimmed cov.ordered (before t p) fun z hz => ((adj.left _).mp hz).1
  refine (h.2 _).mpr ⟨mem,fun eq => ?_⟩
  have := ((adj.left x).mp eq).2
  have := (cov.bounds _ mem).1
  omega

theorem kept (cov : Covers t a) (adj : Adjacent t a p) :
    Ordered (remaining t p) ∧ ∀ x, x ∈ items (remaining t p) ↔
      x ∈ items t ∧ x.hi+1 ≠ p ∧ p+1 ≠ x.lo := by
  obtain ⟨ord,h⟩ := trimmed cov.ordered (before t p) fun z hz => ((adj.left _).mp hz).1
  obtain ⟨fin,g⟩ := trimmed ord (after t p) fun _ hz => second cov adj hz
  refine ⟨fin,fun x => ?_⟩
  rw [remaining,g,h]
  simp only [Ne,adj.left x,adj.right x]
  grind only

theorem absent (cov : Covers t a) (adj : Adjacent t a p) (free : a.raw p = none) :
    ∀ x ∈ items (remaining t p), x.lo ≠ (merged t p).lo := by
  intro x hx
  obtain ⟨m,notLeft,_⟩ := ((kept cov adj).2 x).mp hx
  cases left : before t p with
  | none =>
    have vacant : x.lo ≠ p := fun eq =>
      (cov.stop x m x.lo (Nat.le_refl _) (cov.bounds _ m).1).1 (eq.symm ▸ free)
    simpa [merged,left] using vacant
  | some y =>
    obtain ⟨old,side⟩ := (adj.left _).mp left
    simp only [merged,left,Option.map_some,Option.getD_some]
    intro eq
    have := FundedContents.key cov.ordered m old eq
    exact notLeft (this.symm ▸ side)

theorem contents (cov : Covers t a) (adj : Adjacent t a p) (free : a.raw p = none) :
    Ordered (coalesce t p) ∧ ∀ x, x ∈ items (coalesce t p) ↔
      x = merged t p ∨ x ∈ items t ∧ x.hi+1 ≠ p ∧ p+1 ≠ x.lo := by
  obtain ⟨ord,h⟩ := kept cov adj
  obtain ⟨out,m⟩ := FundedContents.added ord _ (absent cov adj free)
  exact ⟨out,fun x => (m x).trans (or_congr_right (h x))⟩

end Fastpq.Security.FundedUpdate
