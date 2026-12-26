import Iroha.Isi.Asset.NumericPrepare
import Iroha.Isi.Asset.FeeClock

/-! Prepared consumption. The two repeated settlements precede the absolute writes in Rust.
The explicit agreement check documents the domain on which those writes are a Core movement.
The clock and payment frame lemmas establish agreement for aligned, current wallets. Typed
private-pool transfers have their own capability. None of the four public Asset ISIs selects
either private-pool purpose or mutates its funded allowance. -/
namespace Iroha.Isi.Asset.Numeric

def current (w : W) (p : Plan) : Except Err Unit := do
  let from₀ ← lookup (w.ledger.bal p.source)
  check (from₀ == p.delta.beforeSource)
  if p.source != p.destination then check (w.ledger.amount p.destination == p.delta.beforeDestination)
  check ((← activeRecord w.fam.maintenance w.ledger p.source) == p.controlBefore)
  check ((← RetailDay.prepareUsage w.ledger w.fam.retail p.source p.destination p.amount p.monetary) == p.retail)

def recordPayment (p : Plan) : Prog State Unit := mutate fun w => do
  let pay ← Payment.record w.fam.payment ⟨p.source,p.destination.account,p.amount⟩
  return {w.fam with payment := pay}

def shouldRecord (p : Plan) := p.activity == .payment && p.monetary.isNone

def assignable (l : Ledger) (k : AssetKey) (after : Nat) : Except Err Unit := do
  let sp ← lookup (l.spec k.definition)
  check (l.account k.account) .notFound
  check (sp.admits after && (l.bal k).all sp.admits) .spec

def applyChecks (w : W) (p : Plan) : Except Err (List Uid.Usage) := do
  noPrivate w p.source
  Uid.activeBeneficial w.fam.uid p.source
  Uid.activeBeneficial w.fam.uid p.destination
  let updates ← Uid.prepareMovements w.fam.uid w.fam.activity w.ledger w.fam.maintenance.now
    [⟨p.source,p.destination,p.amount,p.activity⟩]
  let same := p.source == p.destination
  reserveFloor w.fam.custody w.ledger p.source (if same then p.delta.afterDestination else p.delta.afterSource)
  assignable w.ledger p.source (if same then p.delta.afterDestination else p.delta.afterSource)
  if !same then assignable w.ledger p.destination p.delta.afterDestination
  return updates

/-- Core.move recomputes the change on the live ledger. These equations are the necessary
alignment of the prepared writes with that operation, including the intermediate self debit. -/
def aligned (l : Ledger) (p : Plan) : Bool :=
  l.bal p.source == some p.delta.beforeSource &&
    checkedSub p.delta.beforeSource p.amount == some p.delta.afterSource &&
    p.delta.beforeDestination == (if p.source == p.destination then p.delta.afterSource
                                  else l.amount p.destination) &&
    checkedAdd p.delta.beforeDestination p.amount == some p.delta.afterDestination

def applyIndices (l : Ledger) (p : Plan) (rows : List Uid.Usage) (s : State) : State := Id.run do
  let mut idx := s.maintenance.indices
  let count := idx.mutations
  if p.source != p.destination && p.delta.afterSource == 0 then
    idx := Maintenance.touched idx l p.source true 0
  idx := Maintenance.touched idx l p.destination (l.bal p.destination).isSome p.delta.afterDestination
  idx := {idx with mutations := count + 1 + (p.source != p.destination && p.delta.afterSource == 0).toNat}
  return {s with activity := Uid.applyUsage s.activity rows, maintenance := {s.maintenance with indices := idx}}

def principal (p : Plan) : Prog State Unit := do
  let w ← view
  let rows ← readResult (applyChecks w p)
  require (aligned w.ledger p) .policy
  move p.source p.destination p.amount
  modifyFam (applyIndices w.ledger p rows)
  observe p.source
  if p.source != p.destination then observe p.destination

def persistPlan (p : Plan) : Prog State Unit := do
  if let some r := p.controlAfter then updateControl p.source r
  if let some r := p.retail then putRetail r

def applyPlan (p : Plan) (batch : Bool) : Prog State Unit := do
  if !batch then
    let _ ← read (fun w => current w p)
  if shouldRecord p then recordPayment p
  settle p.source
  settle p.destination
  principal p
  if !batch then persistPlan p

theorem observe_within (c : Effects) (hf : c.fam = true) (k : AssetKey) :
    (observe k).Within c := mutate_within c hf _

