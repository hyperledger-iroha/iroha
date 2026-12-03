import Iroha.Isi.Registry.LifecycleNamespace

/-! Ordinary and direct data space asset-definition registration. The shared ledger owns the
definition's numeric specification and balances. A definition's absent total is represented
by zero on a backed ledger. Alias scopes use length-delimited Unicode code points for the
identity of each typed permission argument. Creation emits an asset-definition event. -/

namespace Iroha.Isi.Registry.LifecycleDefinition

open Iroha.Isi.Registry.Metadata (Context Guards put checks checks_ok checks_within Reach)
open Iroha.Isi.Registry.LifecycleNamespace
abbrev Domain := String × String

structure Alias where
  name : String
  domain : Option String
  space : String
  deriving DecidableEq

structure Input where
  id : AssetDefId
  name : String
  description : Option String
  alias : Option Alias
  spec : NumericSpec
  mintability : Nat
  logo : Option String
  metadata : List (String × String)
  partitioned : Bool
  domain : Option Domain

structure Details where
  object : Input
  owner : AccountId
  /-- Rust initializes TransparentOnly, with no verifier/parameter IDs or pending transition. -/
  confidentialMode : String
  confidentialParameters : List Nat
  pending : Option Nat

structure Binding where
  alias : Alias
  expiry : Option Nat
  grace : Option Nat
  bound : Nat

structure State where
  dir : Directory
  geometry : Geometry
  domains : Domain → Option AccountId
  definitions : AssetDefId → Option Details
  definitionDomains : AssetDefId → Option Domain
  byDomain : Domain → AssetDefId → Bool
  byOwner : AccountId → AssetDefId → Bool
  incarnations : AssetDefId → Option Nat
  homes : AssetDefId → Option (Nat × Nat)
  counts : AssetDefId → Option Nat
  assets : AssetDefId → List AssetKey
  holders : AssetDefId → List AccountId
  nonzeroHolders : AssetDefId → List AccountId
  aliases : Alias → Option AssetDefId
  bindings : AssetDefId → Option Binding
  beforePresent : AssetDefId → Bool
  beforeIncarnation : AssetDefId → Option Nat
  network : Nat
  txCallHash : Option Nat
  fragments : Nat
  ordinal : Nat
  /-- Domain, execution identity and incarnation canonical encodings and hashes. -/
  parseDomain : String → String → Option Domain
  directHash : Nat → Nat → Nat → Nat
  incarnationHash : Nat → AssetDefId → Nat → Nat → Nat → Nat

def validIncarnation (n : Nat) : Bool := n > 1 && n % 2 == 1

def u64Max : Nat := 2^64 - 1

def incarnation (s : State) (i : Input) : Nat :=
  let header := s.geometry.nowHeader
  let execution := s.txCallHash.getD
    (s.directHash header (min u64Max s.fragments) (s.geometry.index.getD u64Max))
  s.incarnationHash s.network i.id header execution s.ordinal

def white (c : Char) : Bool :=
  let n := c.toNat
  (9 ≤ n && n ≤ 13) || [32, 133, 160, 5760, 8232, 8233, 8239, 8287, 12288].contains n ||
  (8192 ≤ n && n ≤ 8202)

def control (c : Char) : Bool := c.toNat < 32 || (127 ≤ c.toNat && c.toNat ≤ 159)

def trim (x : String) : String :=
  String.ofList (((x.toList.dropWhile white).reverse.dropWhile white).reverse)

/-- The native registration handler wraps field validation diagnostics in InvariantViolation. -/
def human (i : Input) : Guards :=
  [(!(trim i.name).isEmpty, .policy), ((trim i.name).utf8ByteSize ≤ 128, .policy),
   (!(i.name.contains '#' || i.name.contains '@'), .policy), (!i.name.toList.any control, .policy)] ++
  (i.description.elim [] fun x => [(!(trim x).isEmpty, .policy), (x.utf8ByteSize ≤ 2048, .policy),
    (!x.toList.any control, .policy)]) ++
  [(i.alias.all (fun x => x.name.toLower == i.name.toLower), .policy)]

def checked (x : Except Err α) : Guards :=
  match x with | .error e => [(false, e)] | .ok _ => []

