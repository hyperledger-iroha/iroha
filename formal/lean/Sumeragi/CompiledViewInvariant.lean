import Sumeragi.SigningTraceEntry
import Sumeragi.CompiledViewInvariantProgram

/-!
# The view invariant: `high_pqc.view ≤ Core.view`, and `bounded` at every Timeout

`CompiledSigningTrace.Seg.timeout` assumes `bounded`: at a fresh Timeout for view `w`,
the live lock's view is at most `w`. This module derives that premise. It refines
`CompiledSigningTrace.Trace` by `VTrace`, whose steps also carry `Core.view` and the
compiled calls that change it. Every `VTrace` projects to a `Trace` in which each
`Seg.timeout` has its `bounded` premise proved, not assumed.

## What the MIR translator checks (`scripts/formal/sumeragi_view_invariant_mir.py`)

* `Core.view` is written only by `advance_to`, `enter_height` and `restore_round`.
  `Core.high_pqc` is written only by `on_qc`, `enter_height` and `restore_round`.
  `Core.awaiting` is written only by `commit_height` and `enter_height`. No other
  function assigns or mutably borrows these fields.
* `advance_to` is called only by `sign_timeout`, `on_qc` and `on_verified_tc`.
* `sign_timeout` has exactly six call sites (`TimeoutSite`). Four pass a fresh read of
  `Core.view` in the calling block. `signed_defect` passes the proposal view under the
  guard `p.view == view`. `timeout_insert` passes `w_star` under the guard
  `w_star ≥ view`. No `Core` call and no view write lies between the guard and the call.
* `on_qc` is called with a constant route at each of its five call sites
  (`onQcRoutes`). `PqcVia::Tc` is built only in `on_verified_tc`, for the TC's
  `high_pqc`.
* The windows in which the invariant can be false are the store in `on_qc` up to
  its advance (non-TC routes), and the store up to `on_verified_tc`'s advance (TC
  route). The `Core` calls in them (`learnWindow`, `tcWindow`) reach no `sign_timeout`,
  no writer of the view, the lock or `awaiting`, and no `on_qc` or `on_verified_tc`.
  On the TC route, `on_qc` returns from bb69 without any call. **So no `sign_timeout`
  can run between a lock store and the advance that follows it.** The reads of the
  view and `awaiting` in a window equal the reads at its start.

These are frame facts about the MIR. As for `CompiledSigningTrace`, the link from an
execution to a `VTrace` is the translator's check, not a Lean theorem. Within one
height (no `enter_height` or `restore_round`), each change of `Core.view` or
`Core.high_pqc` is a `VStep.timeout`, `VStep.learn` or `VStep.verifiedTc`. Every other
stretch is `Neutral` and changes neither.

## Routes of `on_qc`

* Wire, timeout and formed routes (`VStep.learn`): after the lock step, `on_qc`
  calls `advance_to(c.view, false)` if `c.view > view`. A store requires
  `awaiting = false` (`store_observation`), so that advance runs and `view = c.view`.
