import Iroha.Isi.Privacy.WalletRedemption
import Iroha.Isi.Privacy.WalletNativePayout

namespace Iroha.Isi.Privacy.Wallet.Native.Unloading
open WorldChecks

structure Claim where
  version : Nat
  package : Package
  credential : Credential
  certificates : List Certificate
  account : AccountId
  charge : Option (ChargeQuote × AccountId)

def terms (c : Environment) (x : Claim) : Option Terms := do
  let .unload u := x.package.statement.effect | none
  let d := x.credential
  guard (x.version == 1 && d.valid c.toHashes && exactCerts c.toNative d x.certificates (x.charge.map (·.1.signer)))
  guard (c.accountDigest x.account == some d.account)
  match x.charge with
  | none => guard (u.quote == 0)
  | some (quote,beneficiary) =>
    guard (u.quote != 0 && quote.valid c.toHashes && quote.scheme == d.scheme && quote.asset == d.asset)
    guard (c.quote.digest quote == u.quote && quote.terms false d.wallet u.ordinal u.amount u.charge)
    guard (c.accountDigest beneficiary == some quote.beneficiary)
  guard (x.package.forCredential c.toNative d)
  return u

def admitted (c : Environment) (scheme : Nat) (bytes : List UInt8) (dec : List UInt8 → Option Claim)
    (w : World State) : Option Admission := do
  let x ← dec bytes
  let u ← terms c x
  let r ← registration c.toHashes (walletWorld w) scheme x.credential.asset
  return ⟨r,x.package,⟨u.nullifier,c.packageDigest x.package,u.amount,x.account,
    x.charge.map (fun (quote,b) => (b,quote.online))⟩⟩

def checks (c : Environment) (selected : Bool) (scheme : Nat) (b : List UInt8)
    (decode : List UInt8 → Option Claim) (w : World State) : Checks :=
  let raw := decode b
  header selected true scheme b w.fam ++ [(raw.isSome,.malformed)] ++ raw.toList.flatMap fun x =>
    let d := x.credential
    let r := registration c.toHashes (walletWorld w) scheme d.asset
    [(x.version == 1 && d.version == 1 && x.package.versions && x.charge.all (·.1.version == 1) &&
      x.certificates.all (·.version == 1),Err.malformed), (d.scheme == scheme,Err.policy),
     ((terms c x).isSome,Err.malformed)] ++ quotaChecks w.fam.base.quota x.package ++ [(r.isSome,Err.notFound)] ++
    r.toList.flatMap fun reg =>
      [(credentialTerms c.toHashes reg.scheme d x.certificates,Err.verification),
       (x.charge.all (fun (quote,_) => x.certificates.any (quote.verified c.toHashes c.quote reg.scheme)),Err.verification),
       (x.package.statement.relation == reg.scheme.relation,Err.policy)] ++ nativeChecks c w scheme reg x.package d

def exec (c : Environment) (selected : Bool) (a : AccountId) (scheme : Nat) (b : List UInt8)
    (d : List UInt8 → Option Claim) :=
  settle c false a (checks c selected scheme b d) (admitted c scheme b d)

theorem ok_iff {c selected a s b d w v} : (exec c selected a s b d).run w = .ok ((),v) ↔
    Pass (checks c selected s b d w) ∧ ∃ u, admitted c s b d w = some u ∧ ∃ p,
      Spartan.plan (payoutCodec c false) (projected w false) u.registration u.claim = .ok p ∧
      Settled c false a (charged w u.package) v p := settle_ok

theorem within (c selected a s b d) : (exec c selected a s b d).Within Effects.transfers :=
  settle_within _ _ _ _ _

theorem authority (h : (exec c selected a s b d).run w = .ok ((),v)) :
    ∃ x, d b = some x ∧ c.accountDigest x.account = some x.credential.account := by
  obtain ⟨_,u,hu,_⟩ := ok_iff.mp h
  simp only [admitted, Option.bind_eq_bind, Option.bind_eq_some_iff] at hu
  obtain ⟨x, hx, t, ht, _⟩ := hu
  refine ⟨x, hx, ?_⟩
  unfold terms at ht
  split at ht
  · simp only [Option.bind_eq_bind, Option.bind_eq_some_iff] at ht
    obtain ⟨_, _, _, hg, _⟩ := ht
    simpa [guard] using hg
  · contradiction

theorem conservation (h : (exec c selected a s b d).run w = .ok ((),v)) :
    v.ledger.supply = w.ledger.supply := (within _ _ _ _ _ _).supply_eq rfl rfl rfl h

/-- The indexed producer publishes the movement and accounting atomically.
A successful attempt identifies its precise plan. The additional stage may
refuse, and every accepted stage preserves principal and the root count. -/
theorem indexed_principal (h : (exec c selected a s b d).run w = .ok ((),v)) :
    ∃ u, admitted c s b d w = some u ∧ ∃ p,
      Spartan.plan (payoutCodec c false) (projected w false) u.registration u.claim = .ok p ∧
      Settled c false a (charged w u.package) v p ∧
      Redemption.Conserves false (p.map fun row => row.payout.amount) := by
  obtain ⟨_,u,hu,p,hp,settled⟩ := (ok_iff ..).1 h
  exact ⟨u,hu,p,hp,settled,Redemption.conserves _ _⟩

isi "iroha.kagemusha.wallet.ledger.v1" / "Unload" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/kagemusha_wallet.rs::impl Execute for KagemushaWalletLedgerV1",
    "crates/iroha_core/src/smartcontracts/isi/kagemusha_wallet.rs::pub(crate) fn execute_with_verifier(",
    "crates/iroha_core/src/kagemusha_wallet_v1/redemption.rs::fn change(",
    "crates/iroha_core/src/kagemusha_wallet_v1/redemption.rs::pub(super) fn stage(",
    "crates/iroha_core/src/kagemusha_wallet_v1/redemption.rs::pub(super) fn validate_index_row(",
    "crates/iroha_core/src/kagemusha_wallet_v1/ledger.rs::pub fn pay_unload(",
    "crates/iroha_core/src/kagemusha_wallet_v1/ledger.rs::pub(super) fn settle_unload(",
    "crates/iroha_core/src/kagemusha_wallet_v1/artifacts.rs::impl NativePackageVerifier for LedgerVerifier",
    "crates/iroha_data_model/src/kagemusha/kagemusha_wallet_v1/ledger.rs::impl KagemushaWalletUnloadClaimV1",
    "crates/iroha_core/src/smartcontracts/isi/asset.rs::pub(crate) fn execute_verified_kagemusha_movements("]
  model := exec
  characterization := [ok_iff]
  effects := [within]
  authority := [authority]
  conservation := [indexed_principal,conservation]

end Iroha.Isi.Privacy.Wallet.Native.Unloading
