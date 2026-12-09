import Iroha.Isi.Privacy.WalletRecords

/-! Permanent, issuer-authenticated records. The original certificate row is validated and
compared before any new row in a credential batch is published. -/

namespace Iroha.Isi.Privacy.Wallet

def Certificate.valid (c : Hashes) (t : Certificate) : Bool :=
  t.version == 1 && t.scheme != 0 && c.keyValid t.key && c.signatureCanonical t.signature

def Certificate.verified (c : Hashes) (s : Scheme) (t : Certificate) : Bool :=
  t.valid c && t.scheme == c.scheme s && c.verifyCertificate s.root t

def encodableCert (c : Hashes) (t : Certificate) : Bool :=
  c.encodeCert t && t.valid c && c.certificate t != 0

def certAvailable (s : State) (c : Hashes) (t : Certificate) : Bool :=
  (s.certificates (t.scheme,c.certificate t)).all (· == some t)

def putCert (s : State) (c : Hashes) (t : Certificate) : State :=
  {s with certificates := putRow s.certificates (t.scheme,c.certificate t) (some (some t))}

def retainCertificate (c : Hashes) (_a : AccountId) (scheme asset : Nat) (b : List UInt8)
    (decode : List UInt8 → Option Certificate) : Prog State Unit := do
  let w ← view
  require (scheme != 0) .malformed
  require w.fam.tx.isSome .policy
  require (decide (b.length ≤ 512)) .malformed
  let t ← expect (decode b) .malformed
  require (t.scheme == scheme) .malformed
  let r ← expect (registration c w scheme asset) .policy
  require (t.verified c r.scheme) .verification
  require (encodableCert c t) .malformed
  require (certAvailable w.fam c t) .alreadyExists
  setFam (putCert w.fam c t)

