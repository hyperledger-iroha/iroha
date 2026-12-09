import Iroha.Isi.Registry.SignatoryExec

/-! The complete signatory instruction, its effect class and the facts shared by the edits. -/
namespace Iroha.Isi.Registry.Signatory
open Iroha.Isi.Account.Rekey
open Iroha.Isi.Account.Rekey.Whole (Codec nativeWorld membersLens refreshSigners absorbSigners rekey Rekeyed Kept bounds)
open Iroha.Isi.Account.Alias (Check check need put readResult readResult_ok readResult_within)

def wholeLens : Lens State Whole.State where
  get := State.whole
  put s w := {s with whole := w}
  get_put := by intros; rfl
  put_put := by intros; rfl
  put_get := by intros; rfl

def wholeWorld (w : World State) : World Whole.State := ⟨w.ledger,w.authz,w.fam.whole⟩
def authorityWorld (w : World State) : World Controller.AuthorityState := ⟨w.ledger,w.authz,w.fam.authority⟩

def authorize (who target : AccountId) : Prog State Unit := do
  let w ← view
  match (Controller.check who target).run (authorityWorld w) with
  | .error e => fail e
  | .ok _ => pure ()

theorem authorize_ok (who target) (w v : World State) {u : Unit} :
    (authorize who target).run w = .ok (u,v) ↔ Controller.Authorized (authorityWorld w) who target ∧ v = w := by
  cases u
  simp only [authorize,run_bind,run_view]
  cases h : (Controller.check who target).run (authorityWorld w) with
  | error e =>
    have no : ¬ Controller.Authorized (authorityWorld w) who target := fun good => by
      have := (Controller.check_ok who target (authorityWorld w) _ (u := ())).2 ⟨good,rfl⟩
      rw [h] at this; cases this
    simp [no]
  | ok x =>
    have ha := ((Controller.check_ok ..).1 h).1
    simp [ha,eq_comm]

def exec (c : Codec) (e : Edit) (who target : AccountId) : Prog State Unit := do
  authorize who target
  let w ← view
  let r ← readResult (prepared c e (wholeWorld w) target)
  (identity c target r).lift wholeLens
  (members c e who r).lift wholeLens

/-- Exact condition and result of a signatory or quorum edit. -/
def Done (c : Codec) (e : Edit) (who target : AccountId) (w v : World State) : Prop :=
  Controller.Authorized (authorityWorld w) who target ∧
  ∃ r, prepared c e (wholeWorld w) target = .ok r ∧
  ∃ m, Identity c target r (wholeWorld w) m ∧ ∃ n, MembersDone c e who r m n ∧
    v = ⟨n.ledger,n.authz,{w.fam with whole := n.fam}⟩

theorem exec_ok (c e who target) (w v : World State) :
    (exec c e who target).run w = .ok ((),v) ↔ Done c e who target w v := by
  simp only [exec,bind_ok_iff,authorize_ok,view_ok_iff,readResult_ok,Whole.lift_ok,Done]
  constructor
  · rintro ⟨⟨⟩,_,⟨ha,rfl⟩,_,_,⟨rfl,rfl⟩,r,_,⟨hr,rfl⟩,⟨⟩,_,⟨m,hm,rfl⟩,n,hn,rfl⟩
    exact ⟨ha,r,hr,m,(identity_ok ..).1 hm,n,(members_ok ..).1 hn,rfl⟩
  · rintro ⟨ha,r,hr,m,hm,n,hn,rfl⟩
    exact ⟨(),_,⟨ha,rfl⟩,_,_,⟨rfl,rfl⟩,r,_,⟨hr,rfl⟩,(),_,⟨m,(identity_ok ..).2 hm,rfl⟩,n,
      (members_ok ..).2 hn,rfl⟩

theorem roles_within (p : Roles.W → Check Roles.W) :
    ((Roles.commit p).lift Members.rolesLens).Within Members.bounds := Members.liftRoles p

