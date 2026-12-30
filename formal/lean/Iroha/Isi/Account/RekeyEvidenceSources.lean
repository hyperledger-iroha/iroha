import Iroha.Isi.Account.RekeyEvidenceHistory

/-! Collection of historical exposure, original allocation and service rows and the exact
beneficiary alias/revision predecessors needed by those records. A source is loaded only
when absent from the candidate corpus. -/
namespace Iroha.Isi.Account.Rekey.Evidence
open Iroha.Isi.Account.Alias (Check check need)

def readRow (c : Codec) (rc : Rewards.Codec) (s : Rewards.State) (key : String) (tag : Tag) :
    Check Record := do
  let bytes ← need (s.raw key)
  return ⟨key,← decode c rc false tag bytes,some bytes⟩

def addEntitlement (c : Codec) (rc : Rewards.Codec) (s : Rewards.State) (scope : String)
    (out : List Record) (e : Entitlement) : Check (List Record) := do
  let ak ← Rewards.key rc scope ("Allocation/" ++ toString e.sequence)
  let row ← readRow c rc s ak .allocation
  let .allocation a _ := row.payload | throw .malformed
  let tailKey := "/" ++ rc.accountHash e.validator ++ "/" ++ Rewards.pad e.page
  let k ← Rewards.key rc scope ("Exposure/" ++ Rewards.pad a.period ++ tailKey)
  let mut rows := out
  if !rows.any (·.key == k) then
    let sk ← Rewards.key rc scope ("ExposureSource/" ++ Rewards.pad s.height ++ tailKey)
    let source ← readRow c rc s sk .exposure
    rows := rows ++ [{source with key := k}]
  if !rows.any (·.key == ak) then rows := rows ++ [{row with payload := .allocation a true}]
  return rows

def entitlementSources (c : Codec) (rc : Rewards.Codec) (s : Rewards.State) (scope : String)
    (records : List Record) : Check (List Record) := do
  let periods := (records.filterMap fun r => match r.payload with
    | .allocation a false => some a.period | _ => none).eraseDups.mergeSort (· ≤ ·)
  let entitlements := records.filterMap fun r => match r.payload with | .entitlement e => some e | _ => none
  let mut rows ← entitlements.foldlM (addEntitlement c rc s scope) records
  for n in periods do
    let k ← Rewards.key rc scope ("Service/" ++ Rewards.pad n)
    rows := rows ++ [← readRow c rc s k .service]
  return rows

def beneficiarySources (c : Codec) (rc : Rewards.Codec) (s : Rewards.State) (scope : String)
    (records : List Record) : Check (List Record) := do
  let accounts := (records.flatMap fun r => match r.payload with
    | .entitlement e => e.validators.map Prod.fst | .claim _ a .. => [a]
    | .revision rev => [rev.account] | _ => []).eraseDups.mergeSort (fun a b => a.id ≤ b.id)
  let revisions := (records.filterMap fun r => match r.payload with
    | .claim _ _ a n _ => some (a,n)
    | .revision rev => if rev.index > 0 then some (rev.original,rev.index-1) else none
    | _ => none).eraseDups.mergeSort (fun (a,n) (b,m) => a.id < b.id || (a == b && n ≤ m))
  let mut rows := records
  for a in accounts do
    let k ← Rewards.aliasKey rc scope a
    if !rows.any (·.key == k) then rows := rows ++ [← readRow c rc s k .aliasRow]
  for (a,n) in revisions do
    let k ← Rewards.revKey rc scope a n
    if !rows.any (·.key == k) then rows := rows ++ [← readRow c rc s k .revision]
  return rows

end Iroha.Isi.Account.Rekey.Evidence
