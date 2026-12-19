import Fastpq.Bundle

/-! Ordinary Core worker for one already admitted, authenticated manifest. A retry can stutter
at any stage, even forever. A serviced poll means that the specific active branch obtains its
resources and completes its operation. No time bound or rate of proving is assumed. -/
-- Rust: crates/iroha_core/src/fastpq/lane/source.rs::fn prepare_owned<'a>(
-- Rust: crates/iroha_core/src/fastpq/lane/producer.rs::fn advance_job(
-- Rust: crates/iroha_core/src/fastpq/lane/producer.rs::fn persist_completed(
-- Rust: crates/iroha_core/src/fastpq/lane/durable.rs::fn position(job:
-- Rust: crates/iroha_core/src/fastpq/lane/durable.rs::fn persist(self,
-- Rust: crates/iroha_core/src/fastpq/lane/durable.rs::fn persist_ref(
-- Rust: crates/iroha_core/src/fastpq/lane/durable.rs::fn recover_next(
-- Rust: crates/iroha_core/src/fastpq/lane/source.rs::fn entry(&self, index:

namespace Fastpq.Worker
open Fastpq.Bundle

/-- In Rust the job keeps its original source and next index while a completed entry owns the
exact verified output. `finished` means that the worker advanced to the following height. -/
inductive State (Frame : Type) where
  | job (index : Nat)
  | completed (index : Nat) (artifact : Artifact Frame)
  | finished
  deriving DecidableEq, Repr

inductive Turn where | stalled | serviced
  deriving DecidableEq, Repr

def cursor (count : Nat) : State Frame → Nat
  | .job i | .completed i _ => i
  | .finished => count

/-- The model verifier is always called with the expectation for the original source index. -/
def Verified (check : Request → Frame → Option Nat) (expected : Nat → Claim)
    (i : Nat) (a : Artifact Frame) := ∃ hs, verify check (expected i) a = some hs

/-- `recorded` denotes historical completion of the exact-byte, source-position storage
barrier. It need not imply indefinite file retention. Recovery requires a fresh verifier
success against the original source. Returning a newly produced artifact does not advance
the index. Terminal failures during this manifest are represented by indefinite stuttering. -/
inductive Step (count : Nat) (check : Request → Frame → Option Nat)
    (expected : Nat → Claim) (recorded : Nat → Artifact Frame → Prop) :
    Turn → State Frame → State Frame → Prop where
  | wait : Step count check expected recorded .stalled s s
  | done : Step count check expected recorded .serviced .finished .finished
  | produce : i < count → Verified check expected i a →
      Step count check expected recorded .serviced (.job i) (.completed i a)
  | persist : i < count → recorded i a →
      Step count check expected recorded .serviced (.completed i a) (.job (i+1))
  | recover : i < count → recorded i a → Verified check expected i a →
      Step count check expected recorded .serviced (.job i) (.job (i+1))
  | advance : Step count check expected recorded .serviced (.job count) .finished

/-- Every completed prefix position crossed the exact durable barrier with a verified
artifact for that source. A pending production still carries successful self-verification. -/
structure Invariant (count : Nat) (check : Request → Frame → Option Nat)
    (expected : Nat → Claim) (recorded : Nat → Artifact Frame → Prop) (s : State Frame) : Prop where
  covered : ∀ i < cursor count s, ∃ a, recorded i a ∧ Verified check expected i a
  pending : match s with
    | .completed i a => Verified check expected i a
    | _ => True

theorem initial : Invariant count check expected recorded (.job 0) :=
  ⟨fun _ h => by simp [cursor] at h, trivial⟩

private theorem extend {prior : Nat} {P : Nat → Prop}
    (covered : ∀ i < prior, P i) (next : P prior) : ∀ i < prior+1, P i := by
  intro i h
  by_cases eq : i = prior
  · exact eq ▸ next
  · exact covered i (by omega)

theorem preserved {check : Request → Frame → Option Nat}
    (h : Step count check expected recorded turn s t)
    (inv : Invariant count check expected recorded s) : Invariant count check expected recorded t := by
  cases h with
  | wait | done => exact inv
  | produce hi checked => exact ⟨inv.covered, checked⟩
  | persist hi stored => exact ⟨extend inv.covered ⟨_, stored, inv.pending⟩, trivial⟩
  | recover hi stored checked => exact ⟨extend inv.covered ⟨_, stored, checked⟩, trivial⟩
  | advance => exact ⟨inv.covered, trivial⟩

/-- A missing local record takes at most two successful operations per entry (prove, persist).
Recovery takes one. Advancing the native height takes a final poll, even for an empty manifest. -/
def remaining (count : Nat) : State Frame → Nat
  | .job i => 2*(count-i)+1
  | .completed i _ => 2*(count-i)
  | .finished => 0

theorem nonincreasing {check : Request → Frame → Option Nat}
    (h : Step count check expected recorded turn s t) : remaining count t ≤ remaining count s := by
  cases h <;> simp [remaining] <;> omega

theorem serviced_decreases {check : Request → Frame → Option Nat}
    (h : Step count check expected recorded .serviced s t) (active : s ≠ .finished) :
    remaining count t < remaining count s := by
  cases h <;> simp_all [remaining] <;> omega

/-- All states visited from the first entry preserve proof and persistence custody. -/
theorem trace_invariant {check : Request → Frame → Option Nat}
    (run : Nat → State Frame) (turn : Nat → Turn)
    (start : run 0 = .job 0)
    (follows : ∀ t, Step count check expected recorded (turn t) (run t) (run (t+1))) :
    ∀ t, Invariant count check expected recorded (run t) := by
  intro t
  induction t with
  | zero => rw [start]; exact initial
  | succ t ih => exact preserved (follows t) ih

/-- On every infinite schedule with recurring serviced polls, any fixed finite manifest
finishes. The condition allows arbitrary finite runs of retries and a mix of production
and recovery. It requires the original source to remain usable, finite successful child
processing or fresh verification, working persistence, polling and a representable next
height. These hypotheses may all fail on a real worker. -/
theorem fair_completion {check : Request → Frame → Option Nat}
    (run : Nat → State Frame) (turn : Nat → Turn)
    (follows : ∀ t, Step count check expected recorded (turn t) (run t) (run (t+1)))
    (fair : ∀ t, ∃ u ≥ t, turn u = .serviced) (t : Nat) :
    ∃ u ≥ t, run u = .finished := by
  have later (i j : Nat) (le : i ≤ j) : remaining count (run j) ≤ remaining count (run i) := by
    induction le with
    | refl => exact Nat.le_refl _
    | step _ ih => exact Nat.le_trans (nonincreasing (follows _)) ih
  suffices progress : ∀ k t, remaining count (run t) = k → ∃ u ≥ t, run u = .finished by
    exact progress _ t rfl
  intro k
  induction k using Nat.strongRecOn with
  | ind k ih =>
    intro t rank
    obtain ⟨u, tu, service⟩ := fair t
    by_cases finished : run u = .finished
    · exact ⟨u, tu, finished⟩
    · have hs := follows u
      rw [service] at hs
      have decrease := serviced_decreases hs finished
      have upper := later t u tu
      obtain ⟨v, uv, hv⟩ := ih _ (by omega : remaining count (run (u+1)) < k) (u+1) rfl
      exact ⟨v, by omega, hv⟩

/-- Finite runs counted in serviced polls. Arbitrary retry delays are covered by
`fair_completion`. -/
inductive ServicePath (count : Nat) (check : Request → Frame → Option Nat)
    (expected : Nat → Claim) (recorded : Nat → Artifact Frame → Prop) :
    State Frame → State Frame → Nat → Prop where
  | nil : ServicePath count check expected recorded s s 0
  | cons : Step count check expected recorded .serviced s t →
      ServicePath count check expected recorded t u n →
      ServicePath count check expected recorded s u (n+1)

/-- Construct a successful execution for any finite source inventory from independent
per-child completeness and a store that accepts each generated object at its exact source
position. The proof constructs all artifact-verification premises. No existing disk record
or fairness assumption is needed for this existence result. -/
theorem fresh_manifest_completes (count : Nat) (ctx : Nat → Context)
    (check : Request → Frame → Option Nat) (prove : Request → Frame)
    (recorded : Nat → Artifact Frame → Prop)
    (honest : ∀ i < count, ∀ r ∈ requests (ctx i), ∃ h, check r (prove r) = some h)
    (writable : ∀ i < count, recorded i
      ⟨ctx i, (ctx i).intermediate.length+1, 1, (requests (ctx i)).map prove⟩) :
    ServicePath count check (fun i => (ctx i).claim) recorded (.job 0) .finished (2*count+1) := by
  suffices tail : ∀ left i, i + left = count → ServicePath count check (fun j => (ctx j).claim)
      recorded (.job i) .finished (2*left+1) by
    exact tail count 0 (by omega)
  intro left
  induction left with
  | zero =>
    intro i extent
    have e : i = count := by omega
    subst i
    exact .cons .advance .nil
  | succ left ih =>
    intro i extent
    have inRange : i < count := by omega
    have checked := honest_bundle_completes prove (ctx i) (honest i inRange)
    have next := ih (i+1) (by omega)
    rw [show 2*(left+1)+1 = (2*left+1)+1+1 by omega]
    exact .cons (.produce inRange checked) (.cons (.persist inRange (writable i inRange)) next)

/-- Infinite genuine retries satisfy the transition rules and never finish a one-entry job. -/
theorem stalled_job {check : Request → Frame → Option Nat} (expected : Nat → Claim)
    (recorded : Nat → Artifact Frame → Prop) :
    ∃ run : Nat → State Frame, run 0 = .job 0 ∧
      (∀ t, Step 1 check expected recorded .stalled (run t) (run (t+1))) ∧
      ∀ t, run t ≠ .finished :=
  ⟨fun _ => .job 0, rfl, fun _ => .wait, fun _ h => by cases h⟩

end Fastpq.Worker
