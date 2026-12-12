import Sumeragi.TimerConfiguration

/-! The anchor, view deadline, and due-Tick branch in §6.11 and §9.1. All
state inputs are observed *at the branch*, after build, stage and retransmit
processing. The call to sign_timeout can still encounter a signer refusal. -/
namespace Sumeragi.ViewDeadline

abbrev Word := Fin (2^64)
def maxMillis : Nat := 2^64 - 1

/-- Operations shared by the arithmetic expressions and their Rust rendering. -/
private structure Ops (α : Type) where
  satAdd : α → α → α
  minimum : α → α → α
  firstView : α → α → α → α

private def math : Ops Nat :=
  ⟨fun a b => min maxMillis (a+b), min, fun v a b => if v = 0 then a else b⟩
private def rust : Ops String where
  satAdd a b := a ++ ".saturating_add(" ++ b ++ ")"
  minimum a b := a ++ ".min(" ++ b ++ ")"
  firstView v a b := "if " ++ v ++ " == 0 { " ++ a ++ " } else { " ++ b ++ " }"

private def allowanceExpr (ops : Ops α) (view retry build : α) : α :=
  ops.firstView view (ops.satAdd retry build) build

structure Round where
  entered : Word
  view : Word
  proposal : Option Word
  retry : Word
  build : Word

def allowance (r : Round) : Nat := allowanceExpr math r.view.val r.retry.val r.build.val

def anchor (r : Round) : Nat :=
  math.minimum (math.satAdd r.entered.val (allowance r)) ((r.proposal.map Fin.val).getD maxMillis)

def deadline (r : Round) (duration : Word) : Nat := math.satAdd (anchor r) duration.val

def allowanceRust := "pub fn propose_allowance(view: u64, chain: &ChainParams, build_timeout: Millis) -> Millis { " ++
  allowanceExpr rust "view" "chain.payload_retry_interval" "build_timeout" ++ " }"

def anchorFormulaRust := "pub fn anchor(t_enter: Millis, view: u64, t_prop: Option<Millis>,
    chain: &ChainParams, build_timeout: Millis,) -> Millis { let entered = " ++
  rust.satAdd "t_enter" "propose_allowance(view, chain, build_timeout)" ++ "; " ++
  rust.minimum "entered" "t_prop.unwrap_or(Millis::MAX)" ++ " }"

def anchorRust := "fn anchor(&self) -> Millis { pacemaker::anchor(
  self.t_enter, self.view, self.t_prop, &self.cfg.params, self.local.build_timeout,) }"

def deadlineRust := "pub fn view_deadline(&self, anchor: Millis, view: u64) -> Millis { " ++
  rust.satAdd "anchor" "self.view_timeout(view)" ++ " }"

private inductive Order where | inclusive | strict
private def Order.test : Order → Nat → Nat → Bool
  | .inclusive, a, b => decide (a ≥ b)
  | .strict, a, b => decide (a > b)
private def Order.rust : Order → String
  | .inclusive => ">="
  | .strict => ">"

private def fenceOrder := Order.inclusive
private def tickOrder := Order.inclusive

def eligible (signer : Bool) (last : Option Word) (view : Word) : Bool :=
  !(!signer || last.any (fun t => fenceOrder.test t.val view.val))

def coreDeadline (signer : Bool) (last : Option Word) (r : Round) (duration : Word) : Option Nat :=
  if eligible signer last r.view then some (deadline r duration) else none

/-- The view passed to sign_timeout by the due-view branch. -/
def request (signer : Bool) (last : Option Word) (r : Round) (duration now : Word) : Option Word :=
  if (coreDeadline signer last r duration).any (fun t => tickOrder.test now.val t)
  then some r.view else none

def eligibleRust := "pub(super) fn view_deadline(&self) -> Option<Millis> {
  if self.signer().is_none() || self.timeout_view.is_some_and(|t| t " ++ fenceOrder.rust ++ " self.view) {
    return None; } Some(self.pm.view_deadline(self.anchor(), self.view)) }"

def tickRust := "pub(super) fn on_tick(&mut self) {
  let h0 = self.height;
  self.build_tick();
  self.stage_tick();
  if self.same_height(h0) { self.retransmit_tick(); }
  if self.view_deadline().is_some_and(|t| self.now " ++ tickOrder.rust ++ " t) {
    self.sign_timeout(self.view); }
  if self.now >= self.last_rebroadcast.saturating_add(self.local.rebroadcast_interval) { self.rebroadcast(); }
  if self.now >= self.status_deadline() { self.broadcast_status(); }
  if self.probe_deadline().is_some_and(|t| self.now >= t) { self.probe_tick(); }
  self.sync_tick(); self.fetch_tick(); self.exec_retry_tick(); }"