def value (x : Except Err α) (fallback : α) : α :=
  match x with | .error _ => fallback | .ok a => a

def home (w : World State) (i : Input) : Except Err (Option Nat) := do
  if let some (inc, id) := w.fam.homes i.id then
    ensureE (id != 0 && validIncarnation inc) .malformed
    ensureE ((w.ledger.spec i.id).isSome) .notFound
    ensureE (w.fam.incarnations i.id == some inc) .policy
    ensureE (((w.fam.definitions i.id).bind (fun x => x.object.domain)).isNone) .policy
    ensureE i.domain.isNone .policy
    return some id
  if let some domain := i.domain then byAlias w.fam.dir domain.2 else return some 0

def encodeString (x : String) : List Nat := x.length :: x.toList.map Char.toNat

def aliasArgs (x : Alias) : List Nat :=
  encodeString x.name ++ (x.domain.elim [0] fun d => 1 :: encodeString d) ++ encodeString x.space

def aliasPermission (xs : List Nat) : Perm := ⟨"CanManageAssetDefinitionAlias", xs⟩

def hasAliasPermission (w : World State) (a : AccountId) (xs : List Nat) : Bool :=
  let p := aliasPermission xs
  (w.ledger.account a && (w.authz.direct a).contains p) ||
    (w.authz.roles a).any fun r => (w.authz.rolePerms r).any (·.contains p)

def aliasGuards (w : World State) (a : AccountId) (i : Input) (h : Option Nat) : Guards :=
  match i.alias with
  | none => []
  | some alias =>
    let route := byAlias w.fam.dir alias.space
    let id := (value route none).getD 0
    let domain := alias.domain.bind (fun x => w.fam.parseDomain x alias.space)
    let domainGuards := if alias.domain.isNone then [] else
      [(domain.isSome, .malformed), ((domain.bind w.fam.domains).isSome, .notFound)]
    let exactScope := 0 :: i.id.id :: id :: aliasArgs alias
    let scopeArgs :=  domain.elim [2,id] (fun (d, n) => 1 :: (encodeString d ++ encodeString n))
    checked route ++ [((value route none).isSome, .notFound),
      (h.all (fun homeId => id == homeId || (!restricted w.fam.geometry id &&
        !restricted w.fam.geometry homeId)), .policy)] ++ domainGuards ++
    (if w.fam.geometry.context.height == 1 then [] else
      checked route ++ [((value route none).isSome, .notFound),
       (alias.domain.isNone || domain.isSome, .malformed),
       (hasAliasPermission w a exactScope || hasAliasPermission w a scopeArgs, .policy)])

def directAuthority (w : World State) (a : AccountId) (i : Input) (id : Nat) : Guards :=
  let who := owner w.fam.dir id
  [(id != 0, .policy), (i.domain.isNone, .policy), (id != 0, .policy)] ++ checked who ++
  [(value who none == some a, .unauthorized),
   (w.fam.geometry.txRoute == some id && w.fam.geometry.worldRoute == some id, .policy)] ++
   homeGuards w.fam.geometry w.fam.dir.spaces i.partitioned id

def genericAuthority (w : World State) (a : AccountId) (i : Input) : Guards :=
  if w.fam.geometry.context.genesis && (w.fam.domains ("genesis","universal")).isSome then [] else
  [(i.domain.isSome, .unauthorized), ((i.domain.bind w.fam.domains).isSome, .notFound),
   (i.domain.bind w.fam.domains == some a, .unauthorized)]

def namespaceGuards (w : World State) (a : AccountId) (i : Input) : Guards :=
  let h := home w i
  [(i.domain.isSome || !i.partitioned, .policy)] ++
  (i.domain.elim [] fun d => [((w.fam.domains d).isSome, .notFound),
    (w.fam.domains d == some a, .unauthorized)]) ++
  checked h ++ [((value h none).isSome, .notFound)] ++
  homeGuards w.fam.geometry w.fam.dir.spaces i.partitioned ((value h none).getD 0) ++
  [((w.fam.geometry.txRoute.orElse fun _ => w.fam.geometry.worldRoute).all
    (fun x => value h none == some x), .policy)]