theorem membership_within (c e who sgn r) : (membership c e who sgn r).Within Members.bounds := by
  cases e with
  | add k =>
    unfold membership
    refine Prog.Within.bind Prog.Within.view (fun w => ?_)
    refine Prog.Within.bind (readResult_within _ _) (fun o => ?_)
    refine Prog.Within.bind (Members.registers_within _ _ _) (fun _ => ?_)
    refine Prog.Within.bind Prog.Within.view (fun m => ?_)
    exact Prog.Within.bind (readResult_within _ _) (fun _ =>
      Prog.Within.bind (readResult_within _ _) (fun _ => Prog.Within.pure _))
  | remove k =>
    unfold membership
    exact Prog.Within.bind Prog.Within.view (fun _ => Prog.Within.require _ _)
  | quorum q nz => exact Prog.Within.pure _

theorem members_within (c e who r) : (members c e who r).Within bounds := by
  unfold members
  refine Prog.Within.bind (Prog.Within.modifyFam rfl _) (fun _ => ?_)
  refine Prog.Within.bind (Whole.members_bounds (Prog.Within.lift _ (Prog.Within.bind (Members.store_within _ _ _)
    (fun _ => membership_within _ _ _ _ _)))) (fun _ => ?_)
  exact Prog.Within.bind Prog.Within.view (fun _ => Prog.Within.setFam rfl _)

theorem identity_within (c target r) : (identity c target r).Within bounds := by
  unfold identity
  split
  · exact Prog.Within.pure _
  · exact Prog.Within.bind (Whole.rekey_within _ _ _ _) (fun _ => Prog.Within.modifyFam rfl _)

theorem exec_within (c e who target) : (exec c e who target).Within bounds := by
  unfold exec authorize
  refine Prog.Within.bind ?_ (fun _ => ?_)
  · refine Prog.Within.bind Prog.Within.view (fun w => ?_)
    split <;> effects
  · refine Prog.Within.bind Prog.Within.view (fun w => ?_)
    refine Prog.Within.bind (readResult_within _ _) (fun r => ?_)
    exact Prog.Within.bind (Prog.Within.lift _ (identity_within _ _ _)) (fun _ =>
      Prog.Within.lift _ (members_within _ _ _ _))

theorem members_kept {c e who r} {w v : World Whole.State} (h : MembersDone c e who r w v) : Kept w v := by
  have hw := members_within c e who r
  have supply := hw.supply_eq rfl rfl rfl ((members_ok c e who r w v (u := ())).2 h)
  obtain ⟨s,n,_,_,rfl⟩ := h
  exact ⟨rfl,rfl,rfl,rfl,rfl,rfl,rfl,rfl,supply⟩

theorem sync_native {c : Members.Codec} {s z : Members.State} {p t : Option Native.Record}
    (h : Members.sync c s p t = .ok z) : z.native = s.native := by
  simp only [Members.sync] at h
  obtain ⟨rows,_,h⟩ := Whole.bind_ok h
  cases h
  rfl

/-- The native row of the resulting account is exactly the edited record. -/
theorem stored {c : Members.Codec} {p : Option Native.Record} {r : Native.Record} {w v : World Members.State}
    (h : (Members.store c p r).run w = .ok ((),v)) :
    v.fam.native.native = put w.fam.native.native r.account (some (some r)) ∧ v.ledger = w.ledger := by
  simp only [Members.store,bind_ok_iff,view_ok_iff,require_ok_iff,readResult_ok,setFam_ok_iff] at h
  obtain ⟨_,_,⟨rfl,rfl⟩,_,_,⟨_,rfl⟩,_,_,⟨_,rfl⟩,s,_,⟨hs,rfl⟩,rfl⟩ := h
  refine ⟨?_,rfl⟩
  show s.native.native = _
  rw [sync_native hs]

end Iroha.Isi.Registry.Signatory
