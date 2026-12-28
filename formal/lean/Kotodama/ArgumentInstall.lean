import Kotodama.DirectBudget

/-!
# Argument plan installation

Gas and space at the direct root after validation of a single canonical
argument plan. See `argument_record.rs` and `ivm.rs` in the IVM crate.
Assume the correct schema and TLV order, successful local allocations and
recording, a working u64 meter, checked table layouts, an uncaptured root
and no other debits. The preflight models capacity only. A local refusal,
a malformed plan, a later failed write or an aborted transaction needs its
own outcome. The balance below is a VM balance before fee settlement.
-/
namespace Kotodama.DirectBudget.Arguments.Install

/-- Bytes that the ordered pointer copies would place in HEAP. A spill
leaves the INPUT cursor available for a later, smaller envelope. -/
def spill (cursor : Nat) : List Nat → Nat
  | [] => 0
  | n :: ns =>
    let next := align cursor + n
    if next ≤ 65536 then spill next ns else align n + spill cursor ns

/-- Check each prefix with the argument, aggregate and result storage
already excluded from the available limit. The comparisons include equality. -/
def scan (cursor used limit : Nat) : List Nat → Bool
  | [] => decide (used ≤ limit)
  | n :: ns =>
    let next := align cursor + n
    if next ≤ 65536 then scan next used limit ns
    else decide (used + align n ≤ limit) && scan cursor (used + align n) limit ns

theorem scan_exact (sizes : List Nat) (cursor used limit : Nat) :
    scan cursor used limit sizes = true ↔ used + spill cursor sizes ≤ limit := by
  induction sizes generalizing cursor used with
  | nil => simp [scan, spill]
  | cons n ns ih =>
    simp only [scan, spill]
    split
    · exact ih _ _
    · rw [Bool.and_eq_true, decide_eq_true_eq, ih]
      omega

def preflight (cursor used limit reserved : Nat) (sizes : List Nat) : Bool :=
  decide (reserved ≤ limit) && decide (used ≤ limit - reserved) &&
    scan cursor used (limit - reserved) sizes

theorem combined (sizes : List Nat) (cursor used limit reserved : Nat) :
    preflight cursor used limit reserved sizes = true ↔
      used + reserved + spill cursor sizes ≤ limit := by
  simp only [preflight, Bool.and_eq_true, decide_eq_true_eq, scan_exact]
  omega

/-- A later materialization check may omit the result reservation. -/
theorem recheck (sizes : List Nat) (cursor used limit raw results : Nat)
    (ok : preflight cursor used limit (raw + results) sizes = true) :
    preflight cursor used limit raw sizes = true := by
  rw [combined] at ok ⊢
  omega

theorem spill_le (sizes : List Nat) (cursor : Nat) :
    spill cursor sizes ≤ (sizes.map align).sum := by
  induction sizes generalizing cursor with
  | nil => simp [spill]
  | cons n ns ih =>
    have a := ih cursor
    have b := ih (align cursor + n)
    simp only [spill, List.map_cons, List.sum_cons]
    split <;> omega

/-- Given a bounded cursor, envelope and allocated heap, both
checked additions before aligning and the u64 HEAP addition are exact for
the V1 maximum byte counts. -/
theorem word_limits {cursor n used : Nat} (a : cursor ≤ 65536)
    (b : n ≤ 1048576) (c : used ≤ 1048576) :
    cursor + 7 ≤ NativeGas.ceiling ∧ n + 7 ≤ NativeGas.ceiling ∧
    align cursor + n ≤ NativeGas.ceiling ∧ used + align n ≤ NativeGas.ceiling := by
  unfold align NativeGas.ceiling
  split <;> split <;> omega

/-- The raw allocation bound is separate from the charge. On a fitting
plan the cap on aggregate charging cannot reduce the actual space needed.
The gas also covers record and schema bytes even if every copy spills. -/
theorem charged_space (s : Shape) (ok : Valid s) (sizes : List Nat)
    (cursor used limit raw results : Nat) (heap : limit ≤ 1048576)
    (fits : preflight cursor used limit (8 * s.words + raw + results) sizes = true)
    (represented : sizes.length ≤ s.pointers) (aggregate : min 1048576 raw ≤ s.aggregates)
    (embedded : sizes.sum ≤ s.record) (well : ∀ n ∈ sizes, 39 ≤ n) :
    32 + s.record + s.schema + (8 * s.words + raw + spill cursor sizes) ≤
      charge s (sizes.map align).sum raw ∧ charge s (sizes.map align).sum raw ≤ 3465034 := by
  have bound := maximum s ok
  obtain ⟨r, b, w, _, _⟩ := ok
  have bounded := plan_fits s sizes raw well embedded represented aggregate
  have placed := spill_le sizes cursor
  rw [combined] at fits
  constructor
  · unfold charge cap
    rw [aligned_words w]
    unfold NativeGas.ceiling
    omega
  · omega

/-- VM result at the boundary immediately before materialization. -/
inductive Stage where
  | invalid | short | memory | ready
  deriving DecidableEq, Repr

structure Result where
  stage : Stage
  balance : Nat
  prepaid : Option Nat
  deriving DecidableEq, Repr

