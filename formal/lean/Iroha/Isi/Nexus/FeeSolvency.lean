import Iroha.Isi.Nexus.FeeSteps

/-! Pooled custody covers every vault row, in every reachable state. The invariant needs the
custody account not to sponsor a program; the counterexample at the end shows why. -/

namespace Iroha.Isi.Nexus.Fee

def weight (d : AssetDefId) (k : ProgramId × AssetDefId) (v : Nat) : Nat := if k.2 = d then v else 0

/-- Sum of all vault rows of one asset. -/
def State.claims (s : State) (d : AssetDefId) : Nat := s.vaults.sum (weight d)

structure Solvent (c : AccountId) (w : W) : Prop where
  custody : w.fam.custody = some c
  apart : ∀ p r, w.fam.programs.get p = some r → p.sponsor ≠ c
  covered : ∀ d, w.fam.claims d ≤ w.ledger.amount (custodyKey c d)

/-- A program row is only written under a key that existed, or under an allowed new one. -/
theorem apart_put {c : AccountId} {t : Table ProgramId Program} {p : ProgramId} {r : Program}
    (h : ∀ p r, t.get p = some r → p.sponsor ≠ c) (hp : p.sponsor ≠ c) :
    ∀ q x, (t.put p r).get q = some x → q.sponsor ≠ c := by
  intro q x hq
  rw [Table.get_put] at hq
  split at hq
  · rename_i he; rw [← he]; exact hp
  · exact h q x hq

theorem Solvent.tables {c : AccountId} {w w' : W} (h : Solvent c w) (hs : Same w w')
    (hl : ∀ d, w.ledger.amount (custodyKey c d) ≤ w'.ledger.amount (custodyKey c d))
    (ha : ∀ p r, w'.fam.programs.get p = some r → p.sponsor ≠ c) : Solvent c w' :=
  ⟨hs.custody.trans h.custody, ha, fun d => by
    have := h.covered d
    unfold State.claims at *
    rw [hs.vaults]
    exact Nat.le_trans this (hl d)⟩

theorem claims_put {s : State} {p d v} (e : AssetDefId) :
    (s.setVault p d v).claims e + weight e (p, d) (s.balance p d) = s.claims e + weight e (p, d) v := by
  have := Table.sum_put (weight e) s.vaults (p, d) v
  unfold State.claims State.setVault State.balance
  cases h : s.vaults.get (p, d) with
  | none => rw [h] at this; simpa [weight] using this
  | some u => rw [h] at this; simpa using this

theorem claims_store {s : State} {p d rem q} (hb : s.balance p d = rem + q) (e : AssetDefId) :
    (Withdraw.store s p d rem).claims e + weight e (p, d) q ≤ s.claims e := by
  unfold Withdraw.store
  split
  · rename_i h0
    have := Table.sum_del_le (weight e) s.vaults (p, d)
    unfold State.claims
    unfold State.balance at hb
    cases h : s.vaults.get (p, d) with
    | none =>
      rw [h] at hb this
      have : q = 0 := by simp at hb; omega
      subst this
      have hz : weight e (p, d) 0 = 0 := by unfold weight; split <;> rfl
      simp only [hz, Nat.add_zero] at *
      assumption
    | some u =>
      rw [h] at hb this
      have : u = q := by simp at hb; omega
      subst this
      simpa using this
  · have h1 := claims_put (s := s) (p := p) (d := d) (v := rem) e
    rw [hb] at h1
    by_cases he : d = e
    · simp only [weight, he, if_true] at h1 ⊢; omega
    · simp only [weight, he, if_false] at h1 ⊢; omega

theorem Fund.solvent {K : Kernel} {c : AccountId} (hK : ∀ d, K.Spares (custodyKey c d))
    {a p d q} {w w' : W} (hs : Solvent c w) (h : (Fund.exec K a p d q).run w = .ok ((), w')) :
    Solvent c w' := by
  obtain ⟨_, r, hr, _, c', hc, _, l, t, hm, b, hb, rfl⟩ := (Fund.ok_iff ..).1 h
  rw [hs.custody] at hc; cases hc
  have hne : ∀ e, Fund.source w.fam p d ≠ custodyKey c e :=
    fun e he => hs.apart p r hr (congrArg AssetKey.account he)
  refine ⟨hs.custody, hs.apart, fun e => ?_⟩
  obtain ⟨_, rfl⟩ := checkedAdd_eq_some.1 hb
  have h1 := claims_put (s := (w.fam.withAssets t)) (p := p) (d := d)
    (v := w.fam.balance p d + q) e
  have h2 : State.balance (w.fam.withAssets t) p d = w.fam.balance p d := rfl
  have h3 : State.claims (w.fam.withAssets t) e = w.fam.claims e := rfl
  rw [h2, h3] at h1
  have h4 := hs.covered e
  show State.claims (State.setVault (w.fam.withAssets t) p d
    (w.fam.balance p d + q)) e ≤ l.amount _
  by_cases he : d = e
  · subst he
    have := hm.2.credit (hK d) (hne d)
    simp only [weight, if_true] at h1
    omega
  · have := hm.2.other (hK e) (hne e)
    simp only [weight, if_neg he] at h1
    omega

theorem Withdraw.solvent {K : Kernel} {c : AccountId} (hK : ∀ d, K.Spares (custodyKey c d))
    {a p d q} {w w' : W} (hs : Solvent c w) (h : (Withdraw.exec K a p d q).run w = .ok ((), w')) :
    Solvent c w' := by
  obtain ⟨_, r, _, _, v, hv, rem, he, lk, _, _, c', hc, l, t, hp, rfl⟩ := (Withdraw.ok_iff ..).1 h
  rw [hs.custody] at hc; cases hc
  obtain ⟨hq, _, rfl⟩ := checkedSub_eq_some.1 he
  have hst : ∀ s : State, (Withdraw.store s p d (v - q)).custody = s.custody ∧
      (Withdraw.store s p d (v - q)).programs = s.programs := by
    intro s; unfold Withdraw.store State.setVault; split <;> exact ⟨rfl, rfl⟩
  refine ⟨(hst _).1.trans hs.custody, ?_, fun e => ?_⟩
  · show ∀ p' r', (Withdraw.store _ p d (v - q)).programs.get p' = some r' → _
    rw [(hst _).2]; exact hs.apart
  · have hb : State.balance (w.fam.withAssets t) p d = (v - q) + q := by
      show (w.fam.vaults.get (p, d)).getD 0 = _
      rw [hv]; simp; omega
    have h1 := claims_store hb e
    have h3 : State.claims (w.fam.withAssets t) e = w.fam.claims e := rfl
    rw [h3] at h1
    have h4 := hs.covered e
    show State.claims (Withdraw.store (w.fam.withAssets t) p d (v - q)) e ≤ l.amount _
    by_cases hk : (⟨c, d, w.fam.scope d⟩ : AssetKey) = custodyKey c e
    · have hd : d = e := congrArg AssetKey.definition hk
      have := (hk ▸ hp).debit (hK e)
      have hw : weight e (p, d) q = q := by simp [weight, hd]
      rw [hw] at h1
      omega
    · have := hp.other (hK e) hk
      omega

