import Conformance.Timing
import Iroha.Isi.Witness.RegistryAccountUnregister
import Iroha.Isi.Witness.RegistryAccountRegister
import Iroha.Isi.Witness.RegistryDomain
import Iroha.Isi.Witness.RegistryNft
import Iroha.Isi.Witness.RegistryRetireDomain
import Lean.Data.Json

/-! Registry lifecycle inputs, neutral post-genesis worlds and observable results. The
domain genesis case uses the same initial business rows and an actual signed genesis. -/
namespace Iroha.Conformance.Registry
open Iroha Iroha.Isi.Registry
open Iroha.Isi.Witness.Registry

def domain (n : Nat) : LifecycleDefinition.Domain :=
  (if n == 0 then "conformance" else s!"domain{n}", "universal")

def qualified (n : Nat) : String := (domain n).1 ++ ".universal"

def nftId (n : Nat) : LifecycleDomainObjects.Nft := ⟨domain 0, s!"n{n}"⟩

structure DefinitionInput where
  id : Nat := 7
  name : String := "Copper"
  description : Option String := none
  domainId : Option Nat := some 0
  alias : Option String := none
  deriving Lean.ToJson

structure AccountInput where
  account : Nat := 3
  metadata : List (String × String) := []
  uaid : Option Nat := none
  opaqueIds : List Nat := []
  label : Option String := none
  deriving Lean.ToJson

inductive Call where
  | registerNft (d n : Nat) (field : Option (String × String))
  | unregisterNft (d n : Nat)
  | registerDefinition (i : DefinitionInput)
  | unregisterDefinition (d : Nat)
  | registerDomain (d : Nat) (genesis : Bool)
  | unregisterDomain (d : Nat)
  | registerAccount (i : AccountInput)
  | unregisterAccount (id : Nat)

def Call.wire : Call → String × String
  | .registerNft .. => ("iroha.register", "Nft")
  | .unregisterNft .. => ("iroha.unregister", "Nft")
  | .registerDefinition .. => ("iroha.register", "AssetDefinition")
  | .unregisterDefinition .. => ("iroha.unregister", "AssetDefinition")
  | .registerDomain .. => ("iroha.register", "Domain")
  | .unregisterDomain .. => ("iroha.unregister", "Domain")
  | .registerAccount .. => ("iroha.register", "Account")
  | .unregisterAccount .. => ("iroha.unregister", "Account")

def Call.model : Call → Lean.Name
  | .registerNft .. => ``Metadata.Nft.register
  | .unregisterNft .. => ``Metadata.Nft.unregister
  | .registerDefinition .. => ``LifecycleDefinition.ordinary
  | .unregisterDefinition .. => ``LifecycleUnregisterDefinition.completed
  | .registerDomain .. => ``LifecycleDomain.exec
  | .unregisterDomain .. => ``LifecycleUnregisterDomain.completed
  | .registerAccount .. => ``AccountCreation.exec
  | .unregisterAccount .. => ``AccountRemoval.exec

def Call.accounts : Call → List Nat
  | .registerAccount i => [i.account]
  | .unregisterAccount id => [id]
  | _ => []

def Call.definitions : Call → List Nat
  | .registerDefinition i => [i.id]
  | .unregisterDefinition d => [d]
  | _ => []

def Call.nfts : Call → List Nat
  | .registerNft 0 n _ | .unregisterNft 0 n => [n]
  | _ => []

def Call.domains : Call → List Nat
  | .registerNft d .. | .unregisterNft d .. | .registerDomain d .. | .unregisterDomain d => [d]
  | .registerDefinition i => i.domainId.toList
  | _ => []

def Call.nftKeys : Call → List String
  | .registerNft _ _ (some (k, _)) => [k]
  | _ => []

open Lean in
def Call.json (c : Call) : Json :=
  let (name, args) := match c with
    | .registerNft d n f => ("register_nft", Json.mkObj [("domain", toJson d), ("nft", toJson n), ("field", toJson f)])
    | .unregisterNft d n => ("unregister_nft", Json.mkObj [("domain", toJson d), ("nft", toJson n)])
    | .registerDefinition i => ("register_definition", toJson i)
    | .unregisterDefinition d => ("unregister_definition", Json.mkObj [("definition", toJson d)])
    | .registerDomain d g => ("register_domain", Json.mkObj [("domain", toJson d), ("genesis", toJson g)])
    | .unregisterDomain d => ("unregister_domain", Json.mkObj [("domain", toJson d)])
    | .registerAccount i => ("register_account", toJson i)
    | .unregisterAccount id => ("unregister_account", Json.mkObj [("account", toJson id)])
  Json.mkObj [(name, args)]

