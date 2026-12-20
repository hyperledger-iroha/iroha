import Iroha.Isi.Privacy.WalletRedemption
import Iroha.Isi.Privacy.WalletNativePayout

/-! `ClaimFee` relays a committed Payment and pays the fee of its credit to the beneficiary that
the receiver's signed fee schedule fixes. The receiver's Request and the payer's credential come
from the ledger's own records, by the digests the Payment binds. Anybody may relay a claim. The
successor dispatch does not exclude it once Spartan programs exist. -/
namespace Iroha.Isi.Privacy.Wallet.Native.Fees
open WorldChecks

/-- Request fields that the Send package does not already carry. -/
structure PaymentRequest where
  payerAccount : Nat
  receiverAccount : Nat
  credentialHash : Nat
  scheduleHash : Nat
  policyEpoch : Nat
  policy : Nat
  acceptedTime : Nat
  setHash : Nat
  nonce : Nat
  signature : Nat

structure Claim where
  version : Nat
  paymentVersion : Nat
  request : PaymentRequest
  send : Package
  beneficiary : AccountId

/-- The predecessor lineage and the Send effect of a committed Payment. -/
def Claim.parts (x : Claim) : Option (Lineage × Send) :=
  match x.send.omega, x.send.statement.effect with
  | some o, .send s => some (o, s)
  | _, _ => none

/-- The retained originals completed with the body and signature that the Payment carries. -/
def Claim.completed (x : Claim) (o : Lineage) (s : Send) (r : Request) : Request :=
  let t := x.send.statement
  let q := x.request
  { r with
    version := x.paymentVersion, scheme := t.scheme, asset := t.asset
    payerWallet := o.wallet, payerAccount := q.payerAccount, sendOrdinal := s.ordinal
    receiverWallet := s.receiver, receiverAccount := q.receiverAccount
    credentialHash := q.credentialHash, amount := s.amount, scheduleHash := q.scheduleHash
    fee := s.fee, policyEpoch := q.policyEpoch, policy := q.policy
    acceptedTime := q.acceptedTime, setHash := q.setHash, nonce := q.nonce
    signature := q.signature }

/-- Digest of the complete Payment: request, payer key, payer credential and package. -/
def Claim.payment (x : Claim) (c : Environment) (o : Lineage) (s : Send) : Nat :=
  c.paymentId s.request o.paymentKey o.credential (c.packageDigest x.send)

/-- `KagemushaWalletPaymentV1::digests` and `KagemushaWalletFeeClaimV1::validate`: everything the
claim proves about itself before a ledger record is read. `q` is the carried Request. -/
def digestChecks (c : Environment) (x : Claim) (o : Lineage) (s : Send) (q : Request) : Checks :=
  [(decide (x.send.sigma.length ≤ 3520 ∧ o.proof.length ≤ 5120 ∧
      o.proof.length + x.send.sigma.length ≤ 8640), .malformed),
   (q.validTerms c.toHashes && q.payerWallet != 0 && q.payerAccount != 0 &&
      q.payerWallet != q.receiverWallet && c.signatureCanonical q.signature, .malformed),
   (x.send.signed c.toNative o.wallet o.paymentKey, .verification),
   (c.creditId q == s.credit && c.requestHash q.openForm == s.request, .malformed),
   (decide (q.acceptedTime ≤ s.lower ∧ q.policyEpoch ≤ o.policyEpoch), .malformed),
   (q.scheduleHash != 0 && q.fee != 0, .malformed)]

/-- `KagemushaWalletFeeClaimV1::verify` against the retained Request `r` and the payer's retained
credential. -/
def recordChecks (c : Environment) (reg : Registration) (x : Claim) (o : Lineage) (s : Send)
    (r : Request) (payer : Credential) (certs : List Certificate) : Checks :=
  let q := x.completed o s r
  let d := r.credential
  digestChecks c x o s q ++
  [(r.schedule.any (fun f => scheduleMatches c.toHashes q && f.scheme == q.scheme &&
      f.asset == q.asset && c.accountDigest x.beneficiary == some f.beneficiary), .malformed),
   (q.signature == r.signature && q.openForm == r.openForm && (r == r.openForm || q == r), .malformed),
   (d.valid c.toHashes, .malformed),
   (q.scheme == d.scheme && q.asset == d.asset && q.receiverWallet == d.wallet &&
      q.receiverAccount == d.account && q.credentialHash == c.credential d, .malformed),
   (exactSet c.toHashes q && c.setHash r.certs == some q.setHash, .malformed),
   (c.verifyRequest d.paymentKey q.openForm, .verification),
   (credentialTerms c.toHashes reg.scheme d r.certs, .verification),
   (r.schedule.all (fun f => r.certs.any (fun t => c.certificate t == f.signer && t.role.val == 1 &&
      c.verifySchedule t.key f)), .verification),
   (payer.valid c.toHashes && payer.scheme == q.scheme && payer.asset == q.asset &&
      payer.wallet == q.payerWallet && payer.account == q.payerAccount &&
      payer.paymentKey != d.paymentKey, .malformed),
   (c.credential payer == o.credential && payer.paymentKey == o.paymentKey, .malformed),
   (credentialTerms c.toHashes reg.scheme payer certs, .verification),
   (x.send.statement.valid c.toNative && x.send.statement.scheme == c.scheme reg.scheme &&
      x.send.statement.relation == reg.scheme.relation, .policy)]

