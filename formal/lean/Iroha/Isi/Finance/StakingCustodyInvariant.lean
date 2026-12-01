import Iroha.Isi.Finance.StakingReachable
import Iroha.Isi.Finance.StakingReserve

/-! Every retained staking obligation names a positive amount across arbitrary interleavings
of the ten public-lane staking models. Releasing the last unit removes its storage key. -/
namespace Iroha.Isi.Finance.Staking

private theorem bindOK (c : Except Err α) (f : α → Except Err β) (b : β) :
    (c >>= f) = .ok b ↔ ∃ a, c = .ok a ∧ f a = .ok b := by
  cases c <;> simp [Bind.bind,Except.bind]

theorem prune_frame (s t : State) (h : prune s = .ok t) : t.stakingFrame = s.stakingFrame := by
  simp only [prune,bindOK,Pure.pure,Except.pure,Except.ok.injEq] at h
  obtain ⟨_,_,_,_,rfl⟩ := h
  rfl

theorem lifecycle_frame (s t : State) (h : lifecycle s = .ok t) : t.stakingFrame = s.stakingFrame := by
  simp only [lifecycle,bindOK] at h
  obtain ⟨_,_,_,_,_,_,hp⟩ := h
  have hm := prune_frame _ _ hp
  exact hm

theorem storeShare_frame (s : State) (k sh) : (storeShare s k sh).stakingFrame = s.stakingFrame := by
  unfold storeShare
  split <;> rfl

theorem publishPeer_frame (s : State) (c) : (publishPeer s c).stakingFrame = s.stakingFrame := by
  cases h : c.bind CandidateAdmission.prepared <;> simp [publishPeer,h]
  rfl

theorem publishReg_frame (s : State) (x ca d) :
    (publishRegistration s x ca d).stakingFrame = s.stakingFrame := by
  unfold publishRegistration
  rw [publishPeer_frame,storeShare_frame]
  rfl

theorem publishSlash_frame (s : State) (k p) : (publishSlash s k p).stakingFrame = s.stakingFrame := by
  have aux (l : List (ShareKey × Share)) (r : State) :
      (l.foldl (fun acc (i,sh) => storeShare acc i sh) r).stakingFrame = r.stakingFrame := by
    induction l generalizing r with
    | nil => rfl
    | cons z _ ih =>
      cases z
      rw [List.foldl_cons,ih,storeShare_frame]
  exact aux _ _

theorem activateAfter_frame (s t : State) (k v) (h : activateAfter s k v = .ok t) :
    t.stakingFrame = s.stakingFrame := by
  cases he : v.status <;>
    simp [activateAfter,he,bindOK,Pure.pure,Except.pure] at h <;> grind [setValidator,State.stakingFrame]

theorem rebindAfter_frame (s t : State) (x v) (h : rebindAfter s x v = .ok t) :
    t.stakingFrame = s.stakingFrame := by
  by_cases he : v.peer = x.peer <;>
    simp [rebindAfter,he,bindOK,Pure.pure,Except.pure] at h <;> grind [setValidator,State.stakingFrame]

theorem exitAfter_frame (s t : State) (k v d bh) (h : exitAfter s k bh v d = .ok t) :
    t.stakingFrame = s.stakingFrame := by
  simp only [exitAfter,bindOK] at h
  obtain ⟨v',_,h⟩ := h
  split at h
  · cases h; rfl
  · simp only [bindOK] at h
    obtain ⟨_,_,_,_,_,_,hp⟩ := h
    have hm := prune_frame _ _ hp
    exact hm

theorem prune_custody (s t : State) (h : prune s = .ok t) : t.custody = s.custody :=
  congrArg StakingFrame.custody (prune_frame s t h)

theorem lifecycle_custody (s t : State) (h : lifecycle s = .ok t) : t.custody = s.custody :=
  congrArg StakingFrame.custody (lifecycle_frame s t h)

theorem storeShare_custody (s : State) (k sh) : (storeShare s k sh).custody = s.custody :=
  congrArg StakingFrame.custody (storeShare_frame s k sh)

theorem publishPeer_custody (s : State) (c) : (publishPeer s c).custody = s.custody :=
  congrArg StakingFrame.custody (publishPeer_frame s c)

theorem publishReg_custody (s : State) (x ca d) :
    (publishRegistration s x ca d).custody = s.custody :=
  congrArg StakingFrame.custody (publishReg_frame s x ca d)

theorem publishSlash_custody (s : State) (k p) : (publishSlash s k p).custody = s.custody :=
  congrArg StakingFrame.custody (publishSlash_frame s k p)

