import Iroha.Isi.Registry.MultisigRegisterCatalog

/-! The baseline registration rekeys an identity that nobody proved to control. Under the successor
a registration names the derived identity and moves nothing. -/
namespace Iroha.Isi.Registry.MultisigRegister
open Iroha.Isi.Account.Rekey
open Iroha.Isi.Account.Rekey.Whole (Codec)
open Signatory (Ready controller)

/-- Lease rows after the migration: each planned record replaces its storage row. -/
def movedLeases (s : Leases.Namespace) (jobs : List Leases.Job) : Leases.Namespace :=
  {s with rows := s.rows.map fun (key,r) =>
    (key,((jobs.find? (fun j => j.2.1 == key)).map (fun j => j.2.2)).or r)}

theorem rekey_tables {c old new home} {w v : World Whole.State} (h : Whole.Rekeyed c old new home w v) :
    (∃ rs, Bonds.applyEntitlements new (Bonds.toMove w.fam.bonds old) w.fam.bonds.rights = .ok rs ∧
      v.fam.bonds.rights = rs) ∧ ∃ plan, Preflight.scan c.pre (Whole.preflightView w) old new home = .ok plan ∧
      v.fam.leases = movedLeases w.fam.leases plan.jobs := by
  obtain ⟨r,hp,m,hm,n,_,t,_,rs,hr,rfl⟩ := h
  have f := (Whole.settled_between hm).frame
  have hb : m.fam.bonds = w.fam.bonds := by rw [f]
  have hl : m.fam.leases = w.fam.leases := by rw [f]
  refine ⟨⟨rs,?_,rfl⟩,r.plan,hp.scan,?_⟩
  · rw [← hb]; exact hr
  · show movedLeases m.fam.leases r.plan.jobs = _
    rw [hl]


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

theorem created_same {who i} {w m : World State} (h : Created who i w m) : Same w.fam.whole m.fam.whole := by
  obtain ⟨n,_,rfl⟩ := h
  exact ⟨rfl,rfl,rfl⟩

theorem derived_prior {c i w r} (h : derived c i w = .ok r) : r.prior = r.next := by
  simp only [derived] at h
  obtain ⟨_,_,g1⟩ := Whole.bind_ok h
  obtain ⟨_,_,g2⟩ := Whole.bind_ok g1
  obtain ⟨_,_,g3⟩ := Whole.bind_ok g2
  obtain ⟨_,_,g4⟩ := Whole.bind_ok g3
  clear h g1 g2 g3
  split at g4
  · cases g4; rfl
  · obtain ⟨_,_,g5⟩ := Whole.bind_ok g4
    obtain ⟨_,_,g6⟩ := Whole.bind_ok g5
    obtain ⟨_,_,g7⟩ := Whole.bind_ok g6
    cases g7; rfl

/-- Everything keyed by the old identity after the rekey inside a registration. -/
structure Taken (c : Codec) (old new : AccountId) (a v : Whole.State) : Prop where
  entitlements : ∃ rs, Bonds.applyEntitlements new (Bonds.toMove a.bonds old) a.bonds.rights = .ok rs ∧
    v.bonds.rights = rs
  owners : v.owners = Ownership.after a.owners old new
  leases : ∃ (m : World Preflight.State) (plan : Preflight.Plan) (home : Option Nat),
    Preflight.scan c.pre m old new home = .ok plan ∧ v.leases = movedLeases a.leases plan.jobs

theorem identity_taken {c old r} {w x : World Whole.State} (h : Signatory.Identity c old r w x)
    (ne : r.next.account ≠ old) : Taken c old r.next.account w.fam x.fam := by
  obtain ⟨same,_⟩ | ⟨_,z,hz,rfl⟩ := h
  · exact absurd same ne
  obtain ⟨h1,plan,h3,h4⟩ := rekey_tables hz
  have o : z.fam.owners = Ownership.after w.fam.owners old r.next.account := Whole.rekey_owners hz
  exact ⟨h1,o,_,plan,_,h3,h4⟩

/-- No control of the named identity is needed. If it is unregistered and the specification
derives another identity, every unclaimed bond entitlement, owned object and alias lease still
recorded under the named identity passes to the multisig of the signer's choice. -/
theorem takeover_counterexample {c who i} {w v : World State} (h : (exec c who i).run w = .ok ((),v))
    (new : w.ledger.account i.account = false) : ∃ r : Ready, r.next.spec = i.spec ∧
      (r.next.account ≠ i.account → Taken c i.account r.next.account w.fam.whole v.fam.whole) := by
  obtain ⟨_,_,⟨live,_⟩ | ⟨_,m,hm,r,hr,x,hx,y,hy,rfl⟩⟩ := (exec_ok ..).1 h
  · rw [new] at live; cases live
  refine ⟨r,(derived_ok hr).1,fun ne => ?_⟩
  obtain ⟨e,o,l⟩ := identity_taken hx ne
  have a := created_same hm
  have b := members_same hy
  have a1 : (wholeWorld m).fam.bonds = w.fam.whole.bonds := a.bonds
  have a2 : (wholeWorld m).fam.owners = w.fam.whole.owners := a.owners
  have a3 : (wholeWorld m).fam.leases = w.fam.whole.leases := a.leases
  rw [a1] at e
  rw [a2] at o
  rw [a3] at l
  obtain ⟨rs,e1,e2⟩ := e
  obtain ⟨p,plan,home,l1,l2⟩ := l
  exact ⟨⟨rs,e1,(congrArg Bonds.State.rights b.bonds).trans e2⟩,b.owners.trans o,p,plan,home,l1,
    b.leases.trans l2⟩

