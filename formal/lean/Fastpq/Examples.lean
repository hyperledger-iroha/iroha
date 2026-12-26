import Fastpq.Worker
import Fastpq.Effects

/-! Non-vacuity and refusals at the model boundary. Each example child frame is a request
plus a mock row commitment. The tiny checker enforces exact context and chronology. -/
-- Rust: crates/fastpq_isi/src/compact_challenge/tests.rs::fn query_decoding_checks_raw_acceptance_unbiased_range_occupancy_and_sorted_census(
-- Rust: crates/iroha_core/src/fastpq/lane/durable.rs::fn raw_advertisement_never_advances_authenticated_statement_cursor(

namespace Fastpq.Examples
open Fastpq.Bundle Fastpq.Worker

abbrev Frame := Request × Nat

def check (request : Request) (frame : Frame) : Option Nat :=
  if request = frame.1 then some frame.2 else none

def expected (index : Nat) : Claim := ⟨.ordinary index 23, 2, 13, 112, 191, 62, 37, 143⟩

def axt : Claim := { expected 0 with role := .axt 17 11 12 13 (some [14]) }

def artifact (claim : Claim) : Artifact Frame :=
  let ctx := { claim := claim, statement := 9, intermediate := [129] : Context }
  ⟨ctx, 2, 1, (requests ctx).map fun r => (r, r.ordinal+100)⟩

theorem ordinary_and_axt_accept :
    verify check (expected 0) (artifact (expected 0)) = some [100, 101] ∧
    verify check axt (artifact axt) = some [100, 101] := by decide

theorem wrong_source_or_role_fails :
    verify check (expected 1) (artifact (expected 0)) = none ∧
    verify check axt (artifact (expected 0)) = none := by decide

theorem corrupt_tail_fails :
    let a := artifact axt
    (verify check axt {a with frames := a.frames.reverse} = none) ∧
    (verify check axt {a with frames := a.frames.take 1} = none) ∧
    (verify check axt {a with context.intermediate := [132]} = none) := by decide

def run : Nat → State Frame
  | 0 => .job 0
  | 1 | 2 => .completed 0 (artifact (expected 0))
  | 3 => .job 1
  | 4 => .job 2
  | _+5 => .finished

def turn (t : Nat) : Turn := if t = 1 then .stalled else .serviced

def record (i : Nat) (a : Artifact Frame) : Prop := i < 2 ∧ a = artifact (expected i)

/-- A fresh proof waits one turn for writable storage. The second entry is recovered by
fresh verification. The worker then advances the manifest and has complete prefix custody. -/
theorem two_entry_run (t : Nat) : Step 2 check expected record (turn t) (run t) (run (t+1)) := by
  match t with
  | 0 => exact .produce (by decide) ⟨[100,101], by decide⟩
  | 1 => exact .wait
  | 2 => exact .persist (by decide) ⟨by decide, rfl⟩
  | 3 => exact .recover (a := artifact (expected 1)) (by decide) ⟨by decide, rfl⟩
               ⟨[100,101], by decide⟩
  | 4 => exact .advance
  | _+5 => exact .done

theorem two_entry_run_fair (t : Nat) : ∃ u ≥ t, turn u = .serviced := by
  exact ⟨t+2, by omega, by simp [turn, show t+2 ≠ 1 by omega]⟩

theorem two_entry_run_complete :
    (∃ t, run t = .finished) ∧
    (∀ i < 2, ∃ a, record i a ∧ Verified check expected i a) := by
  obtain ⟨t, _, h⟩ := fair_completion run turn two_entry_run two_entry_run_fair 0
  have invariant := trace_invariant run turn rfl two_entry_run t
  rw [h] at invariant
  exact ⟨⟨t, h⟩, invariant.covered⟩

end Fastpq.Examples
