import Kotodama.StateRead.Budget

/-!
# Optional access logging for state reads

CoreHost.log_state_read_key accounts independently for fresh logical and
physical keys when logging is enabled for a prepass. Assume successful
output measurement, no earlier violation, two bounded key lengths, a stable
scope and truthful set membership. Prior counter usage is an input.
Other output producers and the lifetime of the full journal are separate.
-/
namespace Kotodama.StateRead
open Kotodama.NativeGas

/-- The point at which Core invokes the read logger, even if it is disabled. -/
def readAttempt : Reply → Bool
  | .ok .. | .reject .space => true
  | _ => false

/-- Only placement can reject after the read logger has already been invoked.
This concerns the body reply, before the separate output-budget check. -/
theorem rejected_read_iff (why : Failure) :
    readAttempt (.reject why) = true ↔ why = .space := by
  cases why <;> simp [readAttempt]

/-- Failed preparation and entry rejection both precede the read logger. -/
def callsLogger (reservation : Nat) (entry : Option Failure) (r : Reply) : Bool :=
  if reservation = 0 ∨ entry.isSome then false else readAttempt r

theorem before_reservation (entry : Option Failure) (r : Reply) :
    callsLogger 0 entry r = false := by simp [callsLogger]

theorem before_body (q : Nat) (f : Failure) (r : Reply) :
    callsLogger q (some f) r = false := by simp [callsLogger]

theorem after_body {limit q : Nat} (positive : 0 < q) (late : Bool) (r : Reply) :
    callsLogger (finish limit q late r).reserved none r = readAttempt r := by
  cases r <;> cases late <;> simp [callsLogger, finish, Nat.ne_of_gt positive]

/-- A failed memory placement follows the read log. Even if the output
gate masks the reason, no register result is published and no gas is left. -/
theorem memory_failure {limit q p v : Nat} {m : Room}
    (inside : q ≤ limit) (machine : limit ≤ ceiling) (path : p ≤ pathCap)
    (value : v ≤ valueCap) (fund : base + p + v ≤ q)
    (full : publish m v = none) (late : Bool) :
    let body := get q p (some v) true true m
    let result := finish limit q late body
    callsLogger result.reserved none body = true ∧
    result = ⟨q, ⟨0, .trap⟩, some (if late then .budget else .space), none⟩ := by
  have positive : 0 < q := by unfold base at fund; omega
  simp only [after_body positive, funded_order path value fund, full,
    Bool.true_eq_false, ↓reduceIte, readAttempt, true_and]
  simp [finish, unmetered_trap inside machine (Nat.le_refl _)]

/-- A late budget failure can mask the original host failure. This
statement only applies if the host performs that second budget check. -/
theorem masked_error {limit q : Nat} (inside : q ≤ limit) (machine : limit ≤ ceiling)
    (why : Failure) :
    finish limit q true (.reject why) =
      ⟨q, ⟨0, .trap⟩, some .budget, none⟩ := by
  simp [finish, unmetered_trap inside machine (Nat.le_refl _)]

structure Usage where
  items : Nat
  bytes : Nat
  deriving Repr, DecidableEq

inductive Refusal where
  | items (attempted limit : Nat)
  | bytes (attempted limit : Nat)
  deriving Repr, DecidableEq

structure Retention where
  usage : Usage
  issue : Option Refusal
  deriving Repr, DecidableEq

/-- Logical and physical keys each consume one item and 64 bytes of overhead. -/
def delta (k p : Nat) (freshKey freshPath : Bool) : Usage :=
  ⟨(if freshKey then 1 else 0) + (if freshPath then 1 else 0),
    (if freshKey then k + 64 else 0) + (if freshPath then p + 64 else 0)⟩

theorem new_paths (k p : Nat) :
    delta k p true true = ⟨2, k + 64 + (p + 64)⟩ ∧
    delta k p true false = ⟨1, k + 64⟩ ∧
    delta k p false true = ⟨1, p + 64⟩ := by
  simp [delta]

theorem delta_cap {k p : Nat} (key : k ≤ 16384) (path : p ≤ 16384) (a b : Bool) :
    (delta k p a b).items ≤ 2 ∧ (delta k p a b).bytes ≤ 32896 := by
  cases a <;> cases b <;> simp [delta] <;> omega

theorem duplicate_read (k p : Nat) : delta k p false false = ⟨0, 0⟩ := rfl

