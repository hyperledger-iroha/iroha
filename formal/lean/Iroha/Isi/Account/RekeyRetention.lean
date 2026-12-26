import Iroha.Isi.Account.AliasDirectory
import Iroha.Isi.Account.RekeyBonds
import Iroha.Isi.Asset.RetailDayState
import Iroha.Isi.Registry.LifecycleModerationAppeal
import Iroha.Isi.Registry.LifecycleReserveRetention
import Iroha.Isi.Registry.LifecycleAccountHistory

/-!
# Custody and retention checks for account rekey

Native prefix scans preserve storage order, including errors from unrelated rows. Parsed
canonical bytes, hashes and address spellings are abstract. Eligibility, membership, counts,
policy lifecycle and referenced accounts are checked against the corresponding tables.
See also the separate Parliament retry-history checks, performed after the source lookup.
-/

namespace Iroha.Isi.Account.Rekey.Retention
open Iroha.Isi.Account.Alias (Check check need readResult readResult_ok readResult_within)
open Iroha.Isi.Registry
open Iroha.Isi.Asset
open Iroha.Isi.Privacy (Protocol)

structure Authority where
  /-- The selected descriptor is a services profile with its sorted service-name map. -/
  services : Option (List (String × Nat))
  referenceClosure : Nat
  complianceRole : RoleId

def sorafs (s : Authority) (a : AccountId) (z : Authz) : Check Unit := do
  let profile ← need s.services .malformed
  let some selected := profile.lookup "sorafs_authority_governance" | return ()
  check (selected == s.referenceClosure) .malformed
  let votedToken : Perm → Bool := fun (p : Perm) => ["CanCompleteSorafsReplicationOrder",
    "CanSetSorafsReservePolicy","CanUpsertSorafsProviderCredit"].contains p.name
  check (!(z.direct a).any votedToken && !(z.roles a).any (fun r =>
    r == s.complianceRole || (z.rolePerms r).any (fun ps => ps.any votedToken)))

structure Retail where
  day : RetailDay.Tables
  /-- Raw policy- and identity-root subrange in the original world iterator order. The flag
  distinguishes malformed paths in each root; keys in other roots have already been skipped. -/
  entries : List (Bool × RetailDay.Path)

def retailAccount (s : Retail) (a : AccountId) : Check Bool :=
  s.entries.anyM fun (isPolicy,key) => do
    let some raw ← RetailDay.checkedRow s.day key | throw .malformed
    if isPolicy then
      let .policy p := raw | throw .malformed
      return p.identityIssuer == a || p.monetaryIssuer == a || p.reserve == a
    else
      let .identity i := raw | throw .malformed
      return i.account == a

def retailAsset (s : RetailDay.Tables) (d : AssetDefId) : Check Bool := do
  let some r ← RetailDay.checkedRow s (.marker d) | return false
  let .marker m := r | throw .malformed
  let p ← RetailDay.exactPolicy s d m.space
  let wanted ← RetailDay.markerFor s p m.activated
  check (m == wanted)
  return true

structure Challenge where
  key : Nat
  challenger : AccountId
  escrow : AccountId
  slash : AccountId
  decision : Option Nat
  settled : Option Nat

structure Case where
  key : Nat
  isOpen : Bool
  escrow : AccountId
  slash : AccountId

structure Moderation where
  policy : Option (Option (LifecycleModeration.Policy × Nat × Nat))
  /-- Key IDs are canonical encodings of (case,round), or (case,round,challenge). -/
  appeals : List (Nat × Option LifecycleModeration.Appeal)
  cases : List (Nat × Option Case)
  challenges : List (Nat × Option Challenge)
  appealKey : String → String → Nat
  hashes : LifecycleModeration.Hashes
  spelling : AccountId → String

def moderation (s : Moderation) (a : AccountId) : Check Unit := do
  if let some encoded := s.policy then
    let (p,digest,atTime) ← need encoded .malformed
    check (p.valid && s.hashes.policy p == some digest && digest != 0 && atTime != 0) .malformed
    check (p.escrow != a && p.slash != a)
  for (k,bytes) in s.appeals do
    let r ← need bytes .malformed
    check (k == s.appealKey r.intake.caseId r.intake.round) .malformed
    check (r.valid s.hashes r.intake.caseId r.intake.round) .malformed
    match r.status with
    | .registering | .awaiting =>
      check (r.submittedBy != s.spelling a && r.policy.escrow != a && r.policy.slash != a &&
        !r.intake.excluded.contains (s.spelling a) && !r.eligible.contains (s.spelling a))
    | _ => pure ()
  for (k,bytes) in s.cases do
    let r ← need bytes .malformed
    check (k == r.key) .malformed
    if r.isOpen then check (r.escrow != a && r.slash != a)
  for (k,bytes) in s.challenges do
    let r ← need bytes .malformed
    check (k == r.key) .malformed
    check (r.decision.isNone == r.settled.isNone) .malformed
    if r.decision.isNone then check (a != r.challenger && a != r.escrow && a != r.slash)

