import Iroha.Isi.Custody.SettlementFxQuote
import Iroha.Isi.Custody.SettlementFxAsset
import Iroha.Isi.Custody.SettlementWorld

/-! Exact native FX settlement preflight. Only the latest retained oracle event may price the
signed quantity. The numeric constructor's partial outcome is visible in the standalone quote
model. The Prog here projects all non-commit outcomes to refusal. -/
namespace Iroha.Isi.Custody.Settlement.Fx.Pricing
open Iroha.Isi.Asset (Routing.State)
open Iroha.Isi.Asset (check lookup readResult)

structure Instruction where
  id : BusinessId
  policyId : Nat
  revision : UInt64
  srcAsset : AssetDefId
  dstAsset : AssetDefId
  recipient : AccountId
  src : Nat
  expectedDst : Nat
  evidence : Evidence

structure Price where
  policy : Policy
  rate : Observation
  recorded : UInt64
  next : Usage
  first : Leg
  second : Leg

structure Receipt where
  authority : AccountId
  policy : Nat
  revision : UInt64
  oracle : Evidence
  rate : Observation
  recorded : UInt64
  sourceSpace : DataSpaceId
  destinationSpace : DataSpaceId
  first : Leg
  second : Leg
  height : UInt64
  blockHash : Nat
  executedMs : UInt64

structure Book where
  fx : Fx.State
  history : Nat → List (Event × UInt64)
  receipts : BusinessId → Option (Sum Receipt Nat)

abbrev Full := Combined Book
structure Context where
  hash : Event → Nat
  /-- Canonical construction of a qualified DomainId from its two native Name components. -/
  parseDomain : String → String → Option (String × String)
  height : UInt64
  blockHash : Nat
  creationMs : Nat

def policyWorld (w : World Full) : World Fx.State :=
  let r := w.fam.numeric.routing
  ⟨w.ledger,w.authz,{w.fam.localState.fx with
    restricted := r.restricted,spaceCatalog := Iroha.Isi.Asset.Routing.byId r.txCatalog}⟩

def domains (c : Context) (w : World Full) (p : Policy) (a : AccountId) : Except Err Unit := do
  let r := w.fam.numeric.routing
  let mut found := []
  for alias in Iroha.Isi.Asset.Routing.aliases r w.ledger a do
    if (← Iroha.Isi.Asset.Routing.activeAlias r w.ledger alias) == some a && alias.space == p.destinationSpace then
      if let some name := alias.domain then
        let space ← lookup (Iroha.Isi.Asset.Routing.byId r.txCatalog alias.space)
        let d ← lookup (c.parseDomain name space) .malformed
        if p.allowedDomains.contains d && !found.contains d then found := d :: found
  check (found.length == 1)

def pricing (c : Context) (a : AccountId) (i : Instruction) (w : World Full) : Except Err Price := do
  check (i.id.owner == a)
  check (w.fam.localState.receipts i.id).isNone
  let pw := policyWorld w
  let old ← lookup (getRegistry pw.fam) .malformed
  let p ← lookup (old.policies i.policyId)
  check (entityChecks p pw)
  check p.enabled
  check (a != p.owner)
  check (i.revision == p.revision)
  check (i.srcAsset == p.sourceAsset && i.dstAsset == p.destinationAsset)
  let reserve := escrow pw.fam p
  check (i.recipient != reserve)
  check (w.ledger.account reserve) .notFound
  check (w.ledger.account i.recipient) .notFound
  domains c w p i.recipient
  check (i.src != 0)
  let ss ← lookup (w.ledger.spec p.sourceAsset)
  let ds ← lookup (w.ledger.spec p.destinationAsset)
  check (ss.admits i.src) .spec
  let now := (min (2^64-1) w.fam.numeric.routing.nowMs).toUInt64
  let (rate,recorded) ← lookup (observe pw.fam ⟨w.fam.localState.history,c.hash⟩ now p i.evidence)
  let .exact output := quote i.src ds rate | throw .arithmetic
  check (output == i.expectedDst)
  let r ← lookup (getRegistry pw.fam) .malformed
  let next ← lookup (usage r p now i.src output) .policy
  let sourceKey := fun account => (⟨account,p.sourceAsset,.dataspace p.sourceSpace⟩ : AssetKey)
  let destinationKey := fun account => (⟨account,p.destinationAsset,.dataspace p.destinationSpace⟩ : AssetKey)
  return ⟨p,rate,recorded,next,⟨sourceKey a,sourceKey p.owner,i.src⟩,⟨destinationKey reserve,destinationKey i.recipient,output⟩⟩

def settlePrice (c : Context) (a : AccountId) (i : Instruction) : Prog Full Price := do
  let w ← view
  readResult (pricing c a i w)

theorem price_ok (c a i w v p) : (settlePrice c a i).run w = .ok (p,v) ↔ pricing c a i w = .ok p ∧ v = w := by
  isi_ok [settlePrice,Iroha.Isi.Asset.readResult_ok]

theorem source_authority (c a i w p) (h : pricing c a i w = .ok p) : i.id.owner = a ∧
    w.fam.localState.receipts i.id = none := by
  unfold pricing at h
  by_cases auth : i.id.owner = a <;> cases row : w.fam.localState.receipts i.id <;>
    simp [auth,row,check,Bind.bind,Except.bind] at h ⊢

end Iroha.Isi.Custody.Settlement.Fx.Pricing