theorem Charge.solvent {K : Kernel} {c : AccountId} (hK : ∀ d, K.Spares (custodyKey c d))
    {x el} {w w' : W} (hs : Solvent c w) (h : (Charge.exec K x el).run w = .ok ((), w')) :
    Solvent c w' := by
  obtain ⟨p, _, _, v, _, _, b, _, _, left, hl, cust, hc, hrun⟩ := Charge.ok_iff.1 h
  rw [hs.custody] at hc; cases hc
  obtain ⟨hq, _, rfl⟩ := checkedSub_eq_some.1 hl
  obtain ⟨l, t, rfl, hamt⟩ := Charge.settle_ok hrun
  refine ⟨hs.custody, hs.apart, fun e => ?_⟩
  have h1 := claims_put (s := w.fam) (p := x.program) (d := x.asset)
    (v := w.fam.balance x.program x.asset - x.amount) e
  have h2 := hamt hK e
  have h4 := hs.covered e
  have h5 : State.claims ((x.spend w.fam b (w.fam.balance x.program x.asset - x.amount)).withAssets t) e = (w.fam.setVault x.program x.asset
      (w.fam.balance x.program x.asset - x.amount)).claims e := rfl
  show State.claims _ e ≤ l.amount _
  rw [h5]
  simp only at h2
  by_cases he : e = x.asset
  · simp only [weight, he, if_true] at h1 h2 ⊢
    rw [he] at h4
    omega
  · have he' : ¬ x.asset = e := fun h => he h.symm
    simp only [weight, if_neg he'] at h1
    rw [if_neg he] at h2
    omega

/-- Custody covers the sum of all vault rows, for every asset, in every reachable state. -/
theorem Step.solvent {K : Kernel} {C : Crypto} {c : AccountId}
    (hK : ∀ d, K.Spares (custodyKey c d)) {w w' : W} (hs : Solvent c w) (h : Step K C c w w') :
    Solvent c w' := by
  have old : ∀ {p r}, w.fam.programs.get p = some r → ∀ x, ∀ q y,
      (w.fam.programs.put p x).get q = some y → q.sponsor ≠ c :=
    fun hp _ => apart_put hs.apart (hs.apart _ _ hp)
  cases h with
  | create a r hne h =>
    obtain ⟨_, rfl⟩ := (Create.ok_iff ..).1 h
    exact hs.tables ⟨rfl, rfl⟩ (fun _ => Nat.le_refl _) (apart_put hs.apart hne)
  | stage a r h =>
    obtain ⟨_, p, hp, _, rfl⟩ := (Stage.ok_iff ..).1 h
    exact hs.tables ⟨rfl, rfl⟩ (fun _ => Nat.le_refl _) (old hp _)
  | activate a p n q h =>
    obtain ⟨_, r, hp, _, _, _, v, _, _, k, _, rfl⟩ := (Activate.ok_iff ..).1 h
    exact hs.tables ⟨rfl, rfl⟩ (fun _ => Nat.le_refl _) (old hp _)
  | pause a p h =>
    obtain ⟨_, r, hp, _, rfl⟩ := (Pause.ok_iff ..).1 h
    exact hs.tables ⟨rfl, rfl⟩ (fun _ => Nat.le_refl _) (old hp _)
  | beginClose a p h =>
    obtain ⟨_, r, hp, _, rfl⟩ := (BeginClose.ok_iff ..).1 h
    exact hs.tables ⟨rfl, rfl⟩ (fun _ => Nat.le_refl _) (old hp _)
  | close a p h =>
    obtain ⟨_, r, hp, _, rfl⟩ := (Close.ok_iff ..).1 h
    exact hs.tables ⟨rfl, rfl⟩ (fun _ => Nat.le_refl _) (old hp _)
  | enroll a p b h =>
    have hf := Enroll.frame h
    obtain ⟨_, r, _, _, rfl⟩ := (Enroll.ok_iff ..).1 h
    exact hs.tables hf.1 (fun _ => Nat.le_refl _) (hf.2.1 ▸ hs.apart)
  | unenroll a p b h =>
    obtain ⟨_, _, rfl⟩ := (Unenroll.ok_iff ..).1 h
    exact hs.tables ⟨rfl, rfl⟩ (fun _ => Nat.le_refl _) hs.apart
  | register a m h =>
    have hf := Register.frame h
    have hl := (Register.within C a m).ledger_eq rfl rfl rfl rfl h
    refine hs.tables hf.1 (fun d => ?_) (hf.2.1 ▸ hs.apart)
    unfold Ledger.amount; rw [hl.1]; exact Nat.le_refl _
  | fund a p d q h => exact Fund.solvent hK hs h
  | withdraw a p d q h => exact Withdraw.solvent hK hs h
  | charge x el h => exact Charge.solvent hK hs h
  | block p h =>
    subst h
    have hf := blockStart_frame w.fam p
    refine hs.tables ⟨hf.1, hf.2.1⟩ (fun _ => Nat.le_refl _) ?_
    show ∀ q y, (blockStart w.fam p).programs.get q = some y → _
    unfold blockStart
    repeat' split
    all_goals first | exact hs.apart | exact old (by assumption) _
  | env h =>
    exact hs.tables ⟨h.custody, h.vaults⟩ h.balance (h.programs ▸ hs.apart)

theorem Reachable.solvent {K : Kernel} {C : Crypto} {c : AccountId}
    (hK : ∀ d, K.Spares (custodyKey c d)) {s w : W} (hs : Solvent c s)
    (h : Reachable K C c s w) : Solvent c w := by
  induction h with
  | start => exact hs
  | step _ hstep ih => exact hstep.solvent hK ih

/-- In a solvent state every single withdrawal is backed by custody before it runs. -/
theorem Withdraw.backed {K : Kernel} {c a p d q} {w w' : W} (hs : Solvent c w)
    (h : (Withdraw.exec K a p d q).run w = .ok ((), w')) :
    q ≤ w.fam.balance p d ∧ w.fam.balance p d ≤ w.ledger.amount (custodyKey c d) := by
  have h1 := (Withdraw.conserves h).1
  refine ⟨by omega, Nat.le_trans ?_ (hs.covered d)⟩
  unfold State.balance
  cases hv : w.fam.vaults.get (p, d) with
  | none => exact Nat.zero_le _
  | some v => simpa [weight] using Table.le_sum (weight d) hv

/-- A custody account that sponsors a program credits its vault by moving its own balance to
itself: the vault row grows and custody does not. -/
theorem Fund.self_sponsor_counterexample {K : Kernel} {a p d q c} {w w' : W}
    (hc : w.fam.custody = some c) (hp : p.sponsor = c) (hg : w.fam.global d = true)
    (hk : ∀ p l t s u n r, K.step p l t s u n = some r → r.1 = [])
    (h : (Fund.exec K a p d q).run w = .ok ((), w')) :
    w'.fam.balance p d = w.fam.balance p d + q ∧
      ∀ k, w'.ledger.amount k = w.ledger.amount k := by
  refine ⟨(Fund.conserves h).2.1, ?_⟩
  obtain ⟨_, r, _, _, c', hc', _, l, t, hm, b, _, rfl⟩ := (Fund.ok_iff ..).1 h
  rw [hc] at hc'; cases hc'
  obtain ⟨cs, m, hs, hr, hv⟩ := hm.2.split
  have hcs : cs = [] := hk _ _ _ _ _ _ _ hs
  subst hcs
  cases hr
  obtain ⟨_, _, _, _, _, _, _, _, ham⟩ := Ledger.move_ok hv
  intro k
  have e := ham k
  have hsrc : Fund.source w.fam p d = custodyKey c d := by
    simp [Fund.source, custodyKey, State.scope, hg, hp]
  rw [if_pos hsrc] at e
  exact e

end Iroha.Isi.Nexus.Fee