structure Amx where
  custody : AccountId
  /-- Source, destination and optional settlement of each escrow. -/
  escrows : List (AssetKey × AccountId × Option Nat)

structure Custody where
  historicalSubjects : AccountId → Option Nat
  gameCustody : AccountId → Option Nat
  gameReferences : AccountId → Option Nat
  nftCustody : AccountId → Option Nat
  nftReferences : AccountId → Option Nat
  moderation : Moderation
  /-- Account owner and pending account owner from each contract subject binding.
  A non-account lifecycle owner projects to none. -/
  contracts : List (Option AccountId × Option AccountId)
  amx : Option Amx
  assetEscrows : List AccountId
  vpnLeases : List AccountId
  /-- `is_kaigi_usage_custody`: the custody account of prepaid Kaigi time, while a deposit is open. -/
  kaigiDeposits : Option AccountId := none
  activeVpn : AccountId → Option Nat
  /-- Absent parameter, or decoded/malformed registry. Each policy contributes its canonical
  corridor ID and destination definition. The resulting escrow derivation is a hash. -/
  fx : Option (Option (List (Nat × AssetDefId)))
  fxAccount : Nat → AssetDefId → AccountId

def custody (s : Custody) (a : AccountId) : Check Unit := do
  check ((s.historicalSubjects a).isNone)
  check ((s.gameCustody a).isNone && (s.gameReferences a).getD 0 == 0 &&
    (s.nftCustody a).isNone && (s.nftReferences a).getD 0 == 0)
  moderation s.moderation a
  check (!(s.contracts.any (fun (owner,pending) => owner == some a || pending == some a)))
  let amx := s.amx.any (fun r => r.custody == a || r.escrows.any (fun (src,dst,settled) =>
    settled.isNone && (src.account == a || dst == a)))
  check (!amx && (s.gameCustody a).isNone && !s.assetEscrows.contains a && !s.vpnLeases.contains a &&
    s.kaigiDeposits != some a)
  if let some raw := s.fx then
    let policies ← need raw .malformed
    check (!policies.any (fun (corridor,asset) => s.fxAccount corridor asset == a))

structure Receipt where
  authority : AccountId
  /-- All typed movements in all legs of the settlement receipt. -/
  movements : List (AssetKey × AssetKey)

def receiptsClear (receipts : List Receipt) (a : AccountId) : Bool :=
  !receipts.any fun r => r.authority == a ||
    r.movements.any (fun (s,d) => s.account == a || d.account == a)

def privacy (s : LifecycleReserveRetention.Custody) (a : AccountId) : Check Unit := do
  let mut seen : List AssetKey := []
  for proto in [Protocol.ironwood,.orchard,.ivm] do
    for (physicalKey,encoded) in s.rows proto do
      let (asset,owner) ← need encoded .malformed
      check (owner.valid proto) .malformed
      check (s.assetDigest asset == some physicalKey) .malformed
      check (!seen.contains asset) .malformed
      seen := asset :: seen
  check (!seen.any (·.account == a))

structure First where
  authority : Authority
  retail : Retail
  custody : Custody
  bonds : Bonds.State
  predecessor : LifecycleAccountHistory.History
  /-- The root selects typed Kaigi calls. -/
  typedCalls : Bool

/-- Check through old-account lookup. The source balance iterator is captured from the primary
map; all held definitions are checked even after an earlier governed definition is found. -/
def beforeParliament (s : First) (l : Ledger) (z : Authz) (old new : AccountId)
    (partitions : List AssetDefId) : Check Unit := do
  sorafs s.authority old z
  let retained ← retailAccount s.retail old
  let governed ← partitions.mapM (retailAsset s.retail.day)
  check (!retained && !governed.contains true)
  custody s.custody old
  check ((s.bonds.vaults old).isNone)
  check (s.bonds.bonds.all (fun (k,r) => Bonds.recordingClear s.bonds l old k r))
  check ((s.custody.activeVpn old).isNone)
  check (!l.account new) .alreadyExists
  LifecycleAccountHistory.precheck s.predecessor new
  LifecycleAccountHistory.rekeyable s.typedCalls s.predecessor old
  check (l.account old) .notFound

theorem protected_role_blocks (s : Authority) (old : AccountId) (z : Authz)
    (profile : List (String × Nat)) (p : s.services = some profile)
    (active : profile.lookup "sorafs_authority_governance" = some s.referenceClosure)
    (member : s.complianceRole ∈ z.roles old) : sorafs s old z = .error .policy := by
  simp [sorafs,p,active,need,check,Bind.bind,Except.bind]
  exact fun _ => ⟨s.complianceRole, member, fun h => False.elim (h rfl)⟩

end Iroha.Isi.Account.Rekey.Retention
