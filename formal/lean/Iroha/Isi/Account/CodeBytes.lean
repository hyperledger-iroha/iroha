import Iroha.Isi.Account.CodeBase

/-! Artifact byte registration and erasure. Raw admission is shared by both manifest
registries. A selected service may report a typed header error on failure. The ISI model
projects that error to `.verification` and records only successful table updates. -/
namespace Iroha.Isi.Account.Code

def portableMax : Nat := 2147483647
def u64Max : Nat := 2^64 - 1

def verifyBytesChecks (s : State) (key : Artifact) (b : Bytes) : Checks :=
  let p := profile s b
  let verified := s.admit p b
  let v := verified.getD default
  let existing := s.code key
  [(b.length ≤ u64Max, .arithmetic), (b.length ≤ portableMax, .policy),
   (b.length ≤ cap s, .policy), (verified.isSome, .verification),
   (s.allowsTrace v, .policy),
   (v.hash == key.hash, .verification),
   (existing.all (· == b), .policy), (existing.isSome || !inUse s key, .policy)]

/-- Byte checks pass for a paired-host artifact only while source receipts are active. -/
theorem verifyBytes_paired_receipts {s : State} {k : Artifact} {b : Bytes}
    (distinct : s.runtime.DistinctHosts)
    (paired : s.verify.advertisedHash b = some (s.runtime.abiHash .axtPair))
    (h : (verifyBytesChecks s k b).all Prod.fst) : s.runtime.receipts = true := by
  simp only [verifyBytesChecks, List.all_cons, Bool.and_eq_true] at h
  exact State.admit_paired_receipts distinct h.2.2.2.1 paired

def storeBytes (s : State) (key : Artifact) (b : Bytes) : State :=
  {s with code := if (s.code key).isSome then s.code else put s.code key (some b)}

namespace RegisterBytes

def checks (who : AccountId) (k : Artifact) (b : Bytes) (w : World State) : Checks :=
  (w.ledger.account who, .notFound) :: verifyBytesChecks w.fam k b

def exec (who : AccountId) (k : Artifact) (b : Bytes) : Prog State Unit :=
  checked (checks who k b) (fun s => storeBytes s k b)

theorem ok_iff (who k b w t) : (exec who k b).run w = .ok ((),t) ↔
    (checks who k b w).all Prod.fst ∧ t = {w with fam := storeBytes w.fam k b} :=
  checked_ok .. 

theorem within (who k b) : (exec who k b).Within Effects.tables := checked_within _ _

theorem authority (who k b w t) (h : (exec who k b).run w = .ok ((),t)) :
    w.ledger.account who = true := by
  have hc := ((ok_iff ..).mp h).1
  simp only [checks, List.all_cons, Bool.and_eq_true] at hc
  exact hc.1

theorem existing_bytes_immutable (who k b w t key bytes)
    (h : (exec who k b).run w = .ok ((),t)) (old : w.fam.code key = some bytes) :
    t.fam.code key = some bytes := by
  obtain ⟨_, rfl⟩ := (ok_iff ..).mp h
  by_cases eq : key = k
  · subst key; simp [storeBytes, old]
  · cases he : w.fam.code k <;> simp [storeBytes, he, put, eq, old]

/-- Storing bytes neither starts nor clears a governed execution. -/
theorem preserves_execution_marker (who k b w t) (h : (exec who k b).run w = .ok ((),t)) :
    t.fam.c10Marked = w.fam.c10Marked := by
  obtain ⟨_,rfl⟩ := (ok_iff ..).mp h
  rfl

/-- A contract for the paired host is registered only on a root with active source receipts. -/
theorem paired_requires_receipts (who k b w t) (h : (exec who k b).run w = .ok ((),t))
    (distinct : w.fam.runtime.DistinctHosts)
    (paired : w.fam.verify.advertisedHash b = some (w.fam.runtime.abiHash .axtPair)) :
    w.fam.runtime.receipts = true := by
  have hc := ((ok_iff ..).mp h).1
  simp only [checks, List.all_cons, Bool.and_eq_true] at hc
  exact verifyBytes_paired_receipts distinct paired hc.2

