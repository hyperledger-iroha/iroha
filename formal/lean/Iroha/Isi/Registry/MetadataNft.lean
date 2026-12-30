import Iroha.Isi.Registry.MetadataCommon

/-! NFT registry and metadata. The membership indexes are keyed by exact (owner, NFT) and
(domain, NFT) pairs. Created, deleted and metadata-changed events are consensus-visible output.
They and metrics are omitted. -/
namespace Iroha.Isi.Registry.Metadata.Nft

structure Id where
  domain : Nat
  name : Nat
  deriving DecidableEq

def token (n : String) (i : Id) : Perm := ⟨n, [i.domain, i.name]⟩

structure Row where
  owner : AccountId
  content : Fields

structure Summary where
  hydrated : Bool
  registerAuthorities : List AccountId
  executeIds : List Nat

def Summary.cleared : Summary := ⟨false, [], []⟩

structure State where
  ctx : Context
  domains : Nat → Option AccountId
  rows : Id → Option Row
  byOwner : AccountId × Id → Bool
  byDomain : Nat × Id → Bool
  custodyByNft : Id → Option AccountId
  custodyRecords : AccountId → Bool
  roleEpochs : RoleId → Perm → Option UInt64
  directEntry : AccountId → Bool
  cache : AccountId → Option Summary
  /-- Original JSON payload decoded as a single NFT field; carries no grant decision. -/
  decodeNftPayload : Perm → Option Id

/-- The canonical representation of the three NFT-scoped typed tokens has a known
decoded payload. Other wire payloads use the canonical decoding projection. -/
def decodedNft (s : State) (p : Perm) : Option Id :=
  match p.scope with
  | [d, name] =>
    if ["CanUnregisterNft", "CanTransferNft", "CanModifyNftMetadata"].contains p.name then
      some ⟨d, name⟩ else s.decodeNftPayload p
  | _ => s.decodeNftPayload p

/-- After exact-token admission the Initial executor also checks the raw payload. -/
def rawHolds (w : World State) (a : AccountId) (i : Id) : Bool :=
  let payloadMatches := fun p => decodedNft w.fam p == some i
  (w.authz.direct a).any payloadMatches ||
    (w.authz.roles a).any (fun r => ((w.authz.rolePerms r).getD []).any payloadMatches)

def auth (w : World State) (a : AccountId) (i : Id) (p : Perm) (skip : Bool) : Guards :=
  ownerOrToken skip (w.fam.domains i.domain) a p w

def rawAuth (w : World State) (a : AccountId) (i : Id) : Guards :=
  if w.fam.ctx.genesis then [] else
    [((w.fam.domains i.domain).isSome, .notFound)] ++
    (if w.fam.domains i.domain == some a then [] else
      [(w.ledger.account a, .notFound), (rawHolds w a i, .unauthorized)])

def writeContent (s : State) (i : Id) (k : String) (v : Option String) : State :=
  {s with rows := put s.rows i ((s.rows i).map fun r => {r with content := put r.content k v})}

def field (s : State) (i : Id) (k : String) : Option String := (s.rows i).bind (·.content k)

def metaGuards (w : World State) (a : AccountId) (i : Id) (k : String) (v : Option String) :
    Guards :=
  auth w a i (token "CanModifyNftMetadata" i) w.fam.ctx.genesis ++ rawAuth w a i ++
    [((w.fam.custodyByNft i).isNone, .policy)] ++
    (match v with | some x => [(w.fam.ctx.fits x, .policy)] | none => []) ++
    [((w.fam.rows i).isSome, .notFound)] ++
    (match v with | none => [((field w.fam i k).isSome, .notFound)] | some _ => [])

def edit (a : AccountId) (i : Id) (k : String) (v : Option String) : Prog State Unit :=
  update (fun w => metaGuards w a i k v) (fun w => writeContent w.fam i k v)

