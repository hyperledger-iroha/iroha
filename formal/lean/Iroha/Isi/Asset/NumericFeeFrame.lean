import Iroha.Isi.Asset.PreparedBalance
import Iroha.Isi.Asset.ControlsMaterialize

/-! Composition at the exact boundary between the numeric preparer and the absolute
balance writes. The record path can consume an exemption or append a payment observation. -/
namespace Iroha.Isi.Asset.Numeric

theorem settle_projects {k w v} (h : (settle k).run w = .ok ((),v)) :
    (Maintenance.settle k).run (mw w) = .ok ((),mw v) := by
  rw [settle, Prog.run_lift] at h
  dsimp only [maintenanceLens] at h
  unfold mw
  cases hs : (Maintenance.settle k).run ⟨w.ledger,w.authz,w.fam.maintenance⟩ with
  | error e => simp [hs] at h
  | ok x =>
    rcases x with ⟨⟨⟩,m⟩
    simp only [hs, Except.ok.injEq, Prod.mk.injEq, true_and] at h
    subst v
    rfl

theorem optional_record_frame {p w v}
    (h : (if shouldRecord p then recordPayment p else pure () : Prog State Unit).run w = .ok ((),v)) :
    v.ledger = w.ledger ∧ v.fam.maintenance = w.fam.maintenance := by
  split at h
  · exact recordPayment_frame h
  · have hv := (pure_ok_iff.mp h).2
    rw [hv]
    exact ⟨rfl,rfl⟩

/-- Both physical balances retain the exact values used by a successful delta precheck.
The keyed condition concerns the maintained account rows at the start of preparation's two
settlements. Neither endpoint distinctness nor the absence of fees on the first pass is assumed. -/
theorem prepared_fee_window {before first prepared recorded appliedSrc applied : W} {src dst : AssetKey}
    {q control activity purpose p}
    (keyed : Maintenance.Keyed before.fam.maintenance)
    (prepSrc : (settle src).run before = .ok ((),first))
    (prepDst : (settle dst).run first = .ok ((),prepared))
    (plan : finishPrepare prepared src dst q control activity purpose = .ok p)
    (record : (if shouldRecord p then recordPayment p else pure () : Prog State Unit).run prepared =
      .ok ((),recorded))
    (applySrc : (settle src).run recorded = .ok ((),appliedSrc))
    (applyDst : (settle dst).run appliedSrc = .ok ((),applied)) :
    applied.ledger = prepared.ledger ∧ aligned applied.ledger p = true := by
  obtain ⟨hl,hf⟩ := optional_record_frame record
  have eq := Maintenance.prepare_then_resettle keyed (settle_projects prepSrc)
    (settle_projects prepDst) (recorded := mw recorded) hf (settle_projects applySrc)
    (settle_projects applyDst)
  have same : applied.ledger = prepared.ledger := eq.2.trans hl
  exact ⟨same,same ▸ prepared_aligned _ _ _ _ _ _ _ _ plan⟩

/-- End-to-end preparer form, using the resolved endpoints carried by its own returned plan.
The receiver hook may create an account or charge its admission fee. It need only leave a
protected wallet history at the point where the first endpoint settlement begins. -/
theorem prepare_then_apply_fee_hooks {w prepared recorded first applied : W}
    {a s t q batch receive act purpose p}
    (successful : (prepare a s t q batch receive act purpose).run w = .ok (p,prepared))
    (history : ∀ m, receive.run w = .ok ((),m) → Maintenance.WalletHistory m.fam.maintenance)
    (record : (if shouldRecord p then recordPayment p else pure () : Prog State Unit).run prepared =
      .ok ((),recorded))
    (source : (settle p.source).run recorded = .ok ((),first))
    (destination : (settle p.destination).run first = .ok ((),applied)) :
    applied.ledger = prepared.ledger ∧ aligned applied.ledger p = true := by
  obtain ⟨ctrl,m,⟨src,dst⟩,n,_,hm,_,h₁,h₂,hd⟩ := (prepare_ok ..).mp successful
  have ⟨hs,ht,_⟩ := prepared_endpoints hd
  rw [hs] at source
  rw [ht] at destination
  exact prepared_fee_window (Maintenance.history_keyed (history m hm)) h₁ h₂ hd record source destination

def ReadyPlan (m : Maintenance.State) (p : Plan) : Prop :=
  Maintenance.Keyed m ∧ Maintenance.Ready m p.source ∧ Maintenance.Ready m p.destination

theorem prepared_ready {a s t q b receive act purpose w p v}
    (ok : Prepared a s t q b receive act purpose w p v)
    (keys : ∀ m, receive.run w = .ok ((),m) → Maintenance.Keyed m.fam.maintenance) :
    ReadyPlan v.fam.maintenance p ∧ aligned v.ledger p = true := by
  obtain ⟨ctrl,m,⟨src,dst⟩,n,_,hm,_,h₁,h₂,hd⟩ := ok
  have ⟨hs,ht,_⟩ := prepared_endpoints hd
  obtain ⟨k₁,r₁,_⟩ := Maintenance.settle_cursor (keys m hm) (settle_projects h₁)
  obtain ⟨k₂,r₂,keep,_⟩ := Maintenance.settle_cursor k₁ (settle_projects h₂)
  exact ⟨⟨k₂,hs ▸ keep _ r₁,ht ▸ r₂⟩,prepared_aligned _ _ _ _ _ _ _ _ hd⟩

def Recorded (p : Plan) (w r : W) : Prop :=
  (if shouldRecord p then recordPayment p else pure () : Prog State Unit).run w = .ok ((),r)

/-- Extract the actual intermediate worlds of a successful standalone consumption. -/
theorem applyPlan_window {p : Plan} {w v : W} (ok : (applyPlan p false).run w = .ok ((),v)) :
    ∃ r n x m, Recorded p w r ∧ (settle p.source).run r = .ok ((),n) ∧
      (settle p.destination).run n = .ok ((),x) ∧ (principal p).run x = .ok ((),m) ∧
      (persistPlan p).run m = .ok ((),v) := by
  cases hb : shouldRecord p <;>
    simp only [applyPlan, hb, Bool.not_false, Bool.false_eq_true, if_true, if_false,
      bind_ok_iff,read_ok,pure_ok_iff] at ok <;>
    simp only [Recorded,hb, Bool.false_eq_true,if_false,if_true,pure_ok_iff] <;> grind

theorem ready_window_ledger {p w r n x} (ready : ReadyPlan w.fam.maintenance p)
    (record : Recorded p w r) (src : (settle p.source).run r = .ok ((),n))
    (dst : (settle p.destination).run n = .ok ((),x)) : x.ledger = w.ledger := by
  have ⟨hl,hf⟩ := optional_record_frame record
  have ⟨key,rs,rd⟩ : ReadyPlan r.fam.maintenance p := hf ▸ ready
  have srcOk := settle_projects src
  have dstOk := settle_projects dst
  have first := Maintenance.settle_ready_ledger rs srcOk
  have second := Maintenance.settle_ready_ledger ((Maintenance.settle_cursor key srcOk).2.2.1 _ rd) dstOk
  exact second.trans (first.trans hl)

end Iroha.Isi.Asset.Numeric