theorem updateControl_within (c : Effects) (hf : c.fam = true) (hm : c.moves = true) (k r) :
    (updateControl k r).Within c := Prog.Within.bind Prog.Within.view fun _ =>
      Prog.Within.bind (settle_within c hf hm _) (fun _ => mutate_within c hf _)

theorem principal_within (c : Effects) (hf : c.fam = true) (hm : c.moves = true) (p : Plan) :
    (principal p).Within c := by
  unfold principal
  refine Prog.Within.bind Prog.Within.view fun w => Prog.Within.bind (readResult_within _ c) fun rows =>
    Prog.Within.bind (Prog.Within.require _ _) fun _ => Prog.Within.bind (Prog.Within.move _ _ _ hm) fun _ =>
    Prog.Within.bind (Prog.Within.modifyFam hf _) fun _ => Prog.Within.bind (observe_within c hf _) fun _ => ?_
  split <;> first | exact observe_within c hf _ | exact Prog.Within.pure _

theorem effects_apply (c : Effects) (hf : c.fam = true) (hm : c.moves = true) (p : Plan) (b : Bool) :
    (applyPlan p b).Within c := by
  have persist : (persistPlan p).Within c := by
    unfold persistPlan
    cases p.controlAfter <;> cases p.retail <;>
      first | exact Prog.Within.bind (Prog.Within.pure _) (fun _ => Prog.Within.pure _)
            | exact Prog.Within.bind (Prog.Within.pure _) (fun _ => mutate_within c hf _)
            | exact Prog.Within.bind (updateControl_within c hf hm _ _) (fun _ => Prog.Within.pure _)
            | exact Prog.Within.bind (updateControl_within c hf hm _ _) (fun _ => mutate_within c hf _)
  unfold applyPlan
  have hp : (recordPayment p).Within c := mutate_within c hf _
  cases b <;> cases h : shouldRecord p <;> simp only [Bool.not_true, Bool.not_false,
    Bool.false_eq_true, if_false, if_true] <;>
    effects [persist, hp, principal_within c hf hm, settle_within c hf hm, read_within]

theorem observe_ledger {k w w'} (h : (observe k).run w = .ok ((),w')) : w'.ledger = w.ledger := by
  obtain ⟨_,_,rfl⟩ := mutate_ok.mp h
  rfl

theorem recordPayment_frame {p w w'} (h : (recordPayment p).run w = .ok ((),w')) :
    w'.ledger = w.ledger ∧ w'.fam.maintenance = w.fam.maintenance := by
  obtain ⟨_,hs,rfl⟩ := mutate_ok.mp h
  cases hp : Payment.record w.fam.payment ⟨p.source,p.destination.account,p.amount⟩ <;>
    simp [hp, Bind.bind, Except.bind, Pure.pure, Except.pure] at hs
  cases hs
  exact ⟨rfl,rfl⟩

theorem principal_conservation {p w w'} (h : (principal p).run w = .ok ((),w')) :
    w'.ledger.supply = w.ledger.supply ∧ ∀ k, w'.ledger.amount k =
      if p.source = p.destination then w.ledger.amount k
      else if k = p.source then w.ledger.amount p.source - p.amount
      else if k = p.destination then w.ledger.amount p.destination + p.amount else w.ledger.amount k := by
  unfold principal at h
  simp only [run_bind,run_view] at h
  cases hc : applyChecks w p with
  | error e => simp [hc,readResult] at h
  | ok rows =>
    cases ha : aligned w.ledger p <;> simp [hc,ha,readResult] at h
    simp only [move,run_ledger,LedgerEvent.apply] at h
    cases hm : w.ledger.move p.source p.destination p.amount with
    | error e => simp [hm] at h
    | ok m =>
      simp only [hm] at h
      let mid : W := ⟨m,w.authz,applyIndices w.ledger p rows w.fam⟩
      cases ho : (observe p.source).run mid with
      | error e => dsimp [mid] at ho; rw [ho] at h; cases h
      | ok result =>
        rcases result with ⟨_,v⟩
        dsimp only [mid] at ho
        rw [ho] at h
        have hv : v.ledger = m := observe_ledger ho
        have hw : w'.ledger = v.ledger := by
          by_cases he : p.source = p.destination
          · simp [he] at h; cases h; rfl
          · exact observe_ledger (k := p.destination) (w := v) (w' := w') (by simpa [he] using h)
        rw [hw,hv]
        obtain ⟨_,_,_,_,_,s,_,_,bal⟩ := Ledger.move_ok hm
        exact ⟨s,bal⟩

end Iroha.Isi.Asset.Numeric
