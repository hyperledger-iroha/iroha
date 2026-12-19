import Iroha.Isi.Account.CodeFinalize
import Iroha.Isi.Account.CodeManifests

/-! All seven artifact instructions preserve first-publisher provenance, including through
arbitrary staging and removal of unrelated bytecode. -/
namespace Iroha.Isi.Account.Code

inductive Step : World State → World State → Prop
  | manifest {a k m w t} : (RegisterManifest.exec a k m).run w = .ok ((),t) → Step w t
  | c10 {a k m w t} : (RegisterC10.exec a k m).run w = .ok ((),t) → Step w t
  | register {a k b w t} : (RegisterBytes.exec a k b).run w = .ok ((),t) → Step w t
  | remove {a k w t} : (RemoveBytes.exec a k).run w = .ok ((),t) → Step w t
  | upload {a k d i b w t} : (Upload.exec a k d i b).run w = .ok ((),t) → Step w t
  | finalize {a k d w t} : (Finalize.exec a k d).run w = .ok ((),t) → Step w t
  | cancel {a k w t} : (CancelUpload.exec a k).run w = .ok ((),t) → Step w t

inductive Reach (start : World State) : World State → Prop
  | refl : Reach start start
  | next {w t} : Reach start w → Step w t → Reach start t

theorem Step.retains {w t : World State} (h : Step w t) (k : Artifact) (m : Manifest) :
    (w.fam.manifests k = some m → t.fam.manifests k = some m) ∧
    (w.fam.c10Manifests k = some m → t.fam.c10Manifests k = some m) := by
  cases h with
  | manifest h =>
    refine ⟨RegisterManifest.first_publisher _ _ _ _ _ _ _ h,?_⟩
    obtain ⟨_,rfl⟩ := (RegisterManifest.ok_iff ..).mp h
    unfold RegisterManifest.afterState
    split <;> exact id
  | c10 h =>
    refine ⟨?_,RegisterC10.first_publisher _ _ _ _ _ _ _ h⟩
    obtain ⟨_,rfl⟩ := (RegisterC10.ok_iff ..).mp h
    unfold RegisterC10.afterState
    split <;> exact id
  | register h => obtain ⟨_,rfl⟩ := (RegisterBytes.ok_iff ..).mp h; exact ⟨id,id⟩
  | remove h => obtain ⟨_,rfl⟩ := (RemoveBytes.ok_iff ..).mp h; exact ⟨id,id⟩
  | upload h => obtain ⟨_,rfl⟩ := (Upload.ok_iff ..).mp h; exact ⟨id,id⟩
  | finalize h =>
    obtain ⟨_,rfl⟩ := (Finalize.ok_iff ..).mp h
    unfold Finalize.afterState
    split <;> exact ⟨id,id⟩
  | cancel h => obtain rfl := (CancelUpload.ok_iff ..).mp h; exact ⟨id,id⟩

theorem reachable_first_publisher {w t : World State} (h : Reach w t) (k : Artifact) (m : Manifest) :
    (w.fam.manifests k = some m → t.fam.manifests k = some m) ∧
    (w.fam.c10Manifests k = some m → t.fam.c10Manifests k = some m) := by
  induction h with
  | refl => exact ⟨id,id⟩
  | next _ hs ih =>
    have step := hs.retains k m
    exact ⟨step.1 ∘ ih.1,step.2 ∘ ih.2⟩

end Iroha.Isi.Account.Code