theorem activateAfter_custody (s t : State) (k v) (h : activateAfter s k v = .ok t) :
    t.custody = s.custody :=
  congrArg StakingFrame.custody (activateAfter_frame s t k v h)

theorem rebindAfter_custody (s t : State) (x v) (h : rebindAfter s x v = .ok t) :
    t.custody = s.custody :=
  congrArg StakingFrame.custody (rebindAfter_frame s t x v h)

theorem exitAfter_custody (s t : State) (k v d bh) (h : exitAfter s k bh v d = .ok t) :
    t.custody = s.custody :=
  congrArg StakingFrame.custody (exitAfter_frame s t k v d bh h)

theorem registerWith_positive (a x ca) {w v : World State} (h : RegistrationGuards a x ca w v)
    (hw : PositiveCustody w.fam) : PositiveCustody v.fam := by
  obtain ⟨_,_,_,_,_,s,r,m,hs,_,ht,rfl⟩ := h
  have hpos : PositiveCustody s := by unfold PositiveCustody; rw [lifecycle_custody _ _ hs]; exact hw
  unfold PositiveCustody
  rw [publishReg_custody]
  exact transfer_positive _ _ _ _ _ _ _ _ hpos ht

theorem Step.positive_custody (h : Step w v) (hw : PositiveCustody w.fam) : PositiveCustody v.fam := by
  obtain ⟨a,c,h⟩ := h
  cases c with
  | validator x => exact registerWith_positive _ _ _ ((registerValidator_ok ..).mp h) hw
  | candidate x =>
    obtain ⟨_,_,_,_,_,hg⟩ := (registerCandidate_ok ..).mp h
    exact registerWith_positive _ _ _ hg hw
  | activate k =>
    obtain ⟨_,_,s,r,t,hs,_,ht,rfl⟩ := (activate_ok ..).mp h
    unfold PositiveCustody
    rw [activateAfter_custody _ _ _ _ ht,lifecycle_custody _ _ hs]; exact hw
  | rebind x =>
    obtain ⟨_,_,s,r,t,hs,_,ht,rfl⟩ := (rebind_ok ..).mp h
    unfold PositiveCustody
    rw [rebindAfter_custody _ _ _ _ ht,lifecycle_custody _ _ hs]; exact hw
  | exit k t =>
    obtain ⟨_,_,_,r,d,out,_,_,ht,rfl⟩ := (exit_ok ..).mp h
    unfold PositiveCustody
    rw [exitAfter_custody _ _ _ _ _ _ ht]; exact hw
  | bond x =>
    obtain ⟨_,_,_,_,s,b,m,hs,_,ht,rfl⟩ := (bond_ok ..).mp h
    have hpos : PositiveCustody s := by unfold PositiveCustody; rw [lifecycle_custody _ _ hs]; exact hw
    unfold PositiveCustody bondAfter
    rw [storeShare_custody]
    exact transfer_positive _ _ _ _ _ _ _ _ hpos ht
  | schedule x =>
    obtain ⟨_,_,s,ds,hs,_,rfl⟩ := (schedule_ok ..).mp h
    change PositiveCustody s
    unfold PositiveCustody
    rw [lifecycle_custody _ _ hs]; exact hw
  | finalize x =>
    obtain ⟨_,_,s,u,m,out,hs,_,ht,hp,rfl⟩ := (finalize_ok ..).mp h
    have hpos : PositiveCustody s := by unfold PositiveCustody; rw [lifecycle_custody _ _ hs]; exact hw
    unfold PositiveCustody
    rw [prune_custody _ _ hp,storeShare_custody]
    exact transfer_positive _ _ _ _ _ _ _ _ hpos ht
  | slash x =>
    obtain ⟨_,s,hs,_,_,_,b,m,r,src,dst,rs,n,_,_,_,p,mid,_,ht,rfl⟩ := (slash_ok a x ..).mp h
    have hpos : PositiveCustody s := by unfold PositiveCustody; rw [lifecycle_custody _ _ hs]; exact hw
    unfold PositiveCustody
    rw [publishSlash_custody]
    exact transfer_positive _ _ _ _ _ _ _ _ hpos ht
  | claim x =>
    obtain ⟨_,_,_,_,c,_,_,ht,_⟩ := (claim_ok ..).mp h
    have held := lift_keeps_custody _ _ _ _ ht
    unfold PositiveCustody
    rw [held]; exact hw

theorem Reachable.positive_custody (h : Reachable initial v) (hi : PositiveCustody initial.fam) :
    PositiveCustody v.fam := by
  induction h with
  | refl => exact hi
  | next _ s ih => exact s.positive_custody ih

end Iroha.Isi.Finance.Staking
