import Iroha.Isi.Registry.MultisigRegisterCatalog

/-! No registration takes over an identity. Under every selection a registration names the identity
its specification derives, and a fresh one moves no bond entitlement, owned object or alias lease.
The selection keeps only its TTL rule. -/
namespace Iroha.Isi.Registry.MultisigRegister
open Iroha.Isi.Account.Rekey
open Iroha.Isi.Account.Rekey.Whole (Codec)
open Signatory (controller)

/-- Entitlements, owner columns and alias leases. -/
structure Same (a b : Whole.State) : Prop where
  bonds : b.bonds = a.bonds
  owners : b.owners = a.owners
  leases : b.leases = a.leases

theorem members_same {c who r} {x y : World Whole.State} (h : (members c who r).run x = .ok ((),y)) :
    Same x.fam y.fam := by
  simp only [members,bind_ok_iff,modifyFam_ok_iff,Whole.lift_ok,view_ok_iff,setFam_ok_iff] at h
  obtain ⟨⟨⟩,_,rfl,⟨⟩,_,⟨q,_,rfl⟩,_,_,⟨rfl,rfl⟩,rfl⟩ := h
  exact ⟨rfl,rfl,rfl⟩

theorem created_same {charge c who i} {w m : World State} (h : Created charge c who i w m) : Same w.fam.whole m.fam.whole := by
  obtain ⟨n,_,rfl⟩ := h
  exact ⟨rfl,rfl,rfl⟩

theorem anchored_ok {c i} (h : anchored c i = .ok ()) :
    ∃ ctl, controller c.members.toNativeCodec i.spec = .ok ctl ∧ c.members.account ctl = i.account := by
  simp only [anchored] at h
  obtain ⟨ctl,hc,g⟩ := Whole.bind_ok h
  exact ⟨ctl,hc,beq_iff_eq.1 (Whole.check_ok g)⟩

/-- Under every selection every successful registration names the identity its specification
derives. -/
theorem anchor_derived {charge c who i} {w v : World State}
    (h : (exec charge c who i).run w = .ok ((),v)) :
    ∃ ctl, controller c.members.toNativeCodec i.spec = .ok ctl ∧ c.members.account ctl = i.account := by
  obtain ⟨ha,_,_⟩ := (exec_ok ..).1 h
  exact anchored_ok ha

/-- Under every selection any other anchor is refused, whoever signs. -/
theorem foreign_anchor_refused {charge c who i} {w : World State}
    (foreign : ∀ ctl, controller c.members.toNativeCodec i.spec = .ok ctl → c.members.account ctl ≠ i.account)
    (v : World State) : (exec charge c who i).run w ≠ .ok ((),v) := fun h => by
  obtain ⟨ctl,hc,e⟩ := anchor_derived h
  exact foreign ctl hc e

/-- Under every selection a fresh registration moves no bond entitlement, owned object or alias
lease of any identity. -/
theorem fresh_moves_nothing {charge c who i} {w v : World State}
    (h : (exec charge c who i).run w = .ok ((),v))
    (new : w.ledger.account i.account = false) :
    Same w.fam.whole v.fam.whole := by
  obtain ⟨_,_,⟨live,_⟩ | ⟨_,_,_,m,hm,y,hy,rfl⟩⟩ := (exec_ok ..).1 h
  · rw [new] at live; cases live
  have a := created_same hm
  have b := members_same hy
  exact ⟨b.bonds.trans a.bonds,b.owners.trans a.owners,b.leases.trans a.leases⟩

/-- Under the successor only the account itself changes the TTL of its registration. -/
theorem replay_ttl {charge c who i} {w v : World State} (h : (exec charge c who i).run w = .ok ((),v))
    (sel : w.fam.derived = true) (live : w.ledger.account i.account = true) (other : who ≠ i.account) :
    ∃ r, Native.read c.members.toNativeCodec (Whole.nativeWorld (wholeWorld w)) i.account = .ok (some r) ∧
      r.spec.ttl = i.spec.ttl := by
  obtain ⟨_,_,⟨_,r,hr,_⟩ | ⟨no,_⟩⟩ := (exec_ok ..).1 h
  · rw [sel] at hr
    simp only [replayed] at hr
    obtain ⟨_,_,g3⟩ := Whole.bind_ok hr
    obtain ⟨o,ho,g4⟩ := Whole.bind_ok g3
    obtain ⟨p,hp,g5⟩ := Whole.bind_ok g4
    obtain ⟨_,_,g6⟩ := Whole.bind_ok g5
    obtain ⟨_,_,g7⟩ := Whole.bind_ok g6
    obtain ⟨_,ht,_⟩ := Whole.bind_ok g7
    have e : o = some p := by
      cases o with
      | none => cases hp
      | some q => cases hp; rfl
    have t := Whole.check_ok ht
    simp [other] at t
    exact ⟨p,by rw [ho,e],t⟩
  · rw [live] at no; cases no

isi "iroha.custom" / "Register" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/multisig.rs::fn execute_register(",
    "crates/iroha_core/src/runtime/multisig_registration.rs::pub(crate) fn selected(",
    "crates/iroha_core/src/smartcontracts/isi/multisig.rs::fn validate_registration(",
    "crates/iroha_core/src/smartcontracts/isi/multisig.rs::fn recorded_multisig_policy(",
    "crates/iroha_core/src/smartcontracts/isi/multisig.rs::fn reconcile_multisig_transition(",
    "crates/iroha_core/src/smartcontracts/isi/multisig.rs::fn persist_multisig_account_state(",
    "crates/iroha_core/src/smartcontracts/isi/multisig.rs::fn materialize_missing_signatory_accounts(",
    "crates/iroha_core/src/smartcontracts/isi/multisig.rs::fn configure_roles(",
    "crates/iroha_core/src/smartcontracts/isi/domain/asset_alias_scope.rs::pub(crate) fn register_account(",
    "crates/iroha_core/src/smartcontracts/isi/domain/asset_alias_scope.rs::fn ensure_registration_controller(",
    "crates/iroha_core/src/smartcontracts/isi/domain/asset_alias_scope.rs::fn ensure_revealed_controller_admitted(",
    "crates/iroha_core/src/smartcontracts/isi/account_admission.rs::pub(crate) fn apply_multisig_registration_limits(",
    "crates/iroha_core/src/executor/root_scope.rs::pub fn execution_root_scope(",
    "crates/iroha_core/src/state.rs::pub(crate) fn record_account_controller("]
  model := exec
  characterization := [exec_ok]
  effects := [exec_within]
  authority := [fresh_permissionless]
  conservation := [conservation]
  invariant := [replay_immutable, record, backed]
  property := [anchor_derived, foreign_anchor_refused, fresh_moves_nothing, replay_ttl]

end Iroha.Isi.Registry.MultisigRegister
