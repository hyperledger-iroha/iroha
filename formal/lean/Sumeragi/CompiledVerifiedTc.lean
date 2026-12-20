import Sumeragi.CompiledVerifiedTcProgram
import Sumeragi.TcRouteBound

/-! # The verified-TC step from the compiled `on_verified_tc`

`CompiledViewInvariant.VStep.verifiedTc` models one `on_verified_tc(tc, _)` call by abstract
inputs `t : View` (the TC's view) and `q : Option LockInput` (the input of its
`on_qc(tc.high_pqc, Tc)` call). `TcRouteBound.TcLink raw t q` ties them to the raw TC. This
module derives `TcLink` from the compiled program `CompiledVerifiedTcProgram.effects`.

* `Reads c t q` (**[obs]**): the model's `t` is the TC view the compiled call `c` reads, and
  `q` is the `LockInput` of the `on_qc` call among the call's effects, projected as
  `CompiledRules.toLock` projects a `CompiledLearnProgram.QcIn` (`lockOf`).
* `onQcOf_effects`, `advanceOf_effects`, `send_mem`: what the program does: `on_qc` receives
  `tc.high_pqc` unless `checked_add` overflows, `advance_to` receives `tcNext`, and it forwards
  only on the advancing path.
* `link`: `TcLink c.tc t q`. `route`: every `q` is on the TC route (`VStep.verifiedTc.route`).
* `effects_overflow`: at `tc.view = u64::MAX` the call has no effect: `checked_add` returns
  `None` before the high-TC write, the lock step, the forward and the advance, so `Reads`
  fixes `q = none` (`reads_overflow`). `effects_finite`, `effects_normal`: below it, the call
  runs all of them in order, and `advance_to` receives `tc.view + 1` exactly when the guard
  holds.
* `tcView_advance`: the model's view after the step is `advance_to`'s compiled write
  (`advanceView`) of the call's advance, or the old view.
* `Example`: a call with a QC that satisfies `Reads` (the structure is satisfiable). -/
namespace Sumeragi.CompiledVerifiedTc

open CompiledVerifiedTcProgram
open CompiledSigningTraceProgram (LockInput LockExit PqcVia lockExit)
open CompiledViewInvariantProgram (tcNext advanceView)
open CompiledViewInvariant (VState tcSegs tcSig tcView tc_view)
open SigningRefinement (View)
open TcRouteBound (TcLink)

/-! ## The `on_qc` input -/

/-- The observations of `on_qc(qc, PqcVia::Tc)` other than its argument: the fields of
`CompiledLearnProgram.QcIn` that `CompiledRules.toLock` reads (the awaiting flag at the guard,
`Core.height`, the lock `Core.high_pqc` as a candidate, and the unused wire verdict). -/
structure LockObs where
  awaiting : Bool
  height : UInt64
  high : Option CommitSelection.Candidate
  verified : Bool

/-- The `LockInput` of `on_qc(qc, PqcVia::Tc)`: `CompiledRules.toLock` of the `QcIn` whose
certificate is `CompiledVerifier.toQC qc` and whose route is `.tc`. -/
def lockOf (qc : CompiledVerifierProgram.Qc) (o : LockObs) : LockInput :=
  ⟨(CompiledVerifier.toQC qc).fields.kind == .commit, .tc, o.awaiting, o.height,
    (CompiledVerifier.toQC qc).fields.height,
    ⟨(CompiledVerifier.toQC qc).fields.view.toFin, (CompiledVerifier.toQC qc).fields.value⟩,
    o.high, o.verified⟩

/-- The argument of the first `on_qc` effect. -/
def onQcOf : List Effect → Option CompiledVerifierProgram.Qc
  | [] => none
  | .onQc qc :: _ => some qc
  | _ :: rest => onQcOf rest

/-- The argument of the first `advance_to` effect. -/
def advanceOf : List Effect → Option View
  | [] => none
  | .advance w :: _ => some w
  | _ :: rest => advanceOf rest

/-- **[obs] The model's inputs are read from the compiled call `c`.** `view`: `t` is the TC's
view, which the call reads at bb0 and bb12 (`tc` is never written). `lock`: `q` is the
`LockInput` of the call's `on_qc` effect under some observations `o` of that `on_qc` call
(none if the call makes no `on_qc` call). -/
structure Reads (c : Call) (t : View) (q : Option LockInput) : Prop where
  view : t = c.tc.view.toFin
  lock : ∃ o : LockObs, q = (onQcOf (effects c)).map (fun qc => lockOf qc o)

