import Iroha.Isi.Asset.ControlsClockAdvance

/-! Settlement advances an enrolled fee wallet at the ledger clock, and preserves the current
status of every other endpoint. A successful repeated settlement cannot change physical balances. -/
namespace Iroha.Isi.Asset.Maintenance

def Keyed (s : State) : Prop :=
  ∀ a r, s.wallets a = .ok (some r) → r.account = a

def Ready (s : State) (k : AssetKey) : Prop :=
  ∀ r ps, s.wallets k.account = .ok (some r) → s.registry = .ok (some ps) →
    ps.getLast?.any (fun p => p.definition == k.definition) = true → Current r s.now

private def CursorFrame (v w : State) : Prop :=
  v.wallets = w.wallets ∧ v.now = w.now ∧ v.registry = w.registry

private theorem collect_frame {w v : World State} {k p r b u}
    (h : (collect k p r b).run w = .ok (u,v)) : CursorFrame v.fam w.fam := by
  simp only [collect,bind_ok_iff,view_ok_iff,require_ok_iff,readResult_ok,move_ok_iff,
    modifyFam_ok_iff] at h
  obtain ⟨_,_,⟨rfl,rfl⟩,_,_,⟨_,rfl⟩,_,_,⟨_,rfl⟩,_,_,⟨_,rfl⟩,_,_,⟨_,rfl⟩,
    _,_,⟨_,_,rfl⟩,rfl⟩ := h
  exact ⟨rfl,rfl,rfl⟩

private theorem receipts_frame (k ps b rs) {w v : World State} {u}
    (h : (applyReceipts k ps b rs).run w = .ok (u,v)) : CursorFrame v.fam w.fam := by
  induction rs generalizing b w v with
  | nil =>
    have hp := pure_ok_iff.mp h
    rw [hp.2]
    exact ⟨rfl,rfl,rfl⟩
  | cons r rs ih =>
    simp only [applyReceipts,bind_ok_iff,expect_ok_iff] at h
    obtain ⟨p,_,⟨_,rfl⟩,h⟩ := h
    by_cases hc : r.collected > 0 <;>
      simp only [hc,if_true,if_false,bind_ok_iff,view_ok_iff,readResult_ok,
        pure_ok_iff,setFam_ok_iff] at h
    · obtain ⟨_,m,hc,_,_,⟨rfl,rfl⟩,_,_,⟨_,rfl⟩,_,_,rfl,hr⟩ := h
      obtain ⟨t,n,g⟩ := ih _ hr
      obtain ⟨a,b,c⟩ := collect_frame hc
      exact ⟨t.trans a,n.trans b,g.trans c⟩
    · obtain ⟨_,_,⟨_,rfl⟩,_,_,⟨rfl,rfl⟩,_,_,⟨_,rfl⟩,_,_,rfl,hr⟩ := h
      obtain ⟨t,n,g⟩ := ih _ hr
      exact ⟨t,n,g⟩

private theorem write_fields {s v : State} {r : Wallet} (h : writeWallet s r = .ok v) :
    v.wallets = replace s.wallets r.account (.ok (some r)) ∧ v.now = s.now ∧
      v.registry = s.registry := by
  unfold writeWallet at h
  simp only [Bind.bind, Except.bind, Pure.pure, Except.pure] at h
  repeat first | contradiction | (cases h; exact ⟨rfl,rfl,rfl⟩) | split at h

/-- The protected writer derives the address from the embedded account for every row
it accepts, including a closed wallet and a wallet whose unsettled frontier changes. -/
theorem writeWallet_keyed {s v : State} {r : Wallet} (hkey : Keyed s)
    (h : writeWallet s r = .ok v) : Keyed v := by
  obtain ⟨ht,_,_⟩ := write_fields h
  intro a row hr
  rw [ht] at hr
  by_cases same : a = r.account
  · simp [replace,same] at hr
    rw [← hr,same]
  · exact hkey a row (by simpa [replace,same] using hr)

/-- Native materialization histories start empty and use the protected writer for each
wallet mutation. All other writes can change any component outside that table. -/
inductive WalletHistory : State → Prop where
  | empty (s : State) (h : ∀ a, s.wallets a = .ok none) : WalletHistory s
  | write {s v : State} (prior : WalletHistory s) (r : Wallet)
      (ok : writeWallet s r = .ok v) : WalletHistory v
  | frame {s v : State} (prior : WalletHistory s) (same : v.wallets = s.wallets) : WalletHistory v

theorem history_keyed {s : State} (history : WalletHistory s) : Keyed s := by
  induction history with
  | empty s empty =>
    intro a r hr
    rw [empty a] at hr
    cases hr
  | write _ _ ok ih => exact writeWallet_keyed ih ok
  | frame _ same ih =>
    intro a r hr
    exact ih a r (by simpa only [same] using hr)