theorem anchor_upper (r : Round) : anchor r ≤ r.entered.val + allowance r := by
  simp only [anchor, math]
  omega

theorem anchor_lower (r : Round) (ordered : ∀ t ∈ r.proposal, r.entered.val ≤ t.val) :
    r.entered.val ≤ anchor r := by
  have fits := r.entered.isLt
  cases h : r.proposal with
  | none => simp [anchor, math, maxMillis, h]; omega
  | some p =>
    have hp := ordered p (by simp [h])
    simp [anchor, math, maxMillis, h]
    omega

theorem request_iff (signer : Bool) (last : Option Word) (r : Round) (duration now v : Word) :
    request signer last r duration now = some v ↔
      signer = true ∧ (∀ old ∈ last, old.val < r.view.val) ∧ deadline r duration ≤ now.val ∧ r.view = v := by
  cases signer <;> cases last <;>
    simp [request, coreDeadline, eligible, fenceOrder, tickOrder, Order.test, Option.any] <;>
    split <;> simp_all <;> omega

/-- At the terminal timestamp the saturated deadline is due even if the
mathematical deadline is larger. At every earlier timestamp the two coincide
as tests for firing. -/
theorem deadline_due_iff (r : Round) (duration now : Word) :
    deadline r duration ≤ now.val ↔
      anchor r + duration.val ≤ now.val ∨ now.val = maxMillis := by
  have h := now.isLt
  simp only [deadline, math, maxMillis]
  omega

/-- A good-view decision before the mathematical timeout has positive slack
at the actual branch, provided the decision timestamp is below u64::MAX. -/
theorem noEarlyRequest (signer : Bool) (last : Option Word) (r : Round) (duration now : Word)
    (ordered : ∀ t ∈ r.proposal, r.entered.val ≤ t.val) (room : now.val < maxMillis)
    (early : now.val < r.entered.val + duration.val) :
    request signer last r duration now = none := by
  cases h : request signer last r duration now with
  | none => rfl
  | some v =>
    have due := (deadline_due_iff r duration now).mp ((request_iff ..).mp h).2.2.1
    have lower := anchor_lower r ordered
    omega

/-- Budget used by Liveness.Run.timeout. A tick reaches this branch with the
given live, unfenced round within the allowed tick latency. A successful,
serviced signing request yields the timeout event within localWork. -/
theorem timeoutBy {trace : Liveness.Trace} (p start : Nat) (b : Liveness.Budget)
    (r : Round) (last : Option Word) (duration now : Word)
    (fresh : ∀ old ∈ last, old.val < r.view.val)
    (spread : r.entered.val + allowance r ≤ start + b.anchorSpread)
    (upper : duration.val ≤ b.maxTimeout)
    (tick : deadline r duration ≤ now.val) (service : now.val ≤ deadline r duration + b.tick)
    (signed : request true last r duration now = some r.view →
      Liveness.By trace (now.val + b.localWork) (.sendTimeout p r.view.val)) :
    Liveness.By trace (start + b.timeoutBy) (.sendTimeout p r.view.val) := by
  have fires := (request_iff true last r duration now r.view).mpr ⟨rfl, fresh, tick, rfl⟩
  apply (signed fires).later
  have a := anchor_upper r
  have bound : deadline r duration ≤ anchor r + duration.val := Nat.min_le_right ..
  unfold Liveness.Budget.timeoutBy
  omega

/-- The model's timeout at the current level fits the implementation's Millis. -/
def durationAt (t : Pacemaker.Timer) (startLevel : Fin (2^32)) (view : Word) : Word :=
  ⟨t.timeoutAt (min t.levelCap (startLevel.val + view.val)), by
    have h := TimeoutTableRefinement.timeoutAt_le_cap t (min t.levelCap (startLevel.val + view.val))
    have bound := t.capFits
    omega⟩

/-- Use the current receiver's cached level cap and the compiled level selection
before evaluating the Core Tick branch. -/
def computedRequest (fields : TimerConfiguration.Fields) (startLevel : Fin (2^32)) (signer : Bool)
    (last : Option Word) (r : Round) (now : Word) : Option Word := do
  let ms ← TimerConfiguration.duration fields startLevel.val r.view.val
  if fits : ms < 2^64 then request signer last r ⟨ms, fits⟩ now else none

