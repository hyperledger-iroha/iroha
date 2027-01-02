import Conformance.Timing
import Iroha.Isi.Witness.RegistryAccountSet
import Iroha.Isi.Registry.MetadataObjects
import Iroha.Isi.Registry.MetadataTrigger
import Lean.Data.Json

/-! Concrete worlds for boxed registry metadata. Each call runs the catalog's entry on its own
family world. Primary labels are independent of the domainless accounts. There is no fee policy.
The data triggers have an owner-scoped account filter, indefinite repeats, and no contract call.
The root has no application polls, so no account key enrolls in one. -/

namespace Iroha.Conformance
open Iroha Lean
open Iroha.Isi.Registry.Metadata

inductive RegistryKind where
  | account | trigger | domain | definition
  deriving DecidableEq, BEq

def RegistryKind.name : RegistryKind → String
  | .account => "account" | .trigger => "trigger" | .domain => "domain" | .definition => "definition"

def RegistryKind.variant : RegistryKind → String
  | .account => "Account" | .trigger => "Trigger" | .domain => "Domain" | .definition => "AssetDefinition"

structure RegistryEntry where
  kind : RegistryKind
  id : Nat
  key : String
  value : String

structure TriggerSeed where
  id : Nat
  owner : Nat

structure RegistrySetup where
  entries : List RegistryEntry := []
  triggers : List TriggerSeed := []
  limit : Option UInt64 := none

abbrev RegistryFields := RegistryKind → Nat → Fields

def RegistrySetup.fields (s : RegistrySetup) : RegistryFields := fun kind id key =>
  if kind == .trigger && s.triggers.any (·.id == id) && key == "__registered_block_height" then some "1"
  -- The signed fixture builds four genesis transaction batches from a zero millisecond base.
  -- Registration reads the block's timestamp, one millisecond after the last transaction.
  else if kind == .trigger && s.triggers.any (·.id == id) && key == "__registered_at_ms" then some (toString populatedGenesisTimeMs)
  else if kind == .trigger && s.triggers.any (·.id == id) && key == "__data_scope_authorization_v1" then some "0"
  else (s.entries.find? (fun e => e.kind == kind && e.id == id && e.key == key)).map (·.value)

structure RegistryCall where
  kind : RegistryKind
  id : Nat
  key : String
  value : Option String

def RegistryCall.model (r : RegistryCall) : Name :=
  match r.kind, r.value with
  | .account, some _ => ``Poll.exec | .account, none => ``Account.remove
  | .trigger, some _ => ``Trigger.Set.run | .trigger, none => ``Trigger.Remove.run
  | .domain, some _ => ``Objects.SetDomain.run | .domain, none => ``Objects.RemoveDomain.run
  | .definition, some _ => ``Objects.SetAssetDefinition.run
  | .definition, none => ``Objects.RemoveAssetDefinition.run

def decodeBool (v : String) : Option Bool := (Json.parse v).toOption.bind (·.getBool?.toOption)

def decodeU64 (v : String) : Option UInt64 := do
  let n ← (Json.parse v).toOption.bind (·.getNat?.toOption)
  if n < 2^64 then some n.toUInt64 else none

/-- For these input documents the only valid string-valued JSON allowlist is the empty one.
The counted fixture represents a typed list of distinct account IDs in both worlds. -/
def countedAllowlist (n : Nat) : String := s!"<typed Kaigi relay allowlist of {n}>"

