import Iroha.Isi.Privacy.SpartanMovement
import Iroha.Isi.Privacy.SpartanActivate
import Iroha.Isi.Privacy.SpartanInstall

/-! An authenticated Unload is freely relayable. Its nullifier selects one permanent payout
for its scheme. The original source and amount make an exact retry idempotent, including
after a final payment emptied the reserve. All amount fields in a claim are unsigned u128
minor units; Core movements use the universal scale. -/
namespace Iroha.Isi.Privacy.Spartan
open WorldChecks

def numeric : Lens State Iroha.Isi.Asset.Numeric.State where
  get := State.numeric
  put s n := {s with numeric := n}
  get_put := by intros; rfl
  put_put := by intros; rfl
  put_get := by intros; rfl

def reserveKey (r : Wallet.Registration) : AssetKey := ⟨r.reserve,r.asset.definition,r.scope⟩

def amounts (u : Unload) : List (AccountId × Nat) :=
  let net := u.amount - ((u.charge.map Prod.snd).getD 0)
  (if net == 0 then [] else [(u.account,net)]) ++ u.charge.toList

theorem split_amount (u : Unload) (bound : (u.charge.map Prod.snd).getD 0 ≤ u.amount) :
    ((amounts u).map Prod.snd).sum = u.amount := by
  unfold amounts
  cases hc : u.charge with
  | none => simp [hc] at bound ⊢; split <;> simp_all
  | some p =>
    obtain ⟨a,n⟩ := p
    simp [hc] at bound ⊢
    split <;> simp_all <;> omega

structure Payment where
  payout : Payout
  scheme : Nat
  binding : List UInt8
  reserve : AssetKey
  legs : List Movement.Leg

def validPayout (scheme nullifier : Nat) (p : Payout) : Bool :=
  scheme != 0 && nullifier != 0 && p.nullifier == nullifier && p.source != 0 && p.tx != 0 &&
    p.amount != 0 && decide (p.amount < 2^128)

def plan (c : Crypto) (w : World State) (reg : Wallet.Registration) (u : Unload) :
    Except Err (Option Payment) := do
  let s := w.fam
  let scheme := c.scheme reg.scheme
  let asset := c.asset reg.asset
  let key := (scheme,u.nullifier)
  if let some cell := s.payouts key then
    let prior ← Asset.lookup cell .malformed
    Asset.check (validPayout scheme u.nullifier prior) .malformed
    Asset.check (prior.source == u.source && prior.amount == u.amount) .alreadyExists
    return none
  let tx ← Asset.lookup s.tx .policy
  let row : Payout := ⟨u.nullifier,u.source,u.amount,tx⟩
  Asset.check ((u.charge.map Prod.snd).getD 0 ≤ u.amount) .arithmetic
  let _ ← Asset.lookup (Wallet.registration c.toHashes (project w) scheme asset)
  let encoded ← Asset.lookup (c.payoutFrame scheme row) .malformed
  Asset.check (encoded.length ≤ 512 && validPayout scheme u.nullifier row) .malformed
  let k := reserveKey reg
  Movement.reserve s.numeric.custody k
  let recipients := amounts u
  let transfers ← recipients.mapM fun (a,minor) => do
    Asset.check (minor != 0)
    let q := minor * 10 ^ (maxScale - reg.asset.scale)
    Asset.check (representable q) .arithmetic
    return ((k,{k with account := a},q) : Movement.Leg)
  let binding ← Asset.lookup (c.movementBinding scheme asset tx encoded) .malformed
  return some ⟨row,scheme,binding,k,transfers⟩

def publish (s : State) (p : Payment) : State :=
  {s with payouts := putRow s.payouts (p.scheme,p.payout.nullifier) (some (some p.payout))}

def moves (c : Crypto) (a : AccountId) (p : Payment) (s : State) :=
  Movement.exec (fun fragments legs => c.movementHash s.headerHash fragments s.entrypoint p.binding a legs)
    p.binding a p.reserve true p.legs

