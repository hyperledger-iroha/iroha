import Iroha.Isi.Account.RekeyEvidenceRows

/-! Classification of protected block writes and the archive checkpoint/journal conditions
permitting removal. Both current and pre-block bytes come from the same reward overlay. -/
namespace Iroha.Isi.Account.Rekey.Evidence
open Iroha.Isi.Account.Alias (Check check need)

def decode (c : Codec) (rc : Rewards.Codec) (exact : Bool) (tag : Tag) (bs : Bytes) : Check Payload := do
  match tag with
  | .aliasRow =>
    let a ← need (rc.decodeAlias bs) .malformed
    if exact then check (rc.aliasBytes a == some bs) .malformed
    return .aliasRow a.1 a.2
  | .revision =>
    let r ← need (rc.decodeRevision bs) .malformed
    if exact then check (rc.revisionBytes r == some bs) .malformed
    return .revision r
  | _ =>
    let p ← need (c.decode exact tag bs) .malformed
    check (p.tag == some tag) .malformed
    match p with
    | .allocation a _ => return .allocation a false
    | _ => return p

def reserved (k : String) : Bool :=
  match k.splitOn "/" with
  | "sc" :: hash :: family :: _ =>
    hash.length == 64 && hash.toList.all (fun ch =>
      ch.isDigit || ('a' ≤ ch && ch ≤ 'f') || ('A' ≤ ch && ch ≤ 'F')) &&
    (family == "ValidationFeeRewards" || family == "ValidationFeeConversion")
  | _ => false

def tagFor (k : String) : Option Tag := Id.run do
  if k.startsWith "retail_fee_heads_v1/" then return some .head
  if k.startsWith "retail_fee_receipts_v1/" then return some .receipt
  if !reserved k then return none
  for (fragment,t) in [("/Allocation/",Tag.allocation),("/Entitlement/",.entitlement),
      ("/BeneficiaryAlias/",.aliasRow),("/BeneficiaryHistory/",.revision),("/Attempt/",.attempt),
      ("/Claim/",.claim)] do
    if k.contains fragment then return some t
  return none

def leaf (k : String) : Option (String × String) := do
  let (contract :: tail) := k.splitOn "/ValidationFeeRewards/" | none
  guard (!tail.isEmpty)
  let (custody :: fields) := (String.intercalate "/ValidationFeeRewards/" tail).splitOn "/" | none
  guard (!fields.isEmpty)
  return (contract ++ "/ValidationFeeRewards/" ++ custody,String.intercalate "/" fields)

def permitsRetirement (c : Codec) (rc : Rewards.Codec) (s : Rewards.State) (k : String) : Check Bool := do
  let some (scope,name) := leaf k | return false
  let some part := ["Allocation/","Entitlement/","Claim/","Attempt/","ExposureSource/","BeneficiaryHistory/"].find?
    (fun pre => name.startsWith pre) | return false
  let some (h,seq) ← Rewards.readVal s (← Rewards.key rc scope "HistoryCheckpoint") c.checkpoint | return false
  let some bytes := s.before k | return false
  if part == "Allocation/" then
    let .allocation a _ ← decode c rc true .allocation bytes | throw .malformed
    return a.sequence < seq
  if part == "BeneficiaryHistory/" then
    let .revision old ← decode c rc true .revision bytes | throw .malformed
    check (old.index != UInt64.ofNat (2^64-1)) .arithmetic
    let nk ← Rewards.revKey rc scope old.original (old.index+1)
    let some nb := s.before nk | return false
    let .revision next ← decode c rc true .revision nb | throw .malformed
    if next.original != old.original || next.index != old.index+1 || next.previous != some old.account ||
      next.height > h then return false
    let jk ← Rewards.key rc scope ("HistoryJournal/" ++ Rewards.pad next.height ++ "/" ++ rc.keyHash k)
    let some jb := s.before jk | return false
    let journal ← need (c.journal jb) .malformed
    check (rc.journalBytes journal.1 journal.2 == some jb) .malformed
    return journal.1 == k && journal.2 == rc.valueHash bytes
  let recorded ← match part with
    | "Entitlement/" => do
      let .entitlement e ← decode c rc true .entitlement bytes | throw .malformed
      pure (some e.height)
    | "Claim/" => do
      let .claim time .. ← decode c rc true .claim bytes | throw .malformed
      pure (some time)
    | "Attempt/" => do
      let .attempt time .. ← decode c rc true .attempt bytes | throw .malformed
      pure (some time)
    | _ => pure none
  return recorded.any (· ≤ h)

def addChanged (c : Codec) (rc : Rewards.Codec) (s : Rewards.State) (rows : List Record) (k : String) :
    Check (List Record) := do
  let some tag := tagFor k | return rows
  if (s.raw k).isNone && (← if (s.raw k).isNone then permitsRetirement c rc s k else pure false) then
    return rows
  check (tag == .head || (s.before k).isNone)
  let b ← need (s.raw k)
  let p ← decode c rc true tag b
  return rows ++ [⟨k,p,some b⟩]

end Iroha.Isi.Account.Rekey.Evidence
