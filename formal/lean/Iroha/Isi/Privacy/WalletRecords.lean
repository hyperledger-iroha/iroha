import Iroha.Isi.Privacy.Protocol
import Iroha.Isi.Privacy.WalletClosed

/-! The KAGEMUSHA transaction overlay and permanent wallet and signer-certificate rows.
A double option distinguishes a missing row from bytes rejected by the canonical decoder.
For rows with a size bound, that decoder includes the corresponding frame-size limit.
The model uses the typed controller and UUID bit encodings for their equality and scope. -/

namespace Iroha.Isi.Privacy.Wallet

structure Scheme where
  version : Nat
  network : Nat
  root : Nat
  relation : Nat
  provider : Nat
  deriving DecidableEq

structure Asset where
  version : Nat
  definition : AssetDefId
  incarnation : Nat
  scale : Nat
  deriving DecidableEq

structure Registration where
  scheme : Scheme
  asset : Asset
  reserve : AccountId
  scope : Scope
  deriving DecidableEq

inductive Phase where
  | active | abandoned | closed
  deriving DecidableEq

structure Record where
  asset : Nat
  phase : Phase
  activation : Nat
  nextLoad : Nat
  deriving DecidableEq

structure Certificate where
  version : Nat
  scheme : Nat
  role : Fin 4
  key : Nat
  /-- Original certificate serial number. -/
  serial : Nat
  signature : Nat
  deriving DecidableEq

structure Evidence where
  digest : Nat
  time : Nat
  facts : Nat
  osPatch : Nat
  vendorPatch : Nat
  bootPatch : Nat
  deriving DecidableEq

inductive EvidenceKind where
  | tee | strongbox | apple
  deriving DecidableEq

structure Credential where
  version : Nat
  scheme : Nat
  asset : Nat
  wallet : Nat
  account : Nat
  paymentKey : Nat
  provider : Nat
  kind : EvidenceKind
  enrollmentEvidence : Evidence
  fresh : Evidence
  app : Nat
  controls : Nat
  maxResponse : Nat
  enrollment : Nat
  issued : Nat
  renewal : Nat
  expiry : Nat
  issuer : Nat
  signature : Nat
  deriving DecidableEq

structure FeeSchedule where
  version : Nat
  scheme : Nat
  asset : Nat
  id : Nat
  beneficiary : Nat
  rate : Nat
  fixedFee : Nat
  minimum : Nat
  maximum : Nat
  roundUp : Bool
  signer : Nat
  signature : Nat
  deriving DecidableEq

structure Request where
  version : Nat
  scheme : Nat
  asset : Nat
  payerWallet : Nat
  payerAccount : Nat
  sendOrdinal : Nat
  receiverWallet : Nat
  receiverAccount : Nat
  credentialHash : Nat
  amount : Nat
  scheduleHash : Nat
  fee : Nat
  policyEpoch : Nat
  policy : Nat
  acceptedTime : Nat
  setHash : Nat
  nonce : Nat
  credential : Credential
  schedule : Option FeeSchedule
  certs : List Certificate
  signature : Nat
  deriving DecidableEq

structure Control where
  version : Nat
  scheme : Nat
  asset : Nat
  wallet : Nat
  /-- The other constructors carry Bootstrap or CloseLoads package material. -/
  abandon : Bool
  enrollment : Nat
  generation : Nat
  marker : Nat
  nonce : Nat
  deriving DecidableEq

structure Abandonment where
  version : Nat
  control : Control
  key : Nat
  challenge : Nat
  signature : Nat
  deriving DecidableEq

