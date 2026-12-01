import Iroha.Isi.Privacy.WorldKeyTypes

/-! Asset confidential-policy registration and the metadata that scheduling and cancellation
also write. Hashes are taken on their semantic preimages. The only Rust tree profile is the
depth-16 Pasta Poseidon profile. Digest integers in tree checks read the wire bytes little-endian. -/
namespace Iroha.Isi.Privacy.WorldAssets
open WorldChecks WorldKeys

inductive Mode | transparent | convertible | shielded deriving DecidableEq, Inhabited
structure Transition where
  target : Mode
  previous : Mode
  effective : UInt64
  id : Digest
  window : Option UInt64
  deriving DecidableEq, Inhabited
structure Policy where
  mode : Mode
  keyHash : Option Digest
  poseidon : Option UInt32
  pedersen : Option UInt32
  pending : Option Transition
  deriving DecidableEq, Inhabited

abbrev Binding := KeyId × Digest
structure Metadata where
  mode : Mode
  binding : Option Binding
  pending : Option Transition
  featuresHash : Digest
structure Tree where
  frontier : Fin 16 → Option Digest
  root : Digest
  commitments : List Digest
  history : List Digest
  nullifiers : Digest → Bool
  binding : Option Binding
  checkpoints : List (UInt64 × UInt64 × Digest)
structure Hashes where
  /-- Hash of the zero leaf and domain-separated internal-node hash. -/
  emptyLeaf : Digest
  parentHash : Digest → Digest → Digest
  /-- Hash of backend::name and the fixed-layout hash of key hash, Poseidon and Pedersen ids. -/
  keySetHash : KeyId → Digest
  features : Digest → UInt32 → UInt32 → Digest
  compiledUnshieldKey : String → List UInt8

def emptyRoot : Digest := 0x01929b2b6a76dc9a33eac60e6b249b6e8e26a4bc942c09281378e34b4e0f06ea
def emptyTree : Tree := ⟨fun _ => none,emptyRoot,[],[],fun _ => false,none,[]⟩
def canonical (x : Digest) := decide (x.val < 0x40000000000000000000000000000000224698fc094cf91b992d30ed00000001)

def frontierRoot (h : Hashes) (t : Tree) : Digest :=
  let pair := (List.finRange 16).foldl (fun (current,empty) i =>
    let next := match t.frontier i with
      | some left => h.parentHash left current
      | none => h.parentHash current empty
    (next,h.parentHash empty empty)) (h.emptyLeaf,h.emptyLeaf)
  pair.1

def treeChecks (h : Hashes) (t : Tree) : Checks :=
  let n := t.commitments.length
  [(decide (t.checkpoints.length ≤ 65536), .policy), (decide (n ≤ 65536), .policy), (canonical t.root,.policy)] ++
  (List.finRange 16).flatMap (fun i =>
    [((t.frontier i).isSome == n.testBit i.val,.policy), ((t.frontier i).all canonical,.policy)]) ++
  [(n == 65536 || frontierRoot h t == t.root,.policy)] ++
  (if n == 0 then [(t.history.isEmpty,.policy), (t.root == emptyRoot,.policy)]
   else [(!t.history.isEmpty,.policy), (decide (t.history.length ≤ n),.policy), (t.history.getLast? == some t.root,.policy)]) ++
  match t.checkpoints.getLast? with
  | none => []
  | some (_,count,root) => [(decide (count.toNat ≤ n),.policy), (canonical root,.policy),
    (count != 0 || root == emptyRoot,.policy), (count.toNat != n || root == t.root,.policy)]

structure State where
  height : UInt64
  poseidon : Option UInt32
  pedersen : Option UInt32
  maxPerHeight : UInt32
  notice : UInt64
  delay : UInt64
  registry : Registry
  /-- Projection of the same definition row whose presence is in ledger.spec. -/
  owner : AssetDefId → AccountId
  policies : AssetDefId → Policy
  metadata : AssetDefId → Option Metadata
  assets : AssetDefId → Option Tree
  index : UInt64 × AssetDefId → Bool
  counts : UInt64 → Option UInt32

def authority (a : AccountId) (id : AssetDefId) (w : World State) :=
  w.fam.owner id == a || w.authz.holds a ⟨"CanManageAssetDefinitionConfidentialPolicy",[id.id]⟩
def authChecks (a : AccountId) (id : AssetDefId) (w : World State) : Checks :=
  [((w.ledger.spec id).isSome, .notFound), (authority a id w, .unauthorized)]

