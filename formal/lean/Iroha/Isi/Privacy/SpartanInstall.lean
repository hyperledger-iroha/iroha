import Iroha.Isi.Privacy.SpartanContext

/-! A manager who controls the registered reserve may install exactly one signed program set
per scheme. Identical retries return before the new-admission and mount checks. -/
namespace Iroha.Isi.Privacy.Spartan
open WorldChecks

def management (r : Wallet.Registration) : Perm := ⟨"CanManageKagemushaWallet",[r.asset.definition.id]⟩

def installChecks (c : Crypto) (a : AccountId) (i : Install) (w : World State) : Checks :=
  let r := Wallet.registration c.toHashes (project w) i.scheme i.asset
  [(selects w.fam.selected .install,.policy), (w.fam.tx.isSome,.policy), (r.isSome,.notFound),
   (r.any (fun x => x.reserve == a && w.authz.holds a (management x)),.unauthorized)] ++
  match w.fam.programs i.scheme with
  | some old => [(old == i,.alreadyExists)]
  | none => [(redemption w.fam.selected,.policy)] ++ r.toList.flatMap (fun reg => mountChecks c w.fam reg i)

def installAfter (i : Install) (w : World State) : State :=
  if (w.fam.programs i.scheme).isSome then w.fam else
    {w.fam with programs := putRow w.fam.programs i.scheme (some i)}

def install (c : Crypto) (a : AccountId) (i : Install) : Prog State Unit :=
  applyTables (installChecks c a i) (installAfter i)

theorem install_ok {c a i w w'} : (install c a i).run w = .ok ((),w') ↔
    Pass (installChecks c a i w) ∧ w' = {w with fam := installAfter i w} := tables_ok ..

theorem install_within (c a i) : (install c a i).Within Effects.tables := tables_within _ _

theorem install_authority (h : (install c a i).run w = .ok ((),w')) :
    ∃ r, Wallet.registration c.toHashes (project w) i.scheme i.asset = some r ∧
      r.reserve = a ∧ w.authz.holds a (management r) = true := by
  have hg := install_ok.mp h |>.1
  let r := Wallet.registration c.toHashes (project w) i.scheme i.asset
  have ha := hg (r.any (fun x => x.reserve == a && w.authz.holds a (management x)),.unauthorized)
    (by simp [installChecks,r])
  cases hr : Wallet.registration c.toHashes (project w) i.scheme i.asset with
  | none => simp [r,hr] at ha
  | some reg => exact ⟨reg,rfl,by simpa [r,hr] using ha⟩

theorem install_immutable (h : (install c a i).run w = .ok ((),w'))
    (old : w.fam.programs k = some program) : w'.fam.programs k = some program := by
  obtain ⟨_,rfl⟩ := install_ok.mp h
  by_cases hi : (w.fam.programs i.scheme).isSome
  · simp [installAfter,hi,old]
  · have hk : k ≠ i.scheme := fun e => (by subst k; simp [old] at hi)
    simp [installAfter,hi,putRow,hk,old]

isi "iroha.kagemusha.spartan.programs.install.v1" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/kagemusha_wallet.rs::wallet::spartan::install(state, authority, self)",
   "crates/iroha_core/src/kagemusha_wallet_v1/spartan.rs::pub(crate) fn install(",
   "crates/iroha_core/src/kagemusha_wallet_v1/spartan.rs::fn mounted(",
   "crates/iroha_core/src/kagemusha_wallet_v1/spartan.rs::fn selects(",
   "crates/iroha_core/src/runtime/catalog/kagemusha_spartan.rs::pub(crate) fn spartan_composition(",
   "crates/iroha_core/src/runtime/catalog/kagemusha_spartan.rs::pub(super) fn compile_kagemusha_spartan(",
   "crates/iroha_core/src/runtime/catalog/additions.rs::pub const KAGEMUSHA_SPARTAN: Addition",
   "crates/iroha_data_model/src/runtime/mod.rs::pub const KAGEMUSHA_SPARTAN_WIRE_IDS: [&str; 3] = [",
   "crates/iroha_core/src/kagemusha_wallet_v1/spartan.rs::pub(crate) fn redemption_available(",
   "crates/iroha_core/src/runtime/obligations.rs::pub(crate) fn can_admit_with_completion(",
   "crates/iroha_core/src/kagemusha_wallet_v1/wsv.rs::pub(super) fn require_verifier_manager("]
  model := install
  characterization := [install_ok]
  effects := [install_within]
  authority := [install_authority]
  invariant := [install_immutable]

end Iroha.Isi.Privacy.Spartan
