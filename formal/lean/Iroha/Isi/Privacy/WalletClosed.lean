import Iroha.Core.Catalog

/-! The active KAGEMUSHA wallet implementation rejects the three suffix operations before
reading the scheme, transaction hash, verifier installation, or any suffix or payout row.
The governed successor dispatch forwards all three to the same unconditional refusal. -/

namespace Iroha.Isi.Privacy.Wallet

inductive Suffix where
  | beginStage | appendStage | finalizeStage

/-- The common unconditional branch also covers malformed inputs and every caller. -/
def closed {σ : Type} (_ : Suffix) (_ : AccountId) (_scheme : Nat) (_payload : List UInt8) :
    Prog σ Unit := fail .closed

theorem suffix_refusal {σ : Type} (v : Suffix) (a : AccountId) (s : Nat)
    (p : List UInt8) (w : World σ) : (closed v a s p).run w = .error .closed := rfl

theorem suffix_effects {σ : Type} (v : Suffix) (a : AccountId) (s : Nat) (p : List UInt8) :
    (closed (σ := σ) v a s p).Within Effects.none := trivial

isi "iroha.kagemusha.wallet.ledger.v1" / "SuffixUnloadBegin" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/kagemusha_wallet.rs::impl Execute for KagemushaWalletLedgerV1", "crates/iroha_core/src/smartcontracts/isi/kagemusha_wallet.rs::pub(crate) fn execute_with_verifier(", "crates/iroha_core/src/smartcontracts/isi/kagemusha_wallet.rs::pub(crate) fn dispatch_spartan_ledger("]
  model := closed
  refusal := [suffix_refusal]
  effects := [suffix_effects]

isi "iroha.kagemusha.wallet.ledger.v1" / "SuffixUnloadAppend" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/kagemusha_wallet.rs::impl Execute for KagemushaWalletLedgerV1", "crates/iroha_core/src/smartcontracts/isi/kagemusha_wallet.rs::pub(crate) fn execute_with_verifier(", "crates/iroha_core/src/smartcontracts/isi/kagemusha_wallet.rs::pub(crate) fn dispatch_spartan_ledger("]
  model := closed
  refusal := [suffix_refusal]
  effects := [suffix_effects]

isi "iroha.kagemusha.wallet.ledger.v1" / "SuffixUnloadFinalize" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/kagemusha_wallet.rs::impl Execute for KagemushaWalletLedgerV1", "crates/iroha_core/src/smartcontracts/isi/kagemusha_wallet.rs::pub(crate) fn execute_with_verifier(", "crates/iroha_core/src/smartcontracts/isi/kagemusha_wallet.rs::pub(crate) fn dispatch_spartan_ledger("]
  model := closed
  refusal := [suffix_refusal]
  effects := [suffix_effects]

end Iroha.Isi.Privacy.Wallet
