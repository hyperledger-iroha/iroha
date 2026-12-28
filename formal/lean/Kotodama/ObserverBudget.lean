import Std

/-!
# Public reads and execution summaries

This model starts after the SCALL debit and successful dispatch checks. The
input registry supplies the base and rate. The trigger uses a canonical TLV
with seven header bytes and a 32-byte digest. Assume successful encoding,
allocation and log restoration. For summaries the six lengths come from the
same invocation. A local refusal or unwind has no completed receipt here.

The reserve-only arm in Core preparation uses a positive remaining budget.
Its effective minimum can differ from the selected registry. This does not
establish successful execution, state rollback or settlement.
-/
namespace Kotodama.ObserverBudget

/-- SyscallQuote.reserve_available_syscall_gas_at_least before any host work. -/
def reserve (minimum available : Nat) : Option Nat :=
  if available < minimum then none else some available

theorem reserve_exact (minimum available q : Nat) :
    reserve minimum available = some q ↔ minimum ≤ available ∧ q = available := by
  unfold reserve
  split <;> simp_all <;> omega

/-- The Core arm for GET_PUBLIC_INPUT and 16 other calls always supplies one.
Only the strict interval below the registry minimum witnesses a discrepancy. -/
theorem early_reserve (minimum available : Nat) :
    (reserve 1 available = some available ∧ reserve minimum available = none) ↔
      0 < available ∧ available < minimum := by
  unfold reserve
  split <;> split <;> simp_all <;> omega

theorem floor_agreement (minimum : Nat) :
    (∀ g, reserve 1 g = reserve minimum g) ↔ minimum = 1 := by
  constructor
  · intro same
    have h := same 1
    have z := same 0
    simp [reserve] at h z
    omega
  · rintro rfl g
    rfl

def top : Nat := 18446744073709551615
def sat (n : Nat) := min n top

theorem sat_le (x : Nat) : sat x ≤ top := Nat.min_le_right ..

theorem plus_sat (a b : Nat) : sat (a + sat b) = sat (a + b) := by
  unfold sat
  omega

theorem sat_plus (a b : Nat) : sat (sat a + b) = sat (a + b) := by
  unfold sat
  omega

def registryCost (base rate bytes : Nat) := sat (base + sat (rate * bytes))
def triggerCost (payload : Nat) := registryCost 16 1 (7 + payload + 32)

theorem registry_formula (b r n : Nat) :
    registryCost b r n = min (b + r * n) top := plus_sat ..

theorem trigger_formula (n : Nat) (sized : n ≤ 4294967295) :
    triggerCost n = 55 + n := by
  unfold triggerCost
  rw [registry_formula, Nat.one_mul]
  unfold top
  omega

theorem registry_mono (b r n limit : Nat) (fits : n ≤ limit) :
    registryCost b r n ≤ registryCost b r limit := by
  rw [registry_formula, registry_formula]
  have h := Nat.mul_le_mul_left r fits
  omega

inductive Result where
  | noReserve
  | failed
  | reported
  | overQuote
  deriving DecidableEq, Repr

structure Row where
  status : Result
  reserved : Nat
  spent : Nat
  returned : Nat
  deriving DecidableEq, Repr

/-- The metered OutOfGas refusal consumes its reserve. A completed
    unmetered trap also consumes the quote. -/
def publicRead (available actual : Nat) (completed : Bool) : Row :=
  if available = 0 then ⟨.noReserve, 0, 0, 0⟩
  else if actual > available then ⟨.failed, available, available, 0⟩
  else if completed then ⟨.reported, available, actual, available - actual⟩
  else ⟨.failed, available, available, 0⟩

theorem public_report (g a : Nat) (ok : Bool) :
    (publicRead g a ok).status = .reported ↔
      0 < g ∧ a ≤ g ∧ ok = true := by
  unfold publicRead
  split <;> simp_all
  split <;> simp_all
  · omega
  · cases ok <;> simp_all <;> omega

theorem funding (g a : Nat) :
    (publicRead g a true).status = .reported ↔ max 1 a ≤ g := by
  simp only [public_report, and_true]
  omega

