import Iroha.Isi.SorafsPin.Soradns

/-!
# SoraDNS revocations, release signers and rotation policy
-/

namespace Iroha.Isi.SorafsPin.Soradns

def revoked (s : State) (id reason : Nat) : State :=
  { s with revocations := upd s.revocations id (some (reason, s.nowMs)) }

/-- `RevokeResolver`. -/
def Revoke.exec (_a : AccountId) (id reason : Nat) : Prog State Unit := do
  let w ← view
  require (decide (w.fam.nowMs ≤ u64Max)) .arithmetic
  expectNone (w.fam.revocations id) .alreadyExists
  setFam (revoked w.fam id reason)

theorem Revoke.exec_ok_iff (a : AccountId) (id reason : Nat) (w w' : World State) :
    (Revoke.exec a id reason).run w = .ok ((), w') ↔
      w.fam.nowMs ≤ u64Max ∧ w.fam.revocations id = none ∧
      w' = { w with fam := revoked w.fam id reason } := by
  isi_ok [Revoke.exec]

theorem Revoke.exec_within (a : AccountId) (id reason : Nat) :
    (Revoke.exec a id reason).Within Effects.tables := by
  unfold Revoke.exec; effects

theorem Revoke.native_permissionless (a b : AccountId) (id r : Nat) (w w' : World State)
    (h : (Revoke.exec a id r).run w = .ok ((), w')) : (Revoke.exec b id r).run w = .ok ((), w') := by
  rw [Revoke.exec_ok_iff] at h ⊢; exact h

/-- A revocation is recorded once; its reason and time cannot be rewritten while it stands. -/
theorem Revoke.no_replay (a b : AccountId) (id r r' : Nat) (w w' : World State)
    (h : (Revoke.exec a id r).run w = .ok ((), w')) :
    (Revoke.exec b id r').run w' = .error .alreadyExists := by
  obtain ⟨ht, _, rfl⟩ := (Revoke.exec_ok_iff ..).1 h
  simp [Revoke.exec, revoked, ht]

def unrevoked (s : State) (id : Nat) : State :=
  { s with revocations := upd s.revocations id none }

/-- `UnrevokeResolver`. -/
def Unrevoke.exec (_a : AccountId) (id : Nat) : Prog State Unit := do
  let w ← view
  require (w.fam.revocations id).isSome .notFound
  setFam (unrevoked w.fam id)

theorem Unrevoke.exec_ok_iff (a : AccountId) (id : Nat) (w w' : World State) :
    (Unrevoke.exec a id).run w = .ok ((), w') ↔
      (w.fam.revocations id).isSome = true ∧ w' = { w with fam := unrevoked w.fam id } := by
  isi_ok [Unrevoke.exec]

theorem Unrevoke.exec_within (a : AccountId) (id : Nat) :
    (Unrevoke.exec a id).Within Effects.tables := by
  unfold Unrevoke.exec; effects

theorem Unrevoke.native_permissionless (a b : AccountId) (id : Nat) (w w' : World State)
    (h : (Unrevoke.exec a id).run w = .ok ((), w')) : (Unrevoke.exec b id).run w = .ok ((), w') := by
  rw [Unrevoke.exec_ok_iff] at h ⊢; exact h

/-- Revocation is reversible: undoing it restores the exact earlier table entry. -/
theorem Unrevoke.inverse (a b : AccountId) (id r : Nat) (w w' : World State)
    (h : (Revoke.exec a id r).run w = .ok ((), w')) :
    ∃ v, (Unrevoke.exec b id).run w' = .ok ((), v) ∧ v.fam.revocations = w.fam.revocations := by
  obtain ⟨_, hn, rfl⟩ := (Revoke.exec_ok_iff ..).1 h
  refine ⟨_, (Unrevoke.exec_ok_iff ..).2 ⟨by simp [revoked], rfl⟩, ?_⟩
  funext j
  by_cases hj : j = id <;> simp [unrevoked, revoked, hj, hn]

def signerAdded (s : State) (k : Nat) : State := { s with signers := upd s.signers k true }
def signerRemoved (s : State) (k : Nat) : State := { s with signers := upd s.signers k false }

/-- `AddReleaseSigner`. -/
def AddSigner.exec (_a : AccountId) (k : Nat) : Prog State Unit := do
  let w ← view
  require (!w.fam.signers k) .alreadyExists
  setFam (signerAdded w.fam k)

theorem AddSigner.exec_ok_iff (a : AccountId) (k : Nat) (w w' : World State) :
    (AddSigner.exec a k).run w = .ok ((), w') ↔
      w.fam.signers k = false ∧ w' = { w with fam := signerAdded w.fam k } := by
  isi_ok [AddSigner.exec]

theorem AddSigner.exec_within (a : AccountId) (k : Nat) :
    (AddSigner.exec a k).Within Effects.tables := by
  unfold AddSigner.exec; effects

theorem AddSigner.native_permissionless (a b : AccountId) (k : Nat) (w w' : World State)
    (h : (AddSigner.exec a k).run w = .ok ((), w')) : (AddSigner.exec b k).run w = .ok ((), w') := by
  rw [AddSigner.exec_ok_iff] at h ⊢; exact h

/-- Exactly one signer is added. -/
theorem AddSigner.exact (a : AccountId) (k : Nat) (w w' : World State)
    (h : (AddSigner.exec a k).run w = .ok ((), w')) (j : Nat) :
    w'.fam.signers j = true ↔ j = k ∨ w.fam.signers j = true := by
  obtain ⟨_, rfl⟩ := (AddSigner.exec_ok_iff ..).1 h
  by_cases hj : j = k <;> simp [signerAdded, hj]

/-- `RemoveReleaseSigner`. -/
def RemoveSigner.exec (_a : AccountId) (k : Nat) : Prog State Unit := do
  let w ← view
  require (w.fam.signers k) .notFound
  setFam (signerRemoved w.fam k)

theorem RemoveSigner.exec_ok_iff (a : AccountId) (k : Nat) (w w' : World State) :
    (RemoveSigner.exec a k).run w = .ok ((), w') ↔
      w.fam.signers k = true ∧ w' = { w with fam := signerRemoved w.fam k } := by
  isi_ok [RemoveSigner.exec]

theorem RemoveSigner.exec_within (a : AccountId) (k : Nat) :
    (RemoveSigner.exec a k).Within Effects.tables := by
  unfold RemoveSigner.exec; effects

theorem RemoveSigner.native_permissionless (a b : AccountId) (k : Nat) (w w' : World State)
    (h : (RemoveSigner.exec a k).run w = .ok ((), w')) :
    (RemoveSigner.exec b k).run w = .ok ((), w') := by
  rw [RemoveSigner.exec_ok_iff] at h ⊢; exact h

/-- A removed signer can submit no further draft. -/
theorem RemoveSigner.stops_submission (a b : AccountId) (k : Nat) (x : Submission)
    (w w' : World State) (h : (RemoveSigner.exec a k).run w = .ok ((), w'))
    (hk : x.record.builderKey = k) : ¬ ∃ v, (Submit.exec b x).run w' = .ok ((), v) := by
  obtain ⟨_, rfl⟩ := (RemoveSigner.exec_ok_iff ..).1 h
  rintro ⟨v, hv⟩
  have := (Submit.authority b x _ v hv).1
  simp [signerRemoved, hk] at this

/-- `SetDirectoryRotationPolicy`. -/
def SetPolicy.exec (_a : AccountId) (p : Policy) : Prog State Unit := do
  require p.valid .malformed
  modifyFam (fun s => { s with policy := p })

theorem SetPolicy.exec_ok_iff (a : AccountId) (p : Policy) (w w' : World State) :
    (SetPolicy.exec a p).run w = .ok ((), w') ↔
      p.valid = true ∧ w' = { w with fam := { w.fam with policy := p } } := by
  isi_ok [SetPolicy.exec]

theorem SetPolicy.exec_within (a : AccountId) (p : Policy) :
    (SetPolicy.exec a p).Within Effects.tables := by
  unfold SetPolicy.exec; effects

theorem SetPolicy.native_permissionless (a b : AccountId) (p : Policy) (w w' : World State)
    (h : (SetPolicy.exec a p).run w = .ok ((), w')) : (SetPolicy.exec b p).run w = .ok ((), w') := by
  rw [SetPolicy.exec_ok_iff] at h ⊢; exact h

theorem SetPolicy.keeps_valid (a : AccountId) (p : Policy) (w w' : World State)
    (h : (SetPolicy.exec a p).run w = .ok ((), w')) : w'.fam.policy.valid = true := by
  obtain ⟨hp, rfl⟩ := (SetPolicy.exec_ok_iff ..).1 h
  exact hp

/-- Removing the only signer succeeds whatever council threshold the policy states. -/
theorem RemoveSigner.threshold_counterexample (a : AccountId) (k : Nat) (w : World State)
    (hk : w.fam.signers k = true) (only : ∀ j, j ≠ k → w.fam.signers j = false) :
    ∃ v, (RemoveSigner.exec a k).run w = .ok ((), v) ∧ v.fam.policy = w.fam.policy ∧
      ∀ j, v.fam.signers j = false := by
  refine ⟨_, (RemoveSigner.exec_ok_iff ..).2 ⟨hk, rfl⟩, rfl, fun j => ?_⟩
  by_cases hj : j = k
  · simp [signerRemoved, hj]
  · simp [signerRemoved, hj, only j hj]

end Iroha.Isi.SorafsPin.Soradns