/-- Finite support of the common conformance setup, projected into lifecycle tables. -/
structure Base where
  nft : World Metadata.Nft.State
  accounts : List AccountId
  definitions : List AssetDefId
  owner : AssetDefId → Option AccountId
  keys : List AssetKey
  rows : AssetKey → Option (List (String × String))
  nfts : List Nat
  accountFields : AccountId → List (String × String)

def Base.domainOwner (b : Base) (d : LifecycleDefinition.Domain) : Option AccountId :=
  if d = domain 0 then b.nft.fam.domains 0 else none

def Base.object (b : Base) (d : AssetDefId) : Option LifecycleDefinition.Details := do
  let spec ← b.nft.ledger.spec d
  let owner ← b.owner d
  return ⟨⟨d,s!"d{d.id}",none,none,spec,0,none,[],false,some (domain 0)⟩,owner,"TransparentOnly",[],none⟩

def input (i : DefinitionInput) : LifecycleDefinition.Input :=
  ⟨⟨i.id⟩, i.name, i.description, i.alias.map (fun name => ⟨name, some "conformance", "universal"⟩),
    ⟨some 2⟩, 0, none, [], false, i.domainId.map domain⟩

def Base.registration (b : Base) : World LifecycleDefinition.State :=
  ⟨b.nft.ledger,b.nft.authz,{Iroha.Isi.Witness.Registry.defState with
    domains := b.domainOwner, definitions := b.object
    dir := {Iroha.Isi.Witness.Registry.dir0 with spaces := [⟨0, "universal", none, 0⟩], rows := [], now := ordinaryTimeMs.toNat}
    geometry := {Iroha.Isi.Witness.Registry.geometry0 with
      context := b.nft.fam.ctx, lanes := [publicLane 0], configuredLanes := [publicLane 0]}
    txCallHash := some 3}⟩

def Base.retirement (b : Base) : World LifecycleRetirement.State :=
  let holds := fun d a => (b.nft.ledger.bal ⟨a,d,.global⟩).isSome
  let state := { Iroha.Isi.Witness.Registry.emptyRetirement with
    first := {Iroha.Isi.Witness.Registry.firstTables with context := b.nft.fam.ctx}, last := Iroha.Isi.Witness.Registry.lastTables
    reserves := {Iroha.Isi.Witness.Registry.emptyRetirement.reserves with permanent := ⟨1, fun d => some d.id, fun _ _ => none⟩}
    keys := b.keys, metadata := b.rows, definitionAsset := fun k => b.keys.contains k
    count := fun d => let n := (b.keys.filter (·.definition == d)).length; if n == 0 then none else some n
    holder := holds, nonzeroHolder := holds, domainAsset := fun d k => d == domain 0 && b.keys.contains k
    rows := b.object, domains := fun d => (b.owner d).map fun _ => domain 0
    byDomain := fun d k => d == domain 0 && (b.owner k).isSome
    byOwner := fun a d => b.owner d == some a
    incarnation := fun d => (b.owner d).map (fun _ => 3)
    decodeScope := fun p => match p.scope with | [d] => some (.definition ⟨d⟩) | _ => none }
  ⟨b.nft.ledger,b.nft.authz,state⟩

def domainNumber (p : Perm) : Option Nat :=
  [0,1].find? fun d => p == LifecycleUnregisterDomain.token (domain d)

def Base.domainRetirement (b : Base) : World LifecycleUnregisterDomain.State :=
  let labels := { Iroha.Isi.Witness.Registry.emptyDomain.world.labels with
    domains := fun d => (b.domainOwner d).map fun a => ⟨a, [], ""⟩
    byOwner := fun a d => b.domainOwner d == some a
    spaceName := fun n => if n == 0 then some "universal" else none
    spaceId := fun s => if s == "universal" then some 0 else none
    nameCodec := some, dnsCodec := some }
  let objects := { Iroha.Isi.Witness.Registry.emptyDomain.world.objects with
    ownerNfts := fun a n => b.nfts.any fun k => nftId k == n && (b.nft.fam.rows ⟨0,k⟩).any (·.owner == a)
    domainNfts := fun d n => d == domain 0 && b.nfts.any fun k => nftId k == n
    nftKeys := b.nfts.map nftId
    nfts := fun n => (b.nfts.find? (fun k => nftId k == n)).bind fun k =>
      (b.nft.fam.rows ⟨0,k⟩).map fun r => (r.owner,"content")
    decode := fun p => match domainNumber p, p.scope with
      | some n, _ => some (.domain (domain n))
      | _, [d,n] => some (.nft ⟨domain d,s!"n{n}"⟩)
      | _, [d] => if p.name == "CanRegisterNft" then some (.domain (domain d)) else some (.defn ⟨d⟩)
      | _, _ => none }
  ⟨b.nft.ledger,b.nft.authz,{Iroha.Isi.Witness.Registry.emptyDomain with
    world := ⟨b.retirement.fam, objects, labels, ⟨b.definitions,b.keys,b.accounts,fun _ _ => false⟩⟩
    accounts := {Iroha.Isi.Witness.Registry.emptyDomain.accounts with worldSpaceName := labels.spaceName, worldSpaceId := labels.spaceId}
    bondEscrow := ⟨250⟩, slashReceiver := ⟨251⟩}⟩

