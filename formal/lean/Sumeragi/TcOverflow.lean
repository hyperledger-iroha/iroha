import Sumeragi.CompiledVerifiedTc

/-! # The overflow branch of `on_verified_tc`

`on_verified_tc(tc, _)` computes `tc.view.checked_add(1)` first and, on `None`
(`tc.view = u64::MAX`), drops `tc` and returns before any other effect
(`CompiledVerifiedTc.effects_overflow`; spec §6.7 rule 1). `VStep.verifiedTc` covers only
`tc.view + 1 < 2^64` (premise `finite`). This module represents the other branch.

* `Step` is the overflow branch as a `VStep`-style relation: a lock step of the TC route, if
  any, and no view change (`Step.shape`). `compiled_overflow`: a compiled call at
  `tc.view = u64::MAX` is a `Step`, with no lock step (`CompiledVerifiedTc.lock_overflow`).
* `Step.inv_iff`: from a state satisfying `Inv`, the step ends in a state satisfying `Inv`
  **exactly when** `NoRaise`: a lock it stores is not above the current view.
* `Step.vstep`: under `NoRaise` the step is already a `VStep` (of existing constructors), so
  a trace with such overflow steps (`OTrace`) is a `VTrace` (`OTrace.vtrace`, `otrace_inv`,
  `follows_otrace`).
* `compiled_noRaise`: a compiled call at `u64::MAX` stores no lock, so `NoRaise` holds and
  the call is a `VStep` in every state (`compiled_overflow_vstep`).
  `compiled_vstep`: the step of any compiled call, with `TcLink` and the route derived from
  the program, under `finite ∨ NoRaise` in place of `finite`; `compiled_vstep_any` derives
  that disjunction, so a compiled call needs neither premise.
* `s4_violation`: without `NoRaise` the abstract overflow step breaks `Inv`, and the compiled
  `sign_timeout` of `on_tick` that the model permits next signs `Timeout(0, hq = 1)`, which no
  signer record allows (S4: `hq ≤ v`). So `NoRaise` cannot be dropped from `Step.vstep`. The
  Rust before the §6.7 drop rule reached that step from a verifier-accepted TC at
  `u64::MAX`; the compiled call no longer does (`compiled_noRaise`). -/
namespace Sumeragi.TcOverflow

open CompiledSigningProgram CompiledSigning CompiledSigningTraceProgram CompiledSigningTrace
open CompiledViewInvariantProgram CompiledViewInvariant
open CompiledVerifiedTcProgram (Call Effect effects)
open CompiledVerifiedTc (Reads advanceOf)
open SigningRefinement (View)

/-- `tc.view + 1` overflows: `tc.view = u64::MAX`. -/
abbrev Overflows (t : View) : Prop := t.val + 1 = 2 ^ 64

/-- **The lock the step stores is not above the current view.** -/
def NoRaise (s : VState) (q : Option LockInput) : Prop :=
  ∀ i, q = some i → lockExit i = .store → i.candidate.view ≤ s.view

/-- The stretches of the overflow branch: the lock step of `on_qc`, if it is called. -/
def lockSegs : Option LockInput → List (Event × List Event)
  | none => []
  | some i => [(learnEvent i, [])]

theorem tcNext_overflow {t : View} (max : Overflows t) (view : View) (aw : Bool) :
    tcNext t view aw = none := by
  unfold tcNext
  rw [dif_neg (by omega)]

theorem tcSegs_overflow {t : View} (max : Overflows t) (q : Option LockInput) (view : View) (aw : Bool) :
    tcSegs q t view aw = lockSegs q := by
  unfold tcSegs
  rw [tcNext_overflow max]
  cases q <;> rfl

theorem tcSig_overflow {t : View} (max : Overflows t) (q : Option LockInput) (view : View) (aw : Bool)
    (σ : Sig) : tcSig q t view aw σ = tcLock q σ := by
  unfold tcSig
  rw [tcNext_overflow max]
  rfl

theorem tcView_overflow {t : View} (max : Overflows t) (view : View) (aw : Bool) :
    tcView t view aw = view := by
  unfold tcView
  rw [tcNext_overflow max]
  rfl

/-- A Core that is awaiting does not advance on a TC. -/
theorem tcNext_awaiting (t view : View) : tcNext t view true = none := by
  unfold tcNext
  split <;> simp

/-! ## The step -/