isi "iroha.instruction.v1::smart_contract_code::RegisterSmartContractBytes" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/world.rs::impl Execute for scode::RegisterSmartContractBytes",
    "crates/iroha_core/src/smartcontracts/isi/world.rs::fn ensure_contract_artifact_creation_authority(",
    "crates/iroha_core/src/smartcontracts/isi/world.rs::fn register_verified_contract_code_bytes(",
    "crates/iroha_core/src/smartcontracts/isi/world.rs::fn contract_code_cap_bytes(",
    "crates/iroha_core/src/smartcontracts/ivm/profile.rs::pub(crate) fn resolve_artifact(",
    "crates/iroha_core/src/smartcontracts/ivm/profile.rs::pub(crate) fn activates(",
    "crates/iroha_core/src/smartcontracts/ivm/profile.rs::pub(crate) fn is_selected(",
    "crates/iroha_core/src/smartcontracts/ivm/profile.rs::pub(crate) fn resolve_selected(",
    "crates/ivm_abi/src/profile.rs::pub const IMPLEMENTED:",
    "crates/ivm_abi/src/profile.rs::pub fn of_abi_hash(",
    "crates/ivm_abi/src/profile.rs::pub fn declared(",
    "crates/iroha_data_model/src/runtime/axt_source_receipts.rs::pub fn selected(",
    "crates/iroha_data_model/src/runtime/axt_source_receipts.rs::pub(super) fn selected_in(",
    "crates/iroha_core/src/runtime/catalog/ivm_c10.rs::pub(crate) fn selected(",
    "crates/iroha_core/src/smartcontracts/ivm.rs::pub(crate) fn validate_zk_trace_bound(",
    "crates/ivm_artifact_admission/src/lib.rs::fn verify_contract_artifact_owned("]
  model := exec
  characterization := [ok_iff]
  effects := [within]
  authority := [authority]
  invariant := [existing_bytes_immutable, preserves_execution_marker, paired_requires_receipts]

end RegisterBytes

namespace RemoveBytes

def manage : Perm := ⟨"CanManageSmartContractCode", []⟩

def checks (who : AccountId) (k : Artifact) (w : World State) : Checks :=
  [(w.authz.holds who manage, .unauthorized),
   ((w.fam.manifests k).isNone && (w.fam.c10Manifests k).isNone, .policy),
   (!inUse w.fam k, .policy), ((w.fam.code k).isSome, .notFound)]

def afterState (s : State) (k : Artifact) : State := {s with code := put s.code k none}

def exec (who : AccountId) (k : Artifact) : Prog State Unit :=
  checked (checks who k) (afterState · k)

theorem ok_iff (who k w t) : (exec who k).run w = .ok ((),t) ↔
    (checks who k w).all Prod.fst ∧ t = {w with fam := afterState w.fam k} :=
  checked_ok ..

theorem within (who k) : (exec who k).Within Effects.tables := checked_within _ _

theorem authority (who k w t) (h : (exec who k).run w = .ok ((),t)) :
    w.authz.holds who manage = true := by
  have hc := ((ok_iff ..).mp h).1
  simp only [checks, List.all_cons, Bool.and_eq_true] at hc
  exact hc.1

theorem unreferenced (who k w t) (h : (exec who k).run w = .ok ((),t)) :
    w.fam.manifests k = none ∧ w.fam.c10Manifests k = none ∧ inUse w.fam k = false ∧
    t.fam.code k = none := by
  obtain ⟨hc,rfl⟩ := (ok_iff ..).mp h
  simp [checks, Bool.and_eq_true] at hc
  simp [afterState, put, hc]

isi "iroha.instruction.v1::smart_contract_code::RemoveSmartContractBytes" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/world.rs::impl Execute for scode::RemoveSmartContractBytes",
    "crates/iroha_core/src/smartcontracts/isi/world.rs::fn ensure_contract_artifact_authority(",
    "crates/iroha_core/src/smartcontracts/isi/world.rs::pub(crate) fn has_exact_permission("]
  model := exec
  characterization := [ok_iff]
  effects := [within]
  authority := [authority]
  invariant := [unreferenced]

end RemoveBytes
end Iroha.Isi.Account.Code
