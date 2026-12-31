import FastpqDeployTransferReads
import FastpqDeployReadAttempt
import FastpqDeployLedgerExecution

/-! Bind the admitted keys to the account map, SNS entries and roster
scan in the selected snapshot. The proof follows only the lookups the
transfer requests. An unrelated missing or deferred entry need not be read. -/
namespace Fastpq.Security.DeployLedgerExecution
open Iroha Iroha.Isi.Asset Iroha.Isi.Asset.Numeric
open DeployAccountRows (after)
open DeployAliasStore (Store Scanned ValidAccount select)
open DeployAliasRoute (NeedsSource debitScan creditScan allAliases)
open DeployLedgerArchive (Opening)
open PlanPayment (subject recipient original)
set_option maxHeartbeats 1200000
set_option maxRecDepth 16384
noncomputable section

/-- Every consulted alias resolves at the requested key. A missing
data space has no account lookup. An inactive lease may produce no owner. -/
def CheckedAliases (x : Store) (w : W) (a : AccountId) :=
  let s := w.fam.routing
  w.ledger.account a = true ∧
    ∃ h, DeployAliasScan.hint s w.ledger a = .ok h ∧
      ∀ alias ∈ Routing.aliases s w.ledger a, Scanned x ∧
        ∃ owner, DeployAliasScan.lookupAlias s w.ledger alias = .ok owner ∧
          (Routing.spaceAlias s alias.space = .ok none ∧ owner = none ∨
           ∃ ds sel, Routing.spaceAlias s alias.space = .ok (some ds) ∧
              select s alias ds = .ok sel ∧ ValidAccount x sel)

theorem checkedAliases {x : Store} {w : W} {a h}
    (dir : DeployAliasStore.install w.fam.routing x = w.fam.routing)
    (ok : DeployAliasScan.hint w.fam.routing w.ledger a = .ok h) : CheckedAliases x w a := by
  obtain ⟨present,read⟩ := allAliases ok
  refine ⟨present,h,ok,?_⟩
  intro alias mem
  obtain ⟨owner,hit⟩ := read alias mem
  have via : Routing.activeAlias (DeployAliasStore.install w.fam.routing x)
      w.ledger alias = .ok owner := by rw [dir];exact hit
  obtain ⟨seen,act⟩ := DeployAliasStore.active via
  rw [dir] at act
  exact ⟨seen,owner,(DeployAliasScan.lookup_eq ..).trans hit,act⟩

def Receiver (o : Opening) (d : AccountId) (m : W) :=
  let endRows := after o.accounts d
  let updated := DeployAccountRows.project (DeployAliasStore.world o.state o.directory) o.routes endRows
  m.ledger.account = updated.ledger.account ∧ m.fam.routing = updated.fam.routing ∧
    m.ledger.account d = true ∧
    (o.accounts d = none → m.fam.routing.primaryAlias d = none ∧ m.fam.routing.uaid d = none) ∧
    (∀ a, a ≠ d → m.ledger.account a = (o.accounts a).isSome) ∧
    m.fam.routing.indexedAliases = o.world.fam.routing.indexedAliases ∧
    m.fam.routing.uaidBindings = o.world.fam.routing.uaidBindings

theorem receiver {o : Opening} {raw a dst qty m}
    (ok : (ordinaryReceive a dst qty).run (ExecutorEntry.enter o.world raw) = .ok ((),m)) :
    Receiver o dst.account m := by
  obtain ⟨acc,routing⟩ := DeployAccountRows.receiveFrom
    (w := DeployAliasStore.world o.state o.directory) (u := o.routes) (rows := o.accounts)
    (v := ExecutorEntry.enter o.world raw) rfl rfl ok
  have same : m.fam.routing = o.world.fam.routing := DeployPlanKeys.receive (w := ExecutorEntry.enter o.world raw) ok
  have present := DeployAccountRows.accounts ok
  refine ⟨acc,routing,?_,?_,?_,congrArg Routing.State.indexedAliases same,
    congrArg Routing.State.uaidBindings same⟩
  · simp only [present,↓reduceIte]
  · intro miss
    rw [same]
    change ((o.accounts dst.account).bind DeployAccountRows.Row.label).map
      DeployAccountRows.alias = none ∧
      (o.accounts dst.account).bind DeployAccountRows.Row.uid = none
    rw [miss]
    exact ⟨rfl,rfl⟩
  · intro b ne
    simp only [present,ne,↓reduceIte]
    rfl

