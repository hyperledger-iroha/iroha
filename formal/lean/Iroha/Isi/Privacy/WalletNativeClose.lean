import Iroha.Isi.Privacy.WalletNative

namespace Iroha.Isi.Privacy.Wallet.Native.Close

def exec (c : Environment) (selected : Bool) (a : AccountId) (s : Nat) (b : List UInt8)
    (d : List UInt8 → Option Lifecycle) := lifecycle c selected false a s b d

theorem ok_iff {c selected a s b d w v} : (exec c selected a s b d).run w = .ok ((),v) ↔
    WorldChecks.Pass (lifecycleChecks c selected false s b d w) ∧
    v = {w with fam := lifecycleAfter c false b d w} := lifecycle_ok

theorem within (c selected a s b d) : (exec c selected a s b d).Within Effects.tables :=
  lifecycle_within _ _ _ _ _ _ _

theorem authority (h : (exec c selected a s b d).run w = .ok ((),v)) :
    ∃ x, d b = some x ∧ c.controlSignature x.credential.paymentKey x.control = true := control_authority h

theorem relay (other : AccountId) (h : (exec c selected a s b d).run w = .ok ((),v)) :
    (exec c selected other s b d).run w = .ok ((),v) := h

theorem closes_only_at_issued_ordinal (h : (exec c selected a s b d).run w = .ok ((),v))
    (hx : d b = some x) (hr : registration c.toHashes (walletWorld w) s x.credential.asset = some reg)
    (old : existingWallet w.fam x = some (some row)) : row.nextLoad = x.package.statement.nextLoad := by
  have hg := ok_iff.mp h |>.1
  have hv := hg (row.nextLoad == x.package.statement.nextLoad,.policy)
    (by simp [lifecycleChecks,hx,hr,recordChecks,old])
  simpa using hv

isi "iroha.kagemusha.wallet.ledger.v1" / "CloseLoads" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/kagemusha_wallet.rs::impl Execute for KagemushaWalletLedgerV1",
    "crates/iroha_core/src/smartcontracts/isi/kagemusha_wallet.rs::pub(crate) fn execute_with_verifier(",
    "crates/iroha_core/src/smartcontracts/isi/kagemusha_wallet.rs::pub(crate) fn dispatch_spartan_ledger(",
    "crates/iroha_core/src/kagemusha_wallet_v1/ledger.rs::pub fn close_loads(",
    "crates/iroha_core/src/kagemusha_wallet_v1/artifacts.rs::impl NativePackageVerifier for LedgerVerifier",
    "crates/iroha_core/src/state.rs::pub(crate) fn register_kagemusha_package_proof(",
    "crates/iroha_core/src/kagemusha_wallet_v1/wsv.rs::fn apply(&mut self, batch: Batch)",
    "crates/iroha_data_model/src/kagemusha/kagemusha_wallet_v1/state.rs::impl KagemushaWalletPackageV1"]
  model := exec
  characterization := [ok_iff]
  effects := [within]
  authority := [authority,relay]
  invariant := [closes_only_at_issued_ordinal]

end Iroha.Isi.Privacy.Wallet.Native.Close
