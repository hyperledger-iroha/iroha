import Iroha.Isi.Account.CodeBase

/-! Manifest registration, ordered signature/byte checks, and immutable first-publisher rows.
The C10 host binding is inserted together with its canonical manifest. -/
namespace Iroha.Isi.Account.Code

def signer (m : Manifest) : Nat := (m.provenance.getD (0,0)).1

def signatureChecks (s : State) (a : AccountId) (c10 : Bool) (m : Manifest) : Checks :=
  [(m.provenance.isSome, .malformed), (s.verify.signature c10 s.budget m, .verification),
   ((s.controllerKeys a).contains (signer m), .unauthorized)]

namespace RegisterManifest

def checks (a : AccountId) (k : Artifact) (m : Manifest) (w : World State) : Checks :=
  let s := w.fam
  let bytes := s.code k
  let b := bytes.getD []
  let verified := s.admit (profile s b) b
  let v := verified.getD default
  [(w.ledger.account a, .notFound), (m.content.codeHash.isSome, .malformed),
   (m.content.codeHash == some k.hash, .malformed), (m.content.abiHash.isSome, .malformed),
   ((s.c10Manifests k).isNone && (s.c10Hosts k).isNone, .policy)] ++
    signatureChecks s a false m ++
    [(bytes.isSome, .notFound), (verified.isSome, .verification),
     (s.allowsTrace v, .policy), (v.hash == k.hash, .verification),
     (m.content == v.manifest, .verification),
     ((s.manifests k).all (fun prior => prior.content == m.content), .policy)]

def afterState (s : State) (k : Artifact) (m : Manifest) : State :=
  if (s.manifests k).isSome then s else {s with manifests := put s.manifests k (some m)}

def exec (a : AccountId) (k : Artifact) (m : Manifest) : Prog State Unit :=
  checked (checks a k m) (afterState · k m)

theorem ok_iff (a k m w t) : (exec a k m).run w = .ok ((),t) ↔
    (checks a k m w).all Prod.fst ∧ t = {w with fam := afterState w.fam k m} :=
  checked_ok ..

theorem within (a k m) : (exec a k m).Within Effects.tables := checked_within _ _

theorem authority (a k m w t) (h : (exec a k m).run w = .ok ((),t)) :
    w.ledger.account a = true ∧ signer m ∈ w.fam.controllerKeys a ∧
    w.fam.verify.signature false w.fam.budget m = true := by
  have hc := ((ok_iff ..).mp h).1
  simp [checks, signatureChecks] at hc
  grind

theorem first_publisher (a k m w t key old) (h : (exec a k m).run w = .ok ((),t))
    (present : w.fam.manifests key = some old) : t.fam.manifests key = some old := by
  obtain ⟨_,rfl⟩ := (ok_iff ..).mp h
  cases he : w.fam.manifests k
  · have hn : key ≠ k := fun eq => by simp_all
    simp [afterState, he, put, hn, present]
  · simp [afterState, he, present]

isi "iroha.instruction.v1::smart_contract_code::RegisterSmartContractCode" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/world.rs::impl Execute for smart_contract_code::RegisterSmartContractCode",
    "crates/iroha_core/src/smartcontracts/isi/world.rs::fn ensure_contract_artifact_creation_authority(",
    "crates/iroha_core/src/smartcontracts/isi/world.rs::fn ensure_manifest_signature<'manifest>(",
    "crates/iroha_core/src/smartcontracts/isi/world.rs::fn ensure_manifest_signer_authority(",
    "crates/iroha_core/src/smartcontracts/isi/world.rs::fn verify_registered_contract_artifact_for_manifest<'a>(",
    "crates/iroha_core/src/smartcontracts/ivm.rs::pub(crate) fn validate_zk_trace_bound(",
    "crates/iroha_core/src/smartcontracts/code/registered_manifest.rs::pub(crate) fn agrees_with(",
    "crates/iroha_core/src/smartcontracts/code/registered_manifest.rs::pub(crate) fn verify_provenance<'manifest>(",
    "crates/ivm_artifact_admission/src/lib.rs::fn verify_contract_artifact_owned("]
  model := exec
  characterization := [ok_iff]
  effects := [within]
  authority := [authority]
  invariant := [first_publisher]

end RegisterManifest

namespace RegisterC10