structure Hashes where
  scheme : Scheme → Nat
  asset : Asset → Nat
  keyValid : Nat → Bool
  signatureCanonical : Nat → Bool
  provider : Nat
  certificate : Certificate → Nat
  verifyCertificate : Nat → Certificate → Bool
  enrollment : Nat → Nat → Nat
  wallet : Nat → Nat → Nat → Nat → Nat
  verifyControl : Nat → Control → Nat → Bool
  encodeWallet : Nat → Nat → Record → Bool
  encodeCert : Certificate → Bool
  fieldCanonical : Nat → Bool
  credential : Credential → Nat
  verifyCredential : Nat → Credential → Bool
  encodeCredential : Credential → List Certificate → Bool
  scheduleHash : FeeSchedule → Nat
  setHash : List Certificate → Option Nat
  requestHash : Request → Nat
  verifyRequest : Nat → Request → Bool
  verifySchedule : Nat → FeeSchedule → Bool
  encodeRequest : Request → Bool

abbrev Cell (α : Type) := Option (Option α)

structure State where
  network : Nat
  tx : Option Nat
  restricted : AssetDefId → Bool
  /-- Direct home maps to the data space and the pinned incarnation. -/
  directHome : AssetDefId → Cell (DataSpaceId × Nat)
  /-- Owning domain's data space alias. -/
  domainHome : AssetDefId → Option String
  catalog : String → Option DataSpaceId
  incarnation : AssetDefId → Option Nat
  registrations : Nat × Nat → Cell Registration
  wallets : Nat × Nat → Cell Record
  certificates : Nat × Nat → Cell Certificate
  credentials : Nat × Nat → Cell (Credential × List Certificate)
  requests : Nat × Nat → Cell Request

def marked (n : Nat) : Bool := n % 2 == 1 && n != 1

def Scheme.valid (s : Scheme) (c : Hashes) : Bool := s.version == 1 && marked s.network &&
  c.keyValid s.root && s.relation != 0 && s.provider == c.provider

def Asset.valid (r : Asset) : Bool :=
  let uuid := r.definition.id
  r.version == 1 && (uuid / 2^76) % 16 == 4 && (uuid / 2^62) % 4 == 2 &&
  marked r.incarnation && decide (r.scale ≤ 28)

def homeMatches (s : State) (r : Registration) : Bool :=
  let d := r.asset.definition
  match s.restricted d, r.scope with
  | false, .global => true
  | true, .dataspace h =>
    h.id != 0 && match s.directHome d, s.domainHome d with
    | some (some (direct,inc)), none =>
      direct == h && marked inc && s.incarnation d == some inc
    | none, some dom => dom.toLower != "universal" && s.catalog dom == some h
    | _, _ => false
  | _, _ => false

def validRegistration (c : Hashes) (scheme asset : Nat) (r : Registration) : Bool :=
  scheme != 0 && asset != 0 && r.scheme.valid c && r.asset.valid &&
  c.scheme r.scheme == scheme && c.asset r.asset == asset

def registration (c : Hashes) (w : World State) (scheme asset : Nat) : Option Registration := do
  let r ← (w.fam.registrations (scheme,asset)).join
  if !validRegistration c scheme asset r || r.scheme.network != w.fam.network then none else
  let spec ← w.ledger.spec r.asset.definition
  let inc ← w.fam.incarnation r.asset.definition
  if inc != r.asset.incarnation || spec.scale.getD maxScale != r.asset.scale ||
      !homeMatches w.fam r then none else some r

def validRecord (scheme wallet : Nat) (r : Record) : Bool :=
  scheme != 0 && wallet != 0 && r.asset != 0 &&
    match r.phase with
    | .abandoned => r.activation == 0 && r.nextLoad == 0
    | _ => r.activation != 0

def Abandonment.valid (p : Abandonment) (c : Hashes) : Bool :=
  let b := p.control
  p.version == 1 && c.keyValid p.key && p.challenge != 0 && b.version == 1 &&
  b.scheme != 0 && b.asset != 0 && b.wallet != 0 && b.nonce != 0 && b.abandon &&
  b.enrollment != 0 && b.marker != 0 && b.generation != 0 && c.signatureCanonical p.signature &&
  b.enrollment == c.enrollment p.challenge p.key &&
  b.wallet == c.wallet b.scheme b.asset p.key b.enrollment && c.verifyControl p.key b p.signature