/-- `install_call_arguments` checks the result count, consumes a matching
decode prepayment, charges one gas per byte, then tests the combined limit.
Only the amount is stored. The caller must supply the same authenticated
plan. This check alone cannot establish its identity. -/
def install (actual words balance : Nat) (ticket : Option Nat) (capacity : Bool) : Result :=
  if words = 0 ∨ 8192 < words then ⟨.invalid, balance, ticket⟩
  else if ticket ≠ some actual then ⟨.invalid, balance, ticket⟩
  else if balance < 8 * words then ⟨.short, balance, none⟩
  else ⟨if capacity then .ready else .memory, balance - 8 * words, none⟩

theorem bad_table (actual words balance : Nat) (ticket : Option Nat) (capacity : Bool)
    (bad : words = 0 ∨ 8192 < words) :
    install actual words balance ticket capacity = ⟨.invalid, balance, ticket⟩ := by
  simp [install, bad]

theorem mismatch (actual words balance : Nat) (ticket : Option Nat) (capacity : Bool)
    (bad : ticket ≠ some actual) :
    install actual words balance ticket capacity = ⟨.invalid, balance, ticket⟩ := by
  simp [install, bad]

theorem consume_once (actual words balance : Nat) (capacity : Bool)
    (valid : 1 ≤ words ∧ words ≤ 8192) :
    let r := install actual words balance (some actual) capacity
    r.prepaid = none ∧
    install actual words r.balance r.prepaid true = ⟨.invalid, r.balance, none⟩ := by
  dsimp only
  have used : (install actual words balance (some actual) capacity).prepaid = none := by
    simp only [install]
    split
    · omega
    · simp only [ne_eq, not_true_eq_false, ↓reduceIte]
      split <;> rfl
  rw [used]
  exact ⟨rfl, mismatch _ _ _ _ _ (by simp)⟩

/-- The schema affordability check has passed. Prepaying the actual plan
leaves this balance for the result table. A failed table debit leaves the
balance intact. A later capacity trap retains both debits. -/
theorem classified (actual words budget cursor used raw limit : Nat) (sizes : List Nat)
    (valid : 1 ≤ words ∧ words ≤ 8192) (funded : actual ≤ budget) :
    install actual words (budget - actual) (some actual)
        (preflight cursor used limit (raw + 8 * words) sizes) =
      if budget < actual + 8 * words then ⟨.short, budget - actual, none⟩
      else if used + raw + 8 * words + spill cursor sizes ≤ limit
        then ⟨.ready, budget - (actual + 8 * words), none⟩
        else ⟨.memory, budget - (actual + 8 * words), none⟩ := by
  have table : ¬ (words = 0 ∨ 8192 < words) := by omega
  have short : budget - actual < 8 * words ↔ budget < actual + 8 * words := by omega
  simp only [install, if_neg table, ne_eq, not_true_eq_false, ↓reduceIte, short,
    combined, Nat.sub_sub, Nat.add_assoc]
  split
  · rfl
  · split <;> rfl

/-- Refine the successful prefix of the direct invocation model. On a
valid billed trace, capacity is precisely what remains to check before
materializing the plan. Quote affordability is separate from both debits. -/
theorem prepared (s : Shape) (actual words budget pre post final cursor used raw limit : Nat)
    (sizes : List Nat) (calls : List NativeGas.Call) (frames : List CallBudget.Frame)
    (valid : 1 ≤ words ∧ words ≤ 8192) (bounded : actual ≤ quote s)
    (paid : Runs s (chargeBefore actual words pre) post calls frames budget final) :
    let r := install actual words (budget - actual) (some actual)
        (preflight cursor used limit (raw + 8 * words) sizes)
    r.balance + actual + 8 * words = budget ∧
      (r.stage = .ready ↔ used + raw + 8 * words + spill cursor sizes ≤ limit) := by
  obtain ⟨priced, debit, _⟩ := paid
  unfold chargeBefore at debit
  dsimp only
  rw [classified _ _ _ _ _ _ _ sizes valid (by omega), if_neg (by omega)]
  split <;> simp_all <;> omega

/-- Observable boundary controls include an exact fit, a spill followed
by a shorter INPUT allocation, failed and double debits, invalid words,
mismatched prepayment, and a one-byte capacity shortfall. -/
theorem checked :
    spill 65495 [41, 40] = 48 ∧ spill 65495 [40, 41] = 48 ∧
    spill 65495 [40] = 0 ∧ spill 65536 [39] = 40 ∧
    preflight 65495 8 80 24 [41, 40] = true ∧
    preflight 65495 8 79 24 [41, 40] = false ∧
    preflight 65536 9 48 0 [39] = false ∧
    preflight 65536 0 79 0 [39, 39] = false ∧
    preflight 0 0 7 8 [] = false ∧
    install 17 0 100 (some 17) true = ⟨.invalid, 100, some 17⟩ ∧
    install 17 8193 100 (some 17) true = ⟨.invalid, 100, some 17⟩ ∧
    install 17 1 100 (some 18) true = ⟨.invalid, 100, some 18⟩ ∧
    install 17 1 7 (some 17) true = ⟨.short, 7, none⟩ ∧
    install 17 1 8 (some 17) false = ⟨.memory, 0, none⟩ ∧
    install 17 1 9 (some 17) true = ⟨.ready, 1, none⟩ ∧
    install 17 1 9 none true = ⟨.invalid, 9, none⟩ ∧
    install 17 8192 65536 (some 17) true = ⟨.ready, 0, none⟩ := by decide

end Kotodama.DirectBudget.Arguments.Install
