import FastpqFundedSort
import FastpqFundedRanks
import FastpqFundedBatch

/-! The index written before chronology still selects the correct
full key after canonical sorting. We use the supplied normalized keys
and prove the result for all sorted permutations. The two passes may
order equal keys differently. The key copies themselves must succeed.
TODO: derive the normalized key tape and successful copy operations
from the ledger's funded row builder and its reservation. -/
namespace Fastpq.Security.FundedRows
open NoritoProof (Bytes)
open FundedSort (Sorted arrange)
open FundedDictionary (ordered)
open FundedStatement (keys)
set_option maxHeartbeats 1700000
set_option maxRecDepth 8192

def table (rows : List FundedSort.Row) : List Bytes := FundedRuns.push [] (rows.map Prod.snd)

structure Assignment (rows : List FundedSort.Row) (s : FundedRanks.State) : Prop where
  count : s.count = (table rows).length
  slot : ∀ i k, (i,k) ∈ rows → ∃ j, s.index i = some j ∧ (table rows)[j]? = some k
  distinct : (table rows).Nodup

variable {ks : List Bytes} {first second : List FundedSort.Row} {limit : Nat}

theorem counted (h : Sorted ks first) :
    FundedRuns.unique none (first.map Prod.snd) = ordered ks :=
  (FundedRuns.ordered h.keys).trans (FundedOrder.ordered_eq fun _ => (FundedSort.keys h).mem_iff)

theorem pushed (h : Sorted ks second) : table second = ordered ks := by
  simp only [table,FundedRuns.appended,List.getLast?_nil,List.nil_append,counted h]

theorem refused (h : Sorted ks first) :
    FundedRanks.run first limit = none ↔ limit < (ordered ks).length := by
  rw [FundedRanks.refused,counted h]

theorem assigned (a : Sorted ks first) (b : Sorted ks second)
    (fit : (ordered ks).length ≤ limit) :
    ∃ s, FundedRanks.run first limit = some s ∧ Assignment second s := by
  obtain ⟨s,pass,count,each⟩ :=
    FundedRanks.complete (FundedSort.indices a) ((counted a).symm ▸ fit :
      (FundedRuns.unique none (first.map Prod.snd)).length ≤ limit)
  rw [counted a] at count each
  refine ⟨s,pass,?_,fun i k mem => ?_,?_⟩
  · rw [pushed b,count]
  · rw [pushed b]
    exact each i k ((FundedSort.lookup a).mpr ((FundedSort.lookup b).mp mem))
  · rw [pushed b]
    exact FundedWalk.distinct _

private theorem unambiguous {xs : List Bytes} {i j : Nat} {x : Bytes} (nd : xs.Nodup)
    (p : xs[i]? = some x) (q : xs[j]? = some x) : i = j := by
  induction xs generalizing i j with
  | nil => simp at p
  | cons y ys ih =>
    obtain ⟨out,tail⟩ := List.nodup_cons.mp nd
    cases i <;> cases j
    · rfl
    · simp only [List.getElem?_cons_zero,Option.some.injEq] at p
      subst y
      exact False.elim (out (List.mem_iff_getElem?.mpr ⟨_,q⟩))
    · simp only [List.getElem?_cons_zero,Option.some.injEq] at q
      subst y
      exact False.elim (out (List.mem_iff_getElem?.mpr ⟨_,p⟩))
    · exact congrArg Nat.succ (ih tail p q)

theorem same {s i j x y} (done : Assignment second s) (left : (i,x) ∈ second)
    (right : (j,y) ∈ second) : s.index i = s.index j ↔ x = y := by
  obtain ⟨a,ia,pa⟩ := done.slot _ _ left
  obtain ⟨b,ib,pb⟩ := done.slot _ _ right
  rw [ia,ib,Option.some.injEq]
  constructor
  · rintro rfl
    exact Option.some.inj (pa.symm.trans pb)
  · rintro rfl
    exact unambiguous done.distinct pa pb

/-- Use the computed index for the second pass. The path is selected
from the materialized key array, with one entry per run. -/
def resolve (s : FundedRanks.State) (rows : List FundedSort.Row) (path : Bytes → Option Nat)
    (i : Nat) : Option (Bytes × Nat) := do
  let j ← s.index i
  let k ← (table rows)[j]?
  let p ← path k
  return (k,p)

theorem prepared {c x o} (ready : FundedStatement.Ready c x o)
    (a : Sorted (keys c x) first) (b : Sorted (keys c x) second) :
    ∃ s, FundedRanks.run first c.maxKeys = some s ∧ Assignment second s ∧
      ∀ i k, (i,k) ∈ second → ∃ p, resolve s second o.table.path i = some (k,p) ∧
        o.table.raw p = some k := by
  have fit : (ordered (keys c x)).length ≤ c.maxKeys := by
    have proof := ready.assigned
    simp only [FundedDictionary.build] at proof
    split at proof
    · assumption
    contradiction
  obtain ⟨s,run,done⟩ := assigned a b fit
  refine ⟨s,run,done,fun i k mem => ?_⟩
  obtain ⟨j,ij,jk⟩ := done.slot i k mem
  obtain ⟨valid,h⟩ := FundedDictionary.built ready.assigned
  have key := List.mem_iff_getElem?.mpr ⟨i,(FundedSort.lookup b).mp mem⟩
  obtain ⟨p,found⟩ := Option.isSome_iff_exists.mp ((h k).mpr key)
  exact ⟨p,by simp [resolve,ij,jk,found],(valid.inverse k p).mp found⟩

/-- Execute both sorting passes, the row-index writes and the indexed
arena loop on exactly the key sequence selected by the second pass. -/
theorem generated {c x o} (made : FundedStatement.prepare c x = some o)
    (rank : Nat → Nat) {budget pool credits loc a rem}
    (hold : FundedArena.reserve budget pool (ordered (keys c x)).length credits loc = .ready a rem) :
    let first := arrange (keys c x) (fun _ => 0)
    let second := arrange (keys c x) rank
    ∃ s b, FundedRanks.run first c.maxKeys = some s ∧ Assignment second s ∧
      FundedBatch.run c.maxSteps a (fun _ => none) 0 (table second) =
        some ⟨b,o.table.path,o.table.steps,none⟩ ∧
      ∀ i k, (i,k) ∈ second → ∃ p, resolve s second o.table.path i = some (k,p) ∧
        o.table.raw p = some k := by
  have second := FundedSort.sorted (keys c x) rank
  obtain ⟨s,run,done,each⟩ := prepared (FundedStatement.ready made)
    (FundedSort.sorted (keys c x) (fun _ => 0)) second
  obtain ⟨b,_,exec,_⟩ := FundedBatch.allocated (FundedRuntime.prepared made) hold
  exact ⟨s,b,run,done,by rw [pushed second];exact exec,each⟩

end Fastpq.Security.FundedRows