/-- The retained Request and payer credential that the Payment names. -/
def inputs (x : Claim) (o : Lineage) (s : Send) (w : World State) :
    Option (Request × Credential × List Certificate) := do
  let scheme := x.send.statement.scheme
  let r ← ((walletWorld w).fam.requests (scheme, s.request)).join
  let (payer, certs) ← ((walletWorld w).fam.credentials (scheme, o.credential)).join
  return (r, payer, certs)

def checks (c : Environment) (selected : Bool) (scheme : Nat) (b : List UInt8)
    (decode : List UInt8 → Option Claim) (w : World State) : Checks :=
  let raw := (decode b).bind (fun x => x.parts.map (fun p => (x, p)))
  header selected false scheme b w.fam ++ [(raw.isSome, .malformed)] ++ raw.toList.flatMap fun (x, o, s) =>
    let reg := registration c.toHashes (walletWorld w) scheme x.send.statement.asset
    let row := inputs x o s w
    [(x.version == 1 && x.paymentVersion == 1 && x.send.versions, Err.malformed),
     (x.send.statement.scheme == scheme, Err.policy)] ++ quotaChecks w.fam.base.quota x.send ++
    [(reg.isSome, Err.notFound), (row.isSome, Err.notFound)] ++
    reg.toList.flatMap fun reg => row.toList.flatMap fun (r, payer, certs) =>
      recordChecks c reg x o s r payer certs ++ nativeChecks c w scheme reg x.send payer

def admitted (c : Environment) (scheme : Nat) (b : List UInt8) (dec : List UInt8 → Option Claim)
    (w : World State) : Option Admission := do
  let x ← dec b
  let (o, s) ← x.parts
  let reg ← registration c.toHashes (walletWorld w) scheme x.send.statement.asset
  return ⟨reg, x.send, ⟨s.credit, x.payment c o s, s.fee, x.beneficiary, none⟩⟩

/-- `ClaimFee`: pay the fee of one committed credit once from the reserve. -/
def exec (c : Environment) (selected : Bool) (a : AccountId) (scheme : Nat) (b : List UInt8)
    (d : List UInt8 → Option Claim) : Prog State Unit :=
  settle c true a (checks c selected scheme b d) (admitted c scheme b d)

theorem ok_iff {c selected a s b d w v} : (exec c selected a s b d).run w = .ok ((),v) ↔
    Pass (checks c selected s b d w) ∧ ∃ u, admitted c s b d w = some u ∧ ∃ p,
      Spartan.plan (payoutCodec c true) (projected w true) u.registration u.claim = .ok p ∧
      Settled c true a (charged w u.package) v p := settle_ok

theorem within (c selected a s b d) : (exec c selected a s b d).Within Effects.transfers :=
  settle_within _ _ _ _ _

