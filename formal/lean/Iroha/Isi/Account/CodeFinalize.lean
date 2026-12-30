import Iroha.Isi.Account.CodeUpload

/-! Ordered chunk reassembly and exact byte registration. A retry without a descriptor revalidates
already registered bytes and leaves any unrelated staging records alone. The model describes
completed attempts. A local allocation refusal during reassembly defers the attempt. -/
namespace Iroha.Isi.Account.Code.Finalize

def assembled (s : State) (a : AccountId) (k : Artifact) (d : Descriptor) : Bytes :=
  (List.range d.count).flatMap (fun i => (s.chunks a k i).getD [])

def checks (a : AccountId) (k : Artifact) (d : Descriptor) (w : World State) : Checks :=
  let s := w.fam
  let staged := (s.descriptors a).get? k
  [(w.ledger.account a, .notFound)] ++ descriptorChecks s d ++
    [(staged.all (· == d), .policy)] ++
    if staged.isNone then
      let old := s.code k
      [(old.isSome, .notFound), ((old.getD []).length == d.size, .policy)] ++
        verifyBytesChecks s k (old.getD [])
    else
      let code := assembled s a k d
      (List.range d.count).flatMap (fun i =>
        let chunk := s.chunks a k i
        (chunk.isSome, .notFound) :: chunkChecks s d i (chunk.getD [])) ++
        [(code.length == d.size, Err.policy)] ++ verifyBytesChecks s k code

def afterState (s : State) (a : AccountId) (k : Artifact) (d : Descriptor) : State :=
  if ((s.descriptors a).get? k).isNone then storeBytes s k ((s.code k).getD [])
  else clearUpload (storeBytes s k (assembled s a k d)) a k

def exec (a : AccountId) (k : Artifact) (d : Descriptor) : Prog State Unit :=
  checked (checks a k d) (afterState · a k d)

theorem ok_iff (a k d w t) : (exec a k d).run w = .ok ((),t) ↔
    (checks a k d w).all Prod.fst ∧ t = {w with fam := afterState w.fam a k d} :=
  checked_ok ..

theorem within (a k d) : (exec a k d).Within Effects.tables := checked_within _ _

theorem authority (a k d w t) (h : (exec a k d).run w = .ok ((),t)) :
    w.ledger.account a = true := by
  have hc := ((ok_iff ..).mp h).1
  simp only [checks, List.cons_append, List.all_cons, Bool.and_eq_true] at hc
  exact hc.1

/-- Both a first finalization and an idempotent retry preserve the execution marker. -/
theorem preserves_execution_marker (a k d w t) (h : (exec a k d).run w = .ok ((),t)) :
    t.fam.c10Marked = w.fam.c10Marked := by
  obtain ⟨_,rfl⟩ := (ok_iff ..).mp h
  unfold afterState
  split <;> rfl

theorem staging_consumed (a k d w t) (h : (exec a k d).run w = .ok ((),t))
    (staged : ((w.fam.descriptors a).get? k).isSome) :
    ∀ i, t.fam.chunks a k i = none := by
  obtain ⟨_,rfl⟩ := (ok_iff ..).mp h
  cases he : (w.fam.descriptors a).get? k <;> simp_all [afterState, clearUpload, put]

/-- The bytes that finalization verifies: the staged chunks, or on a retry the stored artifact. -/
def finalized (s : State) (a : AccountId) (k : Artifact) (d : Descriptor) : Bytes :=
  if ((s.descriptors a).get? k).isNone then (s.code k).getD [] else assembled s a k d

/-- Chunked registration of a paired-host contract also needs active source receipts. -/
theorem paired_requires_receipts (a k d w t) (h : (exec a k d).run w = .ok ((),t))
    (distinct : w.fam.runtime.DistinctHosts)
    (paired : w.fam.verify.advertisedHash (finalized w.fam a k d) =
      some (w.fam.runtime.abiHash .axtPair)) :
    w.fam.runtime.receipts = true := by
  have hc := ((ok_iff ..).mp h).1
  unfold checks at hc
  unfold finalized at paired
  split at paired <;> rename_i staged <;>
    simp only [staged, if_true, if_false, Bool.false_eq_true, List.all_append,
      Bool.and_eq_true] at hc <;>
    exact verifyBytes_paired_receipts distinct paired hc.2.2

isi "iroha.instruction.v1::smart_contract_code::FinalizeSmartContractCodeUpload" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/world.rs::impl Execute for scode::FinalizeSmartContractCodeUpload",
    "crates/iroha_core/src/smartcontracts/isi/world.rs::fn ensure_contract_artifact_creation_authority(",
    "crates/iroha_core/src/smartcontracts/isi/world.rs::fn contract_code_cap_bytes(",
    "crates/iroha_core/src/smartcontracts/isi/world.rs::fn validate_contract_upload_descriptor(",
    "crates/iroha_core/src/smartcontracts/isi/world.rs::fn validate_contract_upload_chunk(",
    "crates/iroha_core/src/smartcontracts/isi/world.rs::fn register_verified_contract_code_bytes(",
    "crates/iroha_core/src/smartcontracts/isi/world.rs::fn clear_contract_code_upload(",
    "crates/iroha_core/src/smartcontracts/ivm/profile.rs::pub(crate) fn resolve_artifact(",
    "crates/iroha_core/src/smartcontracts/ivm.rs::pub(crate) fn validate_zk_trace_bound("]
  model := exec
  characterization := [ok_iff]
  effects := [within]
  authority := [authority]
  invariant := [staging_consumed, preserves_execution_marker, paired_requires_receipts]

end Iroha.Isi.Account.Code.Finalize