def checks (a : AccountId) (k : Artifact) (m : Manifest) (w : World State) : Checks :=
  let s := w.fam
  let bytes := s.code k
  let verified := s.admit .abiV1 (bytes.getD [])
  let v := verified.getD default
  [((s.runtime.c10Binding codeWire).isSome, .closed), (w.ledger.account a, .notFound),
   (m.content.codeHash == some k.hash && m.content.abiHash == some (s.runtime.abiHash .abiV1), .malformed)] ++
    signatureChecks s a true m ++
    [(bytes.isSome, .notFound), (verified.isSome, .verification),
     (s.allowsTrace v, .policy), (v.hash == k.hash, .verification),
     (!v.containsBaselineRejectionFilter && m.content == v.manifest, .verification),
     ((s.manifests k).isNone, .policy)] ++
    match s.c10Manifests k with
    | some prior => [(prior.content == m.content && s.c10Hosts k == some s.runtime.c10HostId, .policy)]
    | none => [((s.c10Hosts k).isNone, .policy)]

def afterState (s : State) (k : Artifact) (m : Manifest) : State :=
  if (s.c10Manifests k).isSome then {s with c10Marked := true}
  else {s with c10Marked := true, c10Manifests := put s.c10Manifests k (some m),
               c10Hosts := put s.c10Hosts k (some s.runtime.c10HostId)}

def exec (a : AccountId) (k : Artifact) (m : Manifest) : Prog State Unit :=
  checked (checks a k m) (afterState · k m)

theorem ok_iff (a k m w t) : (exec a k m).run w = .ok ((),t) ↔
    (checks a k m w).all Prod.fst ∧ t = {w with fam := afterState w.fam k m} :=
  checked_ok ..

theorem within (a k m) : (exec a k m).Within Effects.tables := checked_within _ _

theorem authority (a k m w t) (h : (exec a k m).run w = .ok ((),t)) :
    w.ledger.account a = true ∧ signer m ∈ w.fam.controllerKeys a ∧
    w.fam.verify.signature true w.fam.budget m = true ∧
    m.content.abiHash = some (w.fam.runtime.abiHash .abiV1) := by
  have hc := ((ok_iff ..).mp h).1
  simp [checks, signatureChecks] at hc
  grind

theorem first_publisher (a k m w t key old) (h : (exec a k m).run w = .ok ((),t))
    (present : w.fam.c10Manifests key = some old) : t.fam.c10Manifests key = some old := by
  obtain ⟨_,rfl⟩ := (ok_iff ..).mp h
  cases he : w.fam.c10Manifests k
  · have hn : key ≠ k := fun eq => by simp_all
    simp [afterState, he, put, hn, present]
  · simp [afterState, he, present]

isi "iroha.smart_contract.code.c10.register.v1" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/world.rs::impl Execute for iroha_data_model::ivm_c10::RegisterSmartContractCodeC10V1",
    "crates/iroha_core/src/smartcontracts/isi/world.rs::fn c10_registration_binding<'a>(",
    "crates/iroha_core/src/runtime/catalog/ivm_c10.rs::pub(crate) fn selected(",
    "crates/iroha_core/src/smartcontracts/isi/world.rs::fn ensure_c10_manifest_signature<'manifest>(",
    "crates/iroha_core/src/smartcontracts/isi/world.rs::fn ensure_manifest_signer_authority(",
    "crates/iroha_core/src/smartcontracts/isi/world.rs::fn ensure_contract_artifact_creation_authority(",
    "crates/iroha_core/src/smartcontracts/code/registered_manifest.rs::pub(crate) fn verify_provenance<'manifest>(",
    "crates/iroha_core/src/smartcontracts/isi/world.rs::fn verify_registered_contract_artifact_for_manifest<'a>(",
    "crates/iroha_core/src/smartcontracts/ivm.rs::pub(crate) fn validate_zk_trace_bound(",
    "crates/iroha_core/src/smartcontracts/code/registered_manifest.rs::pub(crate) fn agrees_with(",
    "crates/iroha_data_model/src/ivm_c10/manifest/signing.rs::impl TryFrom<ContractManifest> for ContractManifestC10V1",
    "crates/ivm_artifact_admission/src/lib.rs::fn verify_contract_artifact_owned("]
  model := exec
  characterization := [ok_iff]
  effects := [within]
  authority := [authority]
  invariant := [first_publisher]

end RegisterC10
end Iroha.Isi.Account.Code
