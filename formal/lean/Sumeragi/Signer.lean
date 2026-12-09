import Std

/-!
# Sumeragi honest signing at one installed height

Each index in a key's history denotes an original published signature, an effective
durable lock acquisition, or an idle slot. Volatile locks and reservations lost before
persistence contribute no event. A retransmission refers to its original signing slot.
`Sumeragi.Durability` derives this projection from the O2 barrier and intact restore or
abstention at a height where a lost key record could have signed (§7.4).
-/

namespace Sumeragi

/-- Both commitments bound by the Prepare and Commit signing domains. -/
structure Value where
  blockHash : Nat
  result : Nat
  deriving DecidableEq, Repr

/-- Original authenticated messages and verified PrepareQCs learned by one key. -/
inductive Event where
  | idle
  | learn (view : Nat) (value : Value)
  | prepare (view : Nat) (value : Value)
  | commit (view : Nat) (value : Value)
  | timeout (view : Nat) (reported : Option Nat)
  deriving DecidableEq, Repr

namespace Signer

/-- Encoding used for comparing optional QC views. View zero has rank one. -/
def rank : Option Nat → Nat
  | none => 0
  | some view => view + 1

/-- The projection of a durable signer record needed by S2–S5. -/
structure Record where
  lock : Option (Nat × Value) := none
  prepareFloor : Nat := 0
  voteFloor : Nat := 0

/-- The lock can only increase, including when a late PrepareQC arrives. -/
def update (s : Record) : Event → Record
  | .learn v x =>
      if rank (s.lock.map Prod.fst) < v + 1 then { s with lock := some (v, x) } else s
  | .prepare v _ => { s with prepareFloor := max s.prepareFloor (v + 1) }
  | .timeout v _ => { s with voteFloor := max s.voteFloor (v + 1) }
  | _ => s

/-- Effective record immediately before event `t`. -/
def before (events : Nat → Event) : Nat → Record
  | 0 => {}
  | t+1 => update (before events t) (events t)

/-- S2–S4 guards on an original signed message. Certificate checks are in `HonestRules`. -/
def Allowed (s : Record) : Event → Prop
  | .prepare v _ => s.prepareFloor ≤ v ∧ s.voteFloor ≤ v
  | .commit v x => s.voteFloor ≤ v ∧ s.lock = some (v, x)
  | .timeout v reported => s.voteFloor ≤ v ∧ reported = s.lock.map Prod.fst ∧ rank reported ≤ v+1
  | _ => True

/-- The history of one honest signing key obeys the durable guards. -/
def Follows (events : Nat → Event) : Prop :=
  ∀ t, Allowed (before events t) (events t)

private theorem stateIncreases (s : Record) (e : Event) :
    s.prepareFloor ≤ (update s e).prepareFloor ∧ s.voteFloor ≤ (update s e).voteFloor ∧
    rank (s.lock.map Prod.fst) ≤ rank ((update s e).lock.map Prod.fst) := by
  cases e <;> simp [update, Nat.le_max_left]
  next v x =>
    split
    next h => exact ⟨Nat.le_refl _, Nat.le_refl _, Nat.le_of_lt h⟩
    next => simp

private theorem through {f : Nat → Nat} (step : ∀ t, f t ≤ f (t+1))
    {a b : Nat} (h : a ≤ b) : f a ≤ f b := by
  induction h with
  | refl => exact Nat.le_refl _
  | step _ ih => exact Nat.le_trans ih (step _)

/-- A held lock came from a learned PrepareQC with exactly the same view and value. -/
theorem lockLearned {events : Nat → Event} {t v : Nat} {x : Value}
    (locked : (before events t).lock = some (v, x)) :
    ∃ i, i < t ∧ events i = .learn v x := by
  induction t with
  | zero => simp [before] at locked
  | succ t ih =>
    simp only [before] at locked
    cases ev : events t <;> simp only [ev, update] at locked
    case learn w y =>
      split at locked
      · cases locked
        exact ⟨t, Nat.lt_succ_self _, ev⟩
      · obtain ⟨i, hi, he⟩ := ih locked
        exact ⟨i, by omega, he⟩
    all_goals
      obtain ⟨i, hi, he⟩ := ih locked
      exact ⟨i, by omega, he⟩

private theorem noLaterPrepare {events : Nat → Event} (ok : Follows events)
    {a b v : Nat} {x y : Value} (ha : events a = .prepare v x)
    (hb : events b = .prepare v y) (lt : a < b) : False := by
  have bound := through (f := fun i => (before events i).prepareFloor)
    (fun i => (stateIncreases (before events i) (events i)).1) (Nat.succ_le_of_lt lt)
  have gate := ok b
  simp only [hb, Allowed] at gate
  simp only [before, ha, update, Nat.max_le] at bound
  omega

/-- S2 and the durable Prepare reservation give a single value per honest signer and view. -/
theorem prepareUnique {events : Nat → Event} (ok : Follows events)
    {a b v : Nat} {x y : Value} (ha : events a = .prepare v x)
    (hb : events b = .prepare v y) : x = y := by
  rcases Nat.lt_trichotomy a b with lt | eq | gt
  · exact False.elim (noLaterPrepare ok ha hb lt)
  · subst b
    simpa [ha] using hb
  · exact False.elim (noLaterPrepare ok hb ha gt)

/-- §7.5 Lemma 2. A committer's timeout at its commit view or above reports at least
that lock view. The timeout fence rules out the reverse local event order. -/
theorem commitTimeoutCarry {events : Nat → Event} (ok : Follows events)
    {a b v w : Nat} {x : Value} {report : Option Nat} (ha : events a = .commit v x)
    (hb : events b = .timeout w report) (laterView : v ≤ w) : v+1 ≤ rank report := by
  have commitGate := ok a
  have timeoutGate := ok b
  simp only [ha, Allowed] at commitGate
  simp only [hb, Allowed] at timeoutGate
  by_cases h : a ≤ b
  · have bound := through (f := fun i => rank ((before events i).lock.map Prod.fst))
      (fun i => (stateIncreases (before events i) (events i)).2.2) h
    simpa [timeoutGate.2.1, commitGate.2, rank] using bound
  · have bound := through (f := fun i => (before events i).voteFloor)
      (fun i => (stateIncreases (before events i) (events i)).2.1)
      (show b+1 ≤ a by omega)
    simp only [before, hb, update, Nat.max_le] at bound
    omega

end Signer
end Sumeragi
