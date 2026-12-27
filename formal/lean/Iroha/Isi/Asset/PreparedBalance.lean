import Iroha.Isi.Asset.NumericApply

/-! The balance equations that the transfer precheck actually records, independently of the
live-balance agreement required by the Core movement at consumption. -/
namespace Iroha.Isi.Asset.Numeric

private theorem bind_result {r : Except Err α} {f : α → Except Err β} {x : β} :
    (r >>= f) = .ok x ↔ ∃ y, r = .ok y ∧ f y = .ok x := by
  cases r <;> simp [Bind.bind,Except.bind]

private theorem check_result {b : Bool} {e : Err} {u : Unit} :
    check b e = .ok u ↔ b = true := by cases b <;> simp [check]

private theorem lookup_result {o : Option α} {e : Err} {x : α} :
    lookup o e = .ok x ↔ o = some x := by cases o <;> simp [lookup]

def BalanceEquations (l : Ledger) (s t : AssetKey) (q : Nat) (d : Delta) : Prop :=
  l.bal s = some d.beforeSource ∧ checkedSub d.beforeSource q = some d.afterSource ∧
  d.beforeDestination = (if s = t then d.afterSource else l.amount t) ∧
  checkedAdd d.beforeDestination q = some d.afterDestination

theorem delta_equations {m c l s t q d} (h : delta m c l s t q = .ok d) :
    BalanceEquations l s t q d := by
  cases hz : q != 0 <;>
    simp only [delta, hz, Bool.false_eq_true, if_true, if_false, bind_result, check_result,
      lookup_result, Pure.pure, Except.pure, Except.ok.injEq, beq_iff_eq] at h
  all_goals
    unfold BalanceEquations
    grind

theorem delta_reserved_credit {m c l s t q d} (h : delta m c l s t q = .ok d) :
    ∃ r, activeRecord m l t = .ok r ∧
      Maintenance.creditFits m t d.afterDestination (r.bind Controls.Record.holding) = true := by
  cases hz : q != 0 <;>
    simp only [delta, hz, Bool.false_eq_true, if_true, if_false, holding, bind_result,
      check_result, lookup_result, Pure.pure, Except.pure, Except.ok.injEq] at h
  all_goals
    repeat' obtain ⟨y,hy,h⟩ := h
    subst_vars
    assumption

theorem delta_holding_limit {m c l s t q d} (h : delta m c l s t q = .ok d) :
    ∃ r, activeRecord m l t = .ok r ∧
      (r.bind Controls.Record.holding).all (d.afterDestination ≤ ·) = true := by
  obtain ⟨r,hr,hfit⟩ := delta_reserved_credit h
  refine ⟨r,hr,?_⟩
  cases limit : r.bind Controls.Record.holding with
  | none => rfl
  | some cap =>
    simp only [Maintenance.creditFits, limit, Bool.and_eq_true, Option.all_some,
      decide_eq_true_eq] at hfit ⊢
    exact Nat.le_trans (Nat.le_add_right ..) hfit.1

theorem delta_availability {m c l s t q d} (nonzero : q ≠ 0) (h : delta m c l s t q = .ok d) :
    ∃ fromPolicy toPolicy, activeRecord m l s = .ok fromPolicy ∧
      fromPolicy.all Controls.Record.outgoing = true ∧ activeRecord m l t = .ok toPolicy ∧
      toPolicy.all Controls.Record.incoming = true := by
  have hz : (q != 0) = true := by simp [nonzero]
  simp only [delta,hz,if_true,bind_result,check_result,lookup_result,Pure.pure,
    Except.pure,Except.ok.injEq] at h
  grind

theorem prepared_aligned (w : W) (s t q ctrl act purpose p)
    (h : finishPrepare w s t q ctrl act purpose = .ok p) : aligned w.ledger p = true := by
  simp only [finishPrepare, bind_result, pure, Except.pure, Except.ok.injEq] at h
  obtain ⟨_,_,_,_,d,hd,_,_,_,_,rfl⟩ := h
  obtain ⟨h1,h2,h3,h4⟩ := delta_equations hd
  simpa [aligned,and_assoc] using And.intro h1 (And.intro h2 (And.intro h3 h4))

theorem prepared_endpoints {w s t q ctrl act purpose p}
    (h : finishPrepare w s t q ctrl act purpose = .ok p) :
    p.source = s ∧ p.destination = t ∧ p.amount = q := by
  simp only [finishPrepare, bind_result, pure, Except.pure, Except.ok.injEq] at h
  obtain ⟨_,_,_,_,_,_,_,_,_,_,rfl⟩ := h
  exact ⟨rfl,rfl,rfl⟩

theorem prepared_self_transfer {m c l k q d} (h : delta m c l k k q = .ok d) :
    q ≤ d.beforeSource ∧ d.afterDestination = d.beforeSource := by
  obtain ⟨_,hs,hb,ha⟩ := delta_equations h
  obtain ⟨hq,_,hsub⟩ := checkedSub_eq_some.mp hs
  obtain ⟨_,hadd⟩ := checkedAdd_eq_some.mp ha
  simp at hb
  omega

end Iroha.Isi.Asset.Numeric
