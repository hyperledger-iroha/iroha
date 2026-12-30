import Iroha.Isi.Runtime.ObligationReach

/-! RetireRuntimeDefinitionV1, with the block-start census (`record_block`) it depends on.
The execution-witness copy of the receipt is the stored receipt and is not a separate table. -/

namespace Iroha.Isi.Runtime.Obligation

/-- `selected_needed`: dependencies of everything selected, skipping disabled definitions. -/
def neededWalk (defs : Nat → Option Def) (s : Selection) : Nat → List Nat → List Nat → Option (List Nat)
  | 0, [], seen => some seen
  | 0, _ :: _, _ => none
  | _ + 1, [], seen => some seen
  | n + 1, d :: rest, seen =>
    if disabled s d || seen.contains d then neededWalk defs s n rest seen else
    match defs d with
    | none => none
    | some f =>
      let next := match f.kind with
        | .interface wire => ((bindingOf s wire).map Binding.implementation).toList
        | _ => []
      neededWalk defs s n (f.deps ++ next ++ rest) (d :: seen)

def selectedNeeded (e : Env) (s : State) : Option (List Nat) :=
  neededWalk s.defs s.executing e.fuel
    (s.executing.active ++ s.executing.storage ++ [s.executing.kernel, s.executing.services, s.executing.commitment]) []

/-- Definitions the live registered obligations of `owners` capture. -/
def registeredNeeded (e : Env) (s : State) : List AccountId → Option (List Nat)
  | [] => some []
  | o :: os =>
    match s.records o with
    | some r => if live r s.nowMs then do
        let c ← closure e s.defs r.capture
        let rest ← registeredNeeded e s os
        return c ++ rest
      else registeredNeeded e s os
    | none => registeredNeeded e s os

/-- `LiveObligations::of(..).with_registered(..).required_definitions`. -/
def required (e : Env) (owners : List AccountId) (s : State) : Option (List Nat) := do
  let custody ← s.custody
  return (← registeredNeeded e s owners) ++ custody

def receiptOk (r : Receipt) : Bool :=
  decide (2 ≤ r.historyStarted) && decide (r.historyStarted ≤ r.excludedAt) &&
    decide (r.excludedAt ≤ r.receiptHeight) && r.floor != 0 && decide (r.floor ≤ r.receiptHeight) &&
    r.lastRequired.all (fun l => decide (r.historyStarted ≤ l) && decide (l < r.excludedAt) && decide (l < r.floor))

/-- `RuntimeRetirementStateV1::validate`. -/
def rowOk (d : Nat) (r : Row) : Bool :=
  decide (2 ≤ r.historyStarted) && r.lastRequired.all (fun h => decide (r.historyStarted ≤ h)) &&
    r.governedExcludedAt.all (fun h => decide (r.historyStarted ≤ h)) &&
    r.receipt.all (fun q => receiptOk q && q.definition == d && q.historyStarted == r.historyStarted &&
      q.lastRequired == r.lastRequired && r.governedExcludedAt.any (fun h => decide (h ≤ q.excludedAt)))

/-- `validate_persistence` of the selected producer over the enumeration `ids` of the history. -/
def persistent (e : Env) (ids : List Nat) (s : State) : Bool :=
  decide ((ids.filter (fun d => (s.rows d).isSome)).length ≤ e.maxDefinitions) && s.retirementStorage &&
  (selectedNeeded e s).any fun needed => ids.all fun d => (s.rows d).all fun r =>
    rowOk d r && ids.all (fun d' => (s.rows d').all (fun r' => r'.historyStarted == r.historyStarted)) &&
    (r.receipt.isNone || (!needed.contains d && excluded s.executing d))

/-- The last startup floor in force. -/
def floorInForce (s : State) : Option Nat :=
  ((s.floors.filter (fun f => decide (f.2 ≤ s.nowMs))).getLast?).map Prod.fst

def newReceipt (d : Nat) (s : State) (r : Row) : Receipt :=
  ⟨d, r.historyStarted, r.lastRequired, (r.receipt.map Receipt.excludedAt).getD s.height,
   (floorInForce s).getD 0, s.height⟩

/-- A descriptor this root published must be native code. An identity it never published has no
descriptor: its governed exclusion row is then its whole history. -/
def nativeIfPublished (s : State) (d : Nat) : Bool := (s.defs d).all fun f => f.kind == .implementation true

def retireGuards (e : Env) (ids : List Nat) (owners : List AccountId) (d : Nat) (s : State) : Guards :=
  [(s.retirementService, .closed), (persistent e ids s, .policy), (nativeIfPublished s d, .policy),
   (excluded s.executing d && (s.rows d).any (fun r => r.governedExcludedAt.isSome), .policy),
   ((selectedNeeded e s).any (fun n => !n.contains d) && (required e owners s).any (fun n => !n.contains d), .policy),
   ((floorInForce s).isSome, .policy), ((s.rows d).isSome, .notFound),
   ((s.rows d).all (fun r => r.lastRequired.all (fun l => decide (l < (floorInForce s).getD 0))), .policy),
   ((s.rows d).all (fun r => receiptOk (newReceipt d s r)), .policy)]

def retireAfter (d : Nat) (s : State) : State :=
  { s with rows := put s.rows d ((s.rows d).map fun r => { r with receipt := some (newReceipt d s r) }) }

