import Iroha.Isi.Witness.FxReserve
import Iroha.Isi.Custody.SettlementFxExecution
import Std.Data.String

/-! Success witness of a native FX corridor settlement.

Corridor policy 1 (see `CustodyRepoFx`) sells asset 20 homed in data space 1 ("src") for asset 21 homed
in data space 2 ("dst") out of the corridor escrow account 77. Payer 5 pays 4 units of asset 20 to the
policy owner 9; at the retained rate of 2.5 the escrow releases 10 units of asset 21 to recipient 6.
Recipient 6 holds the leased alias `carol@fx.dst`, whose domain is the one the policy allows, and the
name of data space 2 is itself leased. The oracle history of feed 3 holds an older error event and the
latest success event at 4990, the block time is 5000, and the window already contains one settlement.

Alias resolution tests segments with `String.contains`, which Lean's kernel does not unfold. `segment'`
tests membership in the character list instead (`String.contains_char_eq`); the primed programs are
equal to the registered ones (`exec'_eq`). -/

namespace Iroha.Isi.Witness.FxCorridor
open Iroha.Isi.Custody.Settlement Iroha.Isi.Custody.Settlement.Fx
open Iroha.Isi.Custody.Settlement.Fx.Pricing
open Iroha.Isi.Asset (check lookup readResult)
open Iroha.Isi.Asset.Routing (Alias Lease Selector)
open Combined (assetLens)

/-! ### The registered program with kernel-evaluable alias segments -/

abbrev Routes := Iroha.Isi.Asset.Routing.State

def segment' (s : Routes) (x : String) (dots : Bool) : Except Err String := do
  check (!x.isEmpty && (dots || !decide ('.' ∈ x.toList)))
  lookup (s.canonicalName x) .malformed

theorem segment'_eq : @segment' = @Iroha.Isi.Asset.Routing.segment := by
  funext s x d; unfold segment' Iroha.Isi.Asset.Routing.segment; rw [String.contains_char_eq]

def activeAlias' (s : Routes) (l : Ledger) (a : Alias) : Except Err (Option AccountId) := do
  let some ds ← Iroha.Isi.Asset.Routing.spaceAlias s a.space | return none
  let label ← segment' s a.label true
  let domain ← a.domain.mapM fun d => segment' s d false
  let space ← segment' s ds false
  let sel : Selector := ⟨1,0x1001,label ++ "@" ++ (domain.map (· ++ ".")).getD "" ++ space⟩
  let nameHash := s.selectorHash sel
  let some raw := s.accountLease nameHash | return none
  let r ← lookup raw .malformed
  check (r.selector == sel && r.nameHash == nameHash)
  if r.active s.nowMs && s.indexedOwner a == some r.owner && s.rekeyOwner a == some r.owner &&
      l.account r.owner then return some r.owner
  return none

theorem activeAlias'_eq : @activeAlias' = @Iroha.Isi.Asset.Routing.activeAlias := by
  funext s l a; unfold activeAlias' Iroha.Isi.Asset.Routing.activeAlias; rw [segment'_eq]; rfl

def domains' (c : Pricing.Context) (w : World Full) (p : Policy) (a : AccountId) : Except Err Unit := do
  let r := w.fam.numeric.routing
  let mut found := []
  for alias in Iroha.Isi.Asset.Routing.aliases r w.ledger a do
    if (← activeAlias' r w.ledger alias) == some a && alias.space == p.destinationSpace then
      if let some name := alias.domain then
        let space ← lookup (Iroha.Isi.Asset.Routing.byId r.txCatalog alias.space)
        let d ← lookup (c.parseDomain name space) .malformed
        if p.allowedDomains.contains d && !found.contains d then found := d :: found
  check (found.length == 1)

theorem domains'_eq : @domains' = @Pricing.domains := by
  funext c w p a; unfold domains' Pricing.domains; rw [activeAlias'_eq]; rfl

def pricing' (c : Pricing.Context) (a : AccountId) (i : Instruction) (w : World Full) :
    Except Err Price := do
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
  domains' c w p i.recipient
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

theorem pricing'_eq : @pricing' = @pricing := by
  funext c a i w; unfold pricing' pricing; rw [domains'_eq]; rfl

def settlePrice' (c : Pricing.Context) (a : AccountId) (i : Instruction) : Prog Full Price := do
  let w ← view
  readResult (pricing' c a i w)

theorem settlePrice'_eq : @settlePrice' = @settlePrice := by
  funext c a i; unfold settlePrice' settlePrice; rw [pricing'_eq]