/-- Item refusal precedes byte refusal. Neither changes retained usage. -/
def retain (used cap increment : Usage) : Retention :=
  let i := sat (used.items + increment.items)
  let b := sat (used.bytes + increment.bytes)
  if cap.items < i then ⟨used, some (.items i cap.items)⟩
  else if cap.bytes < b then ⟨used, some (.bytes b cap.bytes)⟩
  else ⟨⟨i, b⟩, none⟩

variable {u c d : Usage}

theorem refuse_items (short : c.items < sat (u.items + d.items)) :
    retain u c d = ⟨u, some (.items (sat (u.items + d.items)) c.items)⟩ := by
  simp [retain, short]

theorem refuse_bytes (ok : sat (u.items + d.items) ≤ c.items)
    (short : c.bytes < sat (u.bytes + d.bytes)) :
    retain u c d = ⟨u, some (.bytes (sat (u.bytes + d.bytes)) c.bytes)⟩ := by
  simp [retain, Nat.not_lt.mpr ok, short]

theorem fit_exact :
    (retain u c d).issue = none ↔
      sat (u.items + d.items) ≤ c.items ∧ sat (u.bytes + d.bytes) ≤ c.bytes := by
  by_cases i : sat (u.items + d.items) ≤ c.items
  · by_cases b : sat (u.bytes + d.bytes) ≤ c.bytes
    · simp [retain, i, b, Nat.not_lt.mpr i, Nat.not_lt.mpr b]
    · simp [retain, b, Nat.not_lt.mpr i, Nat.lt_of_not_ge b]
  · simp [retain, i, Nat.lt_of_not_ge i]

/-- Strict caps prevent a saturated counter from concealing a natural overflow. -/
theorem natural_fit (items : c.items < ceiling) (bytes : c.bytes < ceiling) :
    (retain u c d).issue = none ↔
      u.items + d.items ≤ c.items ∧ u.bytes + d.bytes ≤ c.bytes := by
  rw [fit_exact]
  unfold sat
  omega

theorem accepted_counters (items : c.items < ceiling) (bytes : c.bytes < ceiling)
    (ok : (retain u c d).issue = none) :
    (retain u c d).usage = ⟨u.items + d.items, u.bytes + d.bytes⟩ := by
  obtain ⟨i, b⟩ := (natural_fit items bytes).mp ok
  have si : sat (u.items + d.items) = u.items + d.items := by unfold sat; omega
  have sb : sat (u.bytes + d.bytes) = u.bytes + d.bytes := by unfold sat; omega
  simp [retain, si, sb, Nat.not_lt.mpr i, Nat.not_lt.mpr b]

/-- A hypothetical saturated starting usage distinguishes the u64 and
natural interpretations. It is not evidence of reachable resource usage. -/
theorem saturation_example :
    retain ⟨ceiling-1, ceiling-1⟩ ⟨ceiling, ceiling⟩ (delta 1 69 true true) =
      ⟨⟨ceiling, ceiling⟩, none⟩ ∧ ceiling-1 + 2 > ceiling := by decide

def retention (enabled : Bool) (body : Reply) (used cap increment : Usage) : Retention :=
  if enabled && readAttempt body then retain used cap increment else ⟨used, none⟩

theorem no_log (r : Reply) (off : enabled = false ∨ readAttempt r = false) :
    retention enabled r u c d = ⟨u, none⟩ := by
  rcases off with h|h <;> simp [retention, h]

theorem log_refusal_after_write {q lim a : Nat} {write : Publication}
    (inside : q ≤ lim) (machine : lim ≤ ceiling) (failure : (retain u c d).issue ≠ none) :
    let body := Reply.ok a write
    finish lim q (retention true body u c d).issue.isSome body =
      ⟨q, ⟨0, .trap⟩, some .budget, some write⟩ := by
  have h : (retain u c d).issue.isSome = true := by
    cases e : (retain u c d).issue <;> simp_all
  simpa [retention, readAttempt, h] using
    late_rejection (a := a) (write := write) inside machine

theorem log_refusal_masks_space {q lim : Nat} (inside : q ≤ lim)
    (machine : lim ≤ ceiling) (failure : (retain u c d).issue ≠ none) :
    let body := Reply.reject .space
    finish lim q (retention true body u c d).issue.isSome body =
      ⟨q, ⟨0, .trap⟩, some .budget, none⟩ := by
  have h : (retain u c d).issue.isSome = true := by
    cases e : (retain u c d).issue <;> simp_all
  simpa [retention, readAttempt, h] using masked_error inside machine .space
end Kotodama.StateRead