/-- Separate Initial admission and the handler's direct registration check both consult the same
immutable read set before writes. The boxed variant also validates its immutable declared domain. -/
def before (w : World State) (a : AccountId) (i : Input) (id : Option Nat) : Guards :=
  let selected := id.elim (home w i) (fun n => .ok (some n))
  let noConflict := i.alias.all (fun alias => (w.fam.aliases alias).all (· == i.id))
  (id.elim (genericAuthority w a i) (fun n => directAuthority w a i n ++ directAuthority w a i n)) ++
  i.metadata.map (fun (_, v) => (w.fam.geometry.context.fits v, .policy)) ++ human i ++
  checked selected ++ aliasGuards w a i (value selected none) ++
  (if id.isNone then namespaceGuards w a i else []) ++
  [((w.ledger.spec i.id).isNone, .alreadyExists), (noConflict, .policy),
   (w.fam.ordinal < u64Max, .arithmetic)]

def storageGuards (s : State) (i : Input) : Guards :=
  [((s.incarnations i.id).isNone && (s.counts i.id).isNone && (s.assets i.id).isEmpty &&
    (s.holders i.id).isEmpty && (s.nonzeroHolders i.id).isEmpty && (s.homes i.id).isNone, .policy)]

def registerTables (s : State) (a : AccountId) (i : Input) (inc : Nat) : State :=
  let row : Details := ⟨{i with alias := none}, a, "TransparentOnly", [], none⟩
  {s with definitions := put s.definitions i.id (some row),
          definitionDomains := put s.definitionDomains i.id i.domain,
          byDomain := i.domain.elim s.byDomain (fun d => put s.byDomain d (put (s.byDomain d) i.id true)),
          byOwner := put s.byOwner a (put (s.byOwner a) i.id true),
          incarnations := put s.incarnations i.id (some inc)}

def homeInstall (s : State) (i : Input) (id inc : Nat) : Guards :=
  [((s.definitions i.id).isSome, .notFound),
   (!(s.beforePresent i.id && s.beforeIncarnation i.id == some inc), .policy),
   (i.domain.isNone && id != 0, .policy),
   (s.incarnations i.id == some inc, .policy), ((s.homes i.id).isNone, .alreadyExists),
   (id != 0 && validIncarnation inc, .malformed)]

def install (s : State) (i : Input) (id : Option Nat) (inc : Nat) : State :=
  {s with homes := id.elim s.homes fun n => put s.homes i.id (some (inc, n))}

def bindAlias (s : State) (i : Input) : State :=
  match i.alias with
  | none => s
  | some alias =>
    let cleared := match s.bindings i.id with
      | some old => if old.alias != alias then put s.aliases old.alias none else s.aliases
      | none => s.aliases
    {s with aliases := put cleared alias (some i.id),
            bindings := put s.bindings i.id (some ⟨alias, none, none, s.dir.now⟩)}

def base (w : World State) (a : AccountId) (i : Input) :=
  registerTables {w.fam with ordinal := w.fam.ordinal + 1} a i (incarnation w.fam i)

def bindGuards (s : State) (i : Input) : Guards :=
  i.alias.elim [] (fun alias => [((s.aliases alias).all (· == i.id), .policy)])

def createLedger (d : AssetDefId) (s : NumericSpec) : Prog State Unit := ledger (.define d s)

def register (a : AccountId) (i : Input) (id : Option Nat) : Prog State Unit := do
  let w ← view
  checks (before w a i id)
  let next := {w.fam with ordinal := w.fam.ordinal + 1}
  setFam next
  checks (storageGuards next i)
  createLedger i.id i.spec
  let s := base w a i
  setFam s
  let inc := incarnation w.fam i
  checks (id.elim [] fun n => homeInstall s i n inc)
  let installed := install s i id inc
  setFam installed
  checks (bindGuards installed i)
  setFam (bindAlias installed i)

def accepted (w : World State) (a : AccountId) (i : Input) (id : Option Nat) : Prop :=
  let next := {w.fam with ordinal := w.fam.ordinal + 1}
  let s := base w a i
  let inc := incarnation w.fam i
  (∀ p ∈ before w a i id, p.1 = true) ∧
  (∀ p ∈ storageGuards next i, p.1 = true) ∧ (w.ledger.spec i.id).isNone = true ∧
  (∀ p ∈ id.elim [] (fun n => homeInstall s i n inc), p.1 = true) ∧
  (∀ p ∈ bindGuards (install s i id inc) i, p.1 = true)

