import Sumeragi.CompiledVerifiedTc

/-! # The overflow branch of `on_verified_tc`

`on_verified_tc(tc, _)` computes `tc.view.checked_add(1)` before anything else and returns on
`None`: a certificate at `tc.view = u64::MAX` is dropped whole, before the high-TC write, the
`on_qc(tc.high_pqc, Tc)` call, the forward and the advance (`CompiledVerifiedTc.effects_overflow`:
the call has no effect). `VStep.verifiedTc` covers only `tc.view + 1 < 2^64` (premise `finite`).
This module shows that the other branch needs no premise.

* `Step` is the overflow branch: no stretch, and neither the signer state nor the view changes
  (`Step.shape`). `compiled_overflow`: a compiled call at `tc.view = u64::MAX` has no `on_qc`
  input, is a `Step`, and has no effect.
* `Step.inv_iff`: the step ends in a state satisfying `Inv` exactly when it starts in one.
  `Step.vstep`: the step is a `VStep` (`VStep.verifiedTc` of an awaiting Core with no QC), so a
  trace with overflow steps (`OTrace`) is a `VTrace` (`OTrace.vtrace`, `otrace_inv`,
  `follows_otrace`).
* `compiled_vstep`: the step of any compiled call is a `VStep`, with `TcLink` and the route
  derived from the program and no premise on `tc.view`.

**Why the certificate is dropped whole.** An earlier revision of the Rust ran the high-TC
write and `on_qc(tc.high_pqc, Tc)` before `checked_add`. At `tc.view = u64::MAX` with a
`high_pqc` above the current view, that order stored a lock it could not follow with an
advance: `high_pqc.view ≤ Core.view` failed, and the compiled `sign_timeout(view)` of
`on_tick` the model permits next would sign `Timeout(v, hq > v)`, which no signer record
allows (S4: `hq ≤ v`). Its verified-TC step therefore needed the premise
`tc.view + 1 < 2^64 ∨` "the stored lock is not above the view". Dropping the certificate
before any of its effects is what removes that premise: `compiled_vstep` holds for every
compiled call. `CompiledViewInvariant.tc_overflow` keeps the model-level fact behind it: a
verified-TC step that takes the lock step but cannot advance breaks the invariant. -/
namespace Sumeragi.TcOverflow

open CompiledSigningProgram CompiledSigning CompiledSigningTraceProgram CompiledSigningTrace
open CompiledViewInvariantProgram CompiledViewInvariant
open CompiledVerifiedTcProgram (Call Effect effects)
open CompiledVerifiedTc (Reads advanceOf)
open SigningRefinement (View)

/-- `tc.view + 1` overflows: `tc.view = u64::MAX`. -/
abbrev Overflows (t : View) : Prop := t.val + 1 = 2 ^ 64

theorem tcNext_overflow {t : View} (max : Overflows t) (view : View) (aw : Bool) :
    tcNext t view aw = none := by
  unfold tcNext
  rw [dif_neg (by omega)]

/-- With no `on_qc` input, the model's stretches at an overflowing view are empty. -/
theorem tcSegs_overflow {t : View} (max : Overflows t) (view : View) (aw : Bool) :
    tcSegs none t view aw = [] := by
  unfold tcSegs
  rw [tcNext_overflow max]
  rfl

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
`VStep.verifiedTc` is, with no `on_qc` input: `checked_add` returns `None` before the call's
high-TC write, `on_qc`, forward and advance. -/
inductive Step : VState → List (Event × List Event) → VState → Prop where
  | overflow (s : VState) (t : View) (aw : Bool) (max : Overflows t) :
      Step s (tcSegs none t s.view aw) ⟨tcSig none t s.view aw s.sig, tcView t s.view aw⟩

/-- **What the step does**: nothing. No stretch, the signer state and the view are unchanged. -/
theorem Step.shape {s s' : VState} {segs : List (Event × List Event)} (st : Step s segs s') :
    segs = [] ∧ s' = s := by
  cases st with
  | overflow t aw max =>
    refine ⟨tcSegs_overflow max _ aw, ?_⟩
    rw [tcSig_overflow max, tcView_overflow max]
    rfl

/-- The step in its reduced form. -/
theorem Step.of (s : VState) : Step s [] s := by
  have max : Overflows ⟨2 ^ 64 - 1, by decide⟩ := by decide
  have st := Step.overflow s ⟨2 ^ 64 - 1, by decide⟩ false max
  rwa [tcSegs_overflow max, tcSig_overflow max, tcView_overflow max] at st

/-- The step is the empty chain of compiled stretches. -/
theorem Step.chain {s s' : VState} {segs : List (Event × List Event)} (st : Step s segs s') :
    Chain s.sig segs s'.sig := by
  obtain ⟨hsegs, hs'⟩ := st.shape
  subst hsegs
  subst hs'
  exact Chain.nil _

/-- **The invariant survives exactly when it held.** -/
theorem Step.inv_iff {s s' : VState} {segs : List (Event × List Event)} (st : Step s segs s') :
    Inv s' ↔ Inv s := by
  obtain ⟨_, hs'⟩ := st.shape
  subst hs'
  exact Iff.rfl

