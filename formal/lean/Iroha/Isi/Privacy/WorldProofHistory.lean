import Iroha.Isi.Privacy.WorldKeyTypes
import Std.Data.TreeMap

/-! The proof registry, status and tag indexes and retention. The primary TreeMap enumerates in
Rust BTree order (the hash in a proof id is read as a big-endian integer for this comparison).
Retention's stable sort by height therefore breaks ties by id. Pruned events and telemetry are
omitted. An existing bridge payload is an uninterpreted value retained byte-for-byte. -/
namespace Iroha.Isi.Privacy.WorldProofs
open WorldChecks WorldKeys

abbrev ProofId := String × Digest
def compareId (a b : ProofId) : Ordering :=
  match compare a.1 b.1 with
  | .eq => compare a.2.val b.2.val
  | order => order
abbrev Tag := List UInt8
inductive ProofStatus | submitted | verified | rejected deriving DecidableEq, Inhabited
structure ProofRow where
  key : Option KeyId
  commitment : Option Digest
  status : ProofStatus
  height : Option UInt64
  bridge : Option (List UInt8)

structure Quota where
  ops : Nat
  calls : Nat
  bytes : Nat
  blockOps : Nat
  blockCalls : Nat
  blockBytes : Nat
  maxProofSize : Nat
  maxTxCalls : Nat
  maxBlockOps : Nat
  maxBlockCalls : Nat
  maxBlockBytes : Nat

structure BackendLimits where
  enabled : Bool
  envelopeBytes : Nat
  proofBytes : Nat

structure State where
  height : UInt64
  registry : Registry
  quota : Quota
  limits : Engine → BackendLimits
  cap : Nat
  grace : Nat
  batch : Nat
  proofs : Std.TreeMap ProofId ProofRow compareId
  byStatus : ProofStatus × ProofId → Bool
  tags : ProofId → Option (List Tag)
  byTag : Tag × ProofId → Bool

def removals (s : State) (b : String) : List ProofId :=
  let items := s.proofs.toList.filter fun (id,_) => id.1 == b
  let sorted := items.mergeSort (fun x y => (x.2.height.getD 0) ≤ (y.2.height.getD 0))
  let floor := s.height.toNat - s.grace
  let stale := sorted.filter fun (_,r) => s.grace > 0 && (r.height.getD 0).toNat < floor
  let fresh := sorted.drop stale.length
  let keep := if s.cap == 0 then s.grace else min s.grace s.cap
  let cut := stale.length - (keep - fresh.length)
  let retained := stale.drop cut ++ fresh
  let evicted := stale.take cut ++ (if s.cap == 0 then [] else retained.take (retained.length - s.cap))
  (if s.batch == 0 then evicted else evicted.take s.batch).map Prod.fst

def removeRow (s : State) (id : ProofId) : State :=
  let tags := (s.tags id).getD []
  let reverse := tags.foldl (fun index t => overwrite index (t,id) false) s.byTag
  let statuses := (s.proofs.get? id).elim s.byStatus (fun r => overwrite s.byStatus (r.status,id) false)
  {s with proofs := s.proofs.erase id, byStatus := statuses, tags := overwrite s.tags id none, byTag := reverse}

def pruneBackend (s : State) (b : String) : State := (removals s b).foldl removeRow s
def pruned (b : Option String) (s : State) : State :=
  let backends := b.elim ((s.proofs.toList.map (·.1.1)).eraseDups) List.singleton
  backends.foldl pruneBackend s

def prune (_authority : AccountId) (backend : Option String) : Prog State Unit :=
  modifyFam (pruned backend)

theorem prune_ok (a b) (w w' : World State) : (prune a b).run w = .ok ((),w') ↔
    w' = {w with fam := pruned b w.fam} := by isi_ok [prune]
theorem prune_permissionless (a b) (w : World State) : ∃ w', (prune a b).run w = .ok ((),w') :=
  ⟨_,(prune_ok _ _ _ _).mpr rfl⟩
theorem prune_effects (a b) : (prune a b).Within Effects.tables := by unfold prune; effects

isi "iroha.instruction.v1::zk::PruneProofs" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/world.rs::impl Execute for zk::PruneProofs {",
    "crates/iroha_core/src/smartcontracts/isi/world.rs::fn enforce_proof_history_cap(",
    "crates/iroha_core/src/smartcontracts/isi/world.rs::fn proof_retention_removals(",
    "crates/iroha_core/src/smartcontracts/isi/world.rs::fn prune_proof_entries(",
    "crates/iroha_core/src/state.rs::fn remove_proof_record(",
    "crates/iroha_core/src/state.rs::fn untrack_proof_status_index("]
  model := prune
  characterization := [prune_ok]
  authority := [prune_permissionless]
  effects := [prune_effects]

end Iroha.Isi.Privacy.WorldProofs
