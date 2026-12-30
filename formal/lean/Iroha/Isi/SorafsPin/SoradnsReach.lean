import Iroha.Isi.SorafsPin.SoradnsAdmin

/-!
# SoraDNS directory over every reachable state, and the two publication defects
-/

namespace Iroha.Isi.SorafsPin.Soradns

structure Ok (s : State) : Prop where
  /-- A pending identity is not yet published. -/
  fresh : ∀ id d, s.pending id = some d → s.records id = none ∧ d.record.rootHash = id
  keyed : ∀ id r, s.records id = some r → r.rootHash = id
  latest : ∀ id, s.latest = some id → (s.records id).isSome
  paired : s.latest = none ↔ s.lastPublish = none
  listed : ∀ i, i < s.historyLen → (s.history i).isSome
  history : ∀ i id, s.history i = some id → (s.records id).isSome

inductive Step : World State → World State → Prop
  | submit {a x w w'} (h : (Submit.exec a x).run w = .ok ((), w')) : Step w w'
  | publish {a id e w w'} (h : (Publish.exec a id e).run w = .ok ((), w')) : Step w w'
  | revoke {a id r w w'} (h : (Revoke.exec a id r).run w = .ok ((), w')) : Step w w'
  | unrevoke {a id w w'} (h : (Unrevoke.exec a id).run w = .ok ((), w')) : Step w w'
  | add {a k w w'} (h : (AddSigner.exec a k).run w = .ok ((), w')) : Step w w'
  | remove {a k w w'} (h : (RemoveSigner.exec a k).run w = .ok ((), w')) : Step w w'
  | policy {a p w w'} (h : (SetPolicy.exec a p).run w = .ok ((), w')) : Step w w'
  /-- The next block. -/
  | tick (w : World State) (t : Nat) : Step w { w with fam := { w.fam with nowMs := t } }

theorem Submit.preserves {a x} {w w' : World State} (h : (Submit.exec a x).run w = .ok ((), w'))
    (ok : Ok w.fam) : Ok w'.fam := by
  obtain ⟨g, rfl⟩ := (Submit.exec_ok_iff ..).1 h
  refine ⟨fun id d hd => ?_, ok.keyed, ok.latest, ok.paired, ok.listed, ok.history⟩
  by_cases hid : id = x.record.rootHash
  · subst hid; simp [submitted] at hd; subst hd; exact ⟨g.unpublished, rfl⟩
  · simp [submitted, hid] at hd; exact ok.fresh id d hd

