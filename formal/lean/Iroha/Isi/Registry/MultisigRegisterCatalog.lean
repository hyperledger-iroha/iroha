import Iroha.Isi.Registry.MultisigRegisterExec

/-! Theorems of the catalog entry for MultisigRegister. -/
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

/-- The class of the whole program: the native writes and a fee that is transferred or burned. -/
def feeBounds : Effects := {fam := true, authz := true, registers := true, moves := true, burns := true}

theorem bounds_to {e : Effects} (hf : e.fam = true) (ha : e.authz = true) (hm : e.moves = true)
    (hr : e.registers = true) {σ α} {p : Prog σ α} (h : p.Within bounds) : p.Within e :=
  Prog.Within.mono (c := bounds) (c' := e) (fun _ => hf) (fun _ => ha)
    (by intro x; cases x <;> simp [bounds,Effects.allows,hm,hr]) h

theorem create_within_of {charge : AccountCreation.Charge} {e : Effects} (hf : e.fam = true)
    (hm : e.moves = true) (hr : e.registers = true)
    (hc : ∀ p a f, (charge p a f).Within e) (c who i) : (create charge c who i).Within e := by
  unfold create
  refine Prog.Within.bind (Prog.Within.modifyFam hf _) (fun _ => ?_)
  refine Prog.Within.bind (Prog.Within.lift _ ?_) (fun _ => Prog.Within.modifyFam hf _)
  exact AccountCreation.register_within_of hf hm hr hc _ _

theorem exec_within_of {charge : AccountCreation.Charge} {e : Effects} (hf : e.fam = true)
    (ha : e.authz = true) (hm : e.moves = true) (hr : e.registers = true)
    (hc : ∀ p a f, (charge p a f).Within e) (c who i) : (exec charge c who i).Within e := by
  unfold exec
  refine Prog.Within.bind Prog.Within.view (fun w => ?_)
  refine Prog.Within.bind (readResult_within _ _) (fun _ => ?_)
  refine Prog.Within.bind (readResult_within _ _) (fun _ => ?_)
  split
  · refine Prog.Within.bind (readResult_within _ _) (fun r => Prog.Within.lift _ (bounds_to hf ha hm hr ?_))
    unfold reconcile
    refine Prog.Within.bind (Prog.Within.modifyFam rfl _) (fun _ => ?_)
    refine Prog.Within.bind (Whole.members_bounds (Prog.Within.lift _ (Members.reconcile_within _ _ _ _ _))) (fun _ => ?_)
    exact Prog.Within.bind Prog.Within.view (fun _ => Prog.Within.setFam rfl _)
  · unfold fresh
    refine Prog.Within.bind Prog.Within.view (fun m => ?_)
    refine Prog.Within.bind (readResult_within _ _) (fun r => ?_)
    exact Prog.Within.bind (create_within_of hf hm hr hc _ _ _)
      (fun _ => Prog.Within.lift _ (bounds_to hf ha hm hr (members_within _ _ _)))

theorem exec_within {charge : AccountCreation.Charge}
    (hc : ∀ p a f, (charge p a f).Within AccountCreation.feeClass) (c who i) :
    (exec charge c who i).Within feeBounds :=
  exec_within_of rfl rfl rfl rfl (fun p a f => Prog.Within.mono (c := AccountCreation.feeClass)
    (c' := feeBounds) (fun _ => rfl) (fun _ => rfl)
    (by intro x; cases x <;> simp [AccountCreation.feeClass,feeBounds,Effects.allows]) (hc p a f)) c who i

/-- A fresh registration consults its signer only as the payer of the implicit-creation fee. -/
theorem fresh_permissionless {charge c who i} {w v : World State} (other : AccountId)
    (payer : charge who i.account = charge other i.account)
    (h : (exec charge c who i).run w = .ok ((),v)) (new : w.ledger.account i.account = false) :
    (exec charge c other i).run w = .ok ((),v) := by
  rw [exec_ok] at h ⊢
  obtain ⟨ha,hv,⟨live,_⟩ | ⟨_,r,hr,m,hm,rest⟩⟩ := h
  · rw [new] at live; cases live
  · refine ⟨ha,hv,Or.inr ⟨new,r,hr,m,?_,rest⟩⟩
    obtain ⟨n,⟨a,l,hl,s,b,hb,q⟩,rfl⟩ := hm
    have payer' : charge who (payload c i).account = charge other (payload c i).account := payer
    rw [payer'] at hl
    exact ⟨n,⟨a,l,hl,s,b,by simpa [AccountCreation.labelled,payload,AccountCreation.prepareLabel] using hb,q⟩,rfl⟩

/-- A replay cannot change the identity, home, signatories, quorum or universal identity. -/
theorem replay_immutable {charge c who i} {w v : World State} (h : (exec charge c who i).run w = .ok ((),v))
    (live : w.ledger.account i.account = true) :
    ∃ r, Native.read c.members.toNativeCodec (nativeWorld (wholeWorld w)) i.account = .ok (some r) ∧
      r.home = i.home ∧ r.spec.signatories = i.spec.signatories ∧ r.spec.quorum = i.spec.quorum ∧
      w.fam.whole.dir.bindings.uaid i.account = i.uaid := by
  obtain ⟨_,_,⟨_,r,hr,_⟩ | ⟨no,_⟩⟩ := (exec_ok ..).1 h
  · simp only [replayed] at hr
    obtain ⟨_,hu,g3⟩ := Whole.bind_ok hr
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

/-- A fee that is transferred, not burned, keeps every total. -/
theorem conservation {charge c who i} {w v : World State}
    (hc : ∀ p a f, (charge p a f).Within {moves := true})
    (h : (exec charge c who i).run w = .ok ((),v)) : v.ledger.supply = w.ledger.supply :=
  (exec_within_of (e := bounds) rfl rfl rfl rfl (fun p a f => Prog.Within.mono (c := {moves := true})
    (c' := bounds) (fun _ => rfl) (fun _ => rfl) (by intro x; cases x <;> simp [bounds,Effects.allows])
    (hc p a f)) c who i).supply_eq rfl rfl rfl h

theorem backed {charge c who i} {w v : World State} {ks : List AssetKey}
    (h : (exec charge c who i).run w = .ok ((),v))
    (covers : ∀ k ∈ touchedKeys ((exec charge c who i).trace w), k ∈ ks) (nd : ks.Nodup)
    (initial : w.ledger.Backed ks) : v.ledger.Backed ks := run_backed h nd covers initial

theorem admitted_ok {c i w r} (h : admitted c i w = .ok r) : r = ⟨i.account,i.home,i.spec⟩ ∧
    ∃ ctl, controller c.members.toNativeCodec i.spec = .ok ctl ∧ c.members.account ctl = i.account := by
  simp only [admitted] at h
  obtain ⟨ctl,hc,g1⟩ := Whole.bind_ok h
  obtain ⟨_,hb,g2⟩ := Whole.bind_ok g1
  obtain ⟨_,_,g3⟩ := Whole.bind_ok g2
  obtain ⟨_,_,g4⟩ := Whole.bind_ok g3
  cases g4
  exact ⟨rfl,ctl,hc,beq_iff_eq.1 (Whole.check_ok hb)⟩

/-- A fresh registration stores, under the named identity, a native record with the requested
home and specification and a positive quorum its signatories reach. -/
theorem record {charge c who i} {w v : World State} (h : (exec charge c who i).run w = .ok ((),v))
    (new : w.ledger.account i.account = false) :
      v.fam.whole.native.native i.account = some (some ⟨i.account,i.home,i.spec⟩) ∧
      i.spec.quorum ≠ 0 ∧ i.spec.quorum.toNat ≤ Native.weight i.spec := by
  obtain ⟨_,_,⟨live,_⟩ | ⟨_,r,hr,m,_,y,hy,rfl⟩⟩ := (exec_ok ..).1 h
  · rw [new] at live; cases live
  obtain ⟨rfl,ctl,hc,_⟩ := admitted_ok hr
  obtain ⟨q1,q2⟩ := Signatory.controller_quorum hc
  refine ⟨?_,q1,q2⟩
  simp only [members,bind_ok_iff,modifyFam_ok_iff,Whole.lift_ok,view_ok_iff,setFam_ok_iff] at hy
  obtain ⟨⟨⟩,_,rfl,⟨⟩,_,⟨n,⟨⟨⟩,s,h1,h2⟩,rfl⟩,_,_,⟨rfl,rfl⟩,rfl⟩ := hy
  have e := (Signatory.stored h1).1
  rw [← Signatory.membership_native h2] at e
  show n.fam.native.native i.account = _
  rw [e]
  simp [put]

end Iroha.Isi.Registry.MultisigRegister
