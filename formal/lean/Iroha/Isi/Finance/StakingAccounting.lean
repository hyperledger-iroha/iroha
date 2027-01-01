import Iroha.Isi.Finance.StakingCustodyInvariant

/-! Arithmetic consequences of the custody and share guards, in core quantity units. -/
namespace Iroha.Isi.Finance.Staking

private theorem bindOK (c : Except Err α) (f : α → Except Err β) (b : β) :
    (c >>= f) = .ok b ↔ ∃ a, c = .ok a ∧ f a = .ok b := by
  cases c <;> simp [Bind.bind,Except.bind]

private theorem getOK (o : Option α) (a : α) (e : Err) : get o e = .ok a ↔ o = some a := by
  cases o <;> simp [get]

private theorem guardOK (b : Bool) (e : Err) (u : Unit) : check b e = .ok u ↔ b := by
  cases b <;> cases u <;> simp [check]

private theorem plus (a b c) : addQuantity a b = .ok c → c = a + b := by
  intro h
  exact (checkedAdd_eq_some.mp ((getOK ..).mp h)).2

private theorem minus (a b c) : subQuantity a b = .ok c → c + b = a := by
  intro h
  have := checkedSub_eq_some.mp ((getOK ..).mp h)
  omega

def heldFor (s : State) (k : VKey) := ((s.custody k).map Prod.snd).getD 0

def reservedFor (s : State) (asset : AssetKey) := (s.numeric.custody.stake asset).getD 0

theorem custody_credit_exact (s k asset q held reserve)
    (h : heldChange s k asset q true = .ok (held,reserve)) :
    held = heldFor s k + q ∧ reserve = reservedFor s asset + q ∧ held <= reserve := by
  simp only [heldChange,bindOK,Pure.pure,Except.pure,Except.ok.injEq,ite_true,guardOK] at h
  obtain ⟨_,_,_,_,_,hg,a,ha,b,hb,he⟩ := h
  cases he
  have := plus _ _ _ ha
  have := plus _ _ _ hb
  simp [Bool.and_eq_true] at hg
  unfold heldFor reservedFor
  omega

theorem custody_debit_exact (s k asset q held reserve)
    (h : heldChange s k asset q false = .ok (held,reserve)) :
    held + q = heldFor s k ∧ reserve + q = reservedFor s asset ∧ held <= reserve := by
  simp only [heldChange,bindOK,Pure.pure,Except.pure,Except.ok.injEq,guardOK] at h
  obtain ⟨_,_,_,_,_,hg,a,ha,b,hb,he⟩ := h
  cases he
  have := minus _ _ _ ha
  have := minus _ _ _ hb
  simp [Bool.and_eq_true] at hg
  unfold heldFor reservedFor
  omega

theorem scheduled_amounts (s l a x c) (h : prepareUnbond s l a x = .ok c) :
    ∃ sh, shareAt s x.key = .ok sh ∧
      sh.bonded = c.share.bonded + x.amount ∧
      (x.id,⟨x.id,x.amount,x.atMs,c.throughHeight,c.liabilityRelease,(takeLots sh.lots x.amount).1⟩) ∈ c.share.pending := by
  simp only [prepareUnbond,bindOK,Pure.pure,Except.pure,Except.ok.injEq] at h
  obtain ⟨_,_,_,_,_,_,_,_,_,_,_,_,_,_,_,_,_,_,_,_,_,_,_,_,sh,hs,_,_,_,_,_,_,_,_,_,_,_,_,_,_,_,_,_,_,b,hb,_,_,_,_,rfl⟩ := h
  refine ⟨sh,hs,(minus _ _ _ hb).symm,?_⟩
  simp [List.mem_mergeSort]

/-- Every accepted withdrawal, by its owner or for a closed validator, matures within the bound. -/
theorem scheduled_release_bounded (s l a x c) (h : prepareUnbond s l a x = .ok c) :
    ∃ money, s.monetary.read = .ok money ∧ x.atMs <= latestRelease s money := by
  simp only [prepareUnbond,bindOK,guardOK,decide_eq_true_eq] at h
  obtain ⟨_,_,money,hm,_,_,_,_,_,hr,_⟩ := h
  exact ⟨money,hm,hr⟩

end Iroha.Isi.Finance.Staking