def retire (e : Env) (ids : List Nat) (owners : List AccountId) (_ : AccountId) (d : Nat) : Prog State Unit :=
  update (fun w => retireGuards e ids owners d w.fam) (fun w => retireAfter d w.fam)

structure RetireOk (e : Env) (ids : List Nat) (owners : List AccountId) (d : Nat) (r : Row) (fl : Nat)
    (s : State) : Prop where
  service : s.retirementService = true
  persistent : persistent e ids s = true
  native : nativeIfPublished s d = true
  excluded : excluded s.executing d = true
  governed : r.governedExcludedAt.isSome = true
  unneeded : ∃ n, selectedNeeded e s = some n ∧ d ∉ n
  idle : ∃ n, required e owners s = some n ∧ d ∉ n
  floor : floorInForce s = some fl
  row : s.rows d = some r
  below : ∀ l, r.lastRequired = some l → l < fl
  receipt : receiptOk (newReceipt d s r) = true

theorem not_contains {l : List Nat} {d : Nat} : (!l.contains d) = true ↔ d ∉ l := by
  rw [Bool.not_eq_true', ← Bool.not_eq_true, List.contains_iff_mem]

theorem retire_ok (e ids owners a d) (w w' : World State) :
    (retire e ids owners a d).run w = .ok ((), w') ↔
      (∃ r floor, RetireOk e ids owners d r floor w.fam) ∧ w' = { w with fam := retireAfter d w.fam } := by
  rw [retire, update_ok]
  simp only [retireGuards, List.forall_mem_cons, List.not_mem_nil, false_implies, implies_true,
    and_true, Bool.and_eq_true, Option.any_eq_true, not_contains, and_assoc]
  constructor
  · rintro ⟨h1, h2, h4, h5, ⟨r, hr, h6⟩, h7, h8, h9, _, h11, h12, rfl⟩
    cases hf : floorInForce w.fam with
    | none => simp [hf] at h9
    | some f =>
      rw [hr] at h11 h12
      refine ⟨⟨r, f, h1, h2, h4, h5, h6, h7, h8, hf, hr, ?_, by simpa using h12⟩, rfl⟩
      intro l hl; simpa [hl, hf] using h11
  · rintro ⟨⟨r, f, k⟩, rfl⟩
    refine ⟨k.service, k.persistent, k.native, k.excluded, ⟨r, k.row, k.governed⟩,
      k.unneeded, k.idle, by simp [k.floor], by simp [k.row], ?_, by simpa [k.row] using k.receipt, rfl⟩
    rw [k.row]
    simp only [Option.all_some, k.floor, Option.getD_some, Option.all_eq_true, decide_eq_true_eq]
    exact k.below

theorem retire_within (e ids owners a d) : (retire e ids owners a d).Within Effects.tables :=
  update_within _ _

/-- Anyone may finalize: authority lies in the governed exclusion and the unanimous floor. -/
theorem retire_permissionless (e ids owners) (a b : AccountId) (d) (w : World State) :
    (retire e ids owners a d).run w = (retire e ids owners b d).run w := rfl

theorem retire_authority {e ids owners a d} {w w' : World State}
    (h : (retire e ids owners a d).run w = .ok ((), w')) :
    ∃ r f, w.fam.rows d = some r ∧ r.governedExcludedAt.isSome = true ∧ floorInForce w.fam = some f ∧
      (∀ l, r.lastRequired = some l → l < f) ∧ excluded w.fam.executing d = true := by
  obtain ⟨⟨r, f, k⟩, _⟩ := (retire_ok ..).1 h
  exact ⟨r, f, k.row, k.governed, k.floor, k.below, k.excluded⟩

/-- A second finalization keeps the original exclusion height and never loses the receipt. -/
theorem retire_receipt {e ids owners a d} {w w' : World State}
    (h : (retire e ids owners a d).run w = .ok ((), w')) :
    ∃ r, w.fam.rows d = some r ∧
      w'.fam.rows d = some { r with receipt := some (newReceipt d w.fam r) } ∧
      ∀ q, r.receipt = some q → (newReceipt d w.fam r).excludedAt = q.excludedAt := by
  obtain ⟨⟨r, f, k⟩, rfl⟩ := (retire_ok ..).1 h
  refine ⟨r, k.row, by simp [retireAfter, k.row], ?_⟩
  intro q hq; simp [newReceipt, hq]

/-- `record_block`'s refusal: a needed or required definition already carries a receipt. A block
whose start this refuses is not executed at all. -/
def blockStart (e : Env) (owners : List AccountId) (s : State) : Bool :=
  match selectedNeeded e s, required e owners s with
  | some n, some q => (n ++ q).all fun d => (s.rows d).all fun r => r.receipt.isNone
  | _, _ => false

theorem missing_custody_refuses (e : Env) (ids : List Nat) (owners : List AccountId)
    (a : AccountId) (d : Nat) (w w' : World State) (missing : w.fam.custody = none) :
    blockStart e owners w.fam = false ∧ (retire e ids owners a d).run w ≠ .ok ((), w') := by
  have absent : required e owners w.fam = none := by simp [required, missing]
  constructor
  · cases h : selectedNeeded e w.fam <;> simp [blockStart, h, absent]
  · intro ok
    obtain ⟨⟨_, _, checks⟩, _⟩ := (retire_ok ..).1 ok
    simpa [absent] using checks.idle

end Iroha.Isi.Runtime.Obligation
