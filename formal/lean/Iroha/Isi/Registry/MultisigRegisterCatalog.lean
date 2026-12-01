import Iroha.Isi.Registry.MultisigRegisterExec

/-! Catalog entry for MultisigRegister, and the takeover of state keyed by an unregistered
identity that its two-step registration allows. -/
namespace Iroha.Isi.Registry.MultisigRegister
open Iroha.Isi.Account.Rekey
open Iroha.Isi.Account.Rekey.Whole (Codec nativeWorld membersLens refreshSigners absorbSigners bounds Kept)
open Iroha.Isi.Account.Alias (Check check need put readResult readResult_ok readResult_within)
open Signatory (Ready controller)

theorem members_within (c who r) : (members c who r).Within bounds := by
  unfold members
  refine Prog.Within.bind (Prog.Within.modifyFam rfl _) (fun _ => ?_)
  refine Prog.Within.bind (Whole.members_bounds (Prog.Within.lift _ (Prog.Within.bind (Members.store_within _ _ _)
    (fun _ => Signatory.membership_within _ _ _ _ _)))) (fun _ => ?_)
  exact Prog.Within.bind Prog.Within.view (fun _ => Prog.Within.setFam rfl _)

theorem create_within (who i) : (create who i).Within bounds := by
  unfold create
  refine Prog.Within.bind (Prog.Within.modifyFam rfl _) (fun _ => ?_)
  refine Prog.Within.bind (Prog.Within.lift _ ?_) (fun _ => Prog.Within.modifyFam rfl _)
  exact Prog.Within.mono (c := AccountCreation.effectClass) (c' := bounds) (fun _ => rfl) (fun _ => rfl)
    (by intro e; cases e <;> simp [AccountCreation.effectClass,bounds,Effects.allows]) (AccountCreation.within _ _)

theorem exec_within (c who i) : (exec c who i).Within bounds := by
  unfold exec
  refine Prog.Within.bind Prog.Within.view (fun w => ?_)
  refine Prog.Within.bind (readResult_within _ _) (fun _ => ?_)
  split
  · refine Prog.Within.bind (readResult_within _ _) (fun r => Prog.Within.lift _ ?_)
    unfold reconcile
    refine Prog.Within.bind (Prog.Within.modifyFam rfl _) (fun _ => ?_)
    refine Prog.Within.bind (Whole.members_bounds (Prog.Within.lift _ (Members.reconcile_within _ _ _ _ _))) (fun _ => ?_)
    exact Prog.Within.bind Prog.Within.view (fun _ => Prog.Within.setFam rfl _)
  · unfold fresh
    refine Prog.Within.bind (create_within _ _) (fun _ => ?_)
    refine Prog.Within.bind Prog.Within.view (fun m => ?_)
    refine Prog.Within.bind (readResult_within _ _) (fun r => ?_)
    exact Prog.Within.bind (Prog.Within.lift _ (Signatory.identity_within _ _ _)) (fun _ =>
      Prog.Within.lift _ (members_within _ _ _))

/-- A fresh registration never consults its signer. -/
theorem fresh_permissionless {c who i} {w v : World State} (other : AccountId)
    (h : (exec c who i).run w = .ok ((),v)) (new : w.ledger.account i.account = false) :
    (exec c other i).run w = .ok ((),v) := by
  rw [exec_ok] at h ⊢
  obtain ⟨hv,⟨live,_⟩ | ⟨_,m,hm,rest⟩⟩ := h
  · rw [new] at live; cases live
  · refine ⟨hv,Or.inr ⟨new,m,?_,rest⟩⟩
    obtain ⟨n,⟨a,b,hb,q⟩,rfl⟩ := hm
    exact ⟨n,⟨a,b,by simpa [AccountCreation.labelled,payload,AccountCreation.prepareLabel] using hb,q⟩,rfl⟩

/-- A replay cannot change the identity, home, signatories, quorum or universal identity. -/
theorem replay_immutable {c who i} {w v : World State} (h : (exec c who i).run w = .ok ((),v))
    (live : w.ledger.account i.account = true) :
    ∃ r, Native.read c.members.toNativeCodec (nativeWorld (wholeWorld w)) i.account = .ok (some r) ∧
      r.home = i.home ∧ r.spec.signatories = i.spec.signatories ∧ r.spec.quorum = i.spec.quorum ∧
      w.fam.whole.dir.bindings.uaid i.account = i.uaid := by
  obtain ⟨_,⟨_,r,hr,_⟩ | ⟨no,_⟩⟩ := (exec_ok ..).1 h
  · simp only [replayed] at hr
    obtain ⟨ctl,_,g1⟩ := Whole.bind_ok hr
    obtain ⟨_,_,g2⟩ := Whole.bind_ok g1
    obtain ⟨_,hu,g3⟩ := Whole.bind_ok g2
    obtain ⟨o,ho,g4⟩ := Whole.bind_ok g3
    obtain ⟨p,hp,g5⟩ := Whole.bind_ok g4
    obtain ⟨_,hh,g6⟩ := Whole.bind_ok g5
    obtain ⟨_,hs,g7⟩ := Whole.bind_ok g6
    have e : o = some p := by
      cases o with
      | none => cases hp
      | some q => cases hp; rfl
    have hs' := Whole.check_ok hs
    simp only [Bool.and_eq_true,beq_iff_eq] at hs'
    exact ⟨p,by rw [ho,e],beq_iff_eq.1 (Whole.check_ok hh),hs'.1,hs'.2,beq_iff_eq.1 (Whole.check_ok hu)⟩
  · rw [live] at no; cases no

theorem conservation {c who i} {w v : World State} (h : (exec c who i).run w = .ok ((),v)) :
    v.ledger.supply = w.ledger.supply := (exec_within ..).supply_eq rfl rfl rfl h

theorem backed {c who i} {w v : World State} {ks : List AssetKey} (h : (exec c who i).run w = .ok ((),v))
    (covers : ∀ k ∈ touchedKeys ((exec c who i).trace w), k ∈ ks) (nd : ks.Nodup)
    (initial : w.ledger.Backed ks) : v.ledger.Backed ks := run_backed h nd covers initial

theorem derived_ok {c i w r} (h : derived c i w = .ok r) : r.next.spec = i.spec ∧ r.next.home = i.home ∧
    ∃ ctl, controller c.members.toNativeCodec i.spec = .ok ctl ∧ r.next.account = c.members.account ctl := by
  simp only [derived] at h
  obtain ⟨_,_,g1⟩ := Whole.bind_ok h
  obtain ⟨ctl,hc,g2⟩ := Whole.bind_ok g1
  obtain ⟨_,_,g3⟩ := Whole.bind_ok g2
  obtain ⟨_,_,g4⟩ := Whole.bind_ok g3
  clear h g1 g2 g3
  split at g4
  · cases g4; exact ⟨rfl,rfl,ctl,hc,rfl⟩
  · obtain ⟨_,_,g5⟩ := Whole.bind_ok g4
    obtain ⟨_,_,g6⟩ := Whole.bind_ok g5
    obtain ⟨_,_,g7⟩ := Whole.bind_ok g6
    cases g7; exact ⟨rfl,rfl,ctl,hc,rfl⟩

/-- A fresh registration stores a native record with a positive quorum its signatories reach. -/
theorem record {c who i} {w v : World State} (h : (exec c who i).run w = .ok ((),v))
    (new : w.ledger.account i.account = false) : ∃ r : Ready,
      v.fam.whole.native.native r.next.account = some (some r.next) ∧ r.next.spec = i.spec ∧
      r.next.home = i.home ∧ i.spec.quorum ≠ 0 ∧ i.spec.quorum.toNat ≤ Native.weight i.spec := by
  obtain ⟨_,⟨live,_⟩ | ⟨_,m,_,r,hr,x,_,y,hy,rfl⟩⟩ := (exec_ok ..).1 h
  · rw [new] at live; cases live
  obtain ⟨hs,hh,ctl,hc,_⟩ := derived_ok hr
  obtain ⟨q1,q2⟩ := Signatory.controller_quorum hc
  refine ⟨r,?_,hs,hh,q1,q2⟩
  simp only [members,bind_ok_iff,modifyFam_ok_iff,Whole.lift_ok,view_ok_iff,setFam_ok_iff] at hy
  obtain ⟨⟨⟩,_,rfl,⟨⟩,_,⟨n,⟨⟨⟩,s,h1,h2⟩,rfl⟩,_,_,⟨rfl,rfl⟩,rfl⟩ := hy
  have e := (Signatory.stored h1).1
  rw [← Signatory.membership_native h2] at e
  show n.fam.native.native r.next.account = _
  rw [e]
  simp [put]

end Iroha.Isi.Registry.MultisigRegister