variable {base raw : Word} {fields : TimerConfiguration.Fields} (positive : 0 < base.val)
  (ready : TimerConfiguration.Reached base raw fields)
include ready

theorem computedRequest_eq (level : Fin (2^32)) (signer : Bool) (last : Option Word)
    (r : Round) (now : Word) :
    computedRequest fields level signer last r now =
      request signer last r (durationAt (TimerConfiguration.timer base raw positive) level r.view) now := by
  have fits := (durationAt (TimerConfiguration.timer base raw positive) level r.view).isLt
  simp only [durationAt] at fits
  simp [computedRequest, TimerConfiguration.duration_exact positive ready _ _ level.isLt r.view.isLt,
    fits, durationAt]

/-- Supply the timeout event at the bound used by the height-progress proof
from the initialized or reconfigured timer, bounded tick service and a serviced signer. -/
theorem computedTimeoutBy {trace : Liveness.Trace} (p start : Nat) (b : Liveness.Budget)
    (level : Fin (2^32)) (r : Round) (last : Option Word) (now : Word)
    (fresh : ∀ old ∈ last, old.val < r.view.val)
    (spread : r.entered.val + allowance r ≤ start + b.anchorSpread)
    (cap : (TimerConfiguration.timer base raw positive).cap ≤ b.maxTimeout)
    (tick : deadline r (durationAt (TimerConfiguration.timer base raw positive) level r.view) ≤ now.val)
    (service : now.val ≤ deadline r (durationAt (TimerConfiguration.timer base raw positive) level r.view) + b.tick)
    (signed : computedRequest fields level true last r now = some r.view →
      Liveness.By trace (now.val + b.localWork) (.sendTimeout p r.view.val)) :
    Liveness.By trace (start + b.timeoutBy) (.sendTimeout p r.view.val) := by
  rw [computedRequest_eq positive ready] at signed
  apply timeoutBy p start b r last _ now fresh spread _ tick service signed
  exact Nat.le_trans (TimeoutTableRefinement.timeoutAt_le_cap ..) cap

/-- In a mature view with the decision slack required by Liveness.Run.fits,
the actual Tick branch cannot request a timeout through the decision bound.
Here start is the earliest group entry, and proposal acceptance is at or
after this member's entry. Saturation of the host clock is explicit. -/
theorem decisionWindow (start : Nat) (b : Liveness.Budget) (level : Fin (2^32))
    (signer : Bool) (last : Option Word) (r : Round) (now : Word)
    (mature : 69 ≤ r.view.val) (entered : start ≤ r.entered.val)
    (ordered : ∀ t ∈ r.proposal, r.entered.val ≤ t.val)
    (slack : b.decisionBy < (TimerConfiguration.timer base raw positive).cap)
    (before : now.val ≤ start + b.decisionBy) (room : now.val < maxMillis) :
    computedRequest fields level signer last r now = none := by
  rw [computedRequest_eq positive ready]
  apply noEarlyRequest _ _ _ _ _ ordered room
  let t := TimerConfiguration.timer base raw positive
  have reached : t.levelCap ≤ level.val + r.view.val := by
    have h := TimeoutTableRefinement.levelCap_le_69 t
    omega
  have actual : (durationAt t level r.view).val = t.cap := by
    simp only [durationAt, Nat.min_eq_left reached]
    exact Pacemaker.capTimeout t
  change now.val < r.entered.val + (durationAt t level r.view).val
  change b.decisionBy < t.cap at slack
  omega

omit ready

/-- An observer and a voter that already timed out cannot request a timeout on
a tick, even at the terminal clock. An eligible voter fires exactly at equality. -/
example : let r : Round := ⟨5, 3, none, 1, 2⟩
    request true none r 4 10 = none ∧ request true none r 4 11 = some 3 ∧
    request false none r 4 11 = none ∧ request true (some 3) r 4 11 = none := by decide

/-- With one millisecond left on the host clock, two milliseconds of timer
duration give a deadline at the terminal timestamp. Both sides of that
boundary are observable in the normal branch. -/
example : let last : Word := ⟨2^64-1, by decide⟩
    let prev : Word := ⟨2^64-2, by decide⟩
    let r : Round := ⟨prev, 0, some prev, 9, 7⟩
    request true none r 2 prev = none ∧ request true none r 2 last = some 0 := by decide

end Sumeragi.ViewDeadline
