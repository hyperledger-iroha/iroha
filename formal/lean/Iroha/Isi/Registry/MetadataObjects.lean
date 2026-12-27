import Iroha.Isi.Registry.MetadataCommon

/-! Domain and definition metadata on the Initial executor. Metadata change events are
consensus-visible output. They are omitted here, as are logging and metrics. -/

namespace Iroha.Isi.Registry.Metadata.Objects

inductive Target where
  | domain (id : Nat)
  | definition (id : AssetDefId)
  deriving DecidableEq

structure State where
  ctx : Context
  domainOwner : Nat → Option AccountId
  definitionOwner : AssetDefId → AccountId
  metadata : Target → Fields
  /-- Typed canonical decode of the allowlist JSON (sets represented by duplicate-free lists). -/
  decodeAllowlist : String → Option {xs : List AccountId // xs.Nodup}

def owner (w : World State) : Target → Option AccountId
  | .domain d => w.fam.domainOwner d
  | .definition d => (w.ledger.spec d).map (fun _ => w.fam.definitionOwner d)

def token : Target → Perm
  | .domain d => ⟨"CanModifyDomainMetadata", [d]⟩
  | .definition d => ⟨"CanModifyAssetDefinitionMetadata", [d.id]⟩

def reserved (k : String) : Bool :=
  k.startsWith "kaigi__" || k.startsWith "kaigi_relay__" || k.startsWith "kaigi_relay_lease__" || k.startsWith "kaigi_relay_feedback__"

def issuerKey := "iroha:asset_issuer_usage_policy_v1"

def permission (w : World State) (t : Target) (a : AccountId) : Guards :=
  ownerOrToken w.fam.ctx.genesis (owner w t) a (token t) w

def prefixGuards (t : Target) (k : String) : Guards :=
  match t with
  | .domain _ => [(!reserved k, .unauthorized)]
  | .definition _ => []

def nativeGuards (w : World State) (t : Target) (a : AccountId) (k : String)
    (v : Option String) : Guards :=
  match t with
  | .domain _ =>
    [(!reserved k, .policy)] ++
    (match v with
    | some val =>
      if k = "kaigi_relay_allowlist" then
        [(decide (val.utf8ByteSize ≤ 1048576), .policy),
         ((w.fam.decodeAllowlist val).isSome, .malformed),
         ((w.fam.decodeAllowlist val).any (fun xs => xs.val.length ≤ 500), .policy)]
      else []
    | none => [])
  | .definition _ =>
    if k = issuerKey && !w.fam.ctx.genesis then
      [((owner w t).isSome, .notFound), (owner w t == some a, .policy)]
    else []

def guards (w : World State) (t : Target) (a : AccountId) (k : String) (v : Option String) :
    Guards :=
  prefixGuards t k ++ permission w t a ++
    (match t with | .definition _ => permission w t a | _ => []) ++ nativeGuards w t a k v ++
    (match v with | some x => [(w.fam.ctx.fits x, .policy)] | none => []) ++
    [((owner w t).isSome, .notFound)] ++
    (match v with | none => [((w.fam.metadata t k).isSome, .notFound)] | some _ => [])

def after (s : State) (t : Target) (k : String) (v : Option String) : State :=
  {s with metadata := put s.metadata t (put (s.metadata t) k v)}

def exec (t : Target) (a : AccountId) (k : String) (v : Option String) : Prog State Unit :=
  update (fun w => guards w t a k v) (fun w => after w.fam t k v)

theorem ok_iff (t a k v) (w w' : World State) :
    (exec t a k v).run w = .ok ((), w') ↔
      (∀ g ∈ guards w t a k v, g.1 = true) ∧ w' = {w with fam := after w.fam t k v} :=
  update_ok _ _ _ _

theorem within (t a k v) : (exec t a k v).Within Effects.tables := update_within _ _

def Authorized (w : World State) (t : Target) (a : AccountId) : Prop :=
  w.fam.ctx.genesis = true ∨ owner w t = some a ∨
    w.ledger.account a = true ∧ w.authz.holds a (token t) = true

theorem authority (t a k v) {w w' : World State} (h : (exec t a k v).run w = .ok ((), w')) :
    Authorized w t a := by
  have h₁ := ((ok_iff _ _ _ _ _ _).1 h).1
  apply ownerOrToken_authority
  intro g hg
  exact h₁ g (by simp only [guards, List.mem_append]; grind [permission])

theorem written (t a k v) {w w' : World State} (h : (exec t a k v).run w = .ok ((), w')) :
    w'.fam.metadata t k = v ∧ ∀ q j, q ≠ t ∨ j ≠ k → w'.fam.metadata q j = w.fam.metadata q j := by
  obtain ⟨_, rfl⟩ := (ok_iff _ _ _ _ _ _).1 h
  refine ⟨by simp [after, put], ?_⟩
  intro q j h
  by_cases ht : q = t
  · subst q; simp_all [after, put]
  · simp [after, put, ht]

theorem reserved_unchanged (t a k v) {w w' : World State}
    (h : (exec t a k v).run w = .ok ((), w')) (d : Nat) (j : String) (hj : reserved j = true) :
    w'.fam.metadata (.domain d) j = w.fam.metadata (.domain d) j := by
  apply (written _ _ _ _ h).2
  by_cases ht : Target.domain d = t
  · subst t
    apply Or.inr
    intro he
    subst k
    have g := ((ok_iff _ _ _ _ _ _).1 h).1 (!reserved j, .unauthorized)
    simp [guards, prefixGuards, hj] at g
  · exact Or.inl ht

inductive Step : World State → World State → Prop
  | write (t a k v) (h : (exec t a k v).run w = .ok ((), w')) : Step w w'

theorem reachable_reserved {w w' : World State} (h : Reach Step w w') (d j)
    (hj : reserved j = true) : w'.fam.metadata (.domain d) j = w.fam.metadata (.domain d) j := by
  induction h with
  | refl => rfl
  | next _ hs ih => cases hs with | write _ _ _ _ he => exact (reserved_unchanged _ _ _ _ he _ _ hj).trans ih

namespace SetDomain
def run (d : Nat) (a : AccountId) (k : String) (val : String) : Prog State Unit := exec (.domain d) a k (some val)
theorem characterization (d a k val) (w w' : World State) :
    (run d a k val).run w = .ok ((), w') ↔ (∀ g ∈ guards w (.domain d) a k (some val), g.1 = true) ∧
      w' = {w with fam := after w.fam (.domain d) k (some val)} := ok_iff _ _ _ _ _ _
theorem effect (d a k val) : (run d a k val).Within Effects.tables := within _ _ _ _
theorem authorized (d a k val) {w w' : World State} (h : (run d a k val).run w = .ok ((), w')) :
    Authorized w (.domain d) a := authority _ _ _ _ h
theorem exact_key (d a k val) {w w' : World State} (h : (run d a k val).run w = .ok ((), w')) :
    w'.fam.metadata (.domain d) k = (some val) ∧
    ∀ q j, q ≠ (.domain d) ∨ j ≠ k → w'.fam.metadata q j = w.fam.metadata q j :=
  written _ _ _ _ h
isi "iroha.set_key_value" / "Domain" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/domain/asset_alias_scope.rs::impl Execute for SetKeyValue<Domain>",
    "crates/iroha_core/src/executor_initial_permission_authority.rs::fn validate_initial_native_instruction_authority(",
    "crates/iroha_core/src/executor.rs::pub(crate) fn is_initial_genesis_context(",
    "crates/iroha_core/src/executor.rs::fn authority_has_permission(",
    "crates/iroha_core/src/executor.rs::fn authority_has_direct_permission(",
    "crates/iroha_core/src/executor_initial_permission_authority.rs::fn can_modify_domain_metadata_initial(",
    "crates/iroha_core/src/executor_initial_permission_authority.rs::fn authority_owns_domain(",
    "crates/iroha_core/src/smartcontracts/isi/kaigi.rs::pub(crate) fn is_reserved_kaigi_metadata_key(",
    "crates/iroha_core/src/smartcontracts/isi/kaigi.rs::pub(crate) fn validate_kaigi_relay_allowlist_metadata(",
    "crates/iroha_core/src/smartcontracts/isi/kaigi.rs::fn decode_kaigi_relay_allowlist(",
    "crates/iroha_core/src/smartcontracts/limits.rs::pub fn enforce_json_size("]
  model := run
  characterization := [characterization]
  effects := [effect]
  authority := [authorized]
  invariant := [exact_key]
end SetDomain

namespace RemoveDomain
def run (d : Nat) (a : AccountId) (k : String) : Prog State Unit := exec (.domain d) a k none
theorem characterization (d a k) (w w' : World State) :
    (run d a k).run w = .ok ((), w') ↔ (∀ g ∈ guards w (.domain d) a k none, g.1 = true) ∧
      w' = {w with fam := after w.fam (.domain d) k none} := ok_iff _ _ _ _ _ _
theorem effect (d a k) : (run d a k).Within Effects.tables := within _ _ _ _
theorem authorized (d a k) {w w' : World State} (h : (run d a k).run w = .ok ((), w')) :
    Authorized w (.domain d) a := authority _ _ _ _ h
theorem exact_key (d a k) {w w' : World State} (h : (run d a k).run w = .ok ((), w')) :
    w'.fam.metadata (.domain d) k = none ∧
    ∀ q j, q ≠ (.domain d) ∨ j ≠ k → w'.fam.metadata q j = w.fam.metadata q j :=
  written _ _ _ _ h
isi "iroha.remove_key_value" / "Domain" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/domain/asset_alias_scope.rs::impl Execute for RemoveKeyValue<Domain>",
    "crates/iroha_core/src/executor_initial_permission_authority.rs::fn validate_initial_native_instruction_authority(",
    "crates/iroha_core/src/executor.rs::pub(crate) fn is_initial_genesis_context(",
    "crates/iroha_core/src/executor.rs::fn authority_has_permission(",
    "crates/iroha_core/src/executor.rs::fn authority_has_direct_permission(",
    "crates/iroha_core/src/executor_initial_permission_authority.rs::fn can_modify_domain_metadata_initial(",
    "crates/iroha_core/src/executor_initial_permission_authority.rs::fn authority_owns_domain(",
    "crates/iroha_core/src/smartcontracts/isi/kaigi.rs::pub(crate) fn is_reserved_kaigi_metadata_key("]
  model := run
  characterization := [characterization]
  effects := [effect]
  authority := [authorized]
  invariant := [exact_key]
end RemoveDomain

namespace SetAssetDefinition
def run (d : AssetDefId) (a : AccountId) (k : String) (val : String) : Prog State Unit := exec (.definition d) a k (some val)
theorem characterization (d a k val) (w w' : World State) :
    (run d a k val).run w = .ok ((), w') ↔ (∀ g ∈ guards w (.definition d) a k (some val), g.1 = true) ∧
      w' = {w with fam := after w.fam (.definition d) k (some val)} := ok_iff _ _ _ _ _ _
theorem effect (d a k val) : (run d a k val).Within Effects.tables := within _ _ _ _
theorem authorized (d a k val) {w w' : World State} (h : (run d a k val).run w = .ok ((), w')) :
    Authorized w (.definition d) a := authority _ _ _ _ h
theorem exact_key (d a k val) {w w' : World State} (h : (run d a k val).run w = .ok ((), w')) :
    w'.fam.metadata (.definition d) k = (some val) ∧
    ∀ q j, q ≠ (.definition d) ∨ j ≠ k → w'.fam.metadata q j = w.fam.metadata q j :=
  written _ _ _ _ h
isi "iroha.set_key_value" / "AssetDefinition" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/domain/asset_alias_scope.rs::impl Execute for SetKeyValue<AssetDefinition>",
    "crates/iroha_core/src/executor_initial_permission_authority.rs::fn validate_initial_native_instruction_authority(",
    "crates/iroha_core/src/executor.rs::pub(crate) fn is_initial_genesis_context(",
    "crates/iroha_core/src/executor.rs::fn authority_has_permission(",
    "crates/iroha_core/src/executor.rs::fn authority_has_direct_permission(",
    "crates/iroha_core/src/executor_initial_permission_authority.rs::fn can_modify_asset_definition_metadata(",
    "crates/iroha_core/src/executor_initial_permission_authority.rs::fn authority_owns_asset_definition(",
    "crates/iroha_core/src/executor.rs::fn execute_initial_instruction(",
    "crates/iroha_core/src/state/fastpq_quantity_capture.rs::pub(crate) fn asset_definition_metadata_mut(",
    "crates/iroha_core/src/smartcontracts/limits.rs::pub fn enforce_json_size("]
  model := run
  characterization := [characterization]
  effects := [effect]
  authority := [authorized]
  invariant := [exact_key]
end SetAssetDefinition

namespace RemoveAssetDefinition
def run (d : AssetDefId) (a : AccountId) (k : String) : Prog State Unit := exec (.definition d) a k none
theorem characterization (d a k) (w w' : World State) :
    (run d a k).run w = .ok ((), w') ↔ (∀ g ∈ guards w (.definition d) a k none, g.1 = true) ∧
      w' = {w with fam := after w.fam (.definition d) k none} := ok_iff _ _ _ _ _ _
theorem effect (d a k) : (run d a k).Within Effects.tables := within _ _ _ _
theorem authorized (d a k) {w w' : World State} (h : (run d a k).run w = .ok ((), w')) :
    Authorized w (.definition d) a := authority _ _ _ _ h
theorem exact_key (d a k) {w w' : World State} (h : (run d a k).run w = .ok ((), w')) :
    w'.fam.metadata (.definition d) k = none ∧
    ∀ q j, q ≠ (.definition d) ∨ j ≠ k → w'.fam.metadata q j = w.fam.metadata q j :=
  written _ _ _ _ h
isi "iroha.remove_key_value" / "AssetDefinition" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/domain/asset_alias_scope.rs::impl Execute for RemoveKeyValue<AssetDefinition>",
    "crates/iroha_core/src/executor_initial_permission_authority.rs::fn validate_initial_native_instruction_authority(",
    "crates/iroha_core/src/executor.rs::pub(crate) fn is_initial_genesis_context(",
    "crates/iroha_core/src/executor.rs::fn authority_has_permission(",
    "crates/iroha_core/src/executor.rs::fn authority_has_direct_permission(",
    "crates/iroha_core/src/executor_initial_permission_authority.rs::fn can_modify_asset_definition_metadata(",
    "crates/iroha_core/src/executor_initial_permission_authority.rs::fn authority_owns_asset_definition(",
    "crates/iroha_core/src/executor.rs::fn execute_initial_instruction(",
    "crates/iroha_core/src/state/fastpq_quantity_capture.rs::pub(crate) fn asset_definition_metadata_mut("]
  model := run
  characterization := [characterization]
  effects := [effect]
  authority := [authorized]
  invariant := [exact_key]
end RemoveAssetDefinition

end Iroha.Isi.Registry.Metadata.Objects
