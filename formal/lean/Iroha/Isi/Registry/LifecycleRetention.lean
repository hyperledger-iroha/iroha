import Iroha.Isi.Registry.MetadataCommon
import Iroha.Isi.Asset.ControlsTypes
import Iroha.Isi.Asset.FiObservation
import Iroha.Isi.Asset.RetailDayState

/-! Read-only phases of asset-definition retirement, in the order used by
`domain/asset_alias_scope.rs::impl Execute for Unregister<AssetDefinition>`.
`first` spans Initial admission through the retention of native bonds and SCCP routes.
The opaque functions below encode canonical keys/addresses, decode typed payloads or hash.
Later retirement phases live in the monetary, reserve and moderation modules. -/
namespace Iroha.Isi.Registry.LifecycleRetention
open Metadata (Guards Context checks checks_ok checks_within ownerOrToken ownerOrToken_authority)
open Iroha.Isi.Asset

/-- Scanned state paths preserve the physical map's order. Each decoder reads only the
indicated canonical payload type. Its result projects to the definition field. -/
structure TransferTables where
  paths : List String
  uid : String → Option AssetDefId
  fi : String → Option AssetDefId
  attestation : String → Option AssetDefId
  link : String → Option AssetDefId
  receipt : String → Option Fi.Receipt
  receiptPath : Fi.ReceiptKey → String
  instructionHash : Fi.Offramp → Option Nat
  subject : Nat → AccountId
  enrollment : String → Option AssetDefId
  system : String → Option AssetDefId
  reader : String → Option AssetDefId
  accounts : List AccountId
  /-- Absent metadata, corrupt canonical encoding, or decoded account transfer-control store. -/
  controls : AccountId → Except Err (Option Controls.Store)

def inRoot (k root : String) : Bool := k == root || k.startsWith (root ++ "/")

def checkDefinition (v : Option AssetDefId) (d : AssetDefId) : Guards :=
  [(v.isSome,.malformed), (v != some d,.policy)]

def fiRow (t : TransferTables) (k : String) (d : AssetDefId) : Guards :=
  if inRoot k "asset_fi_v1" then checkDefinition (t.fi k) d
  else if inRoot k "asset_fi_link_attestation_v1" then checkDefinition (t.attestation k) d
  else if inRoot k "asset_fi_link_v1" then checkDefinition (t.link k) d
  else if inRoot k "sc/native/asset_fi_transfer_receipt_v1" then
    match t.receipt k with
    | none => [(false,.malformed)]
    | some r =>
      [(r.fields,.policy), (t.instructionHash r.i == some r.instructionHash,.policy),
       (r.controller.all (fun c => t.subject c.address == c.subject),.policy),
       (k == t.receiptPath (r.i.asset,r.i.wallet,r.call,r.idx),.policy), (r.i.asset != d,.policy)]
  else []

def typedControls (t : TransferTables) (d : AssetDefId) : Guards :=
  t.paths.flatMap (fun k => if inRoot k "asset_uid_policy_v1" then checkDefinition (t.uid k) d else []) ++
  t.paths.flatMap (fun k => fiRow t k d) ++
  t.paths.flatMap (fun k => if inRoot k "asset_uid_enrollment_v1" then checkDefinition (t.enrollment k) d
    else if inRoot k "asset_uid_system_v1" then checkDefinition (t.system k) d else []) ++
  t.paths.flatMap (fun k => if k.startsWith "asset_uid_reader_v1/" then checkDefinition (t.reader k) d else [])

def metadataControls (t : TransferTables) (ds : List AssetDefId) : Guards :=
  t.accounts.flatMap (fun a => match Controls.decodeStore (t.controls a) with
    | .error e => [(false,e)] | .ok records => [(!(records.any (fun r => ds.contains r.definition)),.policy)])

def transferChecks (t : TransferTables) (d : AssetDefId) := typedControls t d ++ metadataControls t [d]

inductive EscrowStatus where
  | openOffer | accepted | paymentSent | disputed | released | cancelled | resolved | locked | drawnDown | expired
  deriving DecidableEq

def EscrowStatus.active (s : EscrowStatus) : Bool :=
  [.openOffer,.accepted,.paymentSent,.disputed,EscrowStatus.locked].contains s

structure FirstTables where
  context : Context
  amx : Option (List AssetKey)
  retail : RetailDay.Tables
  transfers : TransferTables
  escrows : List (AssetDefId × AccountId × EscrowStatus)
  vpn : List (AssetDefId × AccountId × Bool)
  bonds : List (AssetDefId × AssetDefId)
  /-- The asset of each SCCP route that has a registered revision. -/
  sccpRoutes : List AssetDefId

structure First extends FirstTables where
  owner : AssetDefId → Option AccountId

def token (d : AssetDefId) : Perm := ⟨"CanUnregisterAssetDefinition",[d.id]⟩

def firstGuards (d : AssetDefId) (a : AccountId) (w : World First) : Guards :=
  let s := w.fam
  let custody := fun defn acc => w.ledger.amount ⟨acc,defn,.global⟩ != 0
  ownerOrToken s.context.genesis (s.owner d) a (token d) w ++
  [(!(s.amx.any (·.any (·.definition == d))),.policy)] ++
  (match RetailDay.retained s.retail d with | .ok isHeld => [(!isHeld,.policy)] | .error e => [(false,e)]) ++
  transferChecks s.transfers d ++
  [(!(s.escrows.any fun (defn,acc,status) => d == defn && (status.active || custody defn acc)),.policy),
   (!(s.vpn.any fun (defn,acc,active) => d == defn && (active || custody defn acc)),.policy),
   (!(s.bonds.any fun (bond,payment) => d == bond || d == payment),.policy),
   (!(s.sccpRoutes.any fun asset => d == asset),.policy)]

def first (d : AssetDefId) (a : AccountId) : Prog First Unit := do
  let w ← view
  checks (firstGuards d a w)

theorem first_ok (d a) (w v : World First) : (first d a).run w = .ok ((),v) ↔
    (∀ g ∈ firstGuards d a w, g.1 = true) ∧ v = w := by isi_ok [first, checks_ok]

theorem first_within (d a) : (first d a).Within Effects.none := by unfold first; effects [checks_within]

theorem first_authority {a d w v} (h : (first d a).run w = .ok ((),v)) :
    w.fam.context.genesis = true ∨ w.fam.owner d = some a ∨
      w.ledger.account a = true ∧ w.authz.holds a (token d) = true := by
  apply ownerOrToken_authority
  intro g hg
  exact ((first_ok ..).1 h).1 g (by simp [firstGuards,hg])

theorem first_bonds {a d w v} (h : (first d a).run w = .ok ((),v))
    {b p} (row : (b,p) ∈ w.fam.bonds) : d ≠ b ∧ d ≠ p := by
  have hg := ((first_ok ..).1 h).1
  have closed := hg (!(w.fam.bonds.any fun (bond,payment) => d == bond || d == payment),Err.policy)
    (by simp [firstGuards])
  simp only [Bool.not_eq_true', List.any_eq_false] at closed
  simpa using closed (b,p) row

theorem first_sccp_routes {a d w v} (h : (first d a).run w = .ok ((),v))
    {asset} (row : asset ∈ w.fam.sccpRoutes) : d ≠ asset := by
  have hg := ((first_ok ..).1 h).1
  have closed := hg (!(w.fam.sccpRoutes.any fun asset => d == asset),Err.policy)
    (by simp [firstGuards])
  simp only [Bool.not_eq_true', List.any_eq_false] at closed
  simpa using closed asset row

end Iroha.Isi.Registry.LifecycleRetention
