import FastpqCaptureStamp
import FastpqWriteProjection
import FastpqRemovalOrder

/-! One ordinary captured operation (possibly several kinds). Start from
the scalar commitment and typed world of the prior prefix. Resolve
prepared writes in business order and compare both projections in key
order. Only a clean callback may extend the optional tape and journal.
We assume an exact key ranking and complete reverse indexes at retirement.
Layout, available grants and callback metadata are supplied by the owner. -/
-- Rust: crates/iroha_core/src/state/fastpq_quantity_capture.rs::fn quantity_pre_state_matches(
-- Rust: crates/iroha_core/src/state/fastpq_quantity_capture.rs::fn quantity_post_checks(
-- Rust: crates/iroha_core/src/state/fastpq_quantity_capture.rs::pub(crate) fn apply_with_quantity_candidate<T>(
namespace Fastpq.Security.CaptureBatch
open FundedTape (Op Tape Effect)
open CaptureLedger (World Mutation Observation plan project observe)
open CaptureGroup (Ready Terminal Cleared)
open CaptureStamp (Saved Source aligned stamp extend)
open CaptureScope (Input accepted specialize)
open EffectContext (Context)
open WritePermits (WorldKey)
open TransferWire (Definition)
set_option maxHeartbeats 2000000
set_option maxRecDepth 16384

structure Batch where
  source : Source
  actions : List (Mutation × Bool)
  removal : Option (GrantLookup.Key × Nat)
  rank : WorldKey → Nat
  scope : Input
  beforeEmpty : Definition → Bool
  afterEmpty : Definition → Bool

def arithmetic : Op → Bool
  | .transfer i k j l x =>
    decide (k.definition = l.definition ∧ i = j ∧
      x.after₀.raw + x.amount.raw = x.before₀.raw ∧
      x.before₁.raw + x.amount.raw = x.after₁.raw ∧
      (k = l → x.after₀.raw = x.before₁.raw))
  | .mint _ _ x => decide (x.amount.raw ≠ 0 ∧
      x.before₀.raw + x.amount.raw = x.after₀.raw ∧
      x.before₁.raw + x.amount.raw = x.after₁.raw)
  | .burn _ _ x => decide (x.after₀.raw + x.amount.raw = x.before₀.raw ∧
      x.after₁.raw + x.amount.raw = x.before₁.raw)
  | .retire _ => true

def before (b : Batch) (w : World) (e : Effect) :=
  arithmetic e.op && FundedBinding.live e.asset.token &&
  decide (w.token e.asset.definition = some e.asset.token) &&
  match e.op with
  | .retire a => decide (w.supply a.definition = 0) && b.beforeEmpty a.definition
  | _ => true

theorem ready {b w e} (ok : before b w e = true) : Ready w e := by
  simp only [before,Bool.and_eq_true,decide_eq_true_eq] at ok
  obtain ⟨⟨⟨arith,_⟩,token⟩,_⟩ := ok
  refine ⟨token,?_⟩
  unfold Effect.asset
  cases h : e.op <;> rw [h] at arith <;>
    simp only [Op.ports,Op.values,FundedKey.Port.asset,FundedKey.Asset.mk.injEq,
      FundedKey.Port.balance.injEq,arithmetic,decide_eq_true_eq,reduceCtorEq] at arith ⊢
  all_goals simp_all

def terminal : Tape → Bool
  | [] => true
  | e::es =>
    (match e.op with
     | .retire a => es.all fun f => decide (f.asset ≠ a)
     | _ => true) && terminal es

theorem terminal_iff (t : Tape) : terminal t = true ↔ Terminal t := by
  induction t with
  | nil => simp [terminal,Terminal]
  | cons e es ih =>
    rw [terminal,Terminal,Bool.and_eq_true,ih]
    cases e.op <;> simp

def post (b : Batch) (w : World) (xs : Tape) (e : Effect) :=
  if xs.any (fun f => match f.op with
      | .retire a => decide (e.asset = a)
      | _ => false) then
    decide (w.token e.asset.definition = none) && b.afterEmpty e.asset.definition
  else decide (w.token e.asset.definition = some e.asset.token)

/-- The caller's projection of reverse-index membership must detect
every remaining row, even a physically present balance of zero. -/
def IndexSound (b : Batch) (v : World) :=
  ∀ d, b.afterEmpty d = true → CaptureEffects.Empty v d

theorem cleared {b v} {t : Tape} (sound : IndexSound b v) (ok : t.all (post b v t) = true) :
    Cleared v t := by
  intro e mem a eq
  have same : e.asset = a := by simp [Effect.asset,eq,Op.ports,FundedKey.Port.asset]
  have h := List.all_eq_true.mp ok e mem
  unfold post at h
  split at h
  · rw [← same]
    exact sound _ ((Bool.and_eq_true ..).mp h).2
  · next miss =>
    exact False.elim (miss (List.any_eq_true.mpr ⟨e,mem,by simp [eq,same]⟩))

def added (s : Saved) (b : Batch) := stamp b.source s.effects.length

def checks (s : Saved) (b : Batch) (v : World) :=
  WriteProjection.check b.rank (CaptureLedger.project s.ledger) (CaptureLedger.project v) (plan (added s b)) &&
    (added s b).all (post b v (added s b))

def staged (c : Context) (s next : Saved) (b : Batch)
    (rs : List CaptureLedger.Row) (obs : List Observation) :=
  CaptureStamp.bind c s next (specialize b.scope rs obs
    (checks s b next.ledger) (terminal next.effects && next.effects.all (fun e => arithmetic e.op)))

def apply (c : Context) (s : Saved) (b : Batch) : Option Saved := do
  let xs := added s b
  if !(xs.all (before b s.ledger)) then none else
    let rs ← RemovalOrder.ordering b.removal (plan xs)
    let (obs,v) ← observe s.ledger b.actions
    let next ← extend s b.source v
    if accepted (staged c s next b rs obs) then some next else none

variable {s next : Saved} {b : Batch} {c : Context}

def Sound (b : Batch) (w : World) :=
  Function.Injective b.rank ∧ ∀ obs v, observe w b.actions = some (obs,v) → IndexSound b v

theorem suffix {xs ys : Tape} (last : Terminal (xs ++ ys)) : Terminal ys := by
  induction xs with
  | nil => exact last
  | cons _ _ ih => exact ih last.2

structure Committed (c : Context) (s : Saved) (b : Batch) (next : Saved) : Prop where
  previous : aligned c s
  journal : aligned c next
  effects : next.effects = s.effects ++ added s b
  world : CaptureTrace.History s.ledger (added s b) next.ledger
  projections : ∀ k, WriteProjection.Chain (CaptureLedger.project s.ledger k) (CaptureLedger.project next.ledger k)
    (WriteProjection.rows k (plan (added s b)))
  writes : ∃ rs obs, RemovalOrder.ordering b.removal (plan (added s b)) = some rs ∧
    observe s.ledger b.actions = some (obs,next.ledger) ∧ obs.map WritePermits.Attempt.write = rs ∧
    (∀ act ∈ obs, act.applied = true) ∧
    accepted (staged c s next b rs obs) = true ∧
    ∃ j a, (CaptureScope.run (staged c s next b rs obs)).published = some j ∧
      (CaptureScope.run (staged c s next b rs obs)).inserted = some a ∧
      j.hash = c.2.hash ∧ a.hash = c.2.hash ∧ j.before = CaptureStamp.original c s ∧
      j.commitment = CaptureStamp.commitment c next.journal ∧ a.effects = next.effects

theorem committed (prior : aligned c s) (sound : Sound b s.ledger)
    (ok : apply c s b = some next) : Committed c s b next := by
  simp only [apply] at ok
  split at ok
  · contradiction
  rename_i incoming
  have good : (added s b).all (before b s.ledger) = true := by simpa using incoming
  obtain ⟨rs,order,ok⟩ := Option.bind_eq_some_iff.mp ok
  obtain ⟨⟨obs,v⟩,seen,ok⟩ := Option.bind_eq_some_iff.mp ok
  obtain ⟨new,extended,ok⟩ := Option.bind_eq_some_iff.mp ok
  split at ok
  · next success =>
    cases ok
    obtain ⟨new_ok,rfl,_,eq,_,_⟩ := CaptureStamp.appended prior extended
    have details := CaptureStamp.published (c := c) (s := s) (next := next)
      (i := specialize b.scope rs obs (checks s b next.ledger)
        (terminal next.effects && next.effects.all (fun e => arithmetic e.op))) success
    obtain ⟨j,a,hj,ha,key₁,key₂,prev,journal,tape,_⟩ := details
    have checked := CaptureScope.checked success
    change WritePermits.accepted rs obs = true ∧ checks s b next.ledger = true ∧
      (terminal next.effects && next.effects.all (fun e => arithmetic e.op)) = true ∧
      b.scope.businessOk = true at checked
    obtain ⟨perm,poststate,facts,_⟩ := checked
    obtain ⟨chain,post_ok⟩ := (Bool.and_eq_true ..).mp poststate
    obtain ⟨executed,acks⟩ := CaptureLedger.sealed seen perm
    have last := (terminal_iff _).mp ((Bool.and_eq_true ..).mp facts).1
    rw [eq] at last
    have history := CaptureGroup.replay (t := added s b) (RemovalOrder.original order executed)
      (fun e mem => ready (List.all_eq_true.mp good e mem)) (suffix last)
      (cleared (sound.2 _ _ seen) post_ok)
    exact ⟨prior,new_ok,eq,history,(WriteProjection.check_iff sound.1).mp chain,
      rs,obs,order,seen,(WritePermits.exact_writes perm).1,acks,success,
      j,a,hj,ha,key₁,key₂,prev,journal,tape⟩
  · contradiction

end Fastpq.Security.CaptureBatch