def pay (c : Crypto) (a : AccountId) (p : Option Payment) : Prog State Unit := do
  match p with
  | none => pure ()
  | some p =>
    let w ← view
    (moves c a p w.fam).lift numeric
    let paid ← view
    setFam (publish paid.fam p)

def Charged (w : World State) (q : Request) : World State :=
  {w with fam := {w.fam with quota := charge w.fam.quota q.claim.length}}

def unload (c : Crypto) (a : AccountId) (q : Request) : Prog State Unit := do
  let w ← view
  check (entryChecks c w q none)
  let reg ← expect (sources c w q).1 .notFound
  setFam (Charged w q).fam
  let u ← expect (result c.unloadProof c w q) .verification
  let p ← Asset.readResult (plan c w reg u)
  pay c a p

def Paid (c : Crypto) (a : AccountId) (w v : World State) : Option Payment → Prop
  | none => v = w
  | some p => ∃ after, (moves c a p w.fam).run ⟨w.ledger,w.authz,w.fam.numeric⟩ = .ok ((),after) ∧
    v = ⟨after.ledger,after.authz,publish {w.fam with numeric := after.fam} p⟩

theorem pay_ok {c a p w v} : (pay c a p).run w = .ok ((),v) ↔ Paid c a w v p := by
  cases p with
  | none => simp [pay,Paid,eq_comm]
  | some p =>
    simp [pay,Paid,Prog.run_lift,numeric]
    cases hm : (moves c a p w.fam).run ⟨w.ledger,w.authz,w.fam.numeric⟩ with
    | error e => simp
    | ok y => obtain ⟨⟨⟩,m⟩ := y; simp [eq_comm]

theorem unload_ok {c a q w v} : (unload c a q).run w = .ok ((),v) ↔
    Pass (entryChecks c w q none) ∧ ∃ reg, (sources c w q).1 = some reg ∧
    ∃ u, result c.unloadProof c w q = some u ∧ ∃ p, plan c w reg u = .ok p ∧ Paid c a (Charged w q) v p := by
  isi_ok [unload,check_ok,Asset.readResult_ok,pay_ok,Charged]

theorem pay_within (c a p) : (pay c a p).Within Effects.transfers := by
  cases p with
  | none => exact Prog.Within.pure _
  | some p =>
    unfold pay
    effects [fun (w : World State) => Prog.Within.lift numeric
      (Movement.within (fun f ls => c.movementHash w.fam.headerHash f w.fam.entrypoint p.binding a ls)
        p.binding a p.reserve true p.legs)]

theorem unload_within (c a q) : (unload c a q).Within Effects.transfers := by
  unfold unload
  effects [check_within,Asset.readResult_within,pay_within]

theorem unload_authority (h : (unload c a q).run w = .ok ((),v)) :
    ∃ u, result c.unloadProof c w q = some u := by
  obtain ⟨_,_,_,u,hu,_⟩ := unload_ok.mp h
  exact ⟨u,hu⟩

theorem conservation (h : (unload c a q).run w = .ok ((),v)) :
    v.ledger.supply = w.ledger.supply := (unload_within _ _ _).supply_eq rfl rfl rfl h

theorem balance_conservation (h : (unload c a q).run w = .ok ((),v))
    (hn : ks.Nodup) (hk : ∀ y ∈ touchedKeys ((unload c a q).trace w), y ∈ ks)
    (hb : w.ledger.Backed ks) (d : AssetDefId) : v.ledger.total d ks = w.ledger.total d ks :=
  (unload_within _ _ _).total_eq rfl rfl rfl h hn hk hb d

