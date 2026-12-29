import FastpqFundedNeighbours
import FastpqFundedUpdate

/-! The live-interval counter in FundedPaths::allocate. Each observed
neighbour contributes one real deletion. Insertion adds a single new span,
even if both deletions rebalanced the tree. When there is another key to
process, the output live count fits the original key-count reservation.
The argument concerns the logical tree. Physical free-list reuse is separate. -/

-- Rust: crates/fastpq_prover/src/gadgets/public_transfer_statement/execution_effect/funded_paths.rs

namespace Fastpq.Security.FundedSize
open FundedTree FundedMerge
open FundedIntervals (Table Valid)
open FundedUpdate (Adjacent trimmed kept second absent)
set_option maxHeartbeats 1000000
set_option maxRecDepth 8192

variable {t : Tree} {a : Table} {p : Nat}

private theorem unique (ord : Ordered t) : (items t).Nodup := by
  unfold Ordered at ord
  exact ord.imp (fun {x y} lt eq => Nat.ne_of_lt lt (congrArg Span.lo eq))

private theorem same_length {xs ys : List Span} (hx : xs.Nodup) (hy : ys.Nodup)
    (mem : ∀ x, x ∈ xs ↔ x ∈ ys) : xs.length = ys.length := by
  apply List.Perm.length_eq
  apply List.perm_iff_count.mpr
  intro x
  by_cases here : x ∈ xs
  · have xlo := List.count_pos_iff.mpr here
    have ylo := List.count_pos_iff.mpr ((mem x).mp here)
    have xhi := List.nodup_iff_count.mp hx x
    have yhi := List.nodup_iff_count.mp hy x
    omega
  · exact (List.count_eq_zero.mpr here).trans (List.count_eq_zero.mpr (mt (mem x).mpr here)).symm

theorem added (ord : Ordered t) (x : Span) (fresh : ∀ z ∈ items t, z.lo ≠ x.lo) :
    (items (add t x)).length = (items t).length + 1 := by
  obtain ⟨ordered,added⟩ := FundedContents.added ord x fresh
  have no : x ∉ items t := fun h => fresh x h rfl
  exact same_length (unique ordered) (List.nodup_cons.mpr ⟨no,unique ord⟩)
    fun z => (added z).trans List.mem_cons.symm

theorem erased (ord : Ordered t) {x : Span} (present : x ∈ items t) :
    (items (erase t x.lo)).length + 1 = (items t).length := by
  obtain ⟨ordered,erased⟩ := FundedContents.erased ord x.lo
  have no : x ∉ items (erase t x.lo) := fun h => ((erased x).mp h).1 rfl
  refine same_length (List.nodup_cons.mpr ⟨no,unique ordered⟩) (unique ord) ?_
  intro z
  rw [List.mem_cons,erased]
  constructor
  · rintro (rfl|⟨_,mem⟩)
    · exact present
    · exact mem
  · intro mem
    by_cases eq : z.lo = x.lo
    · exact .inl (FundedContents.key ord mem present eq)
    · exact .inr ⟨eq,mem⟩

theorem trimmed_size (ord : Ordered t) (x : Option Span)
    (present : ∀ z, x = some z → z ∈ items t) :
    (items (cut t x)).length + x.isSome.toNat = (items t).length := by
  cases x with
  | none => rfl
  | some z => exact erased ord (present z rfl)

private theorem adjacent (cov : Covers t a) (ok : Valid a) (free : a.raw p = none) :
    Adjacent t a p :=
  ⟨FundedNeighbours.left cov ok free,FundedNeighbours.right cov ok free,
   FundedNeighbours.start cov ok free,FundedNeighbours.finish cov ok free⟩

/-- Both subtractions are exact before inserting the merged interval. -/
theorem removals (cov : Covers t a) (ok : Valid a) (free : a.raw p = none) :
    (items (remaining t p)).length + (after t p).isSome.toNat + (before t p).isSome.toNat =
      (items t).length := by
  have adj := adjacent cov ok free
  have prev : ∀ x, before t p = some x → x ∈ items t := fun x hx => ((adj.left x).mp hx).1
  have ord := (trimmed cov.ordered (before t p) prev).1
  rw [remaining,trimmed_size ord (after t p) (fun _ h => second cov adj h),
    trimmed_size cov.ordered (before t p) prev]

theorem next_live (cov : Covers t a) (ok : Valid a) (free : a.raw p = none) :
    (items (coalesce t p)).length =
      (items t).length - (before t p).isSome.toNat - (after t p).isSome.toNat + 1 := by
  have adj := adjacent cov ok free
  have erasures := removals cov ok free
  rw [coalesce,added (kept cov adj).1 _ (absent cov adj free)]
  omega

theorem growth (cov : Covers t a) (ok : Valid a) (free : a.raw p = none) :
    (items (coalesce t p)).length ≤ (items t).length + 1 := by
  rw [next_live cov ok free]
  omega

theorem room (cov : Covers t a) (ok : Valid a) (free : a.raw p = none)
    {processed count : Nat} (live : (items t).length ≤ processed) (pending : processed < count) :
    (items (coalesce t p)).length ≤ count := by
  have bound := growth cov ok free
  omega

end Fastpq.Security.FundedSize