theorem public_preparation (g a : Nat) (ok : Bool) :
    (publicRead g a ok).status ≠ .noReserve ↔ reserve 1 g = some g := by
  rw [reserve_exact]
  unfold publicRead
  cases ok <;> by_cases empty : g = 0 <;> by_cases low : a > g <;>
    simp [empty, low] <;> omega

theorem public_conserved (g a : Nat) (ok : Bool) :
    let row := publicRead g a ok
    row.reserved = g ∧ row.spent + row.returned = g := by
  unfold publicRead
  cases ok <;> split <;> simp_all <;> split <;> simp_all <;> omega

theorem public_underfunded (g a : Nat) (h : g > 0) (under : g < a) (ok : Bool) :
    publicRead g a ok = ⟨.failed, g, g, 0⟩ := by
  simp [publicRead, Nat.ne_of_gt h, under]

theorem public_refund (g a : Nat) (h : max 1 a ≤ g) :
    publicRead g a true = ⟨.reported, g, a, g - a⟩ := by
  have low : g ≠ 0 := by omega
  have high : ¬a > g := by omega
  simp [publicRead, low, high]

theorem public_unmetered (g a : Nat) (h : 0 < g) :
    publicRead g a false = ⟨.failed, g, g, 0⟩ := by
  simp [publicRead, Nat.ne_of_gt h]

theorem zero_price : publicRead 1 (registryCost 0 0 39) true =
    ⟨.reported, 1, 0, 1⟩ := by decide

theorem saturated_price : publicRead (top - 1) (registryCost 0 top 39) true =
    ⟨.failed, top - 1, top - 1, 0⟩ := by decide

theorem no_descriptor_free_ceiling (cap : Nat) (strict : cap < top) :
    ∃ b r, b ≤ top ∧ r ≤ top ∧ cap < registryCost b r 39 := by
  exact ⟨top, 0, Nat.le_refl _, Nat.zero_le _, by simpa [registryCost, sat]⟩

structure History where
  pc : Nat
  delta : Nat
  trace : Nat
  memory : Nat
  registers : Nat
  steps : Nat
  deriving Repr

def events (h : History) :=
  sat (sat (sat (sat (sat (h.pc + h.delta) + h.trace) + h.memory) + h.registers) + h.steps)

def total (h : History) := h.pc + h.delta + h.trace + h.memory + h.registers + h.steps

def summaryCost (h : History) (size : Nat) := sat (sat (128 + sat (events h * 2)) + size)

theorem events_exact (h : History) : events h = sat (total h) := by
  unfold events total
  unfold sat
  omega

theorem summary_formula (h : History) (size : Nat) :
    summaryCost h size = min (128 + total h * 2 + size) top := by
  unfold summaryCost
  rw [events_exact]
  unfold sat
  omega

/-- With a 467-byte canonical encoding the fixed cost is 595. -/
theorem history_funding (h : History) (g : Nat) (strict : g < top) :
    summaryCost h 467 ≤ g ↔ 595 + 2 * total h ≤ g := by
  rw [summary_formula]
  omega

def settle (q a : Nat) : Row :=
  if a > q then ⟨.overQuote, q, q, 0⟩
  else ⟨.reported, q, a, q - a⟩

/-- This conclusion requires stable trace lengths and equal serialized lengths.
    It applies only once the quoted amount has been debited. -/
theorem summary_settles (before after : History) (width actual : Nat)
    (stable : total before = total after) (schema : width = actual) :
    settle (summaryCost before width) (summaryCost after actual) =
      ⟨.reported, summaryCost before width, summaryCost before width, 0⟩ := by
  have same : summaryCost before width = summaryCost after actual := by
    rw [summary_formula, summary_formula, stable, schema]
  simp [same, settle]

/-- Any extra event breaches an unsaturated 467-byte quote. -/
theorem missing_event (before after : History) (more : total after > total before)
    (finite : 595 + total before * 2 < top) :
    (settle (summaryCost before 467) (summaryCost after 467)).status = .overQuote := by
  rw [summary_formula, summary_formula]
  unfold settle
  split
  · rfl
  · omega

end Kotodama.ObserverBudget
