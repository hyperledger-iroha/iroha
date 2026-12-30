/-!
# Exact pulse holds in the civic review experiment

This models `economic_participation::holds::HoldReviewV1` for one account.
Keys identify distinct governance attempts. A registered request has already
passed the membership, exact slot and bounded deadline checks in `register`.
The verifier supplies either the committed pulse height or absence. No caller
can choose a different available sample. A rejected operation keeps its input.

The installed wait has no deadline. Finite deadlines are a review model only.
The model says nothing about delivery, eligibility of a new attempt, or the
subsequent discharge of a successful draw.
-/

namespace Iroha.Isi.Governance.EconomicPulse

inductive Status where
  | pending | ready | expired
  deriving DecidableEq

structure Request where
  slot : Nat
  expires : Option Nat
  spent : Nat
  status : Status

/-- A final observation at the expiry boundary must try the exact result first. -/
def observe (r : Request) (height : Nat) (pulse : Option Nat) : Option Request :=
  if r.status ≠ .pending then none
  else match pulse with
    | some slot =>
      if slot = r.slot ∧ slot ≤ height then some { r with status := .ready } else none
    | none => match r.expires with
      | some cutoff => if cutoff ≤ height then some { r with status := .expired } else some r
      | none => some r

variable {r r' : Request} {h slot deadline : Nat} {pulse : Option Nat}

/-- The historical rule is unchanged even if the wait is arbitrarily long. -/
theorem installed_wait (p : r.status = .pending) (e : r.expires = none) (height : Nat) :
    observe r height none = some r := by
  simp [observe, p, e]

theorem exact_result_wins (p : r.status = .pending) (due : r.slot ≤ h) :
    observe r h (some r.slot) = some { r with status := .ready } := by
  simp [observe, p, due]

theorem no_substitute (wrong : slot ≠ r.slot) : observe r h (some slot) = none := by
  simp [observe, wrong]

theorem no_future_result (late : h < slot) : observe r h (some slot) = none := by
  simp [observe, Nat.not_le.mpr late]

theorem expiry (p : r.status = .pending) (e : r.expires = some deadline) (due : deadline ≤ h) :
    observe r h none = some { r with status := .expired } := by
  simp [observe, p, e, due]

theorem before_deadline (p : r.status = .pending) (e : r.expires = some deadline)
    (early : h < deadline) : observe r h none = some r := by
  simp [observe, p, e, Nat.not_le.mpr early]

theorem expiry_requires_absence (ok : observe r h pulse = some r') (done : r'.status = .expired) :
    pulse = none := by
  cases pulse with
  | none => rfl
  | some slot =>
    unfold observe at ok
    split at ok
    · contradiction
    · simp only at ok
      split at ok
      · cases ok
        contradiction
      · contradiction

theorem preserves_budget_and_slot (ok : observe r h pulse = some r') :
    r'.spent = r.spent ∧ r'.slot = r.slot ∧ r'.expires = r.expires := by
  unfold observe at ok
  split at ok
  · contradiction
  · cases pulse <;> simp only at ok
    · cases he : r.expires <;> simp only [he] at ok
      · cases ok
        exact ⟨rfl, rfl, by simp [he]⟩
      · split at ok <;> cases ok <;> exact ⟨rfl, rfl, by simp [he]⟩
    · split at ok
      · cases ok
        exact ⟨rfl,rfl,rfl⟩
      · contradiction

/-- Both outcomes are terminal. There is no branch that redraws. -/
theorem terminal (done : r.status ≠ .pending) : observe r h pulse = none := by
  simp [observe, done]

abbrev Holds := Nat → Option Request

/-- Insertion is allowed only for a new attempt. A failed insertion has no effect. -/
def register (s : Holds) (id : Nat) (row : Request) : Holds :=
  fun i => if i = id ∧ s id = none then some row else s i

/-- Each observation, including a refusal, affects at most the named attempt. -/
def step (s : Holds) (id height : Nat) (result : Option Nat) : Holds :=
  fun i => if i = id then
    match s id with
    | none => none
    | some row => (observe row height result).or (some row)
  else s i

/-- Any other pending or successful draw continues to retain this account. -/
def retained (s : Holds) : Prop :=
  ∃ id row, s id = some row ∧ row.status ≠ .expired

variable {s : Holds} {id other : Nat}

theorem no_reregister (has : s id = some r) (row : Request) : register s id row = s := by
  funext i
  simp [register, has]

theorem terminal_stays (has : s id = some r) (done : r.status ≠ .pending) :
    step s id h pulse = s := by
  funext i
  by_cases eq : i = id
  · simp [step, eq, has, terminal done, Option.or]
  · simp [step, eq]

theorem other_unchanged (distinct : other ≠ id) : step s id h pulse other = s other := by
  simp [step, distinct]

theorem other_still_holds (distinct : other ≠ id) (has : s other = some r)
    (live : r.status ≠ .expired) : retained (step s id h pulse) := by
  exact ⟨other, r, (other_unchanged distinct).trans has, live⟩

/-- The entry persists, including the spent budget, after expiry.
It cannot be overwritten by a second registration on the same attempt. -/
theorem expiry_is_final (has : s id = some r) (p : r.status = .pending)
    (e : r.expires = some deadline) (due : deadline ≤ h)
    (later : Nat) (result : Option Nat) (row : Request) :
    let t := step s id h none
    t id = some { r with status := .expired } ∧
      register t id row = t ∧ step t id later result = t := by
  have hx : step s id h none id = some { r with status := .expired } := by
    simp [step, has, expiry p e due, Option.or]
  exact ⟨hx, no_reregister hx row, terminal_stays hx (by simp)⟩

/- The Rust test consumes the same 120 boundary cases, including the deadline,
old requests, early and wrong-height pulses, and attempts already discharged. -/
private def label : Status → String
  | .pending => "pending"
  | .ready => "ready"
  | .expired => "expired"

private def transitionLabel (row : Request) (height : Nat) (result : Option Nat) : String :=
  match observe row height result with
  | some next => label next.status
  | none => if row.status = .pending then "stale" else "closed"

private def boundaryCases : String := Id.run do
  let mut output := "status\texpires\theight\tabsent\t18\t19\t20\n"
  for status in [Status.pending, .ready, .expired] do
    for bound in [none, some 31] do
      let row : Request := ⟨19, bound, 2, status⟩
      let limit := match bound with | none => "-" | some n => toString n
      for height in [18,19,30,31,32] do
        let cells := [label status, limit, toString height] ++
          [none, some 18, some 19, some 20].map (transitionLabel row height)
        output := output ++ String.intercalate "\t" cells ++ "\n"
  return output

#guard boundaryCases == (include_str "../../../../../fixtures/governance/parliament_civic_pulse.tsv")

end Iroha.Isi.Governance.EconomicPulse
