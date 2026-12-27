import Iroha.Isi.Finance.StakingClaim
import Iroha.Isi.Finance.StakingSlash

/-! Withdrawal destroys its request row. A reward claim consumes its exact sequence and credit. -/
namespace Iroha.Isi.Finance.Staking

private theorem bindOK (c : Except Err α) (f : α → Except Err β) (b : β) :
    (c >>= f) = .ok b ↔ ∃ a, c = .ok a ∧ f a = .ok b := by
  cases c <;> simp [Bind.bind,Except.bind]

private theorem getOK (o : Option α) (a : α) (e : Err) : get o e = .ok a ↔ o = some a := by
  cases o <;> simp [get]

theorem prune_keeps_shares (s t : State) (h : prune s = .ok t) : t.shares = s.shares := by
  simp only [prune,bindOK,Pure.pure,Except.pure,Except.ok.injEq] at h
  obtain ⟨_,_,_,_,rfl⟩ := h
  rfl

theorem lifecycle_keeps_shares (s t : State) (h : lifecycle s = .ok t) : t.shares = s.shares := by
  simp only [lifecycle,bindOK] at h
  obtain ⟨_,_,_,_,_,_,hp⟩ := h
  have hm := prune_keeps_shares _ _ hp
  exact hm

def AbsentRequest (s : State) (x : FinalizeRequest) : Prop :=
  ∀ sh, (x.key,sh) ∈ s.shares → sh.pending.lookup x.id = none

theorem stored_removed (s : State) (x : FinalizeRequest) (sh : Share) (hu : sh.pending.lookup x.id = none) :
    AbsentRequest (storeShare s x.key sh) x := by
  intro v hv
  unfold storeShare at hv
  split at hv
  · simp at hv
  · simp [List.mem_mergeSort] at hv
    rcases hv with rfl
    exact hu

private theorem lookup_mem [BEq α] [LawfulBEq α] (rows : List (α × β)) (k : α) (v : β)
    (h : rows.lookup k = some v) : (k,v) ∈ rows := by
  obtain ⟨a,b,rfl,_⟩ := List.lookup_eq_some_iff.mp h
  simp

private theorem shareAt_mem (s : State) (k : ShareKey) (v : Share) (h : shareAt s k = .ok v) :
    (k,v) ∈ s.shares := by
  simp only [shareAt,bindOK,getOK,Pure.pure,Except.pure,Except.ok.injEq] at h
  obtain ⟨q,hq,_,_,rfl⟩ := h
  exact lookup_mem _ _ _ hq

theorem withdrawal_needs_request (s : State) (l : Ledger) (x : FinalizeRequest) (u : Withdrawal)
    (h : withdrawal s l x = .ok u) : ¬AbsentRequest s x := by
  intro ha
  simp only [withdrawal,originalWithdrawal,bindOK,getOK] at h
  obtain ⟨_,⟨_,_,_,_,_,_,_,_,_,_,sh,hs,req,hreq,_⟩,_⟩ := h
  have := ha sh (shareAt_mem _ _ _ hs)
  simp_all

theorem withdrawal_removes_id (s : State) (l : Ledger) (x : FinalizeRequest) (u : Withdrawal)
    (h : withdrawal s l x = .ok u) : u.share.pending.lookup x.id = none := by
  simp only [withdrawal,bindOK,Pure.pure,Except.pure,Except.ok.injEq] at h
  obtain ⟨_,_,rfl⟩ := h
  simp [List.lookup_eq_none_iff]
  grind

theorem finalize_consumes (a x) {w v : World State} (h : (finalizeUnbond a x).run w = .ok ((),v)) :
    AbsentRequest v.fam x := by
  obtain ⟨_,s,_,_,u,m,out,hu,_,hp,rfl⟩ := (finalize_ok ..).mp h
  unfold AbsentRequest
  rw [prune_keeps_shares _ _ hp]
  exact stored_removed _ _ _ (withdrawal_removes_id _ _ _ _ hu)

theorem finalize_no_replay (a b x) {w v z : World State}
    (h : (finalizeUnbond a x).run w = .ok ((),v)) :
    (finalizeUnbond b x).run v ≠ .ok ((),z) := by
  intro replay
  obtain ⟨_,s,hs,_,u,_,_,hu,_⟩ := (finalize_ok ..).mp replay
  apply withdrawal_needs_request _ _ _ _ hu
  unfold AbsentRequest
  rw [lifecycle_keeps_shares _ _ hs]
  exact finalize_consumes _ _ h

theorem observed_inputs (s : State) (l : Ledger) (x : ClaimRequest) (c : ObservedClaim)
    (h : observedClaim s l x = .ok c) :
    s.rewards.active s.height = .ok (some c.binding) ∧
    s.rewards.receipts (c.binding.coordinates,c.receipt.sequence) = none ∧
    s.rewards.claimSequence (c.binding.coordinates,c.plan.original) = .ok (c.plan.seq,c.compacted) := by
  simp only [observedClaim,bindOK,getOK,Pure.pure,Except.pure,Except.ok.injEq] at h
  obtain ⟨_,_,o,ho,b,hb,⟨r,n⟩,_,⟨seq,arch⟩,hs,_,_,_,hr,_,_,_,_,_,_,rfl⟩ := h
  cases hb
  refine ⟨ho,?_,hs⟩
  cases he : s.rewards.receipts (b.coordinates,r.sequence) <;> simp_all [check]

/-- Even after further funding of exactly the signed amount, the old counter cannot match. -/
theorem consumed_sequence (c : ObservedClaim) (r : Rewards)
    (stored : r.sequences (c.binding.coordinates,c.plan.original) =
      .ok (some ⟨c.plan.original,c.plan.seq+1,c.compacted⟩)) (archived : Nat) :
    r.claimSequence (c.binding.coordinates,c.plan.original) ≠ .ok (c.plan.seq,archived) := by
  simp [Rewards.claimSequence,stored,Bind.bind,Except.bind,check,Pure.pure,Except.pure]
  split <;> simp

theorem claim_no_replay (a b x) {w v z : World State} (h : (claim a x).run w = .ok ((),v)) :
    (claim b x).run v ≠ .ok ((),z) := by
  intro h'
  obtain ⟨_,_,_,_,c,hc,hp,hm,_⟩ := (claim_ok ..).mp h
  obtain ⟨_,_,_,_,c',hc',hp',_⟩ := (claim_ok ..).mp h'
  have pre := observed_inputs _ _ _ _ hc
  have post := observed_inputs _ _ _ _ hc'
  have held := paid_keeps_rewards _ _ _ hm
  have height : v.fam.height = w.fam.height := by
    unfold rewardPayment at hm
    rw [Prog.run_lift] at hm
    split at hm <;> cases hm <;> rfl
  have binding : c'.binding = c.binding := by
    have same : v.fam.rewards.active v.fam.height = w.fam.rewards.active w.fam.height := by
      rw [held,height]
      rfl
    rw [same,pre.1] at post
    exact (Option.some.inj (Except.ok.inj post.1)).symm
  have seq := post.2.2
  rw [binding, ← hp',hp] at seq
  exact consumed_sequence c v.fam.rewards (by rw [held]; simp [saveClaim,Iroha.Isi.Asset.replace]) _ seq

/-- A previous administrative slash id does not contribute to the handler's tenure test. -/
theorem slash_status_identity_counterexample (v : Validator) (a b height : Nat) :
    inTenure {v with status := .slashed a} height = inTenure {v with status := .slashed b} height := rfl

end Iroha.Isi.Finance.Staking