private def relayAccounts (n : Nat) : {xs : List AccountId // xs.Nodup} :=
  ⟨(List.range n).map AccountId.mk, List.Pairwise.map AccountId.mk
    (fun _ _ distinct eq => distinct (AccountId.mk.inj eq)) List.nodup_range⟩

def decodeAllowlist (v : String) : Option {xs : List AccountId // xs.Nodup} :=
  if v == "{\"allowed_relays\":[]}" then some ⟨[], by decide⟩
  else if v == countedAllowlist 500 then some (relayAccounts 500)
  else if v == countedAllowlist 501 then some (relayAccounts 501)
  else none

structure RegistryResult where
  ledger : Ledger
  fields : RegistryFields
  active : Nat → Bool

def RegistrySetup.triggerState (s : RegistrySetup) : Trigger.State :=
  let action (id : Nat) : Option Trigger.Action := (s.triggers.find? (·.id == id)).map fun t =>
    ⟨⟨t.owner⟩, s.fields .trigger id, none, none⟩
  let initial : Trigger.State :=
    ⟨⟨2, 1, s.limit⟩, .absent, [], fun id => (action id).map (fun _ => .data),
     fun kind id => if kind == .data then action id else none, fun _ => none, fun _ _ => false,
     0, fun _ => none, false, decodeBool, decodeU64⟩
  {initial with activeIds := fun kind id => kind == .data && (action id).any (Trigger.active initial)}

def RegistrySetup.triggerActive (s : RegistrySetup) : Nat → Bool := s.triggerState.activeIds .data

def RegistryCall.evaluate (call : RegistryCall) (auth : AccountId) (s : RegistrySetup)
    (ledger : Ledger) (authz : Authz) (domainOwner : Nat → Option AccountId)
    (definitionOwner : AssetDefId → AccountId)
    (label : AccountId → Option Retail.Alias) : List LedgerEvent × Except Err RegistryResult :=
  let ctx : Context := ⟨2, 1, s.limit⟩
  let base : World Account.State := ⟨ledger, authz, ⟨ctx, fun a => s.fields .account a.id⟩⟩
  let typed : World Retail.State := ⟨ledger, authz, ⟨base.fam,
    { Iroha.Isi.Witness.Registry.retailTables with
      time := ordinaryTimeMs
      captureHeight := 2
      labels := label
      catalog := fun d => if d.id == 0 then some "universal" else none
      codec := { Iroha.Isi.Witness.Registry.retailCodec with
        domain := fun n _ => n.toNat?
        boolValue := decodeBool
        accountDigest := (·.id) } }⟩⟩
  let account : World Poll.State := ⟨ledger, authz, ⟨typed.fam,
    { Iroha.Isi.Witness.Registry.pollTables with
      selected := false, installed := false, now := ordinaryTimeMs.toNat, height := 2 }⟩⟩
  let obj : World Objects.State := ⟨ledger, authz, ⟨ctx, domainOwner, definitionOwner,
    fun | .domain n => s.fields .domain n | .definition d => s.fields .definition d.id,
    decodeAllowlist⟩⟩
  let active := s.triggerActive
  let tw : World Trigger.State := ⟨ledger, authz, s.triggerState⟩
  let id := call.id
  let k := call.key
  let objFields (x : Objects.State) : RegistryFields := fun
    | .domain, n => x.metadata (.domain n)
    | .definition, n => x.metadata (.definition ⟨n⟩)
    | other, n => s.fields other n
  let accountFields (x : Account.State) : RegistryFields := fun
    | .account, n => x.metadata ⟨n⟩
    | other, n => s.fields other n
  match call.kind, call.value with
  | .account, some v => eval (Poll.exec auth ⟨id⟩ k v) account (fun w => accountFields w.base.base) (fun _ => active)
  | .account, none => eval (Account.remove auth ⟨id⟩ k) base accountFields (fun _ => active)
  | .trigger, v =>
    let p := match v with | some x => Trigger.Set.run auth id k x | none => Trigger.Remove.run auth id k
    eval p tw (fun w kind n => if kind == .trigger then fun key =>
      (Trigger.target w n).bind fun x => x.2.metadata key else s.fields kind n)
      (fun w => w.activeIds .data)
  | .domain, v =>
    let p := match v with | some x => Objects.SetDomain.run id auth k x | none => Objects.RemoveDomain.run id auth k
    eval p obj objFields (fun _ => active)
  | .definition, v =>
    let p := match v with | some x => Objects.SetAssetDefinition.run ⟨id⟩ auth k x
                          | none => Objects.RemoveAssetDefinition.run ⟨id⟩ auth k
    eval p obj objFields (fun _ => active)
where
  eval {σ : Type} (p : Prog σ Unit) (w : World σ) (fields : σ → RegistryFields)
      (active : σ → Nat → Bool) : List LedgerEvent × Except Err RegistryResult :=
    (p.trace w, (p.run w).map fun (_, next) => ⟨next.ledger, fields next.fam, active next.fam⟩)

end Iroha.Conformance