/-- What a successful claim rested on: its parts, the registration and both retained records. -/
theorem verified (h : (exec c selected a scheme b d).run w = .ok ((),v)) :
    ∃ x o s reg r payer certs, d b = some x ∧ x.parts = some (o, s) ∧
      registration c.toHashes (walletWorld w) scheme x.send.statement.asset = some reg ∧
      inputs x o s w = some (r, payer, certs) ∧ Pass (recordChecks c reg x o s r payer certs) ∧
      Pass (nativeChecks c w scheme reg x.send payer) := by
  have pass := (ok_iff.mp h).1
  have parsed := pass _ (List.mem_append_left _ (List.mem_append_right _ (List.mem_singleton_self _)))
  obtain ⟨⟨x, o, s⟩, hraw⟩ := Option.isSome_iff_exists.mp parsed
  obtain ⟨x', hx, hp⟩ := Option.bind_eq_some_iff.mp hraw
  obtain ⟨p, hparts, hpair⟩ := Option.map_eq_some_iff.mp hp
  cases hpair
  have inner : ∀ q, q ∈ ([(x.version == 1 && x.paymentVersion == 1 && x.send.versions, Err.malformed),
      (x.send.statement.scheme == scheme, Err.policy)] ++ quotaChecks w.fam.base.quota x.send ++
      [((registration c.toHashes (walletWorld w) scheme x.send.statement.asset).isSome, Err.notFound),
       ((inputs x o s w).isSome, Err.notFound)] ++
      (registration c.toHashes (walletWorld w) scheme x.send.statement.asset).toList.flatMap fun reg =>
        (inputs x o s w).toList.flatMap fun (r, payer, certs) =>
          recordChecks c reg x o s r payer certs ++ nativeChecks c w scheme reg x.send payer) →
      q.1 = true := fun q hq => pass q (by
    unfold checks
    refine List.mem_append_right _ ?_
    rw [hraw]
    simpa using hq)
  have hreg := inner (_, Err.notFound) (by
    refine List.mem_append_left _ (List.mem_append_right _ ?_)
    exact List.mem_cons_self)
  have hrow := inner (_, Err.notFound) (by
    refine List.mem_append_left _ (List.mem_append_right _ ?_)
    exact List.mem_cons_of_mem _ (List.mem_singleton_self _))
  obtain ⟨reg, hreg⟩ := Option.isSome_iff_exists.mp hreg
  obtain ⟨⟨r, payer, certs⟩, hrow⟩ := Option.isSome_iff_exists.mp hrow
  have last : ∀ q ∈ recordChecks c reg x o s r payer certs ++ nativeChecks c w scheme reg x.send payer,
      q.1 = true := fun q hq => inner q (by
    refine List.mem_append_right _ ?_
    simp only [hreg, hrow, Option.toList_some, List.flatMap_cons, List.flatMap_nil, List.append_nil]
    exact hq)
  exact ⟨x, o, s, reg, r, payer, certs, hx, hparts, hreg, hrow,
    fun q hq => last q (List.mem_append_left _ hq), fun q hq => last q (List.mem_append_right _ hq)⟩

/-- Only the beneficiary that the receiver's retained, signed schedule names can be paid, and the
payer's own key signed the committed Send. -/
theorem authority (h : (exec c selected a scheme b d).run w = .ok ((),v)) :
    ∃ x o s r f, d b = some x ∧ x.parts = some (o, s) ∧ r.schedule = some f ∧
      c.accountDigest x.beneficiary = some f.beneficiary ∧ f.quote s.amount = some s.fee ∧
      c.verifyReceipt o.paymentKey o.wallet x.send = true ∧
      c.verifyRequest r.credential.paymentKey (x.completed o s r).openForm = true := by
  obtain ⟨x, o, s, reg, r, payer, certs, hx, hp, _, _, hrec, _⟩ := verified h
  have hsched := hrec (_, Err.malformed) (by
    unfold recordChecks
    exact List.mem_append_right _ List.mem_cons_self)
  have hreq := hrec (c.verifyRequest r.credential.paymentKey (x.completed o s r).openForm, .verification)
    (by simp [recordChecks])
  have hsigned := hrec (x.send.signed c.toNative o.wallet o.paymentKey, .verification)
    (by simp [recordChecks, digestChecks])
  obtain ⟨f, hf, hall⟩ : ∃ f, r.schedule = some f ∧
      (scheduleMatches c.toHashes (x.completed o s r) && f.scheme == (x.completed o s r).scheme &&
        f.asset == (x.completed o s r).asset &&
        c.accountDigest x.beneficiary == some f.beneficiary) = true := by
    cases hs : r.schedule with
    | none => simp [hs] at hsched
    | some f => exact ⟨f, rfl, by simpa [hs] using hsched⟩
  simp only [Bool.and_eq_true, beq_iff_eq] at hall
  have hq : f.quote s.amount = some s.fee := by
    have hm := hall.1.1.1
    simp only [scheduleMatches, Claim.completed, hf, Bool.and_eq_true, beq_iff_eq] at hm
    exact hm.2
  refine ⟨x, o, s, r, f, hx, hp, hf, hall.2, hq, ?_, hreq⟩
  exact (Bool.and_eq_true_iff.mp hsigned).2

