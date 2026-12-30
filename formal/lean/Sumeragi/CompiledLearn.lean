import Sumeragi.CompiledLearnProgram

/-! # The lock rule of the compiled `on_qc` and what its callers checked

Theorems over `CompiledLearnProgram`, the projection of the reviewed MIR of
`Core::on_qc` and its PrepareQC callers.

* `lock_rule`: on a normal return of `on_qc`, the body's lock write either left
  `high_pqc` unchanged or replaced it by the argument; a replacement happens only
  for a PrepareQC of the Core's height, not while awaiting, with a view strictly
  above the old lock's, and on the wire route only after the cheap reject passed
  and `verify_qc_cached` returned `true`.
* `timeout_learned`: on the timeout route a replacement happens only if
  `on_timeout`'s own `verify_qc_cached(qc)` returned `true` (the other way past
  that check, `high_pqc == Some(qc)`, makes the strict increase fail).
* `onTc_enters`: `on_tc` enters `on_verified_tc` only after `verify_tc_cached`
  returned `true` for a TC of the current height and instance.
* `tc_route_calls`: on the TC route `on_qc` broadcasts nothing and never reaches
  `raise_stage` or `try_commit`.

The call-site inventory (`sumeragi_learn_mir.py`) shows that `on_qc` receives a
PrepareQC only from `on_current`/`on_status` (`Wire`), `on_timeout`
(`Timeout`), `on_verified_tc` (`Tc`) and `try_form_qc` (`Formed`), and that
`on_verified_tc` is entered only from `on_tc`, `check_justify` and
`try_form_tc`. `CompiledJustify` joins each route to its check. -/
namespace Sumeragi.CompiledLearn

open CompiledLearnProgram
open VotePool (QC Kind)

/-- The guards passed exactly when no early return happened before the lock step. -/
theorem guard_none {i : QcIn} (passed : onQcGuard i = none) :
    i.qc.fields.kind = .prepare ∧ i.awaiting = false ∧ i.qc.fields.height = i.height ∧
      (i.via = .wire → i.verified = true ∧
        ∀ l, i.lock = some l → i.qc.fields.view > l.fields.view) := by
  unfold onQcGuard at passed
  cases hk : i.qc.fields.kind <;> simp only [hk] at passed
  · cases ha : i.awaiting <;> simp only [ha] at passed
    · by_cases hh : i.qc.fields.height = i.height
      · refine ⟨rfl, rfl, hh, fun wire => ?_⟩
        simp only [hh, wire] at passed
        cases hv : i.verified
        · simp [hv] at passed; split at passed <;> simp at passed
        · refine ⟨rfl, fun l hl => ?_⟩
          simp only [hl] at passed
          by_cases ge : l.fields.view ≥ i.qc.fields.view
          · simp [ge] at passed
          · exact UInt64.not_le.mp ge
      · simp [hh] at passed
    · simp at passed
  · simp at passed

/-- The body either keeps the lock or stores the argument. -/
theorem onQc_lock (i : QcIn) : (onQc i).lock = i.lock ∨ (onQc i).lock = some i.qc := by
  show onQcLock i = i.lock ∨ onQcLock i = some i.qc
  unfold onQcLock
  split
  · exact Or.inl rfl
  · split
    · exact Or.inr rfl
    · exact Or.inl rfl

/-- **Lock rule.** -/
theorem lock_rule (i : QcIn) (changed : (onQc i).lock ≠ i.lock) :
    i.qc.fields.kind = .prepare ∧ i.awaiting = false ∧ i.qc.fields.height = i.height ∧
      (onQc i).lock = some i.qc ∧
      (∀ l, i.lock = some l → l.fields.view < i.qc.fields.view) ∧
      (i.via = .wire → i.verified = true) := by
  change onQcLock i ≠ i.lock at changed
  unfold onQcLock at changed
  split at changed
  · exact absurd rfl changed
  · rename_i passed
    obtain ⟨kind, awaiting, height, wire⟩ := guard_none passed
    by_cases raised : raises i = true
    · have above : ∀ l, i.lock = some l → l.fields.view < i.qc.fields.view := by
        intro l hl
        unfold raises at raised
        rw [hl] at raised
        simpa using raised
      have stored : (onQc i).lock = some i.qc := by
        show onQcLock i = some i.qc
        unfold onQcLock
        rw [passed]
        simp [raised]
      exact ⟨kind, awaiting, height, stored, above, fun w => (wire w).1⟩
    · simp [raised] at changed