theorem Publish.preserves {a id e} {w w' : World State}
    (h : (Publish.exec a id e).run w = .ok ((), w')) (ok : Ok w.fam) : Ok w'.fam := by
  obtain ⟨d, g, rfl⟩ := (Publish.exec_ok_iff ..).1 h
  obtain ⟨hnew, hroot⟩ := ok.fresh id d g.pending
  have grow : ∀ j, (w.fam.records j).isSome → ((published w.fam id d).records j).isSome := by
    intro j hj; by_cases h : j = id <;> simp [published, h]; simpa [h] using hj
  refine ⟨fun j x hx => ?_, fun j r hr => ?_, fun j hj => ?_, ?_, fun i hi => ?_, fun i j hj => ?_⟩
  · by_cases hj : j = id
    · simp [published, hj] at hx
    · simp [published, hj] at hx ⊢; exact ok.fresh j x hx
  · by_cases hj : j = id
    · simp [published, hj] at hr; subst hr; rw [hroot, hj]
    · simp [published, hj] at hr; exact ok.keyed j r hr
  · simp [published] at hj; subst hj; simp [published]
  · simp [published]
  · by_cases he : i = w.fam.historyLen
    · simp [published, he]
    · have : i < w.fam.historyLen := by
        simp only [published, satAdd] at hi; split at hi <;> omega
      simp [published, he]; exact ok.listed i this
  · by_cases he : i = w.fam.historyLen
    · simp [published, he] at hj; subst hj; simp [published]
    · simp [published, he] at hj; exact grow j (ok.history i j hj)

theorem Step.preserves {w w' : World State} (h : Step w w') (ok : Ok w.fam) : Ok w'.fam := by
  cases h with
  | submit h => exact Submit.preserves h ok
  | publish h => exact Publish.preserves h ok
  | revoke h => obtain ⟨_, _, rfl⟩ := (Revoke.exec_ok_iff ..).1 h; exact ⟨ok.1, ok.2, ok.3, ok.4, ok.5, ok.6⟩
  | unrevoke h => obtain ⟨_, rfl⟩ := (Unrevoke.exec_ok_iff ..).1 h; exact ⟨ok.1, ok.2, ok.3, ok.4, ok.5, ok.6⟩
  | add h => obtain ⟨_, rfl⟩ := (AddSigner.exec_ok_iff ..).1 h; exact ⟨ok.1, ok.2, ok.3, ok.4, ok.5, ok.6⟩
  | remove h => obtain ⟨_, rfl⟩ := (RemoveSigner.exec_ok_iff ..).1 h; exact ⟨ok.1, ok.2, ok.3, ok.4, ok.5, ok.6⟩
  | policy h => obtain ⟨_, rfl⟩ := (SetPolicy.exec_ok_iff ..).1 h; exact ⟨ok.1, ok.2, ok.3, ok.4, ok.5, ok.6⟩
  | tick t => exact ⟨ok.1, ok.2, ok.3, ok.4, ok.5, ok.6⟩

inductive Reachable (init : World State) : World State → Prop
  | refl : Reachable init init
  | step {w w'} : Reachable init w → Step w w' → Reachable init w'

theorem Reachable.ok {init w : World State} (hi : Ok init.fam) (h : Reachable init w) :
    Ok w.fam := by
  induction h with
  | refl => exact hi
  | step _ hs ih => exact hs.preserves ih

/-- Published directories are immutable in every reachable continuation. -/
theorem Reachable.immutable {init w : World State} (hi : Ok init.fam) (h : Reachable init w)
    {id : Nat} {r : Record} (hr : init.fam.records id = some r) : w.fam.records id = some r := by
  induction h with
  | refl => exact hr
  | step hp hs ih =>
    cases hs with
    | submit h => obtain ⟨_, rfl⟩ := (Submit.exec_ok_iff ..).1 h; exact ih
    | publish h =>
      obtain ⟨d, g, rfl⟩ := (Publish.exec_ok_iff ..).1 h
      rename_i j _
      have := (hp.ok hi).fresh _ _ g.pending
      by_cases hj : id = j
      · subst hj; rw [ih] at this; simp at this
      · simp [published, hj]; exact ih
    | revoke h => obtain ⟨_, _, rfl⟩ := (Revoke.exec_ok_iff ..).1 h; exact ih
    | unrevoke h => obtain ⟨_, rfl⟩ := (Unrevoke.exec_ok_iff ..).1 h; exact ih
    | add h => obtain ⟨_, rfl⟩ := (AddSigner.exec_ok_iff ..).1 h; exact ih
    | remove h => obtain ⟨_, rfl⟩ := (RemoveSigner.exec_ok_iff ..).1 h; exact ih
    | policy h => obtain ⟨_, rfl⟩ := (SetPolicy.exec_ok_iff ..).1 h; exact ih
    | tick t => exact ih

theorem Publish.immutable {a id e} {w w' : World State} (ok : Ok w.fam)
    (h : (Publish.exec a id e).run w = .ok ((), w')) {j : Nat} {r : Record}
    (hr : w.fam.records j = some r) : w'.fam.records j = some r :=
  Reachable.immutable ok (.step .refl (.publish h)) hr

/-! ## Defects -/

/-- Removing the release signer that built a pending draft does not stop its publication. -/
theorem Publish.removed_signer_counterexample (a b : AccountId) (id : Nat) (e : Option Nat)
    (d : Draft) (w m : World State)
    (hpub : ∃ v, (Publish.exec a id e).run w = .ok ((), v))
    (hr : (RemoveSigner.exec b d.builderKey).run w = .ok ((), m)) :
    m.fam.signers d.builderKey = false ∧ ∃ v, (Publish.exec a id e).run m = .ok ((), v) := by
  obtain ⟨_, rfl⟩ := (RemoveSigner.exec_ok_iff ..).1 hr
  obtain ⟨v, hv⟩ := hpub
  obtain ⟨d', g, _⟩ := (Publish.exec_ok_iff ..).1 hv
  refine ⟨by simp [signerRemoved], _, (Publish.exec_ok_iff ..).2 ⟨d', ?_, rfl⟩⟩
  exact ⟨g.1, g.2, g.3, g.4, g.5, g.6, g.7, g.8⟩

/-- The stated council threshold does not influence publication: any two nonzero thresholds accept
exactly the same publications, each with the builder's single signature. -/
theorem Publish.threshold_counterexample (a : AccountId) (id : Nat) (e : Option Nat) (n : Nat)
    (hn : n ≠ 0) (w v : World State) (h : (Publish.exec a id e).run w = .ok ((), v)) :
    ∃ v', (Publish.exec a id e).run
      { w with fam := { w.fam with policy := { w.fam.policy with councilThreshold := n } } }
      = .ok ((), v') := by
  obtain ⟨d, g, _⟩ := (Publish.exec_ok_iff ..).1 h
  refine ⟨_, (Publish.exec_ok_iff ..).2 ⟨d, ⟨g.1, g.2, g.3, g.4, g.5, g.6, ?_, g.8⟩, rfl⟩⟩
  have hr := g.rotation
  simp only [rotationOk, Policy.valid, Bool.and_eq_true, decide_eq_true_eq] at hr ⊢
  exact ⟨⟨⟨⟨⟨hr.1.1.1.1.1, hr.1.1.1.1.2⟩, hn⟩, hr.1.1.2⟩, hr.1.2⟩, hr.2⟩

theorem Publish.native_permissionless (a b : AccountId) (id : Nat) (e : Option Nat)
    (w w' : World State) (h : (Publish.exec a id e).run w = .ok ((), w')) :
    (Publish.exec b id e).run w = .ok ((), w') := by
  rw [Publish.exec_ok_iff] at h ⊢; exact h

isi "iroha.instruction.v1::soradns::SubmitDirectoryDraft" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/soradns.rs::impl Execute for iroha_data_model::isi::soradns::SubmitDirectoryDraft",
    "crates/iroha_core/src/smartcontracts/isi/soradns.rs::fn ensure_previous_pointer_matches(",
    "crates/iroha_core/src/smartcontracts/isi/soradns.rs::fn ensure_directory_id_available("]
  model := Submit.exec
  characterization := [Submit.exec_ok_iff]
  effects := [Submit.exec_within]
  authority := [Submit.authority]
  invariant := [Submit.preserves, Submit.no_replay]

isi "iroha.instruction.v1::soradns::PublishDirectory" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/soradns.rs::impl Execute for iroha_data_model::isi::soradns::PublishDirectory",
    "crates/iroha_core/src/smartcontracts/isi/soradns.rs::fn enforce_rotation_policy(",
    "crates/iroha_core/src/smartcontracts/isi/soradns.rs::fn verify_builder_signature("]
  model := Publish.exec
  characterization := [Publish.exec_ok_iff]
  effects := [Publish.exec_within]
  authority := [Publish.native_permissionless]
  invariant := [Publish.preserves, Publish.no_replay, Publish.linear, Publish.rotation, Publish.immutable]
  property := [Publish.removed_signer_counterexample, Publish.threshold_counterexample]

isi "iroha.instruction.v1::soradns::RevokeResolver" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/soradns.rs::impl Execute for iroha_data_model::isi::soradns::RevokeResolver"]
  model := Revoke.exec
  characterization := [Revoke.exec_ok_iff]
  effects := [Revoke.exec_within]
  authority := [Revoke.native_permissionless]
  invariant := [Revoke.no_replay]

isi "iroha.instruction.v1::soradns::UnrevokeResolver" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/soradns.rs::impl Execute for iroha_data_model::isi::soradns::UnrevokeResolver"]
  model := Unrevoke.exec
  characterization := [Unrevoke.exec_ok_iff]
  effects := [Unrevoke.exec_within]
  authority := [Unrevoke.native_permissionless]
  property := [Unrevoke.inverse]

isi "iroha.instruction.v1::soradns::AddReleaseSigner" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/soradns.rs::impl Execute for iroha_data_model::isi::soradns::AddReleaseSigner"]
  model := AddSigner.exec
  characterization := [AddSigner.exec_ok_iff]
  effects := [AddSigner.exec_within]
  authority := [AddSigner.native_permissionless]
  property := [AddSigner.exact]

isi "iroha.instruction.v1::soradns::RemoveReleaseSigner" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/soradns.rs::impl Execute for iroha_data_model::isi::soradns::RemoveReleaseSigner"]
  model := RemoveSigner.exec
  characterization := [RemoveSigner.exec_ok_iff]
  effects := [RemoveSigner.exec_within]
  authority := [RemoveSigner.native_permissionless]
  property := [RemoveSigner.stops_submission, RemoveSigner.threshold_counterexample]

isi "iroha.instruction.v1::soradns::SetDirectoryRotationPolicy" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/soradns.rs::impl Execute for iroha_data_model::isi::soradns::SetDirectoryRotationPolicy",
    "crates/iroha_core/src/smartcontracts/isi/soradns.rs::fn validate_rotation_policy("]
  model := SetPolicy.exec
  characterization := [SetPolicy.exec_ok_iff]
  effects := [SetPolicy.exec_within]
  authority := [SetPolicy.native_permissionless]
  invariant := [SetPolicy.keeps_valid]

end Iroha.Isi.SorafsPin.Soradns
