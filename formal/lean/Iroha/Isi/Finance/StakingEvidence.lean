import Iroha.Isi.Finance.StakingDispatch

/-!
# Replay guard for retained native consensus evidence

`sumeragi/penalties.rs::ensure_evidence_penalty_is_unresolved` precedes every consensus
slash and every applied marker. For a native record the marker checks the block height
and pending status, then updates only the status. The other record fields are carried
through unchanged. This module models that table operation. SCCP markers additionally
revalidate each original registration. Evidence admission, pruning and penalty planning
are separate operations from the manual slash instruction.
-/
namespace Iroha.Isi.Finance.Staking.NativeEvidence

inductive PenaltyStatus where
  | pending
  | applied (height : UInt64)
  deriving DecidableEq

structure Record (α : Type) where
  retained : α
  status : PenaltyStatus

abbrev Table (α : Type) := Nat → Option (Record α)

/-- The guard shared by a monetary slash and an applied marker. -/
def unresolved (rows : Table α) (key : Nat) : Except Err (Record α) := do
  let r ← get (rows key) .notFound
  match r.status with
  | .pending => return r
  | .applied _ => .error .policy

def mark (rows : Table α) (key : Nat) (height current : UInt64) : Except Err (Table α) := do
  check (height == current)
  let r ← unresolved rows key
  return fun k => if k = key then some {r with status := .applied height} else rows k

theorem mark_success {α} {rows next : Table α} {key height current}
    (accepted : mark rows key height current = .ok next) :
    height = current ∧ ∃ row, rows key = some row ∧ row.status = .pending ∧
      next key = some {row with status := .applied current} ∧
      ∀ k, k ≠ key → next k = rows k := by
  by_cases same : height = current
  · subst current
    cases hr : rows key with
    | none => simp [mark,unresolved,get,check,hr,bind,Except.bind] at accepted
    | some r =>
      cases hs : r.status with
      | applied h => simp [mark,unresolved,get,check,hr,hs,bind,Except.bind] at accepted
      | pending =>
        simp [mark,unresolved,get,check,hr,hs,bind,Except.bind,pure,Except.pure] at accepted
        subst next
        exact ⟨rfl,r,rfl,hs,by simp,fun k hk => by simp [hk]⟩
  · simp [mark,check,same,bind,Except.bind] at accepted

/-- Once the block has marked this native proof, a further slash cannot pass the
shared evidence check, nor can another marker for the same proof succeed. -/
theorem marked_prevents_repeat {α} {rows next : Table α} {key height current}
    (accepted : mark rows key height current = .ok next) (later : UInt64) :
    unresolved next key = .error .policy ∧ mark next key later later = .error .policy := by
  obtain ⟨_,r,_,_,afterRow,_⟩ := mark_success accepted
  have closed : unresolved next key = .error .policy := by
    simp [unresolved,afterRow,get,bind,Except.bind]
  exact ⟨closed,by simp [mark,check,bind,Except.bind,closed]⟩

end Iroha.Isi.Finance.Staking.NativeEvidence