def abandonPlan (c : Hashes) (w : World State) (p : Abandonment) : Option State := do
  let b := p.control
  let _ ← registration c w b.scheme b.asset
  let k := (b.scheme,b.wallet)
  match w.fam.wallets k with
  | some (some old) =>
    if validRecord b.scheme b.wallet old && old.phase == .abandoned && old.asset == b.asset then
      some w.fam else none
  | some none => none
  | none =>
    let r := Record.mk b.asset .abandoned 0 0
    if c.encodeWallet b.scheme b.wallet r && validRecord b.scheme b.wallet r then
      some {w.fam with wallets := putRow w.fam.wallets k (some (some r))} else none

/-- Payload decoding is bounded canonical Norito. The signature is checked under the enclosed
payment key; the transaction submitter may relay a valid signed abandonment. -/
def abandon (c : Hashes) (_a : AccountId) (scheme : Nat) (bytes : List UInt8)
    (decode : List UInt8 → Option Abandonment) : Prog State Unit := do
  let w ← view
  require (scheme != 0) .malformed
  require w.fam.tx.isSome .policy
  require (decide (bytes.length ≤ 1024)) .malformed
  let p ← expect (decode bytes) .malformed
  require (p.version == 1 && p.control.version == 1 && p.control.scheme == scheme) .malformed
  require (p.valid c) .verification
  setFam (← expect (abandonPlan c w p) .policy)

theorem abandon_ok (c : Hashes) (a : AccountId) (s : Nat) (b : List UInt8)
    (d : List UInt8 → Option Abandonment) (w w' : World State) :
    (abandon c a s b d).run w = .ok ((),w') ↔
    (s != 0) = true ∧ w.fam.tx.isSome = true ∧ b.length ≤ 1024 ∧
    ∃ p, d b = some p ∧ p.version = 1 ∧ p.control.version = 1 ∧ p.control.scheme = s ∧
      p.valid c = true ∧ ∃ t, abandonPlan c w p = some t ∧ w' = {w with fam := t} := by
  isi_ok [abandon]

theorem abandon_effects (c : Hashes) (a : AccountId) (s : Nat) (b : List UInt8) (d) :
    (abandon c a s b d).Within Effects.tables := by unfold abandon; effects

theorem abandon_authority {c a s b d w w'} (h : (abandon c a s b d).run w = .ok ((),w')) :
    ∃ p, d b = some p ∧ c.verifyControl p.key p.control p.signature = true := by
  obtain ⟨_,_,_,p,hd,_,_,_,hv,_⟩ := (abandon_ok ..).1 h
  exact ⟨p,hd,(Bool.and_eq_true_iff.mp hv).2⟩

theorem abandon_permissionless (a : AccountId) {c a₀ s b d w w'}
    (h : (abandon c a₀ s b d).run w = .ok ((),w')) : (abandon c a s b d).run w = .ok ((),w') := h

isi "iroha.kagemusha.wallet.ledger.v1" / "Abandon" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/kagemusha_wallet.rs::impl Execute for KagemushaWalletLedgerV1", "crates/iroha_core/src/smartcontracts/isi/kagemusha_wallet.rs::pub(crate) fn execute_with_verifier(", "crates/iroha_core/src/kagemusha_wallet_v1/ledger.rs::pub fn abandon(", "crates/iroha_core/src/kagemusha_wallet_v1/wsv.rs::fn apply(&mut self, batch: Batch)", "crates/iroha_core/src/kagemusha_wallet_v1/wsv.rs::fn require_asset(", "crates/iroha_core/src/kagemusha_wallet_v1/storage.rs::pub fn validate_row(", "crates/iroha_data_model/src/kagemusha/kagemusha_wallet_v1/ledger.rs::impl KagemushaWalletAbandonmentV1"]
  model := abandon
  characterization := [abandon_ok]
  effects := [abandon_effects]
  authority := [abandon_authority, abandon_permissionless]

end Iroha.Isi.Privacy.Wallet
