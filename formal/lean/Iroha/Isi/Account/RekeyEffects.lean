import Iroha.Isi.Account.RekeyCore

/-! Effect class of the complete identity change and the facts its scan establishes. -/
namespace Iroha.Isi.Account.Rekey.Whole
open Iroha.Isi.Account.Alias (Bindings Check check readResult readResult_ok readResult_within)

theorem prepare_within (c old new home) : (prepare c old new home).Within bounds := by
  unfold prepare checkDestinations
  effects [readResult_within]

theorem settle_within (c old new) : (settle c old new).Within bounds := by
  unfold settle
  refine Prog.Within.bind Prog.Within.view (fun w => ?_)
  refine Prog.Within.bind (transfers_within (Prog.Within.lift _ (Retail.prepare_within _ _ _ _))) (fun _ => ?_)
  refine Prog.Within.bind (tables_within (Prog.Within.lift _ (Rewards.exec_within _ _ _))) (fun _ => ?_)
  refine Prog.Within.bind Prog.Within.view (fun m => ?_)
  refine Prog.Within.bind (readResult_within _ _) (fun _ => ?_)
  exact none_within (Prog.Within.lift _ (Fastpq.exec_within _ _ _))

theorem switch_within (c r old new) : (switch c r old new).Within bounds := by
  unfold switch
  refine Prog.Within.bind Prog.Within.view (fun w => ?_)
  refine Prog.Within.bind (Prog.Within.ledger _ rfl) (fun _ => ?_)
  refine Prog.Within.bind (Prog.Within.ledger _ rfl) (fun _ => ?_)
  exact Prog.Within.bind (Prog.Within.setAuthz rfl _) (fun _ => Prog.Within.setFam rfl _)

theorem finish_within (c r old new) : (finish c r old new).Within bounds := by
  unfold finish
  refine Prog.Within.bind (transfers_within (Prog.Within.lift _ (Indexes.rows_within _ _ _ _))) (fun _ => ?_)
  refine Prog.Within.bind Prog.Within.view (fun w => ?_)
  refine Prog.Within.bind (tables_within (Prog.Within.lift _ (Retail.finish_within _ _ _ _))) (fun _ => ?_)
  refine Prog.Within.bind (Prog.Within.modifyFam rfl _) (fun _ => ?_)
  refine Prog.Within.bind (tables_within (Prog.Within.lift _ (Bonds.moveRights_within _ _))) (fun _ => ?_)
  refine Prog.Within.bind Prog.Within.view (fun m => ?_)
  exact Prog.Within.bind (Prog.Within.setAuthz rfl _) (fun _ => Prog.Within.setFam rfl _)

theorem rekey_within (c old new home) : (rekey c old new home).Within bounds :=
  Prog.Within.bind (prepare_within _ _ _ _) (fun _ => Prog.Within.bind (settle_within _ _ _) (fun _ =>
    Prog.Within.bind (switch_within _ _ _ _) (fun _ => finish_within _ _ _ _)))

theorem bind_ok {x : Check α} {f : α → Check β} {b : β} (h : (x >>= f) = .ok b) :
    ∃ a, x = .ok a ∧ f a = .ok b := by
  cases x with
  | error e => cases h
  | ok a => exact ⟨a,rfl,h⟩

theorem check_ok {b : Bool} {e : Err} {u : Unit} (h : check b e = .ok u) : b = true := by
  cases b <;> simp [check] at h ⊢

theorem before_ok {s : Retention.First} {l : Ledger} {z : Authz} {old new : AccountId} {ds}
    (h : Retention.beforeParliament s l z old new ds = .ok ()) :
    l.account new = false ∧ l.account old = true ∧ Retention.custody s.custody old = .ok () := by
  simp only [Retention.beforeParliament] at h
  obtain ⟨_,_,h⟩ := bind_ok h
  obtain ⟨_,_,h⟩ := bind_ok h
  obtain ⟨_,_,h⟩ := bind_ok h
  obtain ⟨_,_,h⟩ := bind_ok h
  obtain ⟨⟨⟩,hc,h⟩ := bind_ok h
  obtain ⟨_,_,h⟩ := bind_ok h
  obtain ⟨_,_,h⟩ := bind_ok h
  obtain ⟨_,_,h⟩ := bind_ok h
  obtain ⟨_,hn,h⟩ := bind_ok h
  obtain ⟨_,_,h⟩ := bind_ok h
  obtain ⟨_,_,h⟩ := bind_ok h
  exact ⟨by simpa using check_ok hn,check_ok h,hc⟩

/-- An ID that an earlier rekey gave up is not rekeyed once the root selects typed Kaigi calls. -/
theorem before_not_given_up {s : Retention.First} {l : Ledger} {z : Authz} {old new : AccountId} {ds}
    {links : List (AccountId × AccountId)} (typed : s.typedCalls = true)
    (followed : Registry.LifecycleAccountHistory.graph s.predecessor old = .ok links)
    (h : Retention.beforeParliament s l z old new ds = .ok ()) : links.lookup old = none := by
  simp only [Retention.beforeParliament] at h
  iterate 10 obtain ⟨_,_,h⟩ := bind_ok h
  obtain ⟨_,hg,_⟩ := bind_ok h
  cases gone : links.lookup old with
  | none => rfl
  | some next =>
    rw [typed, Registry.LifecycleAccountHistory.given_up_not_rekeyable followed gone] at hg
    cases hg

/-- The scan's snapshot is the complete enumeration of the predecessor's stored balances, the
predecessor exists, and the successor does not. -/
theorem scan_ok {c : Preflight.Codec} {w : World Preflight.State} {old new home} {plan : Preflight.Plan}
    (h : Preflight.scan c w old new home = .ok plan) :
    plan.assets = Preflight.held w.fam w.ledger old ∧ w.ledger.account new = false ∧
      w.ledger.account old = true ∧ Retention.receiptsClear w.fam.receipts old = true ∧
      Retention.custody w.fam.custody old = .ok () ∧ w.fam.monetary.rekeyClear old = true ∧
      w.fam.referenda.openOf new = none := by
  simp only [Preflight.scan] at h
  obtain ⟨⟨⟩,hb,h⟩ := bind_ok h
  obtain ⟨_,_,h⟩ := bind_ok h
  obtain ⟨_,ho,h⟩ := bind_ok h
  obtain ⟨_,_,h⟩ := bind_ok h
  obtain ⟨_,hm,h⟩ := bind_ok h
  obtain ⟨_,hr,h⟩ := bind_ok h
  obtain ⟨_,_,h⟩ := bind_ok h
  have done : plan.assets = Preflight.held w.fam w.ledger old := by
    split at h
    all_goals
      iterate 4
        first
          | (cases h; rfl)
          | (obtain ⟨_,_,h'⟩ := bind_ok h; replace h := h'; clear h')
  obtain ⟨x,y,z⟩ := before_ok hb
  exact ⟨done,x,y,check_ok hr,z,check_ok hm,Option.isNone_iff_eq_none.1 (check_ok ho)⟩

end Iroha.Isi.Account.Rekey.Whole