/-! ## What the program does -/

theorem toFin_val (x : UInt64) : x.toFin.val = x.toNat := rfl

/-- `finite` is the checked sum's `Some` case. -/
theorem finite_iff (c : Call) : finite c = true ↔ c.tc.view.toNat + 1 < 2 ^ 64 := by
  simp [finite]

/-- Without the checked sum there is no advance. -/
theorem next_of_finite_false {c : Call} (h : finite c = false) : next c = none := by
  have h' : ¬ c.tc.view.toNat + 1 < 2 ^ 64 := by simpa [finite] using h
  unfold next tcNext
  rw [dif_neg (by rw [toFin_val]; exact h')]

/-- **`on_qc` receives `tc.high_pqc`** (bb9–bb11), after `checked_add` and the high-TC write;
there is no `on_qc` call when `checked_add` overflows. -/
theorem onQcOf_effects (c : Call) : onQcOf (effects c) = if finite c then c.tc.highPqc else none := by
  unfold effects
  cases finite c <;> cases stores c <;> cases c.tc.highPqc <;> cases next c <;> cases forwards c <;> rfl

/-- `onQcOf_effects` below `u64::MAX`. -/
theorem onQcOf_effects_finite {c : Call} (finite : c.tc.view.toNat + 1 < 2 ^ 64) :
    onQcOf (effects c) = c.tc.highPqc := by
  rw [onQcOf_effects, if_pos ((finite_iff c).mpr finite)]

/-- **`advance_to` receives `tcNext`** of the call's views (bb0–bb1, bb12–bb13, bb24). -/
theorem advanceOf_effects (c : Call) : advanceOf (effects c) = next c := by
  cases hf : finite c with
  | false =>
    rw [next_of_finite_false hf]
    unfold effects
    rw [hf]
    rfl
  | true =>
    unfold effects
    rw [hf]
    cases stores c <;> cases c.tc.highPqc <;> cases next c <;> cases forwards c <;> rfl

/-- **The forward branch** sends only on the path that advances. -/
theorem send_mem (c : Call) : Effect.send ∈ effects c ↔ (next c).isSome ∧ forwards c = true := by
  cases hf : finite c with
  | false =>
    rw [next_of_finite_false hf]
    unfold effects
    rw [hf]
    simp
  | true =>
    unfold effects
    rw [hf]
    cases stores c <;> cases c.tc.highPqc <;> cases next c <;> cases forwards c <;> simp

/-! ## `TcLink` -/

/-- **`TcLink` from the compiled call.** The model's `t` and `q`, read from the call, are the
raw TC's view and the `on_qc` input built from its attached QC. -/
theorem link {c : Call} {t : View} {q : Option LockInput} (reads : Reads c t q) : TcLink c.tc t q := by
  obtain ⟨view, o, lock⟩ := reads
  refine ⟨by rw [view]; rfl, fun i hi => ?_⟩
  rw [lock, onQcOf_effects] at hi
  cases hf : finite c with
  | false => rw [hf] at hi; cases hi
  | true =>
    rw [hf, if_pos rfl] at hi
    cases hq : c.tc.highPqc with
    | none => rw [hq] at hi; cases hi
    | some qc =>
      rw [hq] at hi
      cases hi
      exact ⟨qc, rfl, rfl⟩

/-- **The route premise** of `VStep.verifiedTc`: the `on_qc` input is on the TC route. -/
theorem route {c : Call} {t : View} {q : Option LockInput} (reads : Reads c t q) :
    ∀ i, q = some i → i.via = .tc := by
  intro i hi
  obtain ⟨_, o, lock⟩ := reads
  rw [lock] at hi
  cases hq : onQcOf (effects c) with
  | none => rw [hq] at hi; cases hi
  | some qc => rw [hq] at hi; cases hi; rfl

/-- The model's `tcNext` is the call's. -/
theorem next_eq {c : Call} {t : View} {q : Option LockInput} (reads : Reads c t q) :
    next c = tcNext t c.view.toFin c.awaiting := by
  rw [reads.view]
  rfl

/-! ## The two branches -/

/-- **The overflow branch** (`tc.view = u64::MAX`): `checked_add` returns `None` first and the
call returns (bb2). It has no effect: no high-TC write, no lock step on `tc.high_pqc`, no
forward and no advance. -/
theorem effects_overflow (c : Call) (max : c.tc.view.toNat + 1 = 2 ^ 64) : effects c = [] := by
  have hf : finite c = false := by
    cases h : finite c with
    | false => rfl
    | true => have := (finite_iff c).mp h; omega
  unfold effects
  rw [hf]
  rfl

/-- At `tc.view = u64::MAX` the model's lock input is empty: the call makes no `on_qc` call. -/
theorem reads_overflow {c : Call} {t : View} {q : Option LockInput} (reads : Reads c t q)
    (max : c.tc.view.toNat + 1 = 2 ^ 64) : q = none := by
  obtain ⟨_, o, lock⟩ := reads
  rw [lock, effects_overflow c max]
  rfl

/-- **The normal branch's effects**: below `u64::MAX`, the high-TC write if the TC is newer,
the lock step on `tc.high_pqc`, then the forward and the advance under the guard. -/
theorem effects_finite (c : Call) (finite : c.tc.view.toNat + 1 < 2 ^ 64) :
    effects c = (if stores c then [Effect.storeTc] else []) ++
      (match c.tc.highPqc with
       | some qc => [Effect.onQc qc]
       | none => []) ++
      (match next c with
       | some w => (if forwards c then [Effect.send] else []) ++ [Effect.advance w]
       | none => []) := by
  unfold effects
  rw [if_pos ((finite_iff c).mpr finite)]
  cases c.tc.highPqc <;> cases next c <;> rfl

/-- **The normal branch**: below `u64::MAX`, the call advances to `tc.view + 1` exactly when
`tc.view ≥ Core.view` and the Core is not awaiting. -/
theorem effects_normal (c : Call) (finite : c.tc.view.toNat + 1 < 2 ^ 64) :
    advanceOf (effects c) =
      if decide (c.tc.view.toFin ≥ c.view.toFin) && !c.awaiting then some ⟨c.tc.view.toNat + 1, finite⟩
      else none := by
  rw [advanceOf_effects]
  unfold next tcNext
  rw [dif_pos (by rw [toFin_val]; exact finite)]
  cases c.awaiting <;> by_cases ge : c.tc.view.toFin ≥ c.view.toFin <;> simp [ge] <;> rfl

/-- **The model's view after the step is the compiled `advance_to` write.** If the call
advances to `w`, the view becomes `advanceView view w aw` (bb0–bb2 of `advance_to`), which is
`w`; otherwise it stays. `vs`: the view at bb12 is the step's view (the TC route of `on_qc`
does not advance); `aws`: `aw` is the flag read at bb13. -/
theorem tcView_advance {c : Call} {t : View} {q : Option LockInput} (reads : Reads c t q)
    {view : View} {aw : Bool} (vs : c.view.toFin = view) (aws : aw = c.awaiting) :
    tcView t view aw = match advanceOf (effects c) with
      | some w => advanceView view w aw
      | none => view := by
  rw [advanceOf_effects, next_eq reads, vs, ← aws]
  unfold tcView
  cases hn : tcNext t view aw with
  | none => rfl
  | some w =>
    obtain ⟨hw, ha, hle⟩ := tc_view hn
    subst ha
    have gt : ¬ w ≤ view := by
      intro le
      have := Fin.le_def.mp le
      have := Fin.le_def.mp hle
      omega
    simp [advanceView, gt]

/-! ## A call that satisfies `Reads` -/

namespace Example

def hash : VotePreimage.Hash32 := Vector.replicate 32 0

/-- A Prepare certificate of height 5, view 3. -/
def qc : CompiledVerifierProgram.Qc := ⟨⟨.prepare, hash, 0, hash, 5, 3, hash, hash⟩, [7], 0⟩

/-- A TC of height 5, view 3, carrying `qc`. -/
def tc : CompiledTcVerifierProgram.TimeoutCert := ⟨hash, 0, hash, 5, 3, [], 0, some qc⟩

/-- `on_verified_tc(tc, false)` at view 3, not awaiting, no stored TC. -/
def call : Call := ⟨tc, false, none, 3, false, true, true⟩

def obs : LockObs := ⟨false, 5, none, false⟩

theorem effects_call : effects call = [.storeTc, .onQc qc, .send, .advance ⟨4, by decide⟩] := by
  decide

theorem reads : Reads call ⟨3, by decide⟩ (some (lockOf qc obs)) :=
  ⟨rfl, ⟨obs, by rw [onQcOf_effects_finite (by decide)]; rfl⟩⟩

theorem link_call : TcLink tc ⟨3, by decide⟩ (some (lockOf qc obs)) := link reads

end Example

end Sumeragi.CompiledVerifiedTc
