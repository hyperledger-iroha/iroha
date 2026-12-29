import Kotodama.LoopBudget

/-!
# Allocation bound for integer reductions

Models the reduction in `koto/gas/page.rs` for normal returns. Assume the
validated BGE guard, a straight-line body without side entries, and the
unique unconditional backedge. Every completed iteration contains the
counted trapping-mode INT_ADD calls. Each must publish a fresh integer
envelope before continuing. Neither the input cursor nor the heap cursor
can rewind in this instruction subset. A status-mode failure would not
supply the required publication.

The bound uses the combined capacities and the minimum envelope size.
It assumes no bound on the guest list length. Local slices must cover
the debit projection of the actual words, including the final guard.
This argument gives no peak reservation or trap bound.
-/
namespace Kotodama.ReductionBudget
open Kotodama.LoopBudget Kotodama.FlowBudget

structure Space where
  input : Nat
  heap : Nat

def Space.used (m : Space) := m.input + m.heap

def Holds (cap m : Space) := m.input ≤ cap.input ∧ m.heap ≤ cap.heap

/-- Publishing to input may require padding. A spill to the heap may
round up. Both consume at least the encoded size. -/
inductive Fresh (minimum : Nat) (m : Space) : Space → Prop where
  | input {offset size} (aligned : m.input ≤ offset) (encoded : minimum ≤ size) :
      Fresh minimum m ⟨offset + size, m.heap⟩
  | spill {size aligned} (encoded : minimum ≤ size) (rounded : size ≤ aligned) :
      Fresh minimum m ⟨m.input, m.heap + aligned⟩

theorem growth {minimum : Nat} {m m' : Space} (one : Fresh minimum m m') :
    m.used + minimum ≤ m'.used := by
  cases one <;> simp [Space.used] <;> omega

/-- One publication per successful trapping-mode addition. -/
inductive Publish (minimum : Nat) : Nat → Space → Space → Prop where
  | empty {m} : Publish minimum 0 m m
  | next {k m u v} (one : Fresh minimum m u) (tail : Publish minimum k u v) :
      Publish minimum (k + 1) m v

theorem enough {minimum count : Nat} {m u : Space} (one : Publish minimum count m u) :
    m.used + count * minimum ≤ u.used := by
  induction one with
  | empty => simp
  | next first _ ih =>
    have h := growth first
    rw [Nat.succ_mul]
    omega

/-- The last guard may leave regardless of memory availability. Entering
another iteration can reach the backedge only after publishing all adds.
Each slice is applied to the net-debit projection for return-only quotes. -/
inductive Run (s : LoopBudget.Shape) (minimum count : Nat) :
    Space → Space → Nat → Plan → Prop where
  | exit {m t} (test : Slice s.test .exit t) : Run s minimum count m m 0 t
  | back {m u v n t b p} (test : Slice s.test .exit t)
      (body : Slice s.body .exit b) (progress : Publish minimum count m u)
      (rest : Run s minimum count u v n p) :
      Run s minimum count m v (n + 1) (.seq (.seq t b) p)

variable {s : LoopBudget.Shape} {minimum count n limit : Nat} {cap m u : Space} {p : Plan}

theorem cost (run : Run s minimum count m u n p) :
    m.used + n * (count * minimum) ≤ u.used ∧ FlowBudget.Fits (measure p) (s.price n) := by
  induction run with
  | exit test => simpa [LoopBudget.Shape.price] using test.covered
  | back test body growth _ ih =>
    constructor
    · have step := enough growth
      rw [Nat.succ_mul]
      omega
    · rw [LoopBudget.Shape.unroll]
      exact compose (compose test.covered body.covered) ih.2

/-- The divisor is positive exactly when at least one positive-size
publication is required per completed body. -/
theorem bounded (run : Run s minimum count m u n p) (capacity : Holds cap u)
    (positive : 0 < count * minimum) :
    n ≤ cap.used / (count * minimum) := by
  have enough := (cost run).1
  apply (Nat.le_div_iff_mul_le positive).mpr
  unfold Holds at capacity
  unfold Space.used at *
  omega

theorem returned {physical : Plan} (run : Run s minimum count m u n (debits physical))
    (capacity : Holds cap u) (positive : 0 < count * minimum)
    (fixed : s.checked (cap.used / (count * minimum)) = some limit) :
    (measure physical).spend ≤ limit := by
  have upper := increase (cost run).2 (s.mono (bounded run capacity positive))
  rw [(LoopBudget.Shape.admitted fixed).1]
  have known := upper.2
  rw [net_exact] at known
  exact known

/-- A bounded allocator cannot support infinitely many full iterations.
Insufficient space may cause a trap instead of a normal return. -/
theorem finite (positive : 0 < count * minimum) (seq : Nat → Space)
    (valid : ∀ i, Holds cap (seq i))
    (publish : ∀ i, Publish minimum count (seq i) (seq (i + 1))) : False := by
  have bound : ∀ i, i ≤ (seq i).used := by
    intro i
    induction i with
    | zero => omega
    | succ i ih =>
      have step := enough (publish i)
      omega
  have tooBig := bound (cap.used + 1)
  have inRange := valid (cap.used + 1)
  unfold Holds at inRange
  unfold Space.used at *
  omega

end Kotodama.ReductionBudget
