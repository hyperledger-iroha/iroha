import Iroha.Isi.Musubi.Projection

/-! Archive registration and provider attestations. -/

namespace Iroha.Isi.Musubi
open Iroha.Isi.Nexus

/-! ## RegisterMusubiArchiveV1 -/

structure ArchiveMsg where
  commitment : Commitment
  receipt : Receipt
  policyRev : Nat

/-- `validate_seed_ingress_receipt`. -/
def receiptGuards (C : Crypto) (s : State) (a : AccountId) (m : ArchiveMsg) : Guards :=
  [(m.receipt.network == s.network && m.receipt.publisher == a && m.receipt.archive == m.commitment.id &&
     m.receipt.carBody == m.commitment.car && m.receipt.carLength == m.commitment.carSize, .policy),
   ((s.arc.providerOwners m.receipt.seedProvider).any (· == m.receipt.broker), .unauthorized),
   (decide (m.receipt.issuedAt ≤ s.timeMs ∧ s.timeMs ≤ m.receipt.expiresAt) && C.receiptOk m.receipt,
     .verification)]

def RegisterArchive.fresh (C : Crypto) (s : State) (a : AccountId) (m : ArchiveMsg) : Guards :=
  [(s.policy.revision == m.policyRev, .policy), (s.admitted none a, .unauthorized)] ++ receiptGuards C s a m

def RegisterArchive.archive (s : State) (a : AccountId) (m : ArchiveMsg) : Archive :=
  ⟨m.commitment, m.receipt, a, s.height, 1, []⟩

def RegisterArchive.after (s : State) (a : AccountId) (m : ArchiveMsg) : State :=
  { s with arc := { s.arc with
      archives := s.arc.archives.put m.commitment.id (archive s a m)
      availability := s.arc.availability.put m.commitment.id
        ⟨m.commitment.id, .unavailable, 0, 0, s.height, s.blockHash, s.idx.revision⟩
      refs := s.arc.refs.put m.commitment.id [] } }