theorem meta_ok (a i k v) (w w' : World State) :
    (edit a i k v).run w = .ok ((), w') ↔
    (∀ g ∈ metaGuards w a i k v, g.1 = true) ∧ w' = {w with fam := writeContent w.fam i k v} :=
  update_ok _ _ _ _

theorem meta_within (a i k v) : (edit a i k v).Within Effects.tables := update_within _ _

def Authorized (w : World State) (a : AccountId) (i : Id) (p : Perm) (skip : Bool) : Prop :=
  skip = true ∨ w.fam.domains i.domain = some a ∨ w.ledger.account a = true ∧ w.authz.holds a p = true

theorem meta_authority (a i k v) {w w' : World State}
    (h : (edit a i k v).run w = .ok ((), w')) :
    Authorized w a i (token "CanModifyNftMetadata" i) w.fam.ctx.genesis := by
  apply ownerOrToken_authority
  intro g hg
  exact ((meta_ok _ _ _ _ _ _).1 h).1 g (by simp only [metaGuards, List.mem_append]; grind [auth])

theorem meta_unreserved (a i k v) {w w' : World State}
    (h : (edit a i k v).run w = .ok ((), w')) : w.fam.custodyByNft i = none := by
  have hg := ((meta_ok _ _ _ _ _ _).1 h).1 ((w.fam.custodyByNft i).isNone, .policy)
    (by simp [metaGuards])
  simpa using hg

abbrev Entries := {xs : List (String × String) // (xs.map Prod.fst).Nodup}

def registerToken (i : Id) : Perm := ⟨"CanRegisterNft", [i.domain]⟩

def registerGuards (w : World State) (a : AccountId) (i : Id) (m : Entries) : Guards :=
  auth w a i (registerToken i) false ++
    m.val.map (fun kv => (w.fam.ctx.fits kv.2, Err.policy)) ++
    [((w.fam.custodyByNft i).isNone, .policy), (!w.fam.custodyRecords a, .policy),
     ((w.fam.rows i).isNone, .alreadyExists), ((w.fam.domains i.domain).isSome, .notFound)]

def insert (s : State) (a : AccountId) (i : Id) (m : Entries) : State :=
  {s with
   rows := put s.rows i (some ⟨a, fun k => List.lookup k m.val⟩)
   byOwner := put s.byOwner (a,i) true
   byDomain := put s.byDomain (i.domain,i) true}

def register (a : AccountId) (i : Id) (m : Entries) : Prog State Unit :=
  update (fun w => registerGuards w a i m) (fun w => insert w.fam a i m)

theorem register_ok (a i m) (w w' : World State) :
    (register a i m).run w = .ok ((), w') ↔ (∀ g ∈ registerGuards w a i m, g.1 = true) ∧
      w' = {w with fam := insert w.fam a i m} := update_ok _ _ _ _

theorem register_within (a i m) : (register a i m).Within Effects.tables := update_within _ _

theorem register_authority (a i m) {w w' : World State} (h : (register a i m).run w = .ok ((), w')) :
    w.fam.domains i.domain = some a ∨ w.ledger.account a = true ∧ w.authz.holds a (registerToken i) = true := by
  have g : ∀ p ∈ auth w a i (registerToken i) false, p.1 = true := fun p hp =>
    ((register_ok _ _ _ _ _).1 h).1 p (by simp only [registerGuards, List.mem_append]; grind)
  simpa using ownerOrToken_authority g

theorem register_indexed (a i m) {w w' : World State} (h : (register a i m).run w = .ok ((), w')) :
    w'.fam.byOwner (a,i) = true ∧ w'.fam.byDomain (i.domain,i) = true ∧
      (w'.fam.rows i).map Row.owner = some a := by
  obtain ⟨_, rfl⟩ := (register_ok _ _ _ _ _).1 h
  simp [insert, put]

isi "iroha.register" / "Nft" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/nft.rs::impl Execute for Register<Nft>",
    "crates/iroha_core/src/executor_initial_permission_authority.rs::fn validate_initial_native_instruction_authority(",
    "crates/iroha_core/src/executor_initial_permission_authority.rs::fn can_register_nft_initial(",
    "crates/iroha_core/src/executor_initial_permission_authority.rs::fn authority_owns_domain(",
    "crates/iroha_core/src/executor.rs::fn authority_has_direct_permission(",
    "crates/iroha_core/src/executor.rs::fn authority_has_permission(",
    "crates/iroha_core/src/smartcontracts/limits.rs::pub fn enforce_metadata_value_sizes(",
    "crates/iroha_core/src/smartcontracts/limits.rs::pub fn enforce_json_size(",
    "crates/iroha_core/src/smartcontracts/isi/nft_custody.rs::pub(crate) fn ensure_nft_unreserved(",
    "crates/iroha_core/src/smartcontracts/isi/nft_custody.rs::pub(crate) fn ensure_nft_destination_unreserved(",
    "crates/iroha_core/src/state.rs::pub(crate) fn insert_nft_entry(",
    "crates/iroha_core/src/state.rs::pub(crate) fn track_nft_owner("]
  model := register
  characterization := [register_ok]
  effects := [register_within]
  authority := [register_authority]
  invariant := [register_indexed]

namespace Set
def exec (a : AccountId) (i : Id) (k : String) (val : String) : Prog State Unit := edit a i k (some val)
theorem characterization (a i k val) (w w' : World State) :
    (exec a i k val).run w = .ok ((), w') ↔ (∀ g ∈ metaGuards w a i k (some val), g.1 = true) ∧
      w' = {w with fam := writeContent w.fam i k (some val)} := meta_ok _ _ _ _ _ _
theorem effect (a i k val) : (exec a i k val).Within Effects.tables := meta_within _ _ _ _
theorem authority (a i k val) {w w' : World State} (h : (exec a i k val).run w = .ok ((), w')) :
    Authorized w a i (token "CanModifyNftMetadata" i) w.fam.ctx.genesis := meta_authority _ _ _ _ h
theorem unreserved (a i k val) {w w' : World State} (h : (exec a i k val).run w = .ok ((), w')) :
    w.fam.custodyByNft i = none := meta_unreserved _ _ _ _ h
isi "iroha.set_key_value" / "Nft" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/nft.rs::impl Execute for SetKeyValue<Nft>",
    "crates/iroha_core/src/executor_initial_permission_authority.rs::fn validate_initial_native_instruction_authority(",
    "crates/iroha_core/src/executor_initial_permission_authority.rs::fn can_modify_nft_metadata_initial(",
    "crates/iroha_core/src/executor_initial_permission_authority.rs::fn has_modify_nft_metadata_permission(",
    "crates/iroha_core/src/executor.rs::fn execute_initial_instruction(",
    "crates/iroha_core/src/executor.rs::fn authority_has_permission(",
    "crates/iroha_core/src/executor.rs::fn authority_has_direct_permission(",
    "crates/iroha_core/src/smartcontracts/isi/nft_custody.rs::pub(crate) fn ensure_nft_unreserved(",
    "crates/iroha_core/src/smartcontracts/limits.rs::pub fn enforce_json_size("]
  model := exec
  characterization := [characterization]
  effects := [effect]
  authority := [authority]
  invariant := [unreserved]
end Set

namespace Remove
def exec (a : AccountId) (i : Id) (k : String) : Prog State Unit := edit a i k none
theorem characterization (a i k) (w w' : World State) :
    (exec a i k).run w = .ok ((), w') ↔ (∀ g ∈ metaGuards w a i k none, g.1 = true) ∧
      w' = {w with fam := writeContent w.fam i k none} := meta_ok _ _ _ _ _ _
theorem effect (a i k) : (exec a i k).Within Effects.tables := meta_within _ _ _ _
theorem authority (a i k) {w w' : World State} (h : (exec a i k).run w = .ok ((), w')) :
    Authorized w a i (token "CanModifyNftMetadata" i) w.fam.ctx.genesis := meta_authority _ _ _ _ h
theorem unreserved (a i k) {w w' : World State} (h : (exec a i k).run w = .ok ((), w')) :
    w.fam.custodyByNft i = none := meta_unreserved _ _ _ _ h
isi "iroha.remove_key_value" / "Nft" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/nft.rs::impl Execute for RemoveKeyValue<Nft>",
    "crates/iroha_core/src/executor_initial_permission_authority.rs::fn validate_initial_native_instruction_authority(",
    "crates/iroha_core/src/executor_initial_permission_authority.rs::fn can_modify_nft_metadata_initial(",
    "crates/iroha_core/src/executor_initial_permission_authority.rs::fn has_modify_nft_metadata_permission(",
    "crates/iroha_core/src/executor.rs::fn execute_initial_instruction(",
    "crates/iroha_core/src/executor.rs::fn authority_has_permission(",
    "crates/iroha_core/src/executor.rs::fn authority_has_direct_permission(",
    "crates/iroha_core/src/smartcontracts/isi/nft_custody.rs::pub(crate) fn ensure_nft_unreserved("]
  model := exec
  characterization := [characterization]
  effects := [effect]
  authority := [authority]
  invariant := [unreserved]
end Remove

end Iroha.Isi.Registry.Metadata.Nft