def after (w : World State) (a : AccountId) (i : Input) (id : Option Nat) : World State :=
  {w with ledger := {w.ledger with spec := put w.ledger.spec i.id (some i.spec)},
          fam := bindAlias (install (base w a i) i id (incarnation w.fam i)) i}

theorem define_ok (d : AssetDefId) (s : NumericSpec) (w m : World State) {u : Unit} :
    (createLedger d s).run w = .ok (u,m) ↔
      (w.ledger.spec d).isNone = true ∧
      m = {w with ledger := {w.ledger with spec := put w.ledger.spec d (some s)}} := by
  unfold createLedger
  cases u
  cases h : w.ledger.spec d <;> simp only [run_ledger, LedgerEvent.apply, h,
    Option.isSome_none, Option.isSome_some, Option.isNone_none, Option.isNone_some,
    Bool.false_eq_true, if_false, if_true, Except.ok.injEq, Prod.mk.injEq, true_and,
    false_and]
  · exact eq_comm
  · simp

theorem register_ok (w w' : World State) (a : AccountId) (i : Input) (id : Option Nat) :
    (register a i id).run w = .ok ((), w') ↔ accepted w a i id ∧ w' = after w a i id := by
  isi_ok [register, accepted, after, checks_ok, define_ok]

def effect : Effects := {fam := true, registers := true}

theorem register_within (a : AccountId) (i : Input) (id : Option Nat) :
    (register a i id).Within effect := by unfold register createLedger; effects [checks_within]

def ordinary (a : AccountId) (i : Input) := register a i none
def direct (a : AccountId) (i : Input) (id : Nat) := register a i (some id)

theorem ordinary_ok (w w' : World State) (a : AccountId) (i : Input) :
    (ordinary a i).run w = .ok ((),w') ↔ accepted w a i none ∧ w' = after w a i none :=
  register_ok .. 

theorem direct_ok (w w' : World State) (a : AccountId) (i : Input) (id : Nat) :
    (direct a i id).run w = .ok ((),w') ↔ accepted w a i (some id) ∧ w' = after w a i (some id) :=
  register_ok ..

theorem ordinary_within (a : AccountId) (i : Input) : (ordinary a i).Within effect :=
  register_within a i none

theorem direct_within (a : AccountId) (i : Input) (id : Nat) : (direct a i id).Within effect :=
  register_within a i (some id)

theorem ordinary_authority {a : AccountId} {i : Input} {w w' : World State}
    (h : (ordinary a i).run w = .ok ((),w')) :
    (w.fam.geometry.context.genesis && (w.fam.domains ("genesis","universal")).isSome) = true ∨
    i.domain.bind w.fam.domains = some a := by
  have gs := ((ordinary_ok ..).1 h).1.1
  by_cases ex : (w.fam.geometry.context.genesis && (w.fam.domains ("genesis","universal")).isSome) = true
  · exact Or.inl ex
  right
  have := gs (i.domain.bind w.fam.domains == some a, .unauthorized) (by simp [before, genericAuthority, ex])
  simpa using this

theorem direct_authority {a : AccountId} {i : Input} {id : Nat} {w w' : World State}
    (h : (direct a i id).run w = .ok ((),w')) :
    owner w.fam.dir id = .ok (some a) ∧
    w.fam.geometry.txRoute = some id ∧ w.fam.geometry.worldRoute = some id := by
  have gs := ((direct_ok ..).1 h).1.1
  have own := gs (value (owner w.fam.dir id) none == some a, .unauthorized)
    (by simp [before, directAuthority])
  have routed := gs (w.fam.geometry.txRoute == some id && w.fam.geometry.worldRoute == some id, .policy)
    (by simp [before, directAuthority])
  refine ⟨?_, by simpa using routed⟩
  cases e : owner w.fam.dir id <;> simp_all [value]

theorem ordinary_conserves {a i} {w w' : World State} (h : (ordinary a i).run w = .ok ((),w')) :
    w'.ledger.bal = w.ledger.bal ∧ w'.ledger.supply = w.ledger.supply :=
  (ordinary_within ..).ledger_eq rfl rfl rfl rfl h

theorem ordinary_installs {a i} {w w' : World State} (h : (ordinary a i).run w = .ok ((),w')) :
    w.ledger.spec i.id = none ∧ w'.ledger.spec i.id = some i.spec := by
  obtain ⟨guards, rfl⟩ := (ordinary_ok ..).1 h
  exact ⟨by simpa using guards.2.2.1, by simp [after, put]⟩

theorem direct_installs {a i id} {w w' : World State} (h : (direct a i id).run w = .ok ((),w')) :
    w.ledger.spec i.id = none ∧ w'.ledger.spec i.id = some i.spec ∧
    w'.fam.homes i.id = some (incarnation w.fam i, id) := by
  obtain ⟨guards, rfl⟩ := (direct_ok ..).1 h
  refine ⟨by simpa using guards.2.2.1, by simp [after, put], ?_⟩
  change (bindAlias _ i).homes i.id = _
  unfold bindAlias
  split <;> simp [install, put]

theorem direct_conserves {a i id} {w w' : World State} (h : (direct a i id).run w = .ok ((),w')) :
    w'.ledger.bal = w.ledger.bal ∧ w'.ledger.supply = w.ledger.supply :=
  (direct_within ..).ledger_eq rfl rfl rfl rfl h

inductive Step : World State → World State → Prop
  | register (a i id) (h : (register a i id).run w = .ok ((), v)) : Step w v

theorem reachable_monetary_frame {w v : World State} (steps : Reach Step w v) :
    v.ledger.bal = w.ledger.bal ∧ v.ledger.supply = w.ledger.supply := by
  induction steps with
  | refl => exact ⟨rfl,rfl⟩
  | next _ step ih =>
    cases step with
    | register a i id h =>
      obtain ⟨hb,hs⟩ := (register_within a i id).ledger_eq rfl rfl rfl rfl h
      exact ⟨hb.trans ih.1, hs.trans ih.2⟩

isi "iroha.register" / "AssetDefinition" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/domain/asset_alias_scope.rs::impl Execute for Register<AssetDefinition> {",
    "crates/iroha_core/src/smartcontracts/isi/domain/asset_alias_scope.rs::fn ensure_asset_definition_domain_context(",
    "crates/iroha_core/src/smartcontracts/isi/domain/asset_alias_scope.rs::fn ensure_asset_definition_registered_on_authoritative_route(",
    "crates/iroha_core/src/smartcontracts/isi/domain/asset_alias_scope.rs::fn asset_definition_home_dataspace(",
    "crates/iroha_core/src/executor.rs::pub(crate) fn ensure_asset_definition_registration_allowed(",
    "crates/iroha_core/src/state/direct_homes.rs::pub fn direct_home_dataspace(",
    "crates/iroha_core/src/smartcontracts/isi/domain/asset_alias_scope.rs::fn register_asset_definition(",
    "crates/iroha_core/src/smartcontracts/isi/domain/asset_alias_scope.rs::fn ensure_asset_definition_human_fields(",
    "crates/iroha_core/src/smartcontracts/isi/domain/asset_alias_scope.rs::fn validate_alias_for_asset_definition(",
    "crates/iroha_core/src/smartcontracts/isi/domain/asset_alias_scope.rs::fn validate_asset_definition_alias_route(",
    "crates/iroha_core/src/smartcontracts/isi/domain/asset_alias_scope.rs::fn dataspace_id_for_alias_segment(",
    "crates/iroha_core/src/smartcontracts/isi/domain/asset_alias_scope.rs::fn ensure_alias_namespace_matches_home(",
    "crates/iroha_core/src/smartcontracts/isi/domain/asset_alias_scope.rs::fn ensure_authority_can_manage_asset_definition_alias(",
    "crates/iroha_core/src/smartcontracts/isi/domain/asset_alias_scope.rs::fn ensure_home_admissible(",
    "crates/iroha_data_model/src/asset/definition.rs::pub fn validate_asset_name(",
    "crates/iroha_data_model/src/asset/definition.rs::pub fn validate_asset_description(",
    "crates/iroha_data_model/src/asset/definition.rs::pub fn validate_asset_alias_against_names<",
    "crates/iroha_core/src/alias/mod.rs::pub fn authority_can_manage_asset_definition_alias(",
    "crates/iroha_core/src/alias/mod.rs::fn authority_has_permission(",
    "crates/iroha_core/src/state.rs::pub(crate) fn next_lifecycle_transition_seed(",
    "crates/iroha_core/src/state.rs::pub(crate) fn direct_execution_identity(",
    "crates/iroha_core/src/state.rs::fn register_empty_asset_definition_entry(",
    "crates/iroha_core/src/state.rs::fn update_inserted_asset_definition_indexes(",
    "crates/iroha_core/src/state.rs::pub(crate) fn track_asset_definition_domain(",
    "crates/iroha_core/src/state.rs::pub fn bind_asset_definition_alias(",
    "crates/iroha_core/src/state/fastpq_quantity_capture.rs::pub(crate) fn register_quantity_definition(",
    "crates/iroha_core/src/state/fastpq_quantity_storage.rs::pub(super) fn register_empty_definition(",
    "crates/iroha_core/src/sns.rs::pub fn resolve_active_dataspace_id_by_alias(",
    "crates/iroha_core/src/sns.rs::fn resolve_active_dataspace_by_id(",
    "crates/iroha_core/src/sns.rs::fn active_dataspace_record_id(",
    "crates/iroha_core/src/sns.rs::pub fn effective_status(",
    "crates/iroha_core/src/sns.rs::fn decode_record_for_selector(",
    "crates/iroha_core/src/executor/root_scope.rs::pub fn execution_root_scope(",
    "crates/iroha_core/src/sumeragi/lanes/routing.rs::pub fn read_routing_root_scope(",
    "crates/iroha_core/src/sumeragi/lanes/routing.rs::pub(crate) fn read_committed_root_scope(",
    "crates/iroha_core/src/state/network_policy_routes.rs::pub(crate) fn for_transaction(",
    "crates/iroha_config/src/parameters/actual.rs::pub fn validate_private_root_geometry(",
    "crates/iroha_config/src/parameters/actual.rs::pub fn matches_metadata(",
    "crates/iroha_config/src/parameters/actual.rs::pub fn matches_catalog(&self, catalog: &LaneCatalog)",
    "crates/iroha_sumeragi/src/availability.rs::pub fn validate(&self) -> Result<(), LayoutError>",
    "crates/iroha_core/src/read_scope.rs::pub fn dataspace_is_restricted(",
    "crates/iroha_core/src/smartcontracts/limits.rs::pub fn enforce_metadata_value_sizes(",
    "crates/iroha_core/src/smartcontracts/limits.rs::pub fn enforce_json_size(",
    "crates/iroha_data_model/src/nexus/axt.rs::impl AxtAssetIncarnationV1 {"]
  model := ordinary
  characterization := [ordinary_ok]
  effects := [ordinary_within]
  authority := [ordinary_authority]
  conservation := [ordinary_conserves]
  invariant := [ordinary_installs]

isi "iroha.asset_definition.dataspace.register.v1" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/domain/asset_alias_scope.rs::impl Execute for iroha_data_model::isi::RegisterDataspaceAssetDefinition {",
    "crates/iroha_core/src/smartcontracts/isi/domain/asset_alias_scope.rs::pub(crate) fn ensure_dataspace_asset_definition_registration_allowed(",
    "crates/iroha_core/src/state/direct_homes.rs::pub(crate) fn register_direct_asset_definition_home(",
    "crates/iroha_data_model/src/isi/register_dataspace_asset_definition.rs::pub fn validate(&self)",
    "crates/iroha_core/src/sns.rs::pub fn active_dataspace_owner_by_id(",
    "crates/iroha_core/src/sns.rs::pub fn active_dataspace_owner_and_generation_by_alias(",
    "crates/iroha_core/src/smartcontracts/isi/domain/asset_alias_scope.rs::fn register_asset_definition(",
    "crates/iroha_core/src/smartcontracts/isi/domain/asset_alias_scope.rs::fn ensure_asset_definition_human_fields(",
    "crates/iroha_core/src/smartcontracts/isi/domain/asset_alias_scope.rs::fn validate_alias_for_asset_definition(",
    "crates/iroha_core/src/smartcontracts/isi/domain/asset_alias_scope.rs::fn validate_asset_definition_alias_route(",
    "crates/iroha_core/src/smartcontracts/isi/domain/asset_alias_scope.rs::fn dataspace_id_for_alias_segment(",
    "crates/iroha_core/src/smartcontracts/isi/domain/asset_alias_scope.rs::fn ensure_alias_namespace_matches_home(",
    "crates/iroha_core/src/smartcontracts/isi/domain/asset_alias_scope.rs::fn ensure_authority_can_manage_asset_definition_alias(",
    "crates/iroha_core/src/smartcontracts/isi/domain/asset_alias_scope.rs::fn ensure_home_admissible(",
    "crates/iroha_data_model/src/asset/definition.rs::pub fn validate_asset_name(",
    "crates/iroha_data_model/src/asset/definition.rs::pub fn validate_asset_description(",
    "crates/iroha_data_model/src/asset/definition.rs::pub fn validate_asset_alias_against_names<",
    "crates/iroha_core/src/alias/mod.rs::pub fn authority_can_manage_asset_definition_alias(",
    "crates/iroha_core/src/alias/mod.rs::fn authority_has_permission(",
    "crates/iroha_core/src/state.rs::pub(crate) fn next_lifecycle_transition_seed(",
    "crates/iroha_core/src/state.rs::pub(crate) fn direct_execution_identity(",
    "crates/iroha_core/src/state.rs::fn register_empty_asset_definition_entry(",
    "crates/iroha_core/src/state.rs::fn update_inserted_asset_definition_indexes(",
    "crates/iroha_core/src/state.rs::pub(crate) fn track_asset_definition_domain(",
    "crates/iroha_core/src/state.rs::pub fn bind_asset_definition_alias(",
    "crates/iroha_core/src/state/fastpq_quantity_capture.rs::pub(crate) fn register_quantity_definition(",
    "crates/iroha_core/src/state/fastpq_quantity_storage.rs::pub(super) fn register_empty_definition(",
    "crates/iroha_core/src/sns.rs::pub fn resolve_active_dataspace_id_by_alias(",
    "crates/iroha_core/src/sns.rs::fn resolve_active_dataspace_by_id(",
    "crates/iroha_core/src/sns.rs::fn active_dataspace_record_id(",
    "crates/iroha_core/src/sns.rs::pub fn effective_status(",
    "crates/iroha_core/src/sns.rs::fn decode_record_for_selector(",
    "crates/iroha_core/src/executor/root_scope.rs::pub fn execution_root_scope(",
    "crates/iroha_core/src/sumeragi/lanes/routing.rs::pub fn read_routing_root_scope(",
    "crates/iroha_core/src/sumeragi/lanes/routing.rs::pub(crate) fn read_committed_root_scope(",
    "crates/iroha_core/src/state/network_policy_routes.rs::pub(crate) fn for_transaction(",
    "crates/iroha_config/src/parameters/actual.rs::pub fn validate_private_root_geometry(",
    "crates/iroha_config/src/parameters/actual.rs::pub fn matches_metadata(",
    "crates/iroha_config/src/parameters/actual.rs::pub fn matches_catalog(&self, catalog: &LaneCatalog)",
    "crates/iroha_sumeragi/src/availability.rs::pub fn validate(&self) -> Result<(), LayoutError>",
    "crates/iroha_core/src/read_scope.rs::pub fn dataspace_is_restricted(",
    "crates/iroha_core/src/smartcontracts/limits.rs::pub fn enforce_metadata_value_sizes(",
    "crates/iroha_core/src/smartcontracts/limits.rs::pub fn enforce_json_size(",
    "crates/iroha_data_model/src/nexus/axt.rs::impl AxtAssetIncarnationV1 {"]
  model := direct
  characterization := [direct_ok]
  effects := [direct_within]
  authority := [direct_authority]
  conservation := [direct_conserves]
  invariant := [direct_installs]

end Iroha.Isi.Registry.LifecycleDefinition