theorem anchored_ok {c i} (h : anchored c i true = .ok ()) :
    ∃ ctl, controller c.members.toNativeCodec i.spec = .ok ctl ∧ c.members.account ctl = i.account := by
  simp only [anchored,if_true] at h
  obtain ⟨ctl,hc,g⟩ := Whole.bind_ok h
  exact ⟨ctl,hc,beq_iff_eq.1 (Whole.check_ok g)⟩

/-- Under the successor every successful registration names the identity its specification
derives. -/
theorem anchor_derived {c who i} {w v : World State} (h : (exec c who i).run w = .ok ((),v))
    (sel : w.fam.derived = true) :
    ∃ ctl, controller c.members.toNativeCodec i.spec = .ok ctl ∧ c.members.account ctl = i.account := by
  obtain ⟨_,ha,_⟩ := (exec_ok ..).1 h
  rw [sel] at ha
  exact anchored_ok ha

/-- Under the successor any other anchor is refused, whoever signs. -/
theorem foreign_anchor_refused {c who i} {w : World State} (sel : w.fam.derived = true)
    (foreign : ∀ ctl, controller c.members.toNativeCodec i.spec = .ok ctl → c.members.account ctl ≠ i.account)
    (v : World State) : (exec c who i).run w ≠ .ok ((),v) := fun h => by
  obtain ⟨ctl,hc,e⟩ := anchor_derived h sel
  exact foreign ctl hc e

/-- Under the successor a fresh registration moves no bond entitlement, owned object or alias
lease of any identity. -/
theorem fresh_moves_nothing {c who i} {w v : World State} (h : (exec c who i).run w = .ok ((),v))
    (sel : w.fam.derived = true) (new : w.ledger.account i.account = false) :
    Same w.fam.whole v.fam.whole := by
  obtain ⟨ctl,hc,e⟩ := anchor_derived h sel
  obtain ⟨_,_,⟨live,_⟩ | ⟨_,m,hm,r,hr,x,hx,y,hy,rfl⟩⟩ := (exec_ok ..).1 h
  · rw [new] at live; cases live
  obtain ⟨_,_,ctl',hc',e'⟩ := derived_ok hr
  rw [hc] at hc'
  cases hc'
  obtain ⟨_,rfl⟩ | ⟨ne,_⟩ := hx
  · have a := created_same hm
    have b := members_same hy
    exact ⟨b.bonds.trans a.bonds,b.owners.trans a.owners,b.leases.trans a.leases⟩
  · exact absurd (e'.trans e) ne

/-- Under the successor only the account itself changes the TTL of its registration. -/
theorem replay_ttl {c who i} {w v : World State} (h : (exec c who i).run w = .ok ((),v))
    (sel : w.fam.derived = true) (live : w.ledger.account i.account = true) (other : who ≠ i.account) :
    ∃ r, Native.read c.members.toNativeCodec (Whole.nativeWorld (wholeWorld w)) i.account = .ok (some r) ∧
      r.spec.ttl = i.spec.ttl := by
  obtain ⟨_,_,⟨_,r,hr,_⟩ | ⟨no,_⟩⟩ := (exec_ok ..).1 h
  · rw [sel] at hr
    simp only [replayed] at hr
    obtain ⟨ctl,_,g1⟩ := Whole.bind_ok hr
    obtain ⟨_,_,g2⟩ := Whole.bind_ok g1
    obtain ⟨_,_,g3⟩ := Whole.bind_ok g2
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
    "crates/iroha_core/src/smartcontracts/isi/multisig.rs::fn rekey_multisig_account(",
    "crates/iroha_core/src/smartcontracts/isi/multisig.rs::fn rekey_account_id(",
    "crates/iroha_core/src/smartcontracts/isi/multisig.rs::fn reconcile_multisig_transition(",
    "crates/iroha_core/src/smartcontracts/isi/multisig.rs::fn persist_multisig_account_state(",
    "crates/iroha_core/src/smartcontracts/isi/multisig.rs::fn materialize_missing_signatory_accounts(",
    "crates/iroha_core/src/smartcontracts/isi/multisig.rs::fn configure_roles(",
    "crates/iroha_core/src/smartcontracts/isi/domain/asset_alias_scope.rs::impl Execute for Register<Account> {"]
  model := exec
  characterization := [exec_ok]
  effects := [exec_within]
  authority := [fresh_permissionless]
  conservation := [conservation]
  invariant := [replay_immutable, record, backed]
  property := [takeover_counterexample, anchor_derived, foreign_anchor_refused, fresh_moves_nothing,
    replay_ttl]

end Iroha.Isi.Registry.MultisigRegister
