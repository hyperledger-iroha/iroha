import Iroha.Isi.Privacy.WalletPackTypes
import Iroha.Isi.Privacy.WalletRegister
import Iroha.Isi.Privacy.WorldChecks

/-! Ledger installation compares complete original row bytes. A second installation for the
same scheme can only retain identical bytes, including the authorizing asset and manifest. -/
namespace Iroha.Isi.Privacy.Wallet.Packs
open WorldChecks

structure State extends Wallet.State where
  /-- True when the selected instruction implementation dispatches through dispatch_spartan_ledger. -/
  spartanDispatch : Bool
  spartan : Nat → Bool
  rows : Nat → Option Bytes

def base (w : World State) : World Wallet.State := ⟨w.ledger,w.authz,w.fam.toState⟩

def value (scheme asset manifest : Nat) (bytes : Bytes) : Installation := ⟨1,scheme,asset,manifest,bytes⟩

def checks (c : Codec) (a : AccountId) (s asset m : Nat) (bytes : Bytes) (w : World State) : Checks :=
  let registration := Wallet.registration c.toHashes (base w) s asset
  let install := value s asset m bytes
  let encoded := c.encodeRow install
  let prior := w.fam.rows s
  [(!(w.fam.spartanDispatch && w.fam.spartan s),.alreadyExists), (s != 0,.malformed),
   (w.fam.tx.isSome,.policy), (registration.isSome,.notFound),
   (registration.any (fun r => a == r.reserve && w.ledger.account a && w.authz.holds a (Registry.management r)),.unauthorized),
   (registration.any (fun r => mount c s install == some r.scheme),.verification),
   (encoded.isSome,.malformed),
   (encoded.any (fun b => (decodeRow c s b).isSome),.malformed),
   (prior.all (fun b => (decodeRow c s b).isSome),.malformed), (prior.all (some · == encoded),.alreadyExists)]

def after (c : Codec) (s asset m : Nat) (bytes : Bytes) (w : World State) :=
  {w.fam with rows := putRow w.fam.rows s (c.encodeRow (value s asset m bytes))}

def install (c : Codec) (a : AccountId) (s asset m : Nat) (bytes : Bytes) : Prog State Unit :=
  applyTables (checks c a s asset m bytes) (after c s asset m bytes)

theorem success (c a s asset m bytes) (w w' : World State) : (install c a s asset m bytes).run w = .ok ((),w') ↔
    Pass (checks c a s asset m bytes w) ∧ w' = {w with fam := after c s asset m bytes w} := tables_ok _ _ _ _

theorem effects_bounded (c a s asset m bytes) : (install c a s asset m bytes).Within Effects.tables :=
  tables_within _ _

theorem authority (h : (install c a s asset m bytes).run w = .ok ((),w')) :
    ∃ r, Wallet.registration c.toHashes (base w) s asset = some r ∧
      a = r.reserve ∧ w.ledger.account a ∧ w.authz.holds a (Registry.management r) := by
  have hg := ((success ..).mp h).1
  have ha := hg ((Wallet.registration c.toHashes (base w) s asset).any (fun r =>
    a == r.reserve && w.ledger.account a && w.authz.holds a (Registry.management r)),.unauthorized) (by simp [checks])
  simpa [Option.any_eq_true, and_assoc] using ha

theorem authenticated (h : (install c a s asset m bytes).run w = .ok ((),w')) :
    ∃ r, Wallet.registration c.toHashes (base w) s asset = some r ∧
      mount c s (value s asset m bytes) = some r.scheme := by
  have hg := ((success ..).mp h).1
  have hm := hg ((Wallet.registration c.toHashes (base w) s asset).any (fun r =>
    mount c s (value s asset m bytes) == some r.scheme),.verification) (by simp [checks])
  simpa [Option.any_eq_true] using hm

theorem permanent_step (h : (install c a s asset m bytes).run w = .ok ((),w'))
    (prior : w.fam.rows k = some original) : w'.fam.rows k = some original := by
  obtain ⟨hg,rfl⟩ := (success ..).mp h
  by_cases he : k = s
  · subst k
    have g := hg ((w.fam.rows s).all (some · == c.encodeRow (value s asset m bytes)),.alreadyExists) (by simp [checks])
    simp [prior] at g
    simp [after,putRow,← g]
  · simpa [after,putRow,he] using prior

inductive Reachable (initial : World State) : World State → Prop
  | start : Reachable initial initial
  | step : Reachable initial w → (install c a s asset m bytes).run w = .ok ((),w') → Reachable initial w'

theorem reachable_permanent (h : Reachable initial w) (prior : initial.fam.rows k = some original) :
    w.fam.rows k = some original := by
  induction h with
  | start => exact prior
  | step _ hs ih => exact permanent_step hs ih

isi "iroha.kagemusha.wallet.ledger.v1" / "InstallVerifierPack" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/kagemusha_wallet.rs::impl Execute for KagemushaWalletLedgerV1",
    "crates/iroha_core/src/smartcontracts/isi/kagemusha_wallet.rs::pub(crate) fn dispatch_spartan_ledger(",
    "crates/iroha_core/src/kagemusha_wallet_v1/wsv.rs::pub(crate) fn install_verifier_pack(",
    "crates/iroha_core/src/kagemusha_wallet_v1/wsv.rs::pub(super) fn require_verifier_manager(",
    "crates/iroha_core/src/kagemusha_wallet_v1/wsv.rs::fn insert_immutable(",
    "crates/iroha_core/src/kagemusha_wallet_v1/artifacts.rs::impl VerifierInstallation {",
    "crates/iroha_core_zk/src/kagemusha_wallet_artifacts_v1.rs::pub fn load_verifier(",
    "crates/iroha_core_zk/src/kagemusha_wallet_artifacts_v1.rs::fn inventory_transcript(",
    "crates/iroha_core_zk/src/kagemusha_wallet_artifacts_v1.rs::fn parse_artifact<C: PastaCurve>(",
    "crates/iroha_core_zk/src/kagemusha_wallet_proofs_v1.rs::impl RuntimeBindings {",
    "crates/iroha_data_model/src/kagemusha/kagemusha_wallet_v1/identity.rs::impl KagemushaWalletArtifactManifestV1 {",
    "crates/iroha_data_model/src/kagemusha/kagemusha_wallet_v1/verifying_keys.rs::impl KagemushaWalletVerifyingKeyAllowlistV1 {"]
  model := install
  characterization := [success]
  effects := [effects_bounded]
  authority := [authority]
  invariant := [authenticated,permanent_step]

end Iroha.Isi.Privacy.Wallet.Packs