def Base.domainRegistration (b : Base) (genesis : Bool) : World LifecycleDomain.State :=
  ⟨b.nft.ledger,b.nft.authz,{Iroha.Isi.Witness.Registry.domainState with
    now := if genesis then populatedGenesisTimeMs else ordinaryTimeMs.toNat
    context := if genesis then ⟨1,0,b.nft.fam.ctx.configuredBound⟩ else b.nft.fam.ctx
    domains := fun d => if d == qualified 0 then
      (b.domainOwner (domain 0)).map fun owner => ⟨d,owner,none,[]⟩ else none}⟩

def Base.creation (b : Base) : World AccountCreation.State :=
  let bindings := Iroha.Isi.Witness.Registry.emptyCreation.dir.bindings
  ⟨b.nft.ledger,b.nft.authz,{ Iroha.Isi.Witness.Registry.emptyCreation with
    ctx := b.nft.fam.ctx, beforePolicy := some [0], accountClass := fun _ => .singleKey (some 0)
    codec := ⟨fun _ => true⟩
    dir := {Iroha.Isi.Witness.Registry.emptyCreation.dir with accounts := b.nft.ledger.account, bindings :=
      {bindings with directory := {bindings.directory with catalog := [("universal",⟨0⟩)]}}}
    maintenance := {Iroha.Isi.Witness.Registry.emptyCreation.maintenance with wallets := fun _ => .ok none}}⟩

/-- The same account, quantity, ownership and NFT rows that native teardown enumerates. -/
def Base.removal (b : Base) : World AccountRemoval.State :=
  let state := { Iroha.Isi.Witness.Registry.emptyRemoval with
    context := b.nft.fam.ctx, voted := ⟨some [], 0, ⟨250⟩⟩, kagemushaKey := fun a => some a.id
    -- The Rust fixture has readable, empty economic duty and nominee indexes.
    economic := Iroha.Isi.Account.EconomicRetention.vacant
    dir := {Iroha.Isi.Witness.Registry.emptyRemoval.dir with accounts := b.nft.ledger.account}
    references := {Iroha.Isi.Witness.Registry.emptyRemoval.references with
      monetary := ⟨"header", none, feeCut, feeCut⟩}
    details := fun a => if b.nft.ledger.account a then some ⟨a,b.accountFields a,none,[]⟩ else none
    quantity := b.retirement.fam
    ownedDomains := fun a => if b.domainOwner (domain 0) == some a then [domain 0] else []
    ownedDefinitions := fun a => b.definitions.filter (fun d => b.owner d == some a)
    objects := b.domainRetirement.fam.world.objects
    rights := { Iroha.Isi.Witness.Registry.emptyRemoval.rights with accountField := fun name p =>
      match name, p.scope with
      | "CanMintAssetToAccount", [_, a] => some ⟨a⟩
      | _, a :: _ => some ⟨a⟩
      | _, [] => none } }
  ⟨b.nft.ledger,b.nft.authz,state⟩

def AccountInput.payload (i : AccountInput) : AccountCreation.Payload :=
  ⟨⟨⟨i.account⟩,i.metadata,i.uaid,i.opaqueIds⟩,i.label.map fun s => ⟨s,none,⟨0⟩⟩,none⟩

/-- The registry-specific parts of a successor and the shared tables the operation can write. -/
structure Image where
  ledger : Ledger
  authz : Authz
  nft : Nat → Option Metadata.Nft.Row
  rows : AssetKey → Option (List (String × String))
  domains : Nat → Option AccountId
  definitionOwner : AssetDefId → Option AccountId
  newIdentity : Option LifecycleAccount.Identity := none
  entities : List String := []

def Base.image (b : Base) (l : Ledger) (z : Authz) : Image :=
  { ledger := l, authz := z, nft := fun n => b.nft.fam.rows ⟨0,n⟩, rows := b.rows,
    domains := b.nft.fam.domains, definitionOwner := b.owner }

def fieldEntries : Option (String × String) → Metadata.Nft.Entries
  | none => ⟨[], by simp⟩
  | some (k,v) => ⟨[(k,v)], by simp⟩

def observedDefinition (d : Nat) (details : LifecycleDefinition.Details) : String :=
  let o := details.object
  s!"definition {d} owner={details.owner.id} name={o.name} description={o.description.getD "-"} scale={o.spec.scale.getD 0} domain={(o.domain.map Prod.fst).getD "-"}"