/-- On the TC route `on_qc` returns after the lock and `want` steps. -/
theorem tc_route_calls (i : QcIn) (tc : i.via = .tc) :
    Call.broadcast ∉ (onQc i).calls ∧ Call.raiseStage ∉ (onQc i).calls ∧
      Call.tryCommit ∉ (onQc i).calls := by
  show Call.broadcast ∉ onQcCalls i ∧ Call.raiseStage ∉ onQcCalls i ∧ Call.tryCommit ∉ onQcCalls i
  unfold onQcCalls
  split
  · rename_i calls guard
    unfold onQcGuard at guard
    simp only [tc] at guard
    repeat' split at guard
    all_goals first | (rw [← guard]; simp) | (cases guard; simp) | simp_all
  · simp only [tc, beq_self_eq_true, ite_true, List.append_nil]
    unfold lockCalls
    simp only [List.mem_append]
    refine ⟨?_, ?_, ?_⟩ <;> intro h <;>
      rcases h with ((h | h) | h) | h <;> (try split at h) <;> simp_all

/-- What `on_timeout` checked before passing a certificate to `on_qc`. -/
theorem timeoutQc_spec {i : TimeoutIn} {q : QC} (passed : timeoutQc i = some q) :
    i.height = i.coreHeight ∧ i.signed = true ∧ i.high = some q ∧
      (i.lock = some q ∨ i.verified = true) := by
  unfold timeoutQc at passed
  by_cases hh : i.height = i.coreHeight
  · cases hs : i.slot <;> cases hst : i.stale <;> cases hsg : i.signed <;>
      simp [hh, hs, hst, hsg] at passed
    cases hq : i.high with
    | none => simp [hq] at passed
    | some q' =>
      simp only [hq] at passed
      by_cases hl : i.lock = some q'
      · cases he : i.equivocation <;> simp [hl, he] at passed
        subst passed
        exact ⟨hh, rfl, rfl, Or.inl hl⟩
      · cases hv : i.verified <;> cases he : i.equivocation <;> simp [hl, hv, he] at passed
        subst passed
        exact ⟨hh, rfl, rfl, Or.inr rfl⟩
  · simp [hh] at passed

/-- **Timeout route.** `on_timeout` passes `qc` to `on_qc(qc, PqcVia::Timeout)` with the lock
it read (`same`). A lock replacement implies `on_timeout`'s `verify_qc_cached(qc)` returned
`true`. -/
theorem timeout_learned {i : TimeoutIn} {j : QcIn} {q : QC} (passed : timeoutQc i = some q)
    (arg : j.qc = q) (same : j.lock = i.lock) (changed : (onQc j).lock ≠ j.lock) :
    i.verified = true := by
  obtain ⟨_, _, _, checked⟩ := timeoutQc_spec passed
  obtain ⟨_, _, _, _, above, _⟩ := lock_rule j changed
  rcases checked with locked | verified
  · have := above q (same.trans locked)
    rw [arg] at this
    exact absurd this (UInt64.lt_irrefl _)
  · exact verified

/-- What `on_tc` checked before entering `on_verified_tc`. -/
theorem onTc_enters {i : TcIn} (enters : onTcEnters i = true) :
    i.awaiting = false ∧ i.tcHeight = i.height ∧ i.instanceOk = true ∧ i.verified = true := by
  unfold onTcEnters at enters
  cases ha : i.awaiting <;> simp [ha] at enters
  by_cases hh : i.tcHeight = i.height <;> simp [hh] at enters
  cases hs : i.highTc.any (fun x => decide (x ≥ i.tcView)) <;> simp_all

namespace Example

/-- A Prepare certificate of a four-validator committee (signers 0, 1, 2) at height 5,
view 3, value (7, 8). -/
def qc₃ : QC := ⟨⟨.prepare, 1, 0, 5, 3, ⟨7, 8⟩⟩, [0, 1, 2], 0⟩
def qc₂ : QC := ⟨⟨.prepare, 1, 0, 5, 2, ⟨6, 6⟩⟩, [1, 2, 3], 0⟩

/-- Received on the wire with the lock at view 2: verified and stored. -/
def wireIn : QcIn := ⟨.wire, qc₃, false, 5, some qc₂, true, 3, true, false, true, 3, true, 3, false, true⟩

theorem wire_stores : (onQc wireIn).lock = some qc₃ := by decide
theorem wire_calls : (onQc wireIn).calls = [.verify, .prune, .raiseStage, .tryCommit] := by decide
theorem wire_changed : (onQc wireIn).lock ≠ wireIn.lock := by decide

/-- The carried certificate of a timeout vote, verified by `on_timeout`, then stored. -/
def timeoutIn : TimeoutIn := ⟨5, 5, true, false, true, some qc₃, some qc₂, true, false⟩
def timeoutCall : QcIn := { wireIn with via := .timeout }

theorem timeout_passes : timeoutQc timeoutIn = some qc₃ := by decide
theorem timeout_changed : (onQc timeoutCall).lock ≠ timeoutCall.lock := by decide
theorem timeout_verified : timeoutIn.verified = true :=
  timeout_learned timeout_passes rfl rfl timeout_changed

/-- A stale certificate is not stored. -/
theorem stale_kept : (onQc { wireIn with lock := some qc₃, qc := qc₂ }).lock = some qc₃ := by decide

end Example

end Sumeragi.CompiledLearn
