import FastpqFundedSlice
import FastpqScaleSearch

/-! Connect the two sorts of funded row references to the entry at
the same ordinal in the chronological tape. Indices written on the
first pass select both original port keys on the second pass, even
when a single entry writes the same key twice. -/
namespace Fastpq.Security.FundedPositions
open FundedTape
open FundedKey (name encode)
open FundedSort (arrange)
open FundedDictionary (build ordered locate)
open FundedRows (Assignment resolve)
open EffectExecution (Entry)
set_option maxHeartbeats 1750000
set_option maxRecDepth 8192

def first (t : Tape) := arrange (keys t) (fun _ => 0)
def second (t : Tape) := arrange (keys t) (rank t)

structure Resolved (t : Tape) (o : Result) (s : FundedRanks.State)
    (i : Nat) (e : Effect) (u : Entry) : Prop where
  ordinal : e.ordinal.toNat = i
  kind : u.kind = e.op.kind
  arithmetic : EffectExecution.check u = true
  leftRank : rank t (2*i) = e.op.rank
  rightRank : rank t (2*i+1) = e.op.rank
  left : resolve s (second t) o.table.path (2*i) =
    some (encode e.op.ports.1,u.first.path.toNat)
  right : resolve s (second t) o.table.path (2*i+1) =
    some (encode e.op.ports.2,u.second.path.toNat)
  leftKey : o.table.raw u.first.path.toNat = some (encode e.op.ports.1)
  rightKey : o.table.raw u.second.path.toNat = some (encode e.op.ports.2)
  alias : s.index (2*i) = s.index (2*i+1) ↔ encode e.op.ports.1 = encode e.op.ports.2

structure Assigned (t : Tape) (lim : Limits) (o : Result) : Prop where
  built : build (keys t) lim.maxKeys lim.maxSteps = some o.table
  checked : entries t o.table 0 t = some o.rows
  length : t.length = o.rows.length
  scales : ∀ e ∈ t, ∃ i,
    ScaleSearch.run ScaleSearch.bytes (FundedScales.table (t.map Effect.item)) (name e.asset)
      = some (.ok i) ∧
    (FundedScales.table (t.map Effect.item))[i]? = some (name e.asset,common t e.asset)
  slots : ∃ s, FundedRanks.run (first t) lim.maxKeys = some s ∧
    Assignment (second t) s ∧
    ∀ i e u, t[i]? = some e → o.rows[i]? = some u → Resolved t o s i e u

theorem row {t lim o s i e u} (pass : prepare t lim = some o)
    (done : Assignment (second t) s) (hit : t[i]? = some e) (entry : o.rows[i]? = some u) :
    Resolved t o s i e u := by
  obtain ⟨ord,_,idx,d,check⟩ := selected pass hit
  rw [entry] at idx
  cases idx
  obtain ⟨_,kind,a,b⟩ := FundedSlice.addresses d
  have valid := (FundedDictionary.built (prepared pass).1).1
  have left := (FundedDictionary.inverse valid _ _).mp a
  have right := (FundedDictionary.inverse valid _ _).mp b
  have sorted := FundedSort.sorted (keys t) (rank t)
  obtain ⟨x,y⟩ := FundedSlice.pair hit
  have lx := (FundedSort.lookup sorted).mpr x
  have ry := (FundedSort.lookup sorted).mpr y
  obtain ⟨j,hj,kj⟩ := done.slot _ _ lx
  obtain ⟨k,hk,kk⟩ := done.slot _ _ ry
  refine ⟨ord,kind,check,FundedSlice.axes hit 0 (by decide),FundedSlice.axes hit 1 (by decide),
    ?_,?_,left,right,FundedRows.same done lx ry⟩
  · simp [resolve,hj,kj,(valid.inverse _ _).mpr left]
  · simp [resolve,hk,kk,(valid.inverse _ _).mpr right]

theorem positions {t lim o} (pass : FundedTape.prepare t lim = some o) : Assigned t lim o := by
  obtain ⟨built,checked⟩ := prepared pass
  refine ⟨built,checked,(indexed checked).1,fun e hit => ?_,?_⟩
  · exact ScaleSearch.lookup (xs := t.map Effect.item) (s := e.op.values.peak)
      (List.mem_map.mpr ⟨e,hit,rfl⟩)
  have fit : (ordered (keys t)).length ≤ lim.maxKeys := by
    simp only [build] at built
    split at built
    · assumption
    contradiction
  obtain ⟨s,run,done⟩ := FundedRows.assigned (FundedSort.sorted (keys t) (fun _ => 0))
    (FundedSort.sorted (keys t) (rank t)) fit
  exact ⟨s,run,done,fun _ _ _ => row pass done⟩

end Fastpq.Security.FundedPositions