def evaluate (p : Prog σ Unit) (w : World σ) (observe : World σ → Image) :
    List LedgerEvent × Except Err Image :=
  (p.trace w, (p.run w).map fun (_,v) => observe v)

def Call.eval (c : Call) (a : AccountId) (b : Base) : List LedgerEvent × Except Err Image :=
  match c with
  | .registerNft d n f => nft d n (Metadata.Nft.register a ⟨d,n⟩ (fieldEntries f))
  | .unregisterNft d n => nft d n (Metadata.Nft.unregister a ⟨d,n⟩)
  | .registerDefinition i => evaluate (LifecycleDefinition.ordinary a (input i)) b.registration fun w =>
    let d : AssetDefId := ⟨i.id⟩
    let rows := ((w.fam.definitions d).map (observedDefinition i.id)).toList
    let binding := (w.fam.bindings d).toList.map fun r =>
      s!"alias {i.id} name={r.alias.name} domain={r.alias.domain.getD "-"} space={r.alias.space} bound={r.bound}"
    let forward := ((input i).alias.bind w.fam.aliases).toList.map fun id => s!"alias target={id.id}"
    {b.image w.ledger w.authz with
     definitionOwner := fun id => (w.fam.definitions id).map (·.owner)
     entities := rows ++ binding ++ forward}
  | .unregisterDefinition d => evaluate (LifecycleUnregisterDefinition.completed a ⟨d⟩) b.retirement fun w =>
    {b.image w.ledger w.authz with
     rows := w.fam.metadata, definitionOwner := fun id => (w.fam.rows id).map (·.owner),
     entities := ((w.fam.rows ⟨d⟩).map (observedDefinition d)).toList}
  | .registerDomain d g => evaluate (LifecycleDomain.exec a ⟨qualified d,none,[]⟩) (b.domainRegistration g) fun w =>
    {b.image w.ledger w.authz with
     domains := fun k => (w.fam.domains (qualified k)).map (·.owner)
     entities := ((LifecycleDomain.liveOwner w.fam (qualified d)).map fun owner => s!"lease {d} owner={owner.id}").toList}
  | .unregisterDomain d => evaluate (LifecycleUnregisterDomain.completed a (domain d)) b.domainRetirement fun w =>
    {b.image w.ledger w.authz with
     domains := fun k => (w.fam.world.labels.domains (domain k)).map (·.owner)
     definitionOwner := fun id => (w.fam.world.quantity.rows id).map (·.owner)
     rows := w.fam.world.quantity.metadata
     nft := fun n => (w.fam.world.objects.nfts (nftId n)).bind fun (owner,_) =>
       (b.nft.fam.rows ⟨0,n⟩).map fun row => {row with owner}}
  | .registerAccount i => evaluate (AccountCreation.exec (fun _ _ _ => pure ()) a i.payload) b.creation fun w =>
    let identity := w.fam.details ⟨i.account⟩
    let identityRows := (identity.map fun row =>
      s!"account {i.account} uaid={row.uaid.map toString |>.getD "-"} opaque={",".intercalate (row.opaqueIds.map toString)}").toList
    let uaidRows := i.uaid.toList.flatMap fun u =>
      ((w.fam.dir.uaidAccounts u).map fun owner => s!"uaid {u} owner={owner.id}").toList
    let opaqueRows := i.opaqueIds.filterMap fun k =>
      (w.fam.opaqueUaid k).map fun u => s!"opaque {k} uaid={u}"
    {b.image w.ledger w.authz with newIdentity := identity, entities := identityRows ++ uaidRows ++ opaqueRows}
  | .unregisterAccount id => evaluate (AccountRemoval.exec a ⟨id⟩) b.removal fun w =>
    {b.image w.ledger w.authz with
     rows := w.fam.quantity.metadata
     nft := fun n => (w.fam.objects.nfts (nftId n)).bind fun (owner,_) =>
       (b.nft.fam.rows ⟨0,n⟩).map fun row => {row with owner}}
where
  nft (d n : Nat) (p : Prog Metadata.Nft.State Unit) :=
    let state := {b.nft.fam with
      byOwner := fun (owner,id) => (b.nft.fam.rows id).any (·.owner == owner)
      byDomain := fun (domain,id) => domain == id.domain && (b.nft.fam.rows id).isSome}
    evaluate p {b.nft with fam := state} fun w =>
      let id : Metadata.Nft.Id := ⟨d,n⟩
      let owners := b.accounts.filterMap fun owner =>
        if w.fam.byOwner (owner,id) then some s!"nft {n} owner-index={owner.id}" else none
      let domains := if w.fam.byDomain (d,id) then [s!"nft {n} domain-index={d}"] else []
      {b.image w.ledger w.authz with nft := fun k => w.fam.rows ⟨0,k⟩, entities := owners ++ domains}


end Iroha.Conformance.Registry
