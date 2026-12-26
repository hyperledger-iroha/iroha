import Iroha.Isi.Privacy.WalletCertificates

/-! KAGEMUSHA request retention. All payer-dependent fields are cleared before validating and
retaining the signed receiver terms, its exact credential and its complete certificate set. -/

namespace Iroha.Isi.Privacy.Wallet

def Request.openForm (r : Request) : Request :=
  {r with payerWallet := 0, payerAccount := 0, sendOrdinal := 0}

def Request.validTerms (c : Hashes) (r : Request) : Bool :=
  r.version == 1 && [r.scheme,r.asset,r.receiverWallet,r.receiverAccount,r.nonce,r.credentialHash,r.setHash].all (· != 0) &&
  [r.credentialHash,r.setHash,r.scheduleHash,r.policy].all c.fieldCanonical &&
  r.amount != 0 && decide (r.amount+r.fee < 2^128) &&
  (r.policyEpoch == 0) == (r.policy == 0) && (r.scheduleHash != 0 || r.fee == 0)

def FeeSchedule.quote (f : FeeSchedule) (q : Nat) : Option Nat :=
  let n := q*f.rate
  let raw := f.fixedFee + n/10000 + (if f.roundUp && n%10000 != 0 then 1 else 0)
  if f.rate ≤ 10000 ∧ f.minimum ≤ f.maximum ∧ raw < 2^128 then
    some (min f.maximum (max f.minimum raw)) else none

def scheduleMatches (c : Hashes) (r : Request) : Bool :=
  match r.schedule with
  | none => r.scheduleHash == 0
  | some f =>
    f.version == 1 && f.scheme != 0 && f.asset != 0 && f.beneficiary != 0 && f.signer != 0 &&
    c.fieldCanonical f.signer && c.signatureCanonical f.signature &&
    f.scheme == r.scheme && f.asset == r.asset && c.scheduleHash f == r.scheduleHash &&
    f.quote r.amount == some r.fee

def exactSet (c : Hashes) (r : Request) : Bool :=
  let required := (r.credential.issuer, 0) :: r.schedule.toList.map (fun f => (f.signer,1))
  setValid c r.certs && r.certs.all (fun t => required.contains (c.certificate t,t.role.val)) &&
  required.all (fun (h,role) => r.certs.any fun t => c.certificate t == h && t.role.val == role &&
    t.scheme == r.scheme)

def requestChecks (c : Hashes) (s : State) (reg : Registration) (r : Request) :
    List (Bool × Err) :=
  let p := r.credential
  let cs := r.certs
  [(r.validTerms c, .malformed), (r == r.openForm, .malformed), (p.valid c, .malformed),
   (r.scheme == p.scheme && r.asset == p.asset && r.receiverWallet == p.wallet &&
     r.receiverAccount == p.account && r.credentialHash == c.credential p, .malformed),
   (scheduleMatches c r, .malformed), (exactSet c r && c.setHash cs == some r.setHash, .malformed),
   (c.verifyRequest p.paymentKey r, .verification), (credentialTerms c reg.scheme p cs, .verification),
   (r.schedule.all (fun f => cs.any (fun t => c.certificate t == f.signer && t.role.val == 1 &&
       c.verifySchedule t.key f)), .verification),
   (c.encodeRequest r && c.requestHash r != 0, .malformed),
   (c.encodeCredential p cs && c.credential p != 0, .malformed),
   (cs.all (encodableCert c), .malformed),
   ((s.requests (r.scheme,c.requestHash r)).all (· == some r), .alreadyExists),
   ((s.credentials (p.scheme,c.credential p)).all (· == some (p,cs)), .alreadyExists),
   (cs.all (certAvailable s c), .alreadyExists)]

def requestAfter (c : Hashes) (s : State) (r : Request) : State :=
  putCredential c {s with requests := putRow s.requests (r.scheme,c.requestHash r) (some (some r))}
    r.credential r.certs

def retainRequest (c : Hashes) (_a : AccountId) (scheme : Nat) (b : List UInt8)
    (decode : List UInt8 → Option Request) : Prog State Unit := do
  let w ← view
  require (scheme != 0) .malformed
  require w.fam.tx.isSome .policy
  require (decide (b.length ≤ 2048)) .malformed
  let original ← expect (decode b) .malformed
  require (original.scheme == scheme) .malformed
  let r := original.openForm
  let reg ← expect (registration c w scheme r.asset) .policy
  checkAll (requestChecks c w.fam reg r)
  setFam (requestAfter c w.fam r)

theorem request_ok (c : Hashes) (a : AccountId) (s : Nat) (b : List UInt8) (d) (w w' : World State) :
    (retainRequest c a s b d).run w = .ok ((),w') ↔
    (s != 0) = true ∧ w.fam.tx.isSome = true ∧ b.length ≤ 2048 ∧
    ∃ p, d b = some p ∧ p.scheme = s ∧ ∃ reg, registration c w s p.asset = some reg ∧
      (∀ q ∈ requestChecks c w.fam reg p.openForm, q.1 = true) ∧
      w' = {w with fam := requestAfter c w.fam p.openForm} := by
  isi_ok [retainRequest,checkAll_ok]
  rfl

theorem request_effects (c : Hashes) (a : AccountId) (s : Nat) (b : List UInt8) (d) :
    (retainRequest c a s b d).Within Effects.tables := by
  unfold retainRequest; effects [checkAll_within]

theorem request_authority {c a s b d w w'} (h : (retainRequest c a s b d).run w = .ok ((),w')) :
    ∃ r, d b = some r ∧ c.verifyRequest r.credential.paymentKey r.openForm = true := by
  obtain ⟨_,_,_,r,hr,_,_,_,hg,_⟩ := (request_ok ..).1 h
  exact ⟨r,hr,hg (_, .verification) (by simp [requestChecks,Request.openForm])⟩

theorem request_permissionless (who : AccountId) {c a s b d w w'}
    (h : (retainRequest c a s b d).run w = .ok ((),w')) :
    (retainRequest c who s b d).run w = .ok ((),w') := h

isi "iroha.kagemusha.wallet.ledger.v1" / "RetainRequest" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/kagemusha_wallet.rs::impl Execute for KagemushaWalletLedgerV1", "crates/iroha_core/src/smartcontracts/isi/kagemusha_wallet.rs::pub(crate) fn execute_with_verifier(", "crates/iroha_core/src/kagemusha_wallet_v1/wsv.rs::pub(crate) fn retain_request(", "crates/iroha_core/src/kagemusha_wallet_v1/wsv.rs::fn insert_immutable(", "crates/iroha_core/src/kagemusha_wallet_v1/storage.rs::pub fn validate_row(", "crates/iroha_data_model/src/kagemusha/kagemusha_wallet_v1/messages.rs::impl KagemushaWalletRequestV1", "crates/iroha_data_model/src/kagemusha/kagemusha_wallet_v1/messages.rs::fn validate_request_parts_v1(", "crates/iroha_data_model/src/kagemusha/kagemusha_wallet_v1/policy.rs::impl KagemushaWalletFeeScheduleBodyV1"]
  model := retainRequest
  characterization := [request_ok]
  effects := [request_effects]
  authority := [request_authority, request_permissionless]

end Iroha.Isi.Privacy.Wallet