* TC route (`VStep.verifiedTc`): `on_qc(tc.high_pqc, Tc)` skips the advance. Then
  `on_verified_tc` calls `advance_to(tc.view + 1, true)` if `tc.view ≥ view` and
  `!awaiting`. The invariant is restored if `high_pqc.view ≤ tc.view` (the TC
  verifier's `HqAboveView` check, premise `qcBound`) and `tc.view + 1` does not overflow
  (premise `finite`). Without `finite` this step breaks the invariant (`tc_overflow`).
  The compiled `on_verified_tc` never takes it: it computes `tc.view.checked_add(1)`
  first and drops a TC at `u64::MAX` before `on_qc`, so a call that reaches `on_qc`
  meets `finite`, and the other call has no effect (`TcOverflow.compiled_vstep`).
-/

namespace Sumeragi.CompiledViewInvariant

open CompiledSigningProgram CompiledSigning CompiledSigningTraceProgram CompiledSigningTrace
open CompiledViewInvariantProgram
open SigningRefinement (View)

/-- The signer state together with `Core.view`. -/
structure VState where
  sig : Sig
  view : View

/-- **The view invariant**: the live lock's view does not exceed `Core.view`. -/
def Inv (s : VState) : Prop := ∀ q, s.sig.high = some q → q.view ≤ s.view

/-! ## Chains of stretches -/

/-- A sequence of stretches, each starting where the previous one ended. -/
inductive Chain : Sig → List (Event × List Event) → Sig → Prop where
  | nil (σ : Sig) : Chain σ [] σ
  | cons {σ σ' σ'' : Sig} {e : Event} {out : List Event} {rest : List (Event × List Event)}
      (seg : Seg σ e out σ') (tail : Chain σ' rest σ'') : Chain σ ((e, out) :: rest) σ''

/-- Write the events of a chain at consecutive indices, as `Trace.step` does. -/
def extend : (Nat → Event) → Nat → List (Event × Nat) → List (Event × List Event) →
    (Nat → Event) × Nat × List (Event × Nat)
  | h, n, rel, [] => (h, n, rel)
  | h, n, rel, (e, out) :: rest =>
    extend (appendAt h n e) (n + 1) (rel ++ out.map fun x => (x, n)) rest

theorem traceChain {base : Nat → Event} {cut : Nat} {σ₀ : Sig} {h : Nat → Event} {n : Nat}
    {σ σ' : Sig} {rel : List (Event × Nat)} {segs : List (Event × List Event)}
    (tr : Trace base cut σ₀ h n σ rel) (c : Chain σ segs σ') :
    Trace base cut σ₀ (extend h n rel segs).1 (extend h n rel segs).2.1 σ'
      (extend h n rel segs).2.2 := by
  induction c generalizing h n rel with
  | nil => exact tr
  | cons seg _ ih => exact ih (Trace.step tr seg)

/-- The stretches that change neither the lock nor the view: the `Seg` constructors
other than `timeout`, `learn` and `advance`, with the same premises. -/
inductive Neutral : Sig → Event → List Event → Sig → Prop where
  | prepare (σ : Sig) (controls : PrepareInput) (base : RecordInput) (me : Nat)
      (c : PrepareReservation.Vote) (out : RecordResult) (log : List VoteEffect)
      (record : base.safety = σ.safety) (lock : base.high = σ.high)
      (fence : controls.timeout.map UInt64.toNat = σ.timeoutView.map Fin.val)
      (calls : (prepareStep (prepareFromRecord controls base)).calls = [.persist, .cast me c])
      (run : runPrepareCast controls base = some (out, log)) :
      Neutral σ (prepareEvent (σ.safety.bind (·.prepare)) c) (out.vote.toList.map voteEvent)
        {σ with safety := out.safety, mine := {σ.mine with prepare := out.vote.or σ.mine.prepare}}
  | commit (σ : Sig) (controls : CommitInput) (base : RecordInput) (x : Value)
      (record : base.safety = σ.safety) (lock : base.high = σ.high)
      (fence : controls.floor = σ.timeoutView)
      (cast : CTEffect.cast (.commit controls.view.val x) ∈ commitRun (commitSite controls base)) :
      Neutral σ (.commit controls.view.val x)
        ((recordVote (commitCallee base controls.view x)).vote.toList.map voteEvent)
        {σ with safety := (recordVote (commitCallee base controls.view x)).safety,
                mine := {σ.mine with commit :=
                  (recordVote (commitCallee base controls.view x)).vote.or σ.mine.commit}}
  | persist (σ : Sig) (tc : Option Nat) :
      Neutral σ .idle [] {σ with safety := (persistImage σ.high tc σ.safety).1}
  | proposal (σ : Sig) (o : Nat) :
      Neutral σ .idle [] {σ with safety := σ.safety.map fun r => {r with other := o}}
  | resendPrepare (σ : Sig) (v : OwnVote) (held : σ.mine.prepare = some v) :
      Neutral σ .idle [voteEvent v] σ
  | resendCommit (σ : Sig) (v : OwnVote) (held : σ.mine.commit = some v) :
      Neutral σ .idle [voteEvent v] σ
  | rebroadcast (σ : Sig) (p : Nat × Option Nat) (held : σ.mine.timeout = some p) :
      Neutral σ .idle [.timeout p.1 p.2] σ

theorem Neutral.seg {σ σ' : Sig} {e : Event} {out : List Event} (n : Neutral σ e out σ') :
    Seg σ e out σ' := by
  cases n with
  | prepare controls base me c out log record lock fence calls run =>
    exact .prepare _ controls base me c out log record lock fence calls run
  | commit controls base x record lock fence cast => exact .commit _ controls base x record lock fence cast
  | persist tc => exact .persist _ tc
  | proposal o => exact .proposal _ o
  | resendPrepare v held => exact .resendPrepare _ v held
  | resendCommit v held => exact .resendCommit _ v held
  | rebroadcast p held => exact .rebroadcast _ p held

theorem Neutral.high {σ σ' : Sig} {e : Event} {out : List Event} (n : Neutral σ e out σ') :
    σ'.high = σ.high := by
  cases n <;> rfl

/-! ## The compiled view writes -/

/-- `Seg.advance`'s effect: the `Mine` reset of `advance_to`. -/
def reset (σ : Sig) : Sig := {σ with mine := {timeout := σ.mine.timeout}}

/-- `sign_timeout(w)`: `Core.view` after the call. It calls `advance_to(w, false)` exactly
when the call is accepted and `w > view` (`timeoutRun`'s `.advance w`). `aw` is the
`awaiting` flag `advance_to` reads at bb1. -/
def timeoutNext (i : TimeoutInput) (w : View) (aw : Bool) (view : View) : View :=
  if timeoutAccepted i w && timeoutAdvances i w then advanceView view w aw else view

/-- `on_qc(c, via)` up to its advance: the stretches (lock step, then the `Mine` reset of
`advance_to(c.view, false)` if it runs), the signer state and the view. -/
def learnSegs (i : LockInput) (view : View) : List (Event × List Event) :=
  (learnEvent i, []) :: (if learnAdvances (lockExit i) i.via i.candidate.view view then [(.idle, [])] else [])

def learnSig (i : LockInput) (view : View) (σ : Sig) : Sig :=
  if learnAdvances (lockExit i) i.via i.candidate.view view then reset {σ with high := lockHigh i}
  else {σ with high := lockHigh i}

def learnNext (i : LockInput) (view : View) : View :=
  if learnAdvances (lockExit i) i.via i.candidate.view view then advanceView view i.candidate.view i.awaiting
  else view

/-- `on_verified_tc(tc, _)` from its `on_qc(tc.high_pqc, Tc)` call (if the TC has a high
PrepareQC) to its `advance_to(tc.view + 1, true)`. `t` is `tc.view`. `aw` is the `awaiting`
flag read at bb14, which `advance_to` reads again at bb1. -/
def tcLock (q : Option LockInput) (σ : Sig) : Sig :=
  match q with
  | none => σ
  | some i => {σ with high := lockHigh i}

def tcSegs (q : Option LockInput) (t view : View) (aw : Bool) : List (Event × List Event) :=
  (match q with
   | none => []
   | some i => [(learnEvent i, [])]) ++ (if (tcNext t view aw).isSome then [(.idle, [])] else [])

def tcSig (q : Option LockInput) (t view : View) (aw : Bool) (σ : Sig) : Sig :=
  if (tcNext t view aw).isSome then reset (tcLock q σ) else tcLock q σ

def tcView (t view : View) (aw : Bool) : View := (tcNext t view aw).getD view

/-- One reducer step at one key and height, with the view. Premises are observations of
the compiled call at the step start, as in `Seg`. -/
inductive VStep : VState → List (Event × List Event) → VState → Prop where
  /-- A stretch that writes neither the lock nor the view. -/
  | neutral {s : VState} {e : Event} {out : List Event} {σ' : Sig} (n : Neutral s.sig e out σ') :
      VStep s [(e, out)] ⟨σ', s.view⟩
  /-- `sign_timeout(w)` from the call site `site`, up to its `timeout_insert` call. `x` is
  the site's own value (`signed_defect`'s proposal view, `timeout_insert`'s `w_star`).
  `reach` is the site's compiled guard, read against the current view. There is no
  `bounded` premise. -/
  | timeout (s : VState) (site : TimeoutSite) (x : View) (i : TimeoutInput) (tc : Option Nat)
      (aw : Bool)
      (reach : siteReach site s.view x = true)
      (viewObs : i.view = s.view)
      (floor : i.floor = s.sig.timeoutView)
      (source : i.source = ⟨s.sig.safety.isSome, s.sig.high⟩)
      (advanced : i.advanced = ⟨s.sig.safety.isSome, s.sig.high⟩)
      (prior : ∀ r, s.sig.safety = some r → i.prior.map reservedViews = r.timeout) :
      VStep s [(timeoutSegEvent i (siteArg site s.view x), releasedOf (timeoutRun i (siteArg site s.view x)))]
        ⟨(timeoutRun i (siteArg site s.view x)).foldl (sigApply tc) s.sig,
         timeoutNext i (siteArg site s.view x) aw s.view⟩
  /-- `on_qc(c, via)` on the wire, timeout or formed route, up to its advance. -/
  | learn (s : VState) (i : LockInput) (high : i.high = s.sig.high) (route : i.via ≠ .tc) :
      VStep s (learnSegs i s.view) ⟨learnSig i s.view s.sig, learnNext i s.view⟩
  /-- `on_verified_tc(tc, _)` from its `on_qc(tc.high_pqc, Tc)` call to its advance.
  `qcBound`: the TC verifier rejects `high_pqc.view > tc.view` (`HqAboveView`).
  `awStore`: no `awaiting` write lies between `on_qc`'s read and bb14 (translator).
  `finite`: `tc.view + 1` does not overflow; the compiled call returns before `on_qc`
  otherwise (`CompiledVerifiedTc.effects_overflow`), and `tc_overflow` shows this step
  needs it. -/
  | verifiedTc (s : VState) (t : View) (q : Option LockInput) (aw : Bool)
      (route : ∀ i, q = some i → i.via = .tc)
      (high : ∀ i, q = some i → i.high = s.sig.high)
      (qcBound : ∀ i, q = some i → i.candidate.view ≤ t)
      (awStore : ∀ i, q = some i → lockExit i = .store → aw = i.awaiting)
      (finite : t.val + 1 < 2 ^ 64) :
      VStep s (tcSegs q t s.view aw) ⟨tcSig q t s.view aw s.sig, tcView t s.view aw⟩

/-- A finite sequence of steps from `s₀` at stream index `cut`. -/
inductive VTrace (base : Nat → Event) (cut : Nat) (s₀ : VState) :
    (Nat → Event) → Nat → VState → List (Event × Nat) → Prop where
  | start : VTrace base cut s₀ base cut s₀ []
  | step {h : Nat → Event} {n : Nat} {s s' : VState} {rel : List (Event × Nat)}
      {segs : List (Event × List Event)}
      (prefixRun : VTrace base cut s₀ h n s rel) (st : VStep s segs s') :
      VTrace base cut s₀ (extend h n rel segs).1 (extend h n rel segs).2.1 s' (extend h n rel segs).2.2

/-! ## Call-site arguments and the derived `bounded` premise -/

/-- The exact argument of every `sign_timeout` call site. -/
theorem site_args (v x : View) :
    siteArg .checkHeld v x = v ∧ siteArg .signedDefect v x = x ∧ siteArg .rejectPayload v x = v ∧
      siteArg .timeoutInsert v x = x ∧ siteArg .onTick v x = v ∧ siteArg .rebroadcast v x = v :=
  ⟨rfl, rfl, rfl, rfl, rfl, rfl⟩

/-- **Every `sign_timeout(w)` call site passes `w ≥ view`.** `signed_defect` passes the
view itself (guard `p.view == view`); `timeout_insert` passes `w_star ≥ view`. -/
theorem site_ge (site : TimeoutSite) (v x : View) (reach : siteReach site v x = true) :
    v ≤ siteArg site v x := by
  cases site <;> simp [siteReach, siteArg] at reach ⊢
  · exact Fin.le_of_eq reach.symm
  · exact reach

/-- **`bounded` holds at every `sign_timeout` call site** of a state satisfying the
invariant. This is `Seg.timeout`'s `bounded` premise; the reservation test is not needed. -/
theorem timeout_bounded {s : VState} (inv : Inv s) {site : TimeoutSite} {x : View}
    (reach : siteReach site s.view x = true) (i : TimeoutInput) :
    timeoutReserved i (siteArg site s.view x) = none →
      ∀ q, s.sig.high = some q → q.view.val ≤ (siteArg site s.view x).val :=
  fun _ q hq => Fin.le_trans (inv q hq) (site_ge site s.view x reach)

/-! ## The invariant is preserved -/

theorem sigApply_high (tc : Option Nat) (σ : Sig) (e : CTEffect) : (sigApply tc σ e).high = σ.high := by
  cases e with
  | remember ev => cases ev <;> rfl
  | _ => rfl

theorem fold_high (tc : Option Nat) (l : List CTEffect) (σ : Sig) :
    (l.foldl (sigApply tc) σ).high = σ.high := by
  induction l generalizing σ with
  | nil => rfl
  | cons e l ih => simp only [List.foldl]; rw [ih, sigApply_high]

theorem advanceView_ge (view w : View) (aw : Bool) : view ≤ advanceView view w aw := by
  unfold advanceView
  by_cases h : w ≤ view
  · simp [h]
  · cases aw
    · simp only [h, decide_false, Bool.false_eq_true, if_false]
      exact Fin.le_of_lt (Fin.not_le.mp h)
    · simp [h]

theorem timeoutNext_ge (i : TimeoutInput) (w : View) (aw : Bool) (view : View) :
    view ≤ timeoutNext i w aw view := by
  unfold timeoutNext
  split
  · exact advanceView_ge view w aw
  · exact Fin.le_refl _

theorem learnNext_ge (i : LockInput) (view : View) : view ≤ learnNext i view := by
  unfold learnNext
  split
  · exact advanceView_ge _ _ _
  · exact Fin.le_refl _

theorem tcView_ge (t view : View) (aw : Bool) : view ≤ tcView t view aw := by
  unfold tcView tcNext
  split
  · split
    · cases aw
      · simp only [Bool.false_eq_true, if_false, Option.getD_some]
        rename_i ge
        exact Fin.le_trans (of_decide_eq_true ge) (Fin.le_of_lt (Nat.lt_succ_self _))
      · exact Fin.le_refl _
    · exact Fin.le_refl _
  · exact Fin.le_refl _

/-- A stretch of `on_qc` with an advance requires `awaiting = false`: both the store
and the keep exit are behind the `awaiting` test. -/
theorem learnAdvances_live {i : LockInput} {view : View}
    (adv : learnAdvances (lockExit i) i.via i.candidate.view view = true) : i.awaiting = false := by
  unfold learnAdvances at adv
  cases aw : i.awaiting
  · rfl
  · cases hc : i.commit <;> simp [lockExit, aw, hc] at adv

/-- The TC route never advances inside `on_qc`; `on_verified_tc` does. -/
theorem learnAdvances_tc (e : LockExit) (c view : View) : learnAdvances e .tc c view = false := by
  simp [learnAdvances]

/-- When `on_qc` advances, `advance_to(c.view, false)` runs to the view write, so the view
becomes `c.view` and the `Mine` reset in `learnSig` is a real one. -/
theorem learn_view {i : LockInput} {view : View}
    (adv : learnAdvances (lockExit i) i.via i.candidate.view view = true) :
    learnNext i view = i.candidate.view := by
  have gt : i.candidate.view > view := by
    simp [learnAdvances] at adv
    exact adv.2
  unfold learnNext
  rw [if_pos adv, learnAdvances_live adv]
  simp [advanceView, Fin.not_le.mpr gt]

/-- When `on_verified_tc` advances, it was live, the TC was at or above the view, and the
view becomes `tc.view + 1`. Then `advance_to` runs to the view write, so the `Mine` reset
in `tcSig` is a real one. -/
theorem tc_view {t view v : View} {aw : Bool} (h : tcNext t view aw = some v) :
    v.val = t.val + 1 ∧ aw = false ∧ view ≤ t := by
  unfold tcNext at h
  split at h
  · split at h
    · cases aw
      · simp only [Bool.false_eq_true, if_false, Option.some.injEq] at h
        subst h
        rename_i ge
        exact ⟨rfl, rfl, of_decide_eq_true ge⟩
      · cases h
    · cases h
  · cases h

/-- **Preservation.** Every step from a state satisfying the invariant is a chain of
compiled stretches (with `bounded` proved for its `Seg.timeout`) and ends in a state
satisfying the invariant. -/
theorem VStep.chain_inv {s s' : VState} {segs : List (Event × List Event)} (inv : Inv s)
    (st : VStep s segs s') : Chain s.sig segs s'.sig ∧ Inv s' := by
  cases st with
  | neutral n =>
    refine ⟨Chain.cons n.seg (Chain.nil _), ?_⟩
    intro q hq
    rw [n.high] at hq
    exact inv q hq
  | timeout site x i tc aw reach viewObs floor source advanced prior =>
    refine ⟨Chain.cons (Seg.timeout s.sig i (siteArg site s.view x) tc floor source advanced prior
      (timeout_bounded inv reach i)) (Chain.nil _), ?_⟩
    intro q hq
    simp only [fold_high] at hq
    exact Fin.le_trans (inv q hq) (timeoutNext_ge _ _ _ _)
  | learn i high route =>
    constructor
    · by_cases adv : learnAdvances (lockExit i) i.via i.candidate.view s.view = true
      · simp only [learnSegs, learnSig, adv, if_true]
        exact Chain.cons (Seg.learn s.sig i high) (Chain.cons (Seg.advance _) (Chain.nil _))
      · simp only [learnSegs, learnSig, adv]
        exact Chain.cons (Seg.learn s.sig i high) (Chain.nil _)
    · intro q hq
      have hh : (learnSig i s.view s.sig).high = lockHigh i := by
        unfold learnSig; split <;> rfl
      rw [hh] at hq
      show q.view ≤ learnNext i s.view
      by_cases st : lockExit i = .store
      · rw [show lockHigh i = some i.candidate by simp [lockHigh, st]] at hq
        cases hq
        by_cases adv : learnAdvances (lockExit i) i.via i.candidate.view s.view = true
        · have gt : i.candidate.view > s.view := by
            simp [learnAdvances, st] at adv
            exact adv.2
          unfold learnNext
          rw [if_pos adv, (store_observation st).2.1]
          simp [advanceView, Fin.not_le.mpr gt]
        · unfold learnNext
          rw [if_neg adv]
          simp [learnAdvances, st, route] at adv
          exact adv
      · rw [show lockHigh i = i.high by simp [lockHigh, st], high] at hq
        exact Fin.le_trans (inv q hq) (learnNext_ge i s.view)
  | verifiedTc t q aw route high qcBound awStore finite =>
    constructor
    · cases q with
      | none =>
        by_cases adv : (tcNext t s.view aw).isSome = true
        · simp only [tcSegs, tcSig, tcLock, adv, if_true, List.nil_append]
          exact Chain.cons (Seg.advance _) (Chain.nil _)
        · simp only [tcSegs, tcSig, tcLock, adv, List.nil_append]
          exact Chain.nil _
      | some i =>
        by_cases adv : (tcNext t s.view aw).isSome = true
        · simp only [tcSegs, tcSig, tcLock, adv, if_true, List.singleton_append]
          exact Chain.cons (Seg.learn s.sig i (high i rfl)) (Chain.cons (Seg.advance _) (Chain.nil _))
        · simp only [tcSegs, tcSig, tcLock, adv]
          exact Chain.cons (Seg.learn s.sig i (high i rfl)) (Chain.nil _)
    · intro c hc
      have hh : (tcSig q t s.view aw s.sig).high = (tcLock q s.sig).high := by
        unfold tcSig; split <;> rfl
      rw [hh] at hc
      show c.view ≤ tcView t s.view aw
      cases q with
      | none => exact Fin.le_trans (inv c hc) (tcView_ge _ _ _)
      | some i =>
        simp only [tcLock] at hc
        by_cases st : lockExit i = .store
        · rw [show lockHigh i = some i.candidate by simp [lockHigh, st]] at hc
          cases hc
          have aw0 : aw = false := (awStore i rfl st).trans (store_observation st).2.1
          subst aw0
          have bound := qcBound i rfl
          unfold tcView tcNext
          rw [dif_pos finite]
          by_cases ge : t ≥ s.view
          · simp only [ge, decide_true, if_true, Bool.false_eq_true, if_false, Option.getD_some]
            show i.candidate.view.val ≤ t.val + 1
            exact Nat.le_succ_of_le bound
          · simp only [ge, decide_false, Bool.false_eq_true, if_false, Option.getD_none]
            exact Fin.le_trans bound (Fin.le_of_lt (Fin.not_le.mp ge))
        · rw [show lockHigh i = i.high by simp [lockHigh, st], high i rfl] at hc
          exact Fin.le_trans (inv c hc) (tcView_ge _ _ _)

/-- **Projection.** A `VTrace` from a state satisfying the invariant is a
`CompiledSigningTrace.Trace` of its signer states, and every state on it satisfies the
invariant. -/
theorem project {base : Nat → Event} {cut : Nat} {s₀ : VState} {h : Nat → Event} {n : Nat}
    {s : VState} {rel : List (Event × Nat)} (inv₀ : Inv s₀) (vt : VTrace base cut s₀ h n s rel) :
    Trace base cut s₀.sig h n s.sig rel ∧ Inv s := by
  induction vt with
  | start => exact ⟨Trace.start, inv₀⟩
  | step _ st ih =>
    obtain ⟨tr, inv⟩ := ih
    obtain ⟨c, inv'⟩ := st.chain_inv inv
    exact ⟨traceChain tr c, inv'⟩

/-- **`follows` with no `bounded` premise.** -/
theorem follows' {base : Nat → Event} {cut : Nat} {s₀ : VState} {h : Nat → Event} {n : Nat}
    {s : VState} {rel : List (Event × Nat)}
    (initial : Signer.Follows base) (entry : Matches base cut s₀.sig) (inv₀ : Inv s₀)
    (vt : VTrace base cut s₀ h n s rel) :
    Signer.Follows h ∧ Signer.before h n = proj s.sig ∧
      (∀ x k, (x, k) ∈ rel → ∃ t ≤ k, h t = x) ∧ (∀ t < cut, h t = base t) :=
  follows initial entry (project inv₀ vt).1

/-- A fresh entry satisfies the invariant: it clears the lock and sets view zero
(`CompiledEnter.initial_eq`; the later entry calls write neither). -/
theorem inv_fresh (record : Option RecordImage) : Inv ⟨freshSig record, 0⟩ := by
  intro q hq
  cases hq

/-- **Fresh entry, view invariant and `follows`, composed.** After a compiled fresh entry
with no restored record (view zero), every `VTrace` extends the empty history to one that
follows the signer rule. There is no `entry` and no `bounded` premise. -/
theorem fresh_follows (i : CompiledEnter.Inputs) (c : AppliedNotice.Config) (t : UInt64)
    (other : Nat) (σ : Sig)
    (noneDue : CompiledEnter.dueRecords (CompiledEnter.pruneKeys i.keys t) t = [])
    {h : Nat → Event} {n : Nat} {s : VState} {rel : List (Event × Nat)}
    (vt : VTrace (fun _ => .idle) 0
      ⟨(CompiledEnter.steps i c t).foldl (SigningTraceEntry.entryWrite (CompiledEnter.selected i c t).2.2
        (CompiledEnter.selected i c t).2.1 other) σ, 0⟩ h n s rel) :
    Signer.Follows h ∧ Signer.before h n = proj s.sig ∧ (∀ x k, (x, k) ∈ rel → ∃ u ≤ k, h u = x) ∧
      Inv s := by
  have idle : Signer.Follows (fun _ => Event.idle) := fun _ => trivial
  have inv₀ : Inv ⟨(CompiledEnter.steps i c t).foldl (SigningTraceEntry.entryWrite
      (CompiledEnter.selected i c t).2.2 (CompiledEnter.selected i c t).2.1 other) σ, 0⟩ := by
    show Inv ⟨_, 0⟩
    rw [SigningTraceEntry.compiled_entry i c t other σ noneDue]
    exact inv_fresh _
  have run := follows' idle (SigningTraceEntry.entry_matches i c t other σ noneDue) inv₀ vt
  exact ⟨run.1, run.2.1, run.2.2.1, (project inv₀ vt).2⟩

/-! ## Why `VStep.verifiedTc` needs `finite` -/

/-- **`finite` is needed by the model step.** At a TC view `2^64 - 1` with an attached
PrepareQC above the current view, the model's verified-TC functions (`tcSig`, `tcView`)
store the lock and do not advance. The invariant is then false, and a later `sign_timeout`
from `on_tick` (argument `view`) would sign at a view below the lock, so its `bounded`
premise fails. Every other premise of `VStep.verifiedTc` holds.

This is a statement about the model, not about the compiled program: the compiled
`on_verified_tc` computes `tc.view.checked_add(1)` before its high-TC write and its `on_qc`
call and returns on `None`, so it never takes this step (`CompiledVerifiedTc.effects_overflow`,
`TcOverflow.compiled_vstep`). It is why that order is required. -/
theorem tc_overflow :
    ∃ (s : VState) (t : View) (i : LockInput),
      Inv s ∧ t.val + 1 = 2 ^ 64 ∧ i.via = .tc ∧ i.high = s.sig.high ∧ i.candidate.view ≤ t ∧
      lockExit i = .store ∧ tcNext t s.view i.awaiting = none ∧
      ¬ Inv ⟨tcSig (some i) t s.view i.awaiting s.sig, tcView t s.view i.awaiting⟩ ∧
      siteArg .onTick (tcView t s.view i.awaiting) 0 = 0 ∧
      ∃ q, (tcSig (some i) t s.view i.awaiting s.sig).high = some q ∧ ¬ q.view.val ≤ (0 : View).val := by
  refine ⟨⟨freshSig none, 0⟩, ⟨2 ^ 64 - 1, by decide⟩,
    ⟨false, .tc, false, 3, 3, ⟨1, ⟨7, 11⟩⟩, none, false⟩, inv_fresh none, rfl, rfl, rfl,
    by decide, rfl, rfl, ?_, rfl, ⟨1, ⟨7, 11⟩⟩, rfl, by decide⟩
  intro inv
  have := inv ⟨1, ⟨7, 11⟩⟩ rfl
  exact absurd this (by decide)

end Sumeragi.CompiledViewInvariant
