import Iroha.Isi.Registry.LifecycleDomainKaigi
import Iroha.Isi.Registry.LifecycleRetention
import Iroha.Isi.Account.RekeyRetention

/-! Account-side refusal conditions before domain unregister changes any row.
UID helpers test only the named account fields. Retail DAY scans each held asset even
after finding a retained identity or an earlier governed holding (Rust try_fold). -/
namespace Iroha.Isi.Registry.LifecycleDomainAccounts
open Metadata (Guards)
open Iroha.Isi.Asset
open LifecycleRetention (inRoot TransferTables)
open LifecycleDomainLabels (Domain)
open Iroha.Isi.Account.Rekey
open Iroha.Isi.Account.Alias (Bindings Check)
open LifecycleDomainKaigi (asLabel asDomainLabel)

structure AccountFields where
  /-- Other fields of the same decoded records exposed in TransferTables. Missing or
  malformed bytes are read from that table's Option. -/
  uid : String → List AccountId
  fi : String → AccountId
  attestation : String → AccountId × AccountId
  link : String → AccountId × AccountId × Option Nat
  system : String → AccountId
  readerController : String → Nat

def fiAccount (t : TransferTables) (f : AccountFields) (a : AccountId) (k : String) : Guards :=
  if inRoot k "asset_fi_v1" then [((t.fi k).isSome,.malformed),(f.fi k != a,.policy)]
  else if inRoot k "asset_fi_link_attestation_v1" then
    [((t.attestation k).isSome,.malformed),((f.attestation k).1 != a && (f.attestation k).2 != a,.policy)]
  else if inRoot k "asset_fi_link_v1" then
    let (fi,acct,c) := f.link k
    [((t.link k).isSome,.malformed),(fi != a && acct != a && (c.map t.subject) != some a,.policy)]
  else if inRoot k "sc/native/asset_fi_transfer_receipt_v1" then
    match t.receipt k with
    | none => [(false,.malformed)]
    | some r => [(r.fields,.policy), (t.instructionHash r.i == some r.instructionHash,.policy),
       (r.controller.all (fun c => t.subject c.address == c.subject),.policy),
       (k == t.receiptPath (r.i.asset,r.i.wallet,r.call,r.idx),.policy),
       (a != r.i.wallet && a != r.fi.fi && a != r.authority && (r.link.controller.map t.subject) != some a &&
          (r.controller.map Fi.Controller.subject) != some a,.policy)]
  else []

def uidAccount (t : TransferTables) (f : AccountFields) (a : AccountId) : Guards :=
  t.paths.flatMap (fun k => if inRoot k "asset_uid_policy_v1" then
    [((t.uid k).isSome,.malformed),(!(f.uid k).contains a,.policy)] else []) ++
  t.paths.flatMap (fiAccount t f a) ++
  t.paths.flatMap (fun k => if inRoot k "asset_uid_enrollment_v1" then [((t.enrollment k).isSome,.malformed)]
    else if inRoot k "asset_uid_system_v1" then [((t.system k).isSome,.malformed),(f.system k != a,.policy)] else []) ++
  t.paths.flatMap (fun k => if k.startsWith "asset_uid_reader_v1/" then
    [((t.reader k).isSome,.malformed),(t.subject (f.readerController k) != a,.policy)] else [])

structure Tables where
  nftRefs : Domain → Option Nat
  worldSpaceName : Nat → Option String
  worldSpaceId : String → Option Nat
  relay : Bindings
  calls : Iroha.Isi.Account.Rekey.Directory.Kaigi
  /-- `session::rows::first_call_in_domain`: a typed call of the domain is stored, open or closed. -/
  typedCall : Domain → Bool := fun _ => false
  amx : Option Retention.Amx
  fields : AccountFields
  /-- Native retail DAY policy and identity subranges in world iteration order. -/
  retailEntries : List (Bool × RetailDay.Path)

def worldLabels (t : Tables) (s : LifecycleDomainLabels.State) : LifecycleDomainLabels.State :=
  {s with spaceName := t.worldSpaceName, spaceId := t.worldSpaceId}

def relayBindings (t : Tables) (s : LifecycleDomainLabels.State) : Bindings := {t.relay with
  primaryLabel := fun a => ((s.accounts a).bind LifecycleDomainLabels.Account.label).map asLabel
  owner := fun k => s.aliases (asDomainLabel k)
  byOwner := fun a => ((s.reverse a).getD []).map asLabel
  byHistory := fun a => ((s.historyReverse a).getD []).map asLabel
  history := fun k => (s.history (asDomainLabel k)).map fun h =>
    ⟨asLabel h.storedLabel,h.active,h.previous,h.provenance⟩
  domainExists := fun d => (s.domains d).isSome}

def readCheck : Except Err Unit → Guards
  | .error e => [(false,e)] | .ok _ => []

def kaigi (t : Tables) (s : LifecycleDomainLabels.State) (d : Domain)
    (l : Ledger) (z : Authz) : Guards :=
  let row := s.domains d
  let static := worldLabels t s
  [((t.nftRefs d).getD 0 == 0,.policy), (row.isSome,.notFound),
    (!row.any (fun r => r.metadataKeys.any (fun k => k.startsWith "kaigi__" ||
      k.startsWith "kaigi_relay__" || k.startsWith "kaigi_relay_lease__" || k.startsWith "kaigi_relay_feedback__")),.policy),
    (!t.typedCall d,.policy)] ++
  readCheck (do
    let aliases ← LifecycleDomainKaigi.matched static d (LifecycleDomainLabels.subjects static d)
    LifecycleDomainKaigi.preflight ⟨l,z,relayBindings t s⟩ t.calls aliases)

/-- A domain cannot go while a typed call of it is stored, even a closed one. -/
theorem typed_call_blocks {t : Tables} {s : LifecycleDomainLabels.State} {d : Domain} {l : Ledger}
    {z : Authz} (h : t.typedCall d = true) : ∃ g ∈ kaigi t s d l z, g.1 = false :=
  ⟨(!t.typedCall d,.policy), by simp [kaigi], by simp [h]⟩

def governedHoldings (s : RetailDay.Tables) (keys : List AssetKey) : Check Bool :=
  keys.foldlM (fun found k => do
    let held ← Retention.retailAsset s k.definition
    return found || held) false

def retail (t : Tables) (s : RetailDay.Tables) (a : AccountId) (keys : List AssetKey) : Check Unit := do
  let retained ← Retention.retailAccount ⟨s,t.retailEntries⟩ a
  let governed ← governedHoldings s keys
  if retained || governed then throw .policy

def account (t : Tables) (f : LifecycleRetention.FirstTables) (l : Ledger) (physical : List AssetKey) (a : AccountId) : Guards :=
  [(!t.amx.any (fun r => r.custody == a || r.escrows.any (fun (k,dst,closed) =>
    closed.isNone && (k.account == a || dst == a))),.policy)] ++ uidAccount f.transfers t.fields a ++
  readCheck (retail t f.retail a (physical.filter (fun k => k.account == a && (l.bal k).isSome)))

theorem retail_rejects_binding {t s a keys} (h : retail t s a keys = .ok ()) :
    Retention.retailAccount ⟨s,t.retailEntries⟩ a ≠ .ok true := by
  intro held
  unfold retail at h
  rw [held] at h
  cases e : governedHoldings s keys <;> simp [e,bind,Except.bind] at h

end Iroha.Isi.Registry.LifecycleDomainAccounts