theorem retry_preserves_balances (h : (unload c a q).run w = .ok ((),v))
    (hr : (sources c w q).1 = some reg) (hu : result c.unloadProof c w q = some u)
    (old : w.fam.payouts (c.scheme reg.scheme,u.nullifier) = some cell) : v.ledger = w.ledger := by
  obtain ⟨_,r,h₁,x,h₂,p,hp,hpaid⟩ := unload_ok.mp h
  rw [hr] at h₁
  rw [hu] at h₂
  cases h₁
  cases h₂
  simp only [plan,old,Bind.bind, Except.bind] at hp
  repeat first | split at hp | contradiction
  cases hp
  change v = Charged w q at hpaid
  rw [hpaid]
  rfl

theorem fresh_nullifier (hp : plan c w r u = .ok (some p)) :
    w.fam.payouts (p.scheme,p.payout.nullifier) = none := by
  cases hc : w.fam.payouts (c.scheme r.scheme,u.nullifier) with
  | some cell =>
    simp only [plan,hc,Bind.bind,Except.bind] at hp
    repeat first | split at hp | contradiction
    cases hp
  | none =>
    simp only [plan,hc,Bind.bind,Except.bind] at hp
    repeat first | split at hp | contradiction
    cases hp
    exact hc

theorem unload_payout_retained (h : (unload c a q).run w = .ok ((),v))
    (old : w.fam.payouts k = some cell) : v.fam.payouts k = some cell := by
  obtain ⟨_,r,_,u,_,p,hp,hpaid⟩ := unload_ok.mp h
  cases p with
  | none =>
    change v = Charged w q at hpaid
    rw [hpaid]
    exact old
  | some p =>
    obtain ⟨m,_,rfl⟩ := hpaid
    have empty := fresh_nullifier hp
    have hk : k ≠ (p.scheme,p.payout.nullifier) := fun e => by
      rw [e,empty] at old
      contradiction
    simp only [publish,Charged,putRow,if_neg hk,old]

isi "iroha.kagemusha.spartan.unload.v1" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/kagemusha_wallet.rs::impl Execute for iroha_data_model::isi::kagemusha_wallet::spartan::UnloadKagemushaSpartanV1",
    "crates/iroha_core/src/kagemusha_wallet_v1/spartan.rs::pub(crate) fn unload(",
    "crates/iroha_core/src/kagemusha_wallet_v1/spartan.rs::fn mounted(",
    "crates/iroha_core/src/kagemusha_wallet_v1/spartan.rs::fn selects(",
    "crates/iroha_core/src/runtime/catalog/kagemusha_spartan.rs::pub(crate) fn spartan_composition(",
    "crates/iroha_core/src/runtime/catalog/kagemusha_spartan.rs::pub(super) fn compile_kagemusha_spartan(",
    "crates/iroha_core/src/runtime/catalog/additions.rs::pub const KAGEMUSHA_SPARTAN: Addition",
    "crates/iroha_data_model/src/runtime/mod.rs::pub const KAGEMUSHA_SPARTAN_WIRE_IDS: [&str; 3] = [",
    "crates/iroha_core/src/kagemusha_wallet_v1/ledger.rs::pub(super) fn settle_unload(",
    "crates/iroha_core/src/kagemusha_wallet_v1/ledger.rs::fn prior_payout(",
    "crates/iroha_core/src/kagemusha_wallet_v1/wsv.rs::fn apply(&mut self, batch: Batch)",
    "crates/iroha_core/src/kagemusha_wallet_v1/storage.rs::pub fn validate_row(",
    "crates/iroha_core/src/smartcontracts/isi/asset.rs::pub(crate) fn execute_verified_kagemusha_movements(",
    "crates/iroha_core/src/smartcontracts/isi/asset.rs::impl PreparedNumericAssetMovementBatch"]
  model := unload
  characterization := [unload_ok]
  effects := [unload_within]
  authority := [unload_authority]
  conservation := [conservation,balance_conservation]
  invariant := [retry_preserves_balances,unload_payout_retained]

end Iroha.Isi.Privacy.Spartan