/-- Replay by the original registrant, or first registration. -/
def RegisterArchive.Result (C : Crypto) (a : AccountId) (m : ArchiveMsg) (w w' : W) : Prop :=
  match w.fam.arc.archives.get m.commitment.id with
  | some e => Guards.hold [(e.commitment == m.commitment && e.receipt == m.receipt, .alreadyExists),
      (e.registeredBy == a, .unauthorized)] ∧ w' = w
  | none => (RegisterArchive.fresh C w.fam a m).hold ∧
      w' = { w with fam := RegisterArchive.after w.fam a m }

def RegisterArchive.exec (C : Crypto) (a : AccountId) (m : ArchiveMsg) : Prog State Unit := do
  let w ← view
  require (m.commitment.valid C && m.receipt.valid C) .malformed
  match w.fam.arc.archives.get m.commitment.id with
  | some e => checkAll [(e.commitment == m.commitment && e.receipt == m.receipt, .alreadyExists),
      (e.registeredBy == a, .unauthorized)]
  | none => do
    checkAll (RegisterArchive.fresh C w.fam a m)
    setFam (RegisterArchive.after w.fam a m)

theorem RegisterArchive.ok_iff (C : Crypto) (a : AccountId) (m : ArchiveMsg) (w w' : W) :
    (RegisterArchive.exec C a m).run w = .ok ((), w') ↔
      (m.commitment.valid C && m.receipt.valid C) = true ∧ RegisterArchive.Result C a m w w' := by
  unfold RegisterArchive.Result
  simp only [RegisterArchive.exec, bind_ok_iff, view_ok_iff, require_ok_iff]
  constructor
  · rintro ⟨_, _, ⟨rfl, rfl⟩, _, _, ⟨hv, rfl⟩, h⟩
    refine ⟨hv, ?_⟩
    split at h
    · exact checkAll_ok.1 h
    · obtain ⟨_, _, hg, hs⟩ := bind_ok_iff.1 h
      obtain ⟨hg, rfl⟩ := checkAll_ok.1 hg
      exact ⟨hg, setFam_ok_iff.1 hs⟩
  · rintro ⟨hv, h⟩
    refine ⟨w, w, ⟨rfl, rfl⟩, (), w, ⟨hv, rfl⟩, ?_⟩
    split at h
    · exact checkAll_ok.2 h
    · exact bind_ok_iff.2 ⟨(), w, checkAll_ok.2 ⟨h.1, rfl⟩, setFam_ok_iff.2 h.2⟩

theorem RegisterArchive.within (C : Crypto) (a : AccountId) (m : ArchiveMsg) :
    (RegisterArchive.exec C a m).Within Effects.tables := by
  unfold RegisterArchive.exec; effects [checkAll_within]

/-- The registrant is the publisher named by the authenticated receipt. -/
theorem RegisterArchive.authority {C a m} {w w' : W}
    (h : (RegisterArchive.exec C a m).run w = .ok ((), w')) (hn : w' ≠ w) :
    m.receipt.publisher = a ∧ C.receiptOk m.receipt = true ∧
      w.fam.arc.providerOwners m.receipt.seedProvider = some m.receipt.broker := by
  obtain ⟨_, hr⟩ := (ok_iff ..).1 h
  unfold RegisterArchive.Result at hr
  split at hr
  · exact absurd hr.2 hn
  · have h2 := hr.1.nth 2 rfl
    have h3 := hr.1.nth 3 rfl
    have h4 := hr.1.nth 4 rfl
    simp only [Bool.and_eq_true, beq_iff_eq] at h2 h4
    refine ⟨h2.1.1.1.2, h4.2, ?_⟩
    cases ho : w.fam.arc.providerOwners m.receipt.seedProvider with
    | none => rw [ho] at h3; cases h3
    | some o => rw [ho] at h3; simpa using h3

/-- The registered content of an archive never changes. -/
structure SameArchive (r q : Archive) : Prop where
  commitment : q.commitment = r.commitment
  receipt : q.receipt = r.receipt
  registeredBy : q.registeredBy = r.registeredBy
  registeredAt : q.registeredAt = r.registeredAt

theorem SameArchive.refl (r : Archive) : SameArchive r r := ⟨rfl, rfl, rfl, rfl⟩

def ArchivesKept (s t : State) : Prop := ∀ i r, s.arc.archives.get i = some r →
  ∃ q, t.arc.archives.get i = some q ∧ SameArchive r q

theorem RegisterArchive.immutable {C a m} {w w' : W}
    (h : (RegisterArchive.exec C a m).run w = .ok ((), w')) : ArchivesKept w.fam w'.fam := by
  obtain ⟨_, hr⟩ := (ok_iff ..).1 h
  unfold RegisterArchive.Result at hr
  split at hr
  · obtain ⟨_, rfl⟩ := hr; exact fun _ r h => ⟨r, h, .refl r⟩
  · rename_i hn
    obtain ⟨_, rfl⟩ := hr
    intro i r hi
    have hne : m.commitment.id ≠ i := fun e => by rw [e, hi] at hn; cases hn
    exact ⟨r, by simp [after, hne, hi], .refl r⟩

/-! ## RegisterMusubiProviderBundleAttestationV1 -/

structure AttestMsg where
  attestation : Attestation
  expected : Nat

def RegisterAttestation.record (s : State) (a : AccountId) (m : AttestMsg) : AttRecord :=
  ⟨m.attestation, m.attestation.digest, a, s.height⟩

def RegisterAttestation.replay (C : Crypto) (s : State) (r : Archive) (e : AttRecord) (m : AttestMsg) : Guards :=
  [(e.valid C && C.attestationOk e.attestation, .policy),
   (e.digest == m.attestation.digest && e.attestation == m.attestation, .alreadyExists),
   (s.attests C r e.attestation, .verification)]

def RegisterAttestation.fresh (C : Crypto) (s : State) (a : AccountId) (r : Archive) (m : AttestMsg) : Guards :=
  [(r.revision == m.expected, .policy),
   ((s.arc.binding C r m.attestation.order).any (fun l => !l.retiredB), .policy),
   (s.attests C r m.attestation, .verification), ((record s a m).valid C, .malformed)]

def RegisterAttestation.after (s : State) (a : AccountId) (m : AttestMsg) : State :=
  { s with arc := { s.arc with attestations := s.arc.attestations.put m.attestation.key (record s a m) } }

def RegisterAttestation.Result (C : Crypto) (a : AccountId) (r : Archive) (m : AttestMsg) (w w' : W) : Prop :=
  match w.fam.arc.attestations.get m.attestation.key with
  | some e => (RegisterAttestation.replay C w.fam r e m).hold ∧ w' = w
  | none => (RegisterAttestation.fresh C w.fam a r m).hold ∧
      w' = { w with fam := RegisterAttestation.after w.fam a m }

/-- Location managers of the archive: the registrant or the packages that released it. -/
def State.manager (s : State) (r : Archive) (a : AccountId) : Bool :=
  s.manages r a (fun p => s.gov.can p a .locations)

def RegisterAttestation.exec (C : Crypto) (a : AccountId) (m : AttestMsg) : Prog State Unit := do
  let w ← view
  require (C.attestationShape m.attestation && m.expected != 0) .malformed
  let r ← expect (w.fam.arc.archives.get m.attestation.archive) .notFound
  checkAll [(r.valid C && r.id == m.attestation.archive, .policy), (w.fam.manager r a, .unauthorized)]
  match w.fam.arc.attestations.get m.attestation.key with
  | some e => checkAll (RegisterAttestation.replay C w.fam r e m)
  | none => do
    checkAll (RegisterAttestation.fresh C w.fam a r m)
    setFam (RegisterAttestation.after w.fam a m)

theorem RegisterAttestation.ok_iff (C : Crypto) (a : AccountId) (m : AttestMsg) (w w' : W) :
    (RegisterAttestation.exec C a m).run w = .ok ((), w') ↔
      (C.attestationShape m.attestation && m.expected != 0) = true ∧
      ∃ r, w.fam.arc.archives.get m.attestation.archive = some r ∧
        Guards.hold [(r.valid C && r.id == m.attestation.archive, .policy),
          (w.fam.manager r a, .unauthorized)] ∧ RegisterAttestation.Result C a r m w w' := by
  unfold RegisterAttestation.Result
  simp only [RegisterAttestation.exec, bind_ok_iff, view_ok_iff, require_ok_iff, expect_ok_iff, checkAll_ok]
  constructor
  · rintro ⟨_, _, ⟨rfl, rfl⟩, _, _, ⟨hv, rfl⟩, r, _, ⟨hr, rfl⟩, _, _, ⟨hg, rfl⟩, h⟩
    refine ⟨hv, r, hr, hg, ?_⟩
    split at h
    · exact checkAll_ok.1 h
    · obtain ⟨_, _, hg, hs⟩ := bind_ok_iff.1 h
      obtain ⟨hg, rfl⟩ := checkAll_ok.1 hg
      exact ⟨hg, setFam_ok_iff.1 hs⟩
  · rintro ⟨hv, r, hr, hg, h⟩
    refine ⟨w, w, ⟨rfl, rfl⟩, (), w, ⟨hv, rfl⟩, r, w, ⟨hr, rfl⟩, (), w, ⟨hg, rfl⟩, ?_⟩
    split at h
    · exact checkAll_ok.2 h
    · exact bind_ok_iff.2 ⟨(), w, checkAll_ok.2 ⟨h.1, rfl⟩, setFam_ok_iff.2 h.2⟩

theorem RegisterAttestation.within (C : Crypto) (a : AccountId) (m : AttestMsg) :
    (RegisterAttestation.exec C a m).Within Effects.tables := by
  unfold RegisterAttestation.exec; effects [checkAll_within]

theorem RegisterAttestation.authority {C a m} {w w' : W}
    (h : (RegisterAttestation.exec C a m).run w = .ok ((), w')) :
    ∃ r, w.fam.arc.archives.get m.attestation.archive = some r ∧ w.fam.manager r a = true ∧
      w.fam.attests C r m.attestation = true := by
  obtain ⟨_, r, hr, hg, hres⟩ := (ok_iff ..).1 h
  refine ⟨r, hr, hg.nth 1 rfl, ?_⟩
  unfold RegisterAttestation.Result at hres
  split at hres
  · have h1 := hres.1.nth 1 rfl
    have h2 := hres.1.nth 2 rfl
    simp only [Bool.and_eq_true, beq_iff_eq] at h1
    rw [← h1.2]; exact h2
  · exact hres.1.nth 2 rfl

/-- An attestation identity is bound once, permanently. -/
theorem RegisterAttestation.immutable {C a m} {w w' : W}
    (h : (RegisterAttestation.exec C a m).run w = .ok ((), w')) :
    ∀ k r, w.fam.arc.attestations.get k = some r → w'.fam.arc.attestations.get k = some r := by
  obtain ⟨_, r, _, _, hres⟩ := (ok_iff ..).1 h
  unfold RegisterAttestation.Result at hres
  split at hres
  · obtain ⟨_, rfl⟩ := hres; exact fun _ _ h => h
  · rename_i hn
    obtain ⟨_, rfl⟩ := hres
    intro k q hk
    have hne : m.attestation.key ≠ k := fun e => by rw [e, hk] at hn; cases hn
    simp [after, hne, hk]

end Iroha.Isi.Musubi
