import ParliamentUpgrade.ReceiptCustody

/-! Source rule correspondence for the bounded G3 result custody. The same instructions
are interpreted here and rendered as Rust for whole-item token checking. The observable
state of a Vec is its elements in their original order. Payload retains the concrete
stage and state digest through the push. Measurement and fallible allocation are inputs. -/

-- Rust: crates/iroha_data_model/src/governance/anonymous_ballot/runtime_enactment.rs::pub fn validate(
-- Rust: crates/iroha_data_model/src/governance/anonymous_ballot/runtime_enactment.rs::pub fn admit(
-- Rust: crates/iroha_data_model/src/governance/anonymous_ballot/runtime_enactment.rs::pub fn fits(
-- Rust: crates/iroha_data_model/src/governance/anonymous_ballot/runtime_enactment.rs::pub const fn new(
-- Rust: crates/iroha_data_model/src/governance/anonymous_ballot/runtime_enactment.rs::pub fn finish(
-- Rust: crates/iroha_data_model/src/governance/types.rs::pub enum GovernanceAttemptStatusV1 {

namespace ParliamentUpgrade.ReceiptRefinement
open Enactment

inductive Status | Active | Certified | Rejected | Enacted | Superseded | ExecutionFailed
  deriving DecidableEq, Repr

def Status.verdict : Status → Option Verdict
  | .Enacted => some .enacted
  | .Superseded => some .superseded
  | .ExecutionFailed => some .failed
  | _ => none

structure Raw (Payload : Type) where
  attempt : Nat
  anchor : Anchor
  status : Status
  payload : Payload

/-- Total projection for arbitrary initial vectors. Admission proves the verdict exists
before a new raw receipt ever reaches the model. -/
def Raw.view (r : Raw α) : Receipt := ⟨r.attempt, r.anchor, r.status.verdict.getD .failed⟩

def viewVec (xs : List (Raw α)) := xs.reverse.map Raw.view

structure Env (Payload : Type) where
  height : Nat
  time : Nat
  frameLen : Raw Payload → Option Nat
  reserve : Nat → Bool

/-- The model receives this call's observations of the complete raw receipt. Other
receipts with the same projection may have different frames or allocation outcomes. -/
def Env.block (e : Env α) (r : Raw α) : ReceiptCustody.Block :=
  ⟨e.height, e.time, fun _ => e.frameLen r, fun _ => e.reserve 1⟩

def maxU64 : Nat := 2^64 - 1
def maxCount : Nat := 16
def maxFrame : Nat := 1024

inductive Condition
  | zeroHeight | statusOutside (allowed : List Status) | otherBlock
  | outOfOrder | repeated | badSize | full
  deriving Repr

inductive Failure
  | zeroHeight | nonterminal | otherBlock | position | duplicateAttempt | oversized | capacity | allocation
  deriving DecidableEq, Repr

inductive Command
  | reject (condition : Condition) (reason : Failure)
  | validate | measure | reserve (n : Nat) | push
  deriving Repr

def validateCode : List Command := [
  .reject .zeroHeight .zeroHeight,
  .reject (.statusOutside [.Enacted, .Superseded, .ExecutionFailed]) .nonterminal]

def admitCode : List Command := [
  .validate, .reject .otherBlock .otherBlock, .reject .outOfOrder .position,
  .reject .repeated .duplicateAttempt, .measure, .reject .badSize .oversized,
  .reject .full .capacity, .reserve 1, .push]

def fits (n : Nat) : Bool := decide (min n maxU64 < maxCount)

def Condition.eval (e : Env α) (r : Raw α) (xs : List (Raw α)) (bytes : Nat) : Condition → Bool
  | .zeroHeight => r.anchor.height == 0
  | .statusOutside allowed => !allowed.contains r.status
  | .otherBlock => r.anchor.height != e.height || r.anchor.time != e.time
  | .outOfOrder => xs.getLast?.any (fun last => decide (r.anchor.position ≤ last.anchor.position))
  | .repeated => xs.any (fun held => held.attempt == r.attempt)
  | .badSize => !(decide (bytes ≤ maxU64) && decide (bytes ≤ maxFrame))
  | .full => !fits xs.length

/-- A returned error stops subsequent instructions. Prior Vec writes remain observable. -/
abbrev Result (α : Type) := Option Failure × List (Raw α)

def run (validation : Raw α → Option Failure) (e : Env α) (r : Raw α)
    (xs : List (Raw α)) (bytes : Nat) : List Command → Result α
  | [] => (none, xs)
  | cmd :: rest =>
    match cmd with
    | .reject cond reason =>
      if cond.eval e r xs bytes then (some reason, xs) else run validation e r xs bytes rest
    | .validate =>
      match validation r with
      | some err => (some err, xs)
      | none => run validation e r xs bytes rest
    | .measure =>
      match e.frameLen r with
      | none => (some .oversized, xs)
      | some size => run validation e r xs size rest
    | .reserve n =>
      if e.reserve n then run validation e r xs bytes rest else (some .allocation, xs)
    | .push => run validation e r (xs ++ [r]) bytes rest

def validation (e : Env α) (r : Raw α) := (run (fun _ => none) e r [] 0 validateCode).1

def admit (e : Env α) (r : Raw α) (xs : List (Raw α)) : Result α :=
  run (validation e) e r xs 0 admitCode

private theorem statusChecked (s : Status) :
    [Status.Enacted, .Superseded, .ExecutionFailed].contains s = s.verdict.isSome := by
  cases s <;> decide

private theorem fits_iff (n : Nat) : fits n = true ↔ n < 16 := by
  simp [fits, maxU64, maxCount]
  omega

private theorem pos_iff (xs : List (Raw α)) (r : Raw α) :
    (xs.getLast?.any (fun p => decide (r.anchor.position ≤ p.anchor.position))) = false ↔
    (viewVec xs).head?.all (·.atPass.position < r.anchor.position) = true := by
  simp only [viewVec, List.head?_map, List.head?_reverse]
  cases xs.getLast? <;> simp [Raw.view]

private theorem unique_iff (xs : List (Raw α)) (r : Raw α) :
    xs.any (fun p => p.attempt == r.attempt) = false ↔
    r.attempt ∉ (viewVec xs).map Receipt.attempt := by
  simp [viewVec, List.any_eq_false, Function.comp_def, Raw.view]

private theorem validation_eq (e : Env α) (r : Raw α) :
    validation e r = (if r.anchor.height = 0 then some .zeroHeight
      else if r.status.verdict.isSome then none else some .nonterminal) := by
  simp only [validation, validateCode, run, Condition.eval, statusChecked]
  cases r.status.verdict <;> by_cases z : r.anchor.height = 0 <;> simp [z]

private theorem pass_guard (c : Bool) (xs : List (Raw α)) (why : Failure)
    (tail : Result α) :
    (if c then (some why, xs) else tail).1 = none ↔ c = false ∧ tail.1 = none := by
  cases c <;> simp

/-- Success iff the raw status denotes an enactment outcome and the existing custody
model admits it. The theorem covers either answer from the allocator and encoder,
all block coordinates, and all old vectors, including oversized initial vectors. -/
theorem admit_refines (e : Env α) (r : Raw α) (xs : List (Raw α)) :
    (admit e r xs).1 = none ↔ r.status.verdict.isSome = true ∧
      ReceiptCustody.admits (e.block r) (viewVec xs) r.view = true := by
  have val : validation e r = none ↔ 0 < r.anchor.height ∧ r.status.verdict.isSome := by
    rw [validation_eq]
    by_cases hz : r.anchor.height = 0 <;> cases r.status.verdict <;> simp_all <;> omega
  have sizeOk (n : Nat) : (decide (n ≤ maxU64) && decide (n ≤ maxFrame)) = true ↔ n ≤ 1024 := by
    simp [maxU64, maxFrame]
    omega
  have len : (viewVec xs).length = xs.length := by simp [viewVec]
  simp only [admit, admitCode, run, ReceiptCustody.admits, Env.block, Raw.view,
    decide_eq_true_eq, len]
  have fit := fits_iff xs.length
  cases h : validation e r <;> cases hf : e.frameLen r <;>
    cases hc : fits xs.length <;> cases hr : e.reserve 1 <;>
    simp only [hc, Bool.not_true, Bool.not_false, if_true, if_false,
      pass_guard, Condition.eval, Bool.not_eq_false',
      Bool.or_eq_false_iff, bne_eq_false_iff_eq, sizeOk, pos_iff, unique_iff,
      Option.any_none, Option.any_some, decide_eq_true_eq, reduceCtorEq,
      and_true, and_false, false_and] <;> grind only

/-- An error preserves every raw element. Success appends the exact input including
the erased payload. This also establishes the representation relation across a step. -/
theorem elements_after (e : Env α) (r : Raw α) (xs : List (Raw α)) :
    (admit e r xs).2 = (if (admit e r xs).1 = none then xs ++ [r] else xs) := by
  simp only [admit, admitCode, run]
  cases validation e r <;> cases e.frameLen r <;> dsimp only <;> (repeat' split) <;> simp_all

theorem step_preserves_reachability (e : Env α) (r : Raw α) (xs : List (Raw α))
    (prior : ReceiptCustody.Reachable (e.block r) (viewVec xs)) :
    ReceiptCustody.Reachable (e.block r) (viewVec (admit e r xs).2) := by
  rw [elements_after]
  split
  next ok =>
    simpa [viewVec] using ReceiptCustody.Reachable.add prior ((admit_refines _ _ _).1 ok).2
  next => exact prior

end ParliamentUpgrade.ReceiptRefinement
