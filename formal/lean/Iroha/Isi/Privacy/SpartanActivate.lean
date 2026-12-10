import Iroha.Isi.Privacy.SpartanContext

/-! Verified Bootstrap packages bind the submitted wallet id and the signing account.
A retry preserves the previous load counter and never reopens a closed incarnation. -/
namespace Iroha.Isi.Privacy.Spartan
open WorldChecks

def receipt (q : Request) (v : Activation) : Wallet.Record := ⟨q.asset,.active,v.package,0⟩

def activationChecks (c : Crypto) (a : AccountId) (q : Request) (wallet : Nat) (w : World State) : Checks :=
  let proof := result c.activationProof c w q
  entryChecks c w q (some wallet) ++ [(proof.isSome,.verification)] ++
  proof.toList.flatMap fun v =>
    [(c.accountDigest a == some v.account && v.wallet == wallet,.unauthorized)] ++
    match w.fam.wallets (q.scheme,wallet) with
    | some none => [(false,.malformed)]
    | some (some old) => [(Wallet.validRecord q.scheme wallet old,.malformed),
      (old.asset == q.asset && old.activation == v.package,.alreadyExists), (old.phase != .abandoned,.policy)]
    | none => [(c.encodeWallet q.scheme wallet (receipt q v),.malformed),
      (Wallet.validRecord q.scheme wallet (receipt q v),.malformed)]

def activationAfter (c : Crypto) (q : Request) (wallet : Nat) (w : World State) : State :=
  let s := {w.fam with quota := charge w.fam.quota q.claim.length}
  let k := (q.scheme,wallet)
  match s.wallets k, result c.activationProof c w q with
  | none, some v => {s with wallets := putRow s.wallets k (some (some (receipt q v)))}
  | _,_ => s

def activate (c : Crypto) (a : AccountId) (q : Request) (wallet : Nat) : Prog State Unit :=
  applyTables (activationChecks c a q wallet) (activationAfter c q wallet)

theorem activate_ok {c a q k w w'} : (activate c a q k).run w = .ok ((),w') ↔
    Pass (activationChecks c a q k w) ∧ w' = {w with fam := activationAfter c q k w} := tables_ok ..

theorem activate_within (c a q k) : (activate c a q k).Within Effects.tables := tables_within _ _

theorem activate_authority (h : (activate c a q k).run w = .ok ((),w')) :
    ∃ v, result c.activationProof c w q = some v ∧ c.accountDigest a = some v.account ∧ v.wallet = k := by
  have hg := activate_ok.mp h |>.1
  have hp := hg ((result c.activationProof c w q).isSome,.verification) (by simp [activationChecks])
  cases hv : result c.activationProof c w q with
  | none => simp [hv] at hp
  | some v =>
    have ha := hg (c.accountDigest a == some v.account && v.wallet == k,.unauthorized)
      (by simp [activationChecks,hv])
    exact ⟨v,rfl,by simpa using ha⟩

theorem retry_keeps_wallet (h : (activate c a q k).run w = .ok ((),w'))
    (present : w.fam.wallets (q.scheme,k) = some old) : w'.fam.wallets (q.scheme,k) = some old := by
  obtain ⟨_,rfl⟩ := activate_ok.mp h
  simp [activationAfter,present]

isi "iroha.kagemusha.spartan.activate.v1" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/kagemusha_wallet.rs::impl Execute for iroha_data_model::isi::kagemusha_wallet::spartan::ActivateKagemushaSpartanV1",
    "crates/iroha_core/src/kagemusha_wallet_v1/spartan.rs::pub(crate) fn activate(",
    "crates/iroha_core/src/kagemusha_wallet_v1/spartan.rs::fn mounted(",
    "crates/iroha_core/src/kagemusha_wallet_v1/spartan.rs::fn selects(",
    "crates/iroha_core/src/runtime/catalog/kagemusha_spartan.rs::pub(crate) fn spartan_composition(",
    "crates/iroha_core/src/runtime/catalog/kagemusha_spartan.rs::pub(super) fn compile_kagemusha_spartan(",
    "crates/iroha_core/src/runtime/catalog/additions.rs::pub const KAGEMUSHA_SPARTAN: Addition",
    "crates/iroha_data_model/src/runtime/mod.rs::pub const KAGEMUSHA_SPARTAN_WIRE_IDS: [&str; 3] = [",
    "crates/iroha_core/src/state.rs::pub(crate) fn register_kagemusha_suffix_proofs(",
    "crates/iroha_core/src/kagemusha_wallet_v1/ledger.rs::pub(super) fn activate_verified(",
    "crates/iroha_core/src/kagemusha_wallet_v1/wsv.rs::fn apply(&mut self, batch: Batch)"]
  model := activate
  characterization := [activate_ok]
  effects := [activate_within]
  authority := [activate_authority]
  invariant := [retry_keeps_wallet]

end Iroha.Isi.Privacy.Spartan