theorem cert_ok (c : Hashes) (a : AccountId) (s e : Nat) (b : List UInt8) (d) (w w' : World State) :
    (retainCertificate c a s e b d).run w = .ok ((),w') ↔
    (s != 0) = true ∧ w.fam.tx.isSome = true ∧ b.length ≤ 512 ∧
    ∃ t, d b = some t ∧ t.scheme = s ∧ ∃ r, registration c w s e = some r ∧
    t.verified c r.scheme = true ∧ encodableCert c t = true ∧ certAvailable w.fam c t = true ∧
    w' = {w with fam := putCert w.fam c t} := by
  isi_ok [retainCertificate]

theorem cert_effects (c : Hashes) (a : AccountId) (s e : Nat) (b : List UInt8) (d) :
    (retainCertificate c a s e b d).Within Effects.tables := by unfold retainCertificate; effects

theorem cert_authority {c a s e b d w w'} (h : (retainCertificate c a s e b d).run w = .ok ((),w')) :
    ∃ t r, d b = some t ∧ registration c w s e = some r ∧ c.verifyCertificate r.scheme.root t = true := by
  obtain ⟨_,_,_,t,ht,_,r,hr,hv,_⟩ := (cert_ok ..).1 h
  exact ⟨t,r,ht,hr,(Bool.and_eq_true_iff.mp hv).2⟩

theorem cert_permissionless (who : AccountId) {c a s e b d w w'}
    (h : (retainCertificate c a s e b d).run w = .ok ((),w')) :
    (retainCertificate c who s e b d).run w = .ok ((),w') := h

def Evidence.valid (k : EvidenceKind) (v : Evidence) : Bool :=
  let forbidden := if k == .apple then 63 else 448
  v.digest != 0 && v.facts &&& 3583 == v.facts && v.facts &&& forbidden == 0 &&
  (k != .apple || (v.osPatch == 0 && v.vendorPatch == 0 && v.bootPatch == 0))

def enrollmentValid (k : EvidenceKind) (v : Evidence) : Bool :=
  let mask := match k with | .tee => 45 | .strongbox => 47 | .apple => 192
  v.valid k && v.facts &&& mask == mask && (k != .tee || !v.facts.testBit 1)

def Credential.valid (c : Hashes) (p : Credential) : Bool :=
  p.version == 1 && p.scheme != 0 && p.asset != 0 && p.account != 0 && p.app != 0 &&
  p.enrollment != 0 && p.issuer != 0 && c.fieldCanonical p.issuer && c.keyValid p.paymentKey &&
  p.provider == c.provider && c.wallet p.scheme p.asset p.paymentKey p.enrollment == p.wallet &&
  enrollmentValid p.kind p.enrollmentEvidence && p.fresh.valid p.kind &&
  (if p.renewal == 0 then p.fresh == p.enrollmentEvidence else decide (p.enrollmentEvidence.time ≤ p.fresh.time)) &&
  decide (p.controls < 4) && (p.maxResponse != 0) == (p.controls != 0) &&
  (p.expiry != 0) == p.controls.testBit 1 && c.signatureCanonical p.signature

def setValid (c : Hashes) (cs : List Certificate) : Bool :=
  decide (cs.length ≤ 3) && cs.all (Certificate.valid c) &&
  decide ((cs.map c.certificate).Pairwise (· < ·))

def credentialTerms (c : Hashes) (s : Scheme) (p : Credential) (cs : List Certificate) : Bool :=
  setValid c cs && cs.all (Certificate.verified c s) &&
  cs.any (fun t => c.certificate t == p.issuer && t.role.val == 0 &&
    p.valid c && p.scheme == c.scheme s && p.provider == s.provider && c.verifyCredential t.key p)

def putCredential (c : Hashes) (s : State) (p : Credential) (cs : List Certificate) : State :=
  let next := {s with credentials := putRow s.credentials (p.scheme,c.credential p) (some (some (p,cs)))}
  cs.foldl (fun acc t => putCert acc c t) next

def credentialChecks (c : Hashes) (s : State) (r : Registration) (p : Credential)
    (cs : List Certificate) : List (Bool × Err) :=
  [(credentialTerms c r.scheme p cs, .verification),
   (c.encodeCredential p cs && c.credential p != 0, .malformed),
   (cs.all (encodableCert c), .malformed),
   ((s.credentials (p.scheme,c.credential p)).all (· == some (p,cs)), .alreadyExists),
   (cs.all (certAvailable s c), .alreadyExists)]

def retainCredential (c : Hashes) (_a : AccountId) (scheme : Nat) (b orig : List UInt8)
    (decode : List UInt8 → Option Credential) (setDecode : List UInt8 → Option (List Certificate)) :
    Prog State Unit := do
  let w ← view
  require (scheme != 0) .malformed
  require w.fam.tx.isSome .policy
  require (decide (b.length ≤ 1024)) .malformed
  let p ← expect (decode b) .malformed
  require (p.version == 1 && p.scheme == scheme && p.valid c) .malformed
  require (decide (orig.length ≤ 3*512+128)) .malformed
  let cs ← expect (setDecode orig) .malformed
  let r ← expect (registration c w scheme p.asset) .policy
  checkAll (credentialChecks c w.fam r p cs)
  setFam (putCredential c w.fam p cs)

theorem credential_ok (c : Hashes) (a : AccountId) (s : Nat) (b o : List UInt8) (d ds)
    (w w' : World State) : (retainCredential c a s b o d ds).run w = .ok ((),w') ↔
    (s != 0) = true ∧ w.fam.tx.isSome = true ∧ b.length ≤ 1024 ∧
    ∃ p, d b = some p ∧ p.version = 1 ∧ p.scheme = s ∧ p.valid c = true ∧ o.length ≤ 3*512+128 ∧
    ∃ cs, ds o = some cs ∧ ∃ r, registration c w s p.asset = some r ∧
    (∀ q ∈ credentialChecks c w.fam r p cs, q.1 = true) ∧ w' = {w with fam := putCredential c w.fam p cs} := by
  isi_ok [retainCredential,checkAll_ok]

theorem credential_effects (c : Hashes) (a : AccountId) (s : Nat) (b o : List UInt8) (d ds) :
    (retainCredential c a s b o d ds).Within Effects.tables := by
  unfold retainCredential; effects [checkAll_within]

theorem credential_authority {c a s b o d ds w w'} (h : (retainCredential c a s b o d ds).run w = .ok ((),w')) :
    ∃ p cs t, d b = some p ∧ ds o = some cs ∧ t ∈ cs ∧ c.certificate t = p.issuer ∧
      t.role.val = 0 ∧ c.verifyCredential t.key p = true := by
  obtain ⟨_,_,_,p,hp,_,_,_,_,cs,hcs,r,_,hg,_⟩ := (credential_ok ..).1 h
  have hx := hg (credentialTerms c r.scheme p cs,.verification) (by simp [credentialChecks])
  have ⟨t,ht,hv⟩ := List.any_eq_true.1 (Bool.and_eq_true_iff.mp hx).2
  simp only [Bool.and_eq_true, beq_iff_eq] at hv
  exact ⟨p,cs,t,hp,hcs,ht,hv.1.1.1.1.1,hv.1.1.1.1.2,hv.2⟩

theorem credential_permissionless (who : AccountId) {c a s b o d ds w w'}
    (h : (retainCredential c a s b o d ds).run w = .ok ((),w')) :
    (retainCredential c who s b o d ds).run w = .ok ((),w') := h

isi "iroha.kagemusha.wallet.ledger.v1" / "RetainCertificate" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/kagemusha_wallet.rs::impl Execute for KagemushaWalletLedgerV1", "crates/iroha_core/src/smartcontracts/isi/kagemusha_wallet.rs::pub(crate) fn execute_with_verifier(", "crates/iroha_core/src/kagemusha_wallet_v1/wsv.rs::pub(crate) fn retain_certificate(", "crates/iroha_core/src/kagemusha_wallet_v1/wsv.rs::fn insert_immutable(", "crates/iroha_core/src/kagemusha_wallet_v1/wsv.rs::fn require_asset(", "crates/iroha_core/src/kagemusha_wallet_v1/storage.rs::pub fn validate_row(", "crates/iroha_data_model/src/kagemusha/kagemusha_wallet_v1/identity.rs::impl KagemushaWalletSignerCertificateV1"]
  model := retainCertificate
  characterization := [cert_ok]
  effects := [cert_effects]
  authority := [cert_authority, cert_permissionless]

isi "iroha.kagemusha.wallet.ledger.v1" / "RetainCredential" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/kagemusha_wallet.rs::impl Execute for KagemushaWalletLedgerV1", "crates/iroha_core/src/smartcontracts/isi/kagemusha_wallet.rs::pub(crate) fn execute_with_verifier(", "crates/iroha_core/src/kagemusha_wallet_v1/wsv.rs::pub(crate) fn retain_credential(", "crates/iroha_core/src/kagemusha_wallet_v1/wsv.rs::fn insert_immutable(", "crates/iroha_core/src/kagemusha_wallet_v1/storage.rs::pub fn validate_row(", "crates/iroha_data_model/src/kagemusha/kagemusha_wallet_v1/identity.rs::impl KagemushaWalletCredentialV1", "crates/iroha_data_model/src/kagemusha/kagemusha_wallet_v1/identity.rs::impl KagemushaWalletCredentialBodyV1", "crates/iroha_data_model/src/kagemusha/kagemusha_wallet_v1/identity.rs::impl KagemushaWalletCertificateSetV1"]
  model := retainCredential
  characterization := [credential_ok]
  effects := [credential_effects]
  authority := [credential_authority, credential_permissionless]

end Iroha.Isi.Privacy.Wallet