theorem conservation (h : (exec c selected a scheme b d).run w = .ok ((),v)) :
    v.ledger.supply = w.ledger.supply := (within _ _ _ _ _ _).supply_eq rfl rfl rfl h

/-- One fee per credit: once the credit's payout row exists, every further claim leaves the ledger
unchanged. -/
theorem paid_once (h : (exec c selected a scheme b d).run w = .ok ((),v))
    (hx : d b = some x) (hp : x.parts = some (o, s))
    (hr : registration c.toHashes (walletWorld w) scheme x.send.statement.asset = some reg)
    (paid : w.fam.feePayouts (c.scheme reg.scheme, s.credit) = some cell) :
    v.ledger = w.ledger := by
  obtain ⟨_, u, hu, p, hplan, hset⟩ := ok_iff.mp h
  simp only [admitted, hx, hp, hr, Option.bind_eq_bind, Option.bind_some, Option.pure_def,
    Option.some.injEq] at hu
  subst hu
  have hnone : p = none := by
    have hcell : (projected w true).fam.payouts
        ((payoutCodec c true).scheme reg.scheme, s.credit) = some cell := paid
    simp only [Spartan.plan, hcell, bind, Except.bind] at hplan
    repeat' first | split at hplan | contradiction
    all_goals first | (cases hplan; rfl) | (simp_all; done)
  subst hnone
  exact (settled_retry hset).trans rfl

/-- The indexed producer publishes the movement and accounting atomically.
A successful attempt identifies its precise plan. The additional stage may
refuse, and every accepted stage preserves principal and the root count. -/
theorem indexed_principal (h : (exec c selected a s b d).run w = .ok ((),v)) :
    ∃ u, admitted c s b d w = some u ∧ ∃ p,
      Spartan.plan (payoutCodec c true) (projected w true) u.registration u.claim = .ok p ∧
      Settled c true a (charged w u.package) v p ∧
      Redemption.Conserves false (p.map fun row => row.payout.amount) := by
  obtain ⟨_,u,hu,p,hp,settled⟩ := (ok_iff ..).1 h
  exact ⟨u,hu,p,hp,settled,Redemption.conserves _ _⟩

isi "iroha.kagemusha.wallet.ledger.v1" / "ClaimFee" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/kagemusha_wallet.rs::impl Execute for KagemushaWalletLedgerV1",
    "crates/iroha_core/src/smartcontracts/isi/kagemusha_wallet.rs::pub(crate) fn execute_with_verifier(",
    "crates/iroha_core/src/smartcontracts/isi/kagemusha_wallet.rs::pub(crate) fn dispatch_spartan_ledger(",
    "crates/iroha_core/src/kagemusha_wallet_v1/redemption.rs::fn change(",
    "crates/iroha_core/src/kagemusha_wallet_v1/redemption.rs::pub(super) fn stage(",
    "crates/iroha_core/src/kagemusha_wallet_v1/redemption.rs::pub(super) fn validate_index_row(",
    "crates/iroha_core/src/kagemusha_wallet_v1/ledger.rs::pub fn pay_fee(",
    "crates/iroha_core/src/kagemusha_wallet_v1/ledger.rs::fn prior_payout(",
    "crates/iroha_core/src/kagemusha_wallet_v1/wsv.rs::fn fee_inputs(",
    "crates/iroha_core/src/kagemusha_wallet_v1/wsv.rs::fn apply(&mut self, batch: Batch)",
    "crates/iroha_core/src/kagemusha_wallet_v1/artifacts.rs::impl NativePackageVerifier for LedgerVerifier",
    "crates/iroha_data_model/src/kagemusha/kagemusha_wallet_v1/ledger.rs::impl KagemushaWalletFeeClaimV1",
    "crates/iroha_data_model/src/kagemusha/kagemusha_wallet_v1/messages.rs::impl KagemushaWalletPaymentV1",
    "crates/iroha_data_model/src/kagemusha/kagemusha_wallet_v1/messages.rs::fn require_request_payer_v1(",
    "crates/iroha_core/src/smartcontracts/isi/asset.rs::pub(crate) fn execute_verified_kagemusha_movements("]
  model := exec
  characterization := [ok_iff]
  effects := [within]
  authority := [authority]
  conservation := [indexed_principal,conservation]
  invariant := [paid_once]
  property := [verified]

end Iroha.Isi.Privacy.Wallet.Native.Fees