def exec' (c : Pricing.Context) (a : AccountId) (i : Instruction) : Prog Full Unit := do
  let s ← settlePrice' c a i
  let before ← view
  let cx := (policyWorld before).fam
  let _ ← (preparePair cx a s).lift assetLens
  let w ← view
  let r ← expect (getRegistry w.fam.localState.fx) .malformed
  require (w.fam.localState.fx.graphPool == w.fam.localState.fx.committeePool) .policy
  (applyPair cx a s).lift assetLens
  modifyFam (after c a i s r)

theorem exec'_eq : @exec' = @Pricing.exec := by
  funext c a i; unfold exec' Pricing.exec; rw [settlePrice'_eq]

/-! ### The world -/

def payer : AccountId := ⟨5⟩
def recipient : AccountId := ⟨6⟩
def reserve : AccountId := ⟨77⟩
def owner : AccountId := CustodyRepoFx.owner
def srcAsset : AssetDefId := ⟨20⟩
def dstAsset : AssetDefId := ⟨21⟩
def srcSpace : DataSpaceId := ⟨1⟩
def dstSpace : DataSpaceId := ⟨2⟩
def policy : Policy := CustodyRepoFx.policy

def hash (s : Selector) : Nat := s.label.toList.foldl (fun n c => 257 * n + c.toNat) s.suffix

def carol : Alias := ⟨"carol", some "fx", dstSpace⟩
def carolName : Selector := ⟨1, 0x1001, "carol@fx.dst"⟩
def spaceName : Selector := ⟨1, 0x1003, "dst"⟩

/-- A lease of a name, expiring after the block time 5000. -/
def lease (n : Selector) (a : AccountId) (id : Option (Option DataSpaceId)) : Lease :=
  ⟨n, hash n, a, false, none, 90000, 95000, 99000, id⟩

def routing : Routes :=
  {(numericBig 5000).routing with
    nowMs := 5000
    restricted := fun d => d == srcAsset || d == dstAsset
    directHome := fun d => if d = srcAsset then some (3, srcSpace)
      else if d = dstAsset then some (5, dstSpace) else none
    liveIncarnation := fun d => if d = srcAsset then some 3 else if d = dstAsset then some 5 else none
    worldCatalog := [(srcSpace, "src"), (dstSpace, "dst")]
    txCatalog := [(srcSpace, "src"), (dstSpace, "dst")]
    indexedAliases := fun a => if a = recipient then [carol] else []
    indexedOwner := fun x => if x = carol then some recipient else none
    rekeyOwner := fun x => if x = carol then some recipient else none
    spaceLeases := [(hash spaceName, some (lease spaceName owner (some (some dstSpace))))]
    accountLease := fun h => if h = hash carolName then some (some (lease carolName recipient none)) else none
    selectorHash := hash }

def numeric : Iroha.Isi.Asset.Numeric.State :=
  let n := numericBig 5000
  {n with routing := routing, custody := {n.custody with fxAccounts := .ok [reserve]}}

/-- The feed reported an error at slot 7 and the rate 2.5 at slot 8. -/
def failed : Event := ⟨3, 1, 7, 70, none, 700⟩
def success : Event := ⟨3, 1, 8, 80, some ⟨25, 1⟩, 800⟩

def ctx : Pricing.Context :=
  ⟨fun e => 10000 * e.slot + e.payload, fun d s => some (d, s), 12, 1234, 5000⟩

/-- One settlement of 3 for 6 units already happened in the window starting at 5000. -/
def registry : Registry :=
  ⟨[(1, policy)], fun i => if i = 1 then some ⟨5000, 1, 3, 6⟩ else none⟩

def book : Book :=
  ⟨{CustodyRepoFx.fxState with registry := some (some registry)},
    fun f => if f = 3 then [(failed, 4900), (success, 4990)] else [], fun _ => none⟩

def ledger : Ledger where
  spec _ := some ⟨none⟩
  bal k := if k = ⟨payer, srcAsset, .dataspace srcSpace⟩ then some 9
    else if k = ⟨reserve, dstAsset, .dataspace dstSpace⟩ then some 40 else none
  supply d := if d = srcAsset then 9 else if d = dstAsset then 40 else 0
  account a := a == payer || a == recipient || a == owner || a == reserve

def world : World Full :=
  ⟨ledger, ⟨fun _ => [], fun _ => [], fun _ => none⟩, ⟨book, numeric⟩⟩

def instruction : Instruction :=
  ⟨⟨payer, 1⟩, 1, 1, srcAsset, dstAsset, recipient, 4, 10, ⟨3, 1, 8, 80, 80800⟩⟩

theorem exec'_succeeds : (exec' ctx payer instruction).succeeds world = true := by decide +kernel

theorem corridor_succeeds : (Pricing.exec ctx payer instruction).succeeds world = true := by
  rw [← exec'_eq]; exact exec'_succeeds
witness "iroha.settlement" / "SettleFxCorridor" := corridor_succeeds

end Iroha.Isi.Witness.FxCorridor
