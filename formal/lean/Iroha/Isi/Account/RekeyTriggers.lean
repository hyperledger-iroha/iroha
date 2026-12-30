import Iroha.Isi.Account.AliasDirectory

/-! Trigger preflight and migration of a controller change. Both trigger generations are read
before the first write; the capacity and scope checks repeated by `replace_account_id` see the
same rows and cannot fail afterwards. Data event filters are opaque values with the two pure
functions the handler applies to them. The lifecycle journal is an execution-output record. -/
namespace Iroha.Isi.Account.Rekey.Triggers
open Iroha.Isi.Account.Alias (Check check need put)

/-- `scope` is the decoded v1 authorization: absent when malformed, `some none` for an owned
trigger, and the recorded direct-capability holder for a global one. -/
structure DataRow where
  authority : AccountId
  scope : Option (Option AccountId)
  filter : Nat
  active : Bool
  rest : Nat
  deriving DecidableEq

structure PlainRow where
  authority : AccountId
  rest : Nat
  deriving DecidableEq

structure CallRow where
  authority : AccountId
  under : Option AccountId
  rest : Nat
  deriving DecidableEq

inductive C10Filter where
  | data (scope : Option (Option AccountId)) (filter : Nat)
  | call (under : Option AccountId)
  | other
  deriving DecidableEq

structure C10Row where
  authority : AccountId
  filter : C10Filter
  rest : Nat
  deriving DecidableEq

inductive Kind where
  | data | pipeline | time | call
  deriving DecidableEq

structure Filters where
  references : Nat → AccountId → Bool
  /-- The replaced filter, when replacement changed it. -/
  replaced : Nat → AccountId → AccountId → Option Nat

structure State where
  ids : List (Nat × Kind)
  dataIds : List Nat
  data : Nat → Option DataRow
  pipeline : Nat → Option PlainRow
  time : Nat → Option PlainRow
  call : Nat → Option CallRow
  index : Nat → Option Nat
  generation : Nat
  eligible : Nat → Option Nat
  c10 : List (Nat × C10Row)

def maxPerAuthority : Nat := 64

def rep (old new a : AccountId) : AccountId := if a = old then new else a

def dataRows (s : State) : List DataRow := s.dataIds.filterMap s.data

def merged (s : State) (old new : AccountId) : Nat :=
  ((dataRows s).filter (fun r => r.authority == old || r.authority == new)).length

structure Scan where
  ids : List Nat := []
  pairs : List (AccountId × AccountId) := []
  count : Nat := 0

def scanRow (f : Filters) (old new : AccountId) (acc : Scan) (row : Nat × C10Row) : Check Scan := do
  let (id,r) := row
  let owned := r.authority == old
  match r.filter with
  | .data scope filter =>
    let g ← need scope .policy
    let count := acc.count + (if owned || r.authority == new then 1 else 0)
    let pairs := match g with
      | some x => if owned then acc.pairs ++ [(x,rep old new x)] else acc.pairs
      | none => acc.pairs
    let affected := owned || g == some old || f.references filter old
    return ⟨if affected then acc.ids ++ [id] else acc.ids,pairs,count⟩
  | .call under =>
    return {acc with ids := if owned || under == some old then acc.ids ++ [id] else acc.ids}
  | .other => return {acc with ids := if owned then acc.ids ++ [id] else acc.ids}

/-- `preflight_c10_rekey`. -/
def scanC10 (f : Filters) (s : State) (old new : AccountId) : Check Scan := do
  let out ← s.c10.foldlM (scanRow f old new) {}
  if out.count != 0 then check (out.count + merged s old new ≤ maxPerAuthority)
  return out

/-- `global_data_trigger_permission_rekeys`: every data row must decode, whoever owns it. -/
def scanBaseline (s : State) (old new : AccountId) : Check (List (AccountId × AccountId)) := do
  check (merged s old new ≤ maxPerAuthority)
  let rows ← (dataRows s).mapM fun r => do
    let g ← need r.scope .policy
    return match g with
      | some x => if r.authority == old then [(x,rep old new x)] else []
      | none => []
  return rows.flatten

def scopeAfter (old new : AccountId) (s : Option (Option AccountId)) : Option (Option AccountId) :=
  s.map (Option.map (rep old new))

def moveData (f : Filters) (old new : AccountId) (s : State) (id : Nat) (r : DataRow) : State :=
  let changed := f.replaced r.filter old new
  let row := {r with authority := rep old new r.authority, scope := scopeAfter old new r.scope
                     filter := changed.getD r.filter}
  let s := {s with data := put s.data id (some row)}
  match changed with
  | none => s
  | some next =>
    let s := {s with index := put s.index id (some next)}
    if r.active then
      {s with generation := s.generation + 1, eligible := put s.eligible id (some (s.generation + 1))}
    else s

def moveCall (old new : AccountId) (r : CallRow) : CallRow :=
  let owner := rep old new r.authority
  let update := match r.under with | some a => a == old | none => owner == new
  {r with authority := owner, under := if update then some new else r.under}

def moveOne (f : Filters) (old new : AccountId) (s : State) (entry : Nat × Kind) : State :=
  let (id,kind) := entry
  match kind with
  | .data => match s.data id with | some r => moveData f old new s id r | none => s
  | .pipeline => {s with pipeline := put s.pipeline id ((s.pipeline id).map fun r =>
      {r with authority := rep old new r.authority})}
  | .time => {s with time := put s.time id ((s.time id).map fun r =>
      {r with authority := rep old new r.authority})}
  | .call => {s with call := put s.call id ((s.call id).map (moveCall old new))}

def moveC10Row (f : Filters) (old new : AccountId) (r : C10Row) : C10Row × Bool :=
  let owner := rep old new r.authority
  match r.filter with
  | .data scope filter =>
    let changed := f.replaced filter old new
    ({r with authority := owner, filter := .data (scopeAfter old new scope) (changed.getD filter)},
      changed.isSome)
  | .call under => ({r with authority := owner, filter := .call (under.map (rep old new))},false)
  | .other => ({r with authority := owner},false)

def moveC10 (f : Filters) (old new : AccountId) (s : State) (id : Nat) : State :=
  let hit := (s.c10.lookup id).map (moveC10Row f old new)
  let s := {s with c10 := s.c10.map fun (k,r) => (k,if k == id then (moveC10Row f old new r).1 else r)}
  if hit.any (·.2) then
    {s with generation := s.generation + 1, eligible := put s.eligible id (some (s.generation + 1))}
  else s

def moved (f : Filters) (old new : AccountId) (ids : List Nat) (s : State) : State :=
  ids.foldl (moveC10 f old new) (s.ids.foldl (moveOne f old new) s)

/-- Migrations of recorded capability holders and the complete trigger successor. -/
def plan (f : Filters) (s : State) (old new : AccountId) : Check (List (AccountId × AccountId) × State) := do
  let c10 ← scanC10 f s old new
  let pairs ← scanBaseline s old new
  return (pairs ++ c10.pairs,moved f old new c10.ids s)

end Iroha.Isi.Account.Rekey.Triggers