def writePolicy (h : Hashes) (id : AssetDefId) (p : Policy) (b : Option Binding) (s : State) : State :=
  let policyMeta : Metadata := ⟨p.mode,b,p.pending,h.features (p.keyHash.getD 0) (p.poseidon.getD 0) (p.pedersen.getD 0)⟩
  {s with policies := overwrite s.policies id p, metadata := overwrite s.metadata id (some policyMeta)}

def newBinding (s : State) (key : Option KeyId) := key.bind fun k =>
  (s.registry.keys k).map fun r => (k,r.commitment)

def registerChecks (h : Hashes) (a : AccountId) (id : AssetDefId) (key : Option KeyId) (w : World State) : Checks :=
  let s := w.fam
  let t := (s.assets id).getD emptyTree
  let b := newBinding s key
  authChecks a id w ++
    (match key with
     | none => []
     | some k => [((s.registry.keys k).isSome,.notFound), ((s.registry.keys k).any (·.activeAt s.height),.policy)]) ++
    (if t.commitments.isEmpty then [] else [(t.binding.isSome,.policy), (b.isSome,.policy),
      (t.binding.map Prod.snd == b.map Prod.snd,.policy)]) ++
    (match key with
     | none => []
     | some k =>
       let row := (s.registry.keys k).getD default
       let vk := row.key.getD default
       [(row.circuit == full || row.circuit == change,.policy), (row.key.isSome,.notFound),
        (vk.backend == "pipa-r/pasta", .verification),
        (!vk.bytes.isEmpty && decide (vk.bytes.length ≤ 65536),.verification),
        (vk.bytes == h.compiledUnshieldKey row.circuit,.verification)]) ++ treeChecks h t

def registered (h : Hashes) (id : AssetDefId) (key : Option KeyId) (s : State) : State :=
  let current := s.policies id
  let mode := if current.mode == .transparent && key.isSome then .convertible else current.mode
  let p := ⟨mode,key.map h.keySetHash,s.poseidon,s.pedersen,current.pending⟩
  let b := newBinding s key
  let tree := {(s.assets id).getD emptyTree with binding := b}
  {(writePolicy h id p b s) with assets := overwrite s.assets id (some tree)}

def register (h : Hashes) (a : AccountId) (id : AssetDefId) (key : Option KeyId) : Prog State Unit :=
  applyTables (registerChecks h a id key) (registered h id key ·.fam)
theorem register_ok (h a id k) (w w' : World State) :
    (register h a id k).run w = .ok ((),w') ↔ Pass (registerChecks h a id k w) ∧
    w' = {w with fam := registered h id k w.fam} := tables_ok _ _ _ _
theorem register_auth (h a id k) (w w' : World State) (suc : (register h a id k).run w = .ok ((),w')) :
    authority a id w := ((register_ok _ _ _ _ _ _).mp suc).1 (authority a id w,.unauthorized)
      (by simp [registerChecks,authChecks])
theorem register_effects (h a id k) : (register h a id k).Within Effects.tables := tables_within _ _

theorem register_preserves_committed_binding (h a id k) (w w' : World State) (t : Tree)
    (suc : (register h a id k).run w = .ok ((),w')) (found : w.fam.assets id = some t)
    (nonempty : t.commitments.isEmpty = false) :
    (w'.fam.assets id).bind (fun t' => t'.binding.map Prod.snd) = t.binding.map Prod.snd := by
  obtain ⟨cs,rfl⟩ := (register_ok _ _ _ _ _ _).mp suc
  have eq := cs (t.binding.map Prod.snd == (newBinding w.fam k).map Prod.snd,.policy)
    (by simp [registerChecks,found,nonempty])
  simpa [registered,overwrite] using (beq_iff_eq.mp eq).symm

isi "iroha.instruction.v1::zk::RegisterZkAsset" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/world.rs::impl Execute for zk::RegisterZkAsset {",
    "crates/iroha_core/src/smartcontracts/isi/world.rs::fn ensure_can_modify_confidential_policy(",
    "crates/iroha_core/src/smartcontracts/isi/world.rs::fn ensure_committed_unshield_binding_is_preserved(",
    "crates/iroha_core/src/smartcontracts/isi/world.rs::fn persist_policy_metadata(",
    "crates/iroha_core/src/state/zk_asset_state.rs::pub fn validate_tree_metadata(",
    "crates/iroha_core_zk/src/confidential_v2.rs::pub fn validate_confidential_tree_frontier_v2(",
    "crates/iroha_core_zk/src/confidential_native/mod.rs::pub(super) fn validate_key("]
  model := register
  characterization := [register_ok]
  authority := [register_auth]
  effects := [register_effects]
  invariant := [register_preserves_committed_binding]

end Iroha.Isi.Privacy.WorldAssets