private theorem plan_fields {w : World State} {k : AssetKey} {p}
    (h : plan w k = .ok (some p)) :
    w.fam.wallets k.account = .ok (some p.before) ∧ w.fam.registry = .ok (some p.policies) ∧
    p.policies.getLast?.any (fun p => p.definition == k.definition) = true ∧
    Current p.after w.fam.now ∧ p.after.account = p.before.account := by
  cases hw : w.fam.wallets k.account with
  | error e => simp [plan,hw,Bind.bind,Except.bind] at h
  | ok o =>
    cases o with
    | none => simp [plan,hw,Bind.bind,Except.bind,Pure.pure,Except.pure] at h
    | some r =>
      cases hg : w.fam.registry with
      | error e => simp [plan,hw,hg,Bind.bind,Except.bind] at h
      | ok o =>
        cases o with
        | none => simp [plan,hw,hg,lookup,Bind.bind,Except.bind] at h
        | some ps =>
          cases he : ps.getLast?.any (fun p => p.definition == k.definition) with
          | false => simp [plan,hw,hg,he,lookup,Bind.bind,Except.bind,Pure.pure,Except.pure] at h
          | true =>
            cases hv : reserved k (w.fam.reserve k) with
            | error e => simp [plan,hw,hg,he,hv,lookup,Bind.bind,Except.bind,Pure.pure,Except.pure] at h
            | ok a =>
              simp only [plan,hw,hg,lookup,Option.elim,he,Bool.not_true,Bool.false_eq_true,
                if_false,hv,Bind.bind,Except.bind,Pure.pure,Except.pure] at h
              split at h
              · cases h
              · rename_i result hp
                obtain ⟨after,rs⟩ := result
                cases h
                exact ⟨rfl,rfl,he,project_establishes_current _ _ _ _ _ _ hp⟩

private theorem ready_of_none {w : World State} {k : AssetKey} (h : plan w k = .ok none) :
    Ready w.fam k := by
  intro r ps hw hg he
  simp only [plan,hw,hg,lookup,Option.elim,he,Bool.not_true,Bool.false_eq_true,if_false,
    Bind.bind,Except.bind,Pure.pure,Except.pure] at h
  repeat first | contradiction | (cases h; done) | split at h

private theorem settle_writes {w v : World State} {k : AssetKey} {p} (hp : plan w k = .ok (some p))
    (h : (settle k).run w = .ok ((),v)) :
    v.fam.wallets = replace w.fam.wallets p.after.account (.ok (some p.after)) ∧
      v.fam.now = w.fam.now ∧ v.fam.registry = w.fam.registry := by
  simp only [settle,bind_ok_iff,view_ok_iff,readResult_ok] at h
  obtain ⟨_,_,⟨rfl,rfl⟩,o,_,⟨ho,rfl⟩,h⟩ := h
  rw [hp] at ho
  cases ho
  obtain ⟨_,m,hr,h⟩ := bind_ok_iff.mp h
  obtain ⟨a,b,c⟩ := receipts_frame _ _ _ _ hr
  by_cases hc : p.receipts.any (fun r => r.collected > 0) = true <;>
    simp only [hc,Bool.false_eq_true,if_true,if_false,bind_ok_iff,view_ok_iff,readResult_ok,pure_ok_iff,setFam_ok_iff] at h
  · obtain ⟨_,_,⟨rfl,rfl⟩,_,_,rfl,_,_,⟨rfl,rfl⟩,_,_,⟨hw,rfl⟩,rfl⟩ := h
    obtain ⟨t,n,g⟩ := write_fields hw
    exact ⟨t.trans (congrArg (fun f => replace f p.after.account (.ok (some p.after))) a),
      n.trans b,g.trans c⟩
  · obtain ⟨_,_,⟨_,rfl⟩,_,_,⟨rfl,rfl⟩,_,_,⟨hw,rfl⟩,rfl⟩ := h
    obtain ⟨t,n,g⟩ := write_fields hw
    exact ⟨t.trans (congrArg (fun f => replace f p.after.account (.ok (some p.after))) a),
      n.trans b,g.trans c⟩

/-- A successful settlement advances exactly its keyed wallet and retains readiness elsewhere. -/
theorem settle_cursor {w v : World State} {k : AssetKey} (hkey : Keyed w.fam)
    (h : (settle k).run w = .ok ((),v)) :
    Keyed v.fam ∧ Ready v.fam k ∧ (∀ j, Ready w.fam j → Ready v.fam j) ∧
      v.fam.now = w.fam.now ∧ v.fam.registry = w.fam.registry := by
  cases hp : plan w k with
  | error e => simp [settle,hp,readResult] at h
  | ok o =>
    cases o with
    | none =>
      simp [settle,hp,readResult] at h
      subst v
      exact ⟨hkey,ready_of_none hp,fun _ hi => hi,rfl,rfl⟩
    | some p =>
      obtain ⟨hw,_,_,hc,ha⟩ := plan_fields hp
      obtain ⟨ht,hn,hg⟩ := settle_writes hp h
      have hak := ha.trans (hkey k.account p.before hw)
      refine ⟨?_,?_,?_,hn,hg⟩
      · intro a r hr
        rw [ht] at hr
        by_cases eq : a = p.after.account
        · simpa [replace,eq] using (show r.account = p.after.account from by
            simp [replace,eq] at hr; rw [← hr])
        · exact hkey a r (by simpa [replace,eq] using hr)
      · intro r ps hr _ _
        rw [ht] at hr
        simp [replace,hak] at hr
        rwa [← hr,hn]
      · intro j ready r ps hr gp he
        rw [ht] at hr
        rw [hn]
        by_cases eq : j.account = p.after.account
        · simp [replace,eq] at hr
          rwa [← hr]
        · exact ready r ps (by simpa [replace,eq] using hr) (hg.symm.trans gp) he

theorem settle_ready_ledger {w v : World State} {k : AssetKey}
    (ready : Ready w.fam k) (h : (settle k).run w = .ok ((),v)) : v.ledger = w.ledger := by
  cases hp : plan w k with
  | error e => simp [settle,hp,readResult] at h
  | ok o =>
    cases o with
    | none =>
      simp [settle,hp,readResult] at h
      rw [← h]
    | some p =>
      obtain ⟨_,hg,he,_⟩ := plan_fields hp
      exact settle_current_ledger w v k (fun r hr => ready r p.policies hr hg he) h

end Iroha.Isi.Asset.Maintenance
