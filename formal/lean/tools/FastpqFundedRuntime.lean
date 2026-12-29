import FastpqFundedCapacity
import FastpqFundedWindow
import FastpqFundedArena

/-! Resource bounds for every entry census accepted by preparation.
The tree walk and the declarative assignment give identical locations,
steps and failures. Capacity follows from the distinct assigned paths.
The arena theorem applies to admitted indexed edits on that capacity.
TODO: connect every recursive edit in the linked preparer to these edits. -/
namespace Fastpq.Security.FundedRuntime
open NoritoProof (Bytes)
open FundedDictionary (ordered)
open FundedWalk (Models Matches run empty)
open FundedStatement (Census Input Output keys)
set_option maxHeartbeats 1500000
set_option maxRecDepth 8192

/-- This bound applies to the entire ordered assignment after reservation.
The exhausted limit counts the failing lookup. -/
theorem outcome (rows : List Bytes) (cap : Nat) (fit : (ordered rows).length ≤ 2^32) :
    let ks := ordered rows
    (∃ s tab, run ks.length cap empty ks = some (.ok s) ∧ Models s tab ∧
      FundedDictionary.scan ks.length cap FundedIntervals.empty ks = some tab ∧
      s.steps ≤ 4 * ks.length) ∨
    (∃ r a, run ks.length cap empty ks = some (.error r) ∧ Models r.committed a ∧
      r.halt = ⟨.limit,cap+1⟩ ∧ cap < 4 * ks.length) := by
  let ks := ordered rows
  have same := FundedWalk.all rows cap (by omega)
  have scan := FundedCharge.scan ks.length cap ks FundedIntervals.initial
    (Nat.zero_le _) (by decide)
  change Matches (run ks.length cap empty ks) (FundedCharge.run ks.length cap FundedIntervals.empty ks) at same
  dsimp only
  cases tree : run ks.length cap empty ks with
  | none =>
    rw [tree] at same
    cases FundedCharge.run ks.length cap FundedIntervals.empty ks <;> contradiction
  | some result =>
    rw [tree] at same
    cases spec : FundedCharge.run ks.length cap FundedIntervals.empty ks with
    | error ref =>
      rw [spec] at same
      cases result with
      | ok _ => contradiction
      | error e =>
        obtain ⟨agree,model⟩ := same
        obtain ⟨cost,small⟩ := FundedWindow.limit fit spec
        exact .inr ⟨e,ref.committed,rfl,model,agree.trans cost,small⟩
    | ok a =>
      rw [spec] at same scan
      cases result with
      | error _ => contradiction
      | ok s =>
        have model : Models s a := same
        have ok : FundedDictionary.scan ks.length cap FundedIntervals.empty ks = some a := scan.symm
        refine .inl ⟨s,a,rfl,model,ok,?_⟩
        rw [model.steps]
        simpa [FundedIntervals.empty] using FundedWindow.scan_cost FundedIntervals.initial ok

/-- The signed payment uses a table obtained from the charged tree walk.
No bound on the caller's abstract Natural-valued limits is needed. -/
def Allocated (c : Census) (x : Input) (o : Output) : Prop :=
  let ks := ordered (keys c x)
  ks.length ≤ 2^32 ∧ 32 * ks.length ≤ 9223372036854775807 ∧
  ∃ s, run ks.length c.maxSteps empty ks = some (.ok s) ∧
    Models s o.table ∧ s.steps ≤ 4 * ks.length

theorem prepared {c x o} (made : FundedStatement.prepare c x = some o) :
    Allocated c x o := by
  have built := (FundedStatement.ready made).assigned
  have bound := FundedCapacity.size built
  obtain ⟨s,done,model⟩ := FundedWalk.prepared made (by omega)
  refine ⟨bound,by omega,s,done,model,?_⟩
  rw [model.steps]
  simp only [FundedDictionary.build] at built
  split at built
  · simpa [FundedIntervals.empty] using FundedWindow.scan_cost FundedIntervals.initial built
  contradiction

theorem custody {c x o} (made : FundedStatement.prepare c x = some o)
    {budget pool credits loc a rem b}
    (hold : FundedArena.reserve budget pool (ordered (keys c x)).length credits loc = .ready a rem)
    (edits : FundedArena.Edits a b) :
    b.backing.pool = budget ∧ b.backing.held + rem = credits ∧ b.live ≤ 2^32 ∧
    ∃ fs, FundedArena.follow b.nodes b.nodes.length b.free = some fs ∧ FundedArena.Valid b fs := by
  obtain ⟨eq,_,paid,live,chain⟩ := FundedArena.custody hold edits
  exact ⟨eq,paid,Nat.le_trans live (prepared made).1,chain⟩

end Fastpq.Security.FundedRuntime