theorem unchangedReceiver {a dst qty w m}
    (admit : (ordinaryReceive a dst qty).run w = .ok ((),m))
    (present : w.ledger.account dst.account = true) : m = w := by
  unfold ordinaryReceive Numeric.admit at admit
  rw [Admission.exec_ok_iff] at admit
  split at admit
  · exact admit
  · contradiction

def Routed (q : IteratorExecution.Request) (z : Result) :=
  let o := z.snapshot.initial
  let w := initial q z
  let x := z.recd.message
  let src := original x
  let dst := AssetKey.mk (recipient x) src.definition .global
  let amount := (TransferWire.project x.call).quantity
  let p := z.recd.plan
  (∀ a, existingSubject w a = if (o.accounts a).isSome then .ok a else .error .notFound) ∧
    ∃ originalKey h k m,
      Routing.resolve w.fam.routing w.ledger src none = .ok originalKey ∧
      sourceAuthority w (subject x) originalKey = true ∧
      DeployAliasRoute.debit w.fam.routing w.ledger src = .ok h ∧
      Routing.resolve w.fam.routing w.ledger src h = .ok k ∧
      sourceAuthority w (subject x) k = true ∧
      (ordinaryReceive (subject x) dst amount).run w = .ok ((),m) ∧
      Receiver o dst.account m ∧
      DeployAliasRoute.pair m.fam.routing m.ledger src dst = .ok (p.source,p.destination) ∧
      sourceAuthority m (subject x) p.source = true ∧
      DeployReadAttempt.Verified (DeployTransferReads.stages w.fam.routing m.fam.routing
        o.directory w.ledger m.ledger src dst originalKey) (h,k,p.source,p.destination) ∧
      (w.ledger.account dst.account = true → k = p.source) ∧
      (NeedsSource w.fam.routing src →
        CheckedAliases o.directory w src.account ∧ CheckedAliases o.directory m src.account) ∧
      (p.source.scope ≠ .dataspace Routing.universal → CheckedAliases o.directory m dst.account)

/-- A single effect replay determines the account rows on both sides of
admission. The two resolved ports are precisely those of the stored plan. -/
theorem routed {xs q cost policy count z} (made : Computed xs q cost policy count z) :
    Routed q z := by
  let o := z.snapshot.initial
  let w := initial q z
  have dir : DeployAliasStore.install w.fam.routing o.directory = w.fam.routing := rfl
  obtain ⟨originalKey,h,k,m,_,base,initialAllowed,hint,resolve,allowed,admit,frame,move,owned,_⟩ :=
    DeployPlanKeys.permissions made.run
  have pair := DeployAliasRoute.movement move
  obtain ⟨_,_,left,_,right,_⟩ := DeployAliasRoute.selected pair
  have openHint := (DeployAliasRoute.debit_eq ..).trans hint
  have current : DeployAliasStore.install m.fam.routing o.directory = m.fam.routing := by
    rw [frame]; exact dir
  have path := DeployTransferReads.resolved dir current base openHint resolve
    (fun present => by rw [unchangedReceiver admit present];exact ⟨rfl,rfl⟩) pair
  refine ⟨fun a => DeployAccountRows.subject (DeployAliasStore.world o.state o.directory)
    o.routes o.accounts a,originalKey,h,k,m,base,initialAllowed,openHint,resolve,allowed,admit,
    receiver (o := o) (raw := q.signedBytes) admit,pair,owned,
    DeployReadAttempt.verified _ path.1,path.2,?_,?_⟩
  · intro need
    obtain ⟨_,before,_⟩ := debitScan openHint need
    obtain ⟨_,afterward,_⟩ := debitScan left (by rw [frame]; exact need)
    exact ⟨checkedAliases dir before,checkedAliases current afterward⟩
  · intro need
    obtain ⟨_,credit⟩ := creditScan right rfl need
    exact checkedAliases current credit

#print axioms checkedAliases
#print axioms receiver
#print axioms unchangedReceiver
#print axioms routed
end
end Fastpq.Security.DeployLedgerExecution