/-- Preservation, in `VStep.chain_inv`'s form. -/
theorem Step.chain_inv {s s' : VState} {segs : List (Event × List Event)}
    (inv : Inv s) (st : Step s segs s') : Chain s.sig segs s'.sig ∧ Inv s' :=
  ⟨st.chain, st.inv_iff.mpr inv⟩

/-- **The overflow step is a `VStep`**: `VStep.verifiedTc` of a TC that carries no QC, at an
awaiting Core, which does not advance. -/
theorem Step.vstep {s s' : VState} {segs : List (Event × List Event)} (st : Step s segs s') :
    VStep s segs s' := by
  obtain ⟨hsegs, hs'⟩ := st.shape
  rw [hsegs, hs']
  have v := VStep.verifiedTc s 0 none true (fun _ h => by cases h) (fun _ h => by cases h)
    (fun _ h => by cases h) (fun _ h => by cases h) (by decide)
  have e1 : tcSegs none 0 s.view true = [] := by
    simp [tcSegs, tcNext_awaiting]
  have e2 : tcSig none 0 s.view true s.sig = s.sig := by
    simp [tcSig, tcNext_awaiting, tcLock]
  have e3 : tcView 0 s.view true = s.view := by
    simp [tcView, tcNext_awaiting]
  rw [e1, e2, e3] at v
  exact v

/-! ## Traces with overflow steps -/

/-- `VTrace` with overflow steps. -/
inductive OTrace (base : Nat → Event) (cut : Nat) (s₀ : VState) :
    (Nat → Event) → Nat → VState → List (Event × Nat) → Prop where
  | start : OTrace base cut s₀ base cut s₀ []
  | step {h : Nat → Event} {n : Nat} {s s' : VState} {rel : List (Event × Nat)}
      {segs : List (Event × List Event)}
      (prefixRun : OTrace base cut s₀ h n s rel) (st : VStep s segs s') :
      OTrace base cut s₀ (extend h n rel segs).1 (extend h n rel segs).2.1 s' (extend h n rel segs).2.2
  | overflow {h : Nat → Event} {n : Nat} {s s' : VState} {rel : List (Event × Nat)}
      {segs : List (Event × List Event)}
      (prefixRun : OTrace base cut s₀ h n s rel) (st : Step s segs s') :
      OTrace base cut s₀ (extend h n rel segs).1 (extend h n rel segs).2.1 s' (extend h n rel segs).2.2

/-- Every such trace is a `VTrace`. -/
theorem OTrace.vtrace {base : Nat → Event} {cut : Nat} {s₀ : VState} {h : Nat → Event} {n : Nat}
    {s : VState} {rel : List (Event × Nat)} (tr : OTrace base cut s₀ h n s rel) :
    VTrace base cut s₀ h n s rel := by
  induction tr with
  | start => exact .start
  | step _ st ih => exact .step ih st
  | overflow _ st ih => exact .step ih st.vstep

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

/-- **A compiled call at `tc.view = u64::MAX` is the overflow step**: `reads` [obs] fixes the
model's `t` and leaves no `on_qc` input, and the call has no effect (in particular it neither
forwards nor advances). -/
theorem compiled_overflow {c : Call} {t : View} {q : Option LockInput} (reads : Reads c t q)
    (max : c.tc.view.toNat + 1 = 2 ^ 64) (s : VState) (aw : Bool) :
    q = none ∧ Step s (tcSegs q t s.view aw) ⟨tcSig q t s.view aw s.sig, tcView t s.view aw⟩ ∧
      effects c = [] ∧ advanceOf (effects c) = none ∧ Effect.send ∉ effects c := by
  have ov : Overflows t := by rw [reads.view]; exact max
  have hq := CompiledVerifiedTc.reads_overflow reads max
  have he := CompiledVerifiedTc.effects_overflow c max
  subst hq
  refine ⟨rfl, .overflow s t aw ov, he, ?_, ?_⟩
  · rw [he]
    rfl
  · rw [he]
    simp

/-- **The `VStep` of the overflow case of a compiled call** (the `EStep.vstep` case of an
overflow constructor): no `finite`, `qcBound`, `awStore` or lock premise. -/
theorem vstep_of_overflow (s : VState) (t : View) (q : Option LockInput) (aw : Bool) {c : Call}
    (reads : Reads c t q) (max : Overflows t) :
    VStep s (tcSegs q t s.view aw) ⟨tcSig q t s.view aw s.sig, tcView t s.view aw⟩ :=
  (compiled_overflow reads (by rw [← CompiledVerifiedTc.toFin_val, ← reads.view]; exact max) s aw).2.1.vstep

/-- **The verified-TC step of a compiled call**, with no premise on `tc.view`. `TcLink` and the
route come from the compiled program (`CompiledVerifiedTc.link`, `route`); `den`/`sound` are
as in `TcRouteBound.verifiedTc_sound`. Below `u64::MAX` this is that theorem; at `u64::MAX`
the call has no effect and the step is `Step.vstep`. -/
theorem compiled_vstep {C : Committee} {H : History C} (s : VState) {c : Call} {t : View}
    {q : Option LockInput} (aw : Bool) (reads : Reads c t q) {tc : CompiledJustify.Tc}
    (den : CompiledTcVerifier.Denotes C.members c.tc tc) (sound : CompiledJustify.TcSound H tc)
    (high : ∀ i, q = some i → i.high = s.sig.high)
    (awStore : ∀ i, q = some i → lockExit i = .store → aw = i.awaiting) :
    VStep s (tcSegs q t s.view aw) ⟨tcSig q t s.view aw s.sig, tcView t s.view aw⟩ := by
  by_cases finite : t.val + 1 < 2 ^ 64
  · exact TcRouteBound.verifiedTc_sound s t q aw den sound (CompiledVerifiedTc.link reads)
      (CompiledVerifiedTc.route reads) high awStore finite
  · have ov : Overflows t := by have := t.isLt; omega
    exact vstep_of_overflow s t q aw reads ov

end Sumeragi.TcOverflow