/-- **The overflow branch of `on_verified_tc(tc, _)`** at `tc.view = u64::MAX`, stated as
`VStep.verifiedTc` is, without `qcBound`, `awStore` and `finite`: the lock step of
`on_qc(tc.high_pqc, Tc)` for an input `q`, and no advance. The compiled call has `q = none`
(`compiled_overflow`); the relation also admits a lock step so that `s4_violation` can show
what the §6.7 drop rule excludes. -/
inductive Step : VState → Option LockInput → List (Event × List Event) → VState → Prop where
  | overflow (s : VState) (t : View) (q : Option LockInput) (aw : Bool)
      (route : ∀ i, q = some i → i.via = .tc)
      (high : ∀ i, q = some i → i.high = s.sig.high)
      (max : Overflows t) :
      Step s q (tcSegs q t s.view aw) ⟨tcSig q t s.view aw s.sig, tcView t s.view aw⟩

/-- **What the step does**: the lock step and nothing else; the view is unchanged. -/
theorem Step.shape {s s' : VState} {q : Option LockInput} {segs : List (Event × List Event)}
    (st : Step s q segs s') :
    segs = lockSegs q ∧ s' = ⟨tcLock q s.sig, s.view⟩ ∧ (∀ i, q = some i → i.high = s.sig.high) ∧
      (∀ i, q = some i → i.via = .tc) := by
  cases st with
  | overflow t _ aw route high max =>
    exact ⟨tcSegs_overflow max _ _ aw, by rw [tcSig_overflow max, tcView_overflow max], high, route⟩

/-- The step in its reduced form, for any input on the TC route. -/
theorem Step.of (s : VState) (q : Option LockInput) (route : ∀ i, q = some i → i.via = .tc)
    (high : ∀ i, q = some i → i.high = s.sig.high) :
    Step s q (lockSegs q) ⟨tcLock q s.sig, s.view⟩ := by
  have max : Overflows ⟨2 ^ 64 - 1, by decide⟩ := by decide
  have st := Step.overflow s ⟨2 ^ 64 - 1, by decide⟩ q false route high max
  rwa [tcSegs_overflow max, tcSig_overflow max, tcView_overflow max] at st

/-- The step is a chain of compiled stretches (one `Seg.learn`, or none), whatever the lock. -/
theorem Step.chain {s s' : VState} {q : Option LockInput} {segs : List (Event × List Event)}
    (st : Step s q segs s') : Chain s.sig segs s'.sig := by
  obtain ⟨hsegs, hs', high, _⟩ := st.shape
  subst hsegs
  subst hs'
  cases q with
  | none => exact Chain.nil _
  | some i => exact Chain.cons (Seg.learn s.sig i (high i rfl)) (Chain.nil _)

/-- **Exactly when the invariant survives.** From a state satisfying `Inv`, the overflow step
ends in a state satisfying `Inv` if and only if it stores no lock above the current view. -/
theorem Step.inv_iff {s s' : VState} {q : Option LockInput} {segs : List (Event × List Event)}
    (inv : Inv s) (st : Step s q segs s') : Inv s' ↔ NoRaise s q := by
  obtain ⟨_, hs', high, _⟩ := st.shape
  subst hs'
  cases q with
  | none =>
    exact ⟨fun _ _ hi _ => (by cases hi), fun _ => inv⟩
  | some i =>
    constructor
    · intro inv' j hj st
      have e := Option.some.inj hj
      subst e
      exact inv' _ (by show lockHigh _ = some _; simp [lockHigh, st])
    · intro safe c hc
      change lockHigh i = some c at hc
      show c.view ≤ s.view
      by_cases st : lockExit i = .store
      · rw [show lockHigh i = some i.candidate by simp [lockHigh, st]] at hc
        cases hc
        exact safe i rfl st
      · rw [show lockHigh i = i.high by simp [lockHigh, st], high i rfl] at hc
        exact inv c hc

/-- Preservation, in `VStep.chain_inv`'s form. -/
theorem Step.chain_inv {s s' : VState} {q : Option LockInput} {segs : List (Event × List Event)}
    (inv : Inv s) (st : Step s q segs s') (safe : NoRaise s q) : Chain s.sig segs s'.sig ∧ Inv s' :=
  ⟨st.chain, (st.inv_iff inv).mpr safe⟩

/-! ## Under `NoRaise` the step is a `VStep` -/

/-- `lockExit` reads the route only through `via == .wire`. -/
theorem lockExit_via {i : LockInput} (tc : i.via = .tc) : lockExit {i with via := .timeout} = lockExit i := by
  obtain ⟨commit, via, aw, ht, qh, cand, hi, ver⟩ := i
  cases tc
  rfl

/-- A non-storing lock step written as a dropped one: same event (`.idle`), same lock. -/
def dropped (i : LockInput) : LockInput := {i with via := .timeout, commit := false, awaiting := true}

theorem lockExit_dropped (i : LockInput) : lockExit (dropped i) = .dropped := rfl

/-- **The overflow step under `NoRaise` is a `VStep`.** With no QC it is `VStep.verifiedTc` of a
TC that does not advance; a storing lock step is `VStep.learn` of the same input on a non-TC
route (it does not advance because the stored view is not above the view); a non-storing one
is `VStep.learn` of a dropped input with the same event and lock. -/
theorem Step.vstep {s s' : VState} {q : Option LockInput} {segs : List (Event × List Event)}
    (st : Step s q segs s') (safe : NoRaise s q) : VStep s segs s' := by
  obtain ⟨hsegs, hs', high, route⟩ := st.shape
  subst hsegs
  subst hs'
  cases q with
  | none =>
    have v := VStep.verifiedTc s 0 none true (fun _ h => by cases h) (fun _ h => by cases h)
      (fun _ h => by cases h) (fun _ h => by cases h) (by decide)
    have e1 : tcSegs none 0 s.view true = lockSegs none := by
      simp [tcSegs, tcNext_awaiting, lockSegs]
    have e2 : tcSig none 0 s.view true s.sig = tcLock none s.sig := by
      simp [tcSig, tcNext_awaiting]
    have e3 : tcView 0 s.view true = s.view := by
      simp [tcView, tcNext_awaiting]
    rwa [e1, e2, e3] at v
  | some i =>
    have hi := high i rfl
    have tc := route i rfl
    by_cases st : lockExit i = .store
    · have ex : lockExit {i with via := .timeout} = .store := (lockExit_via tc).trans st
      have v := VStep.learn s {i with via := .timeout} hi (by simp)
      have noAdv : learnAdvances (lockExit {i with via := .timeout}) PqcVia.timeout i.candidate.view s.view = false := by
        have le := safe i rfl st
        rw [ex]
        simp [learnAdvances, Fin.not_lt.mpr le]
      have ev : learnEvent {i with via := .timeout} = learnEvent i := by
        simp only [learnEvent, ex, st]
      have lh : lockHigh {i with via := .timeout} = lockHigh i := by
        simp only [lockHigh, ex, st]
      have e1 : learnSegs {i with via := .timeout} s.view = lockSegs (some i) := by
        simp only [learnSegs, noAdv, ev, lockSegs]
        rfl
      have e2 : learnSig {i with via := .timeout} s.view s.sig = tcLock (some i) s.sig := by
        simp only [learnSig, noAdv, lh]
        rfl
      have e3 : learnNext {i with via := .timeout} s.view = s.view := by
        simp only [learnNext, noAdv]
        rfl
      rwa [e1, e2, e3] at v
    · have v := VStep.learn s (dropped i) hi (by simp [dropped])
      have noAdv : learnAdvances (lockExit (dropped i)) (dropped i).via (dropped i).candidate.view s.view = false := by
        rw [lockExit_dropped]
        rfl
      have ev : learnEvent (dropped i) = learnEvent i := by
        simp only [learnEvent, lockExit_dropped, st]
        rfl
      have lh : lockHigh (dropped i) = lockHigh i := by
        have hb : (lockExit i == .store) = false := by
          cases h : lockExit i <;> simp_all
        simp only [lockHigh, lockExit_dropped, hb]
        rfl
      have e1 : learnSegs (dropped i) s.view = lockSegs (some i) := by
        simp only [learnSegs, noAdv, ev, lockSegs]
        rfl
      have e2 : learnSig (dropped i) s.view s.sig = tcLock (some i) s.sig := by
        simp only [learnSig, noAdv, lh]
        rfl
      have e3 : learnNext (dropped i) s.view = s.view := by
        simp only [learnNext, noAdv]
        rfl
      rwa [e1, e2, e3] at v

/-! ## Traces with overflow steps -/

/-- `VTrace` with overflow steps that store no lock above the view. -/
inductive OTrace (base : Nat → Event) (cut : Nat) (s₀ : VState) :
    (Nat → Event) → Nat → VState → List (Event × Nat) → Prop where
  | start : OTrace base cut s₀ base cut s₀ []
  | step {h : Nat → Event} {n : Nat} {s s' : VState} {rel : List (Event × Nat)}
      {segs : List (Event × List Event)}
      (prefixRun : OTrace base cut s₀ h n s rel) (st : VStep s segs s') :
      OTrace base cut s₀ (extend h n rel segs).1 (extend h n rel segs).2.1 s' (extend h n rel segs).2.2
  | overflow {h : Nat → Event} {n : Nat} {s s' : VState} {rel : List (Event × Nat)}
      {segs : List (Event × List Event)} {q : Option LockInput}
      (prefixRun : OTrace base cut s₀ h n s rel) (st : Step s q segs s') (safe : NoRaise s q) :
      OTrace base cut s₀ (extend h n rel segs).1 (extend h n rel segs).2.1 s' (extend h n rel segs).2.2

/-- Every such trace is a `VTrace`. -/
theorem OTrace.vtrace {base : Nat → Event} {cut : Nat} {s₀ : VState} {h : Nat → Event} {n : Nat}
    {s : VState} {rel : List (Event × Nat)} (tr : OTrace base cut s₀ h n s rel) :
    VTrace base cut s₀ h n s rel := by
  induction tr with
  | start => exact .start
  | step _ st ih => exact .step ih st
  | overflow _ st safe ih => exact .step ih (st.vstep safe)

/-- **The invariant on traces with overflow steps** (`CompiledRules.vtrace_inv`'s form). -/
theorem otrace_inv {base : Nat → Event} {cut : Nat} {s₀ : VState} {h : Nat → Event} {n : Nat}
    {s : VState} {rel : List (Event × Nat)} (tr : OTrace base cut s₀ h n s rel) (inv₀ : Inv s₀) : Inv s :=
  (project inv₀ tr.vtrace).2

/-- `follows'` for traces with overflow steps. -/
theorem follows_otrace {base : Nat → Event} {cut : Nat} {s₀ : VState} {h : Nat → Event} {n : Nat}
    {s : VState} {rel : List (Event × Nat)}
    (initial : Signer.Follows base) (entry : Matches base cut s₀.sig) (inv₀ : Inv s₀)
    (tr : OTrace base cut s₀ h n s rel) :
    Signer.Follows h ∧ Signer.before h n = proj s.sig ∧
      (∀ x k, (x, k) ∈ rel → ∃ t ≤ k, h t = x) ∧ (∀ t < cut, h t = base t) :=
  follows' initial entry inv₀ tr.vtrace

/-! ## The compiled call -/

/-- **A compiled call at `tc.view = u64::MAX` is the overflow step**, and it neither
forwards nor advances. `reads` [obs] fixes the model's `t` and `q` (here `q = none`,
`CompiledVerifiedTc.lock_overflow`); `high` [obs] is the lock `on_qc` reads. -/
theorem compiled_overflow {c : Call} {t : View} {q : Option LockInput} (reads : Reads c t q)
    (max : c.tc.view.toNat + 1 = 2 ^ 64) (s : VState) (aw : Bool)
    (high : ∀ i, q = some i → i.high = s.sig.high) :
    Step s q (tcSegs q t s.view aw) ⟨tcSig q t s.view aw s.sig, tcView t s.view aw⟩ ∧
      advanceOf (effects c) = none ∧ Effect.send ∉ effects c := by
  have ov : Overflows t := by rw [reads.view]; exact max
  refine ⟨.overflow s t q aw (CompiledVerifiedTc.route reads) high ov, ?_, ?_⟩
  · rw [CompiledVerifiedTc.advanceOf_effects]
    unfold CompiledVerifiedTcProgram.next
    rw [← reads.view]
    exact tcNext_overflow ov _ _
  · intro mem
    obtain ⟨some, _⟩ := (CompiledVerifiedTc.send_mem c).mp mem
    unfold CompiledVerifiedTcProgram.next at some
    rw [← reads.view, tcNext_overflow ov] at some
    cases some

/-- **The `VStep` of the overflow case of a compiled call** (the `EStep.vstep` case of an
overflow constructor): the route comes from the program; no `finite`, `qcBound` or `awStore`. -/
theorem vstep_of_overflow (s : VState) (t : View) (q : Option LockInput) (aw : Bool) {c : Call}
    (reads : Reads c t q) (high : ∀ i, q = some i → i.high = s.sig.high) (max : Overflows t)
    (noRaise : NoRaise s q) :
    VStep s (tcSegs q t s.view aw) ⟨tcSig q t s.view aw s.sig, tcView t s.view aw⟩ :=
  (Step.overflow s t q aw (CompiledVerifiedTc.route reads) high max).vstep noRaise

/-- **A compiled call at `u64::MAX` stores no lock**: it makes no `on_qc` call, so `NoRaise`
holds in every state. -/
theorem compiled_noRaise {c : Call} {t : View} {q : Option LockInput} (reads : Reads c t q)
    (max : c.tc.view.toNat + 1 = 2 ^ 64) (s : VState) : NoRaise s q := by
  rw [CompiledVerifiedTc.lock_overflow reads max]
  intro i hi
  cases hi

/-- **The verified-TC step of a compiled call, `finite` replaced by `finite ∨ NoRaise`.**
`TcLink` and the route come from the compiled program (`CompiledVerifiedTc.link`, `route`);
`den`/`sound` are as in `TcRouteBound.verifiedTc_sound`. -/
theorem compiled_vstep {C : Committee} {H : History C} (s : VState) {c : Call} {t : View}
    {q : Option LockInput} (aw : Bool) (reads : Reads c t q) {tc : CompiledJustify.Tc}
    (den : CompiledTcVerifier.Denotes C.members c.tc tc) (sound : CompiledJustify.TcSound H tc)
    (high : ∀ i, q = some i → i.high = s.sig.high)
    (awStore : ∀ i, q = some i → lockExit i = .store → aw = i.awaiting)
    (safe : t.val + 1 < 2 ^ 64 ∨ NoRaise s q) :
    VStep s (tcSegs q t s.view aw) ⟨tcSig q t s.view aw s.sig, tcView t s.view aw⟩ := by
  by_cases finite : t.val + 1 < 2 ^ 64
  · exact TcRouteBound.verifiedTc_sound s t q aw den sound (CompiledVerifiedTc.link reads)
      (CompiledVerifiedTc.route reads) high awStore finite
  · have ov : Overflows t := by have := t.isLt; omega
    have noRaise : NoRaise s q := safe.resolve_left finite
    exact (Step.overflow s t q aw (CompiledVerifiedTc.route reads) high ov).vstep noRaise

/-- **The `VStep` of a compiled call at `u64::MAX`**, with no premise on the state or the TC
beyond its reads: the call stores no lock (`compiled_noRaise`). -/
theorem compiled_overflow_vstep (s : VState) {c : Call} {t : View} {q : Option LockInput} (aw : Bool)
    (reads : Reads c t q) (max : c.tc.view.toNat + 1 = 2 ^ 64)
    (high : ∀ i, q = some i → i.high = s.sig.high) :
    VStep s (tcSegs q t s.view aw) ⟨tcSig q t s.view aw s.sig, tcView t s.view aw⟩ :=
  vstep_of_overflow s t q aw reads high (by rw [reads.view]; exact max) (compiled_noRaise reads max s)

/-- **The verified-TC step of every compiled call**, with neither `finite` nor `NoRaise`:
below `u64::MAX` it is `VStep.verifiedTc`; at `u64::MAX` the call stores no lock
(`compiled_noRaise`). -/
theorem compiled_vstep_any {C : Committee} {H : History C} (s : VState) {c : Call} {t : View}
    {q : Option LockInput} (aw : Bool) (reads : Reads c t q) {tc : CompiledJustify.Tc}
    (den : CompiledTcVerifier.Denotes C.members c.tc tc) (sound : CompiledJustify.TcSound H tc)
    (high : ∀ i, q = some i → i.high = s.sig.high)
    (awStore : ∀ i, q = some i → lockExit i = .store → aw = i.awaiting) :
    VStep s (tcSegs q t s.view aw) ⟨tcSig q t s.view aw s.sig, tcView t s.view aw⟩ := by
  refine compiled_vstep s aw reads den sound high awStore ?_
  by_cases finite : t.val + 1 < 2 ^ 64
  · exact Or.inl finite
  · have tv : t.val = c.tc.view.toNat := by rw [reads.view]; rfl
    have := t.isLt
    exact Or.inr (compiled_noRaise reads (by omega) s)

/-! ## Without `NoRaise`: a signing-rule violation -/

/-- The value of the counterexample's PrepareQC. -/
def value : Value := ⟨7, 11⟩

/-- `on_qc(Q, Tc)` for a PrepareQC `Q` of view 1 at the Core's height, no lock, not awaiting:
it stores `Q`. -/
def storeInput : LockInput := ⟨false, .tc, false, 5, 5, ⟨⟨1, by decide⟩, value⟩, none, false⟩

/-- The signer state after the overflow call: the lock at view 1, the view still 0. -/
def after : VState := ⟨{freshSig none with high := some ⟨⟨1, by decide⟩, value⟩}, 0⟩

/-- The `sign_timeout(view)` call of `on_tick` in `after`: no record, no fence, a signer. -/
def tickInput : TimeoutInput :=
  ⟨0, none, none, none, ⟨false, some ⟨⟨1, by decide⟩, value⟩⟩, ⟨false, some ⟨⟨1, by decide⟩, value⟩⟩, true, true⟩

/-- **`NoRaise` is needed.** From the fresh state at view 0 (which satisfies `Inv`), the
overflow step with `storeInput` stores the lock at view 1 above the view, so `Inv` fails
afterwards. The model then permits the compiled `sign_timeout(view)` of `on_tick`
(`VStep.timeout` with all its premises), whose event is `Timeout(0, hq = 1)`; no signer record
allows it (S4, `hq ≤ v`: `rank (some 1) = 2 > 0 + 1`), so no history containing it follows
the signer rule. -/
theorem s4_violation :
    Inv ⟨freshSig none, 0⟩ ∧
      Step ⟨freshSig none, 0⟩ (some storeInput) (lockSegs (some storeInput)) after ∧
      ¬ NoRaise ⟨freshSig none, 0⟩ (some storeInput) ∧ ¬ Inv after ∧
      (∃ s'', VStep after [(timeoutSegEvent tickInput (siteArg .onTick after.view 0),
          releasedOf (timeoutRun tickInput (siteArg .onTick after.view 0)))] s'') ∧
      timeoutSegEvent tickInput (siteArg .onTick after.view 0) = .timeout 0 (some 1) ∧
      (∀ r : Signer.Record, ¬ Signer.Allowed r (.timeout 0 (some 1))) ∧
      (∀ (h : Nat → Event) (k : Nat), h k = .timeout 0 (some 1) → ¬ Signer.Follows h) := by
  have st : Step ⟨freshSig none, 0⟩ (some storeInput) (lockSegs (some storeInput)) after := by
    have := Step.of ⟨freshSig none, 0⟩ (some storeInput) (fun _ h => by cases h; rfl)
      (fun _ h => by cases h; rfl)
    exact this
  have bad : ∀ r : Signer.Record, ¬ Signer.Allowed r (.timeout 0 (some 1)) := by
    intro r allowed
    have := allowed.2.2
    simp [Signer.rank] at this
  refine ⟨inv_fresh none, st, ?_, ?_, ⟨_, VStep.timeout after .onTick 0 tickInput none false rfl rfl rfl rfl rfl
      (fun r hr => by cases hr)⟩, by decide, bad, ?_⟩
  · intro safe
    have := safe storeInput rfl (by decide)
    exact absurd this (by decide)
  · intro inv
    have := inv ⟨⟨1, by decide⟩, value⟩ rfl
    exact absurd this (by decide)
  · intro h k hk follows
    have := follows k
    rw [hk] at this
    exact bad _ this

/-! ## An overflow step that keeps the invariant -/

namespace Example

/-- `on_qc(Q, Tc)` for a PrepareQC of view 3 while the Core is at view 5 with no lock. -/
def input : LockInput := ⟨false, .tc, false, 5, 5, ⟨⟨3, by decide⟩, value⟩, none, false⟩

def start : VState := ⟨freshSig none, 5⟩

theorem safe : NoRaise start (some input) := by
  intro i hi _
  cases hi
  decide

theorem step : Step start (some input) (lockSegs (some input)) ⟨tcLock (some input) start.sig, start.view⟩ :=
  Step.of start (some input) (fun _ h => by cases h; rfl) (fun _ h => by cases h; rfl)

theorem inv_after : Inv ⟨tcLock (some input) start.sig, start.view⟩ :=
  (step.inv_iff (fun _ h => by cases h)).mpr safe

theorem vstep : VStep start (lockSegs (some input)) ⟨tcLock (some input) start.sig, start.view⟩ :=
  step.vstep safe

end Example

end Sumeragi.TcOverflow
