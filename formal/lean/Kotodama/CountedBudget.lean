import Kotodama.LoopProgress

/-!
# Counted-loop entry, progress and execution budget

Refines the decoded scan in `koto/gas/counted.rs`. The preheader rows are
the last at most 32 words, nearest first. Origins list every direct transfer
to the header in scan order, counting duplicates. Assume faithful decoding
of words, targets, literal integers and callable positions, no side entry
into the body, and the validated unconditional backedge at the tail.

Successful iterations preserve the represented integer and its immutable
storage outside the checked addition. Publication writes r10, a queued
transfer preserves registers, and numeric calls may write r10 and r11.
A change packages the exact trapping INT_ADD setup and the following
zero-immediate copies through the sole index write. A failed word stops
its slice. Prices must cover the measured plans, including reservations.
A separate continuation is charged only for an actual exit.
-/
namespace Kotodama.CountedBudget
open Kotodama.LoopBudget Kotodama.LoopProgress Kotodama.FlowBudget

/-- The literal itself can be a join. A join between it and the head could
bypass the write. A barrier includes an unrecognized write to the index. -/
inductive Before where
  | literal (value : Nat)
  | other (join : Bool)
  | barrier

def initialized : List Before → Bool
  | .literal v :: _ => v == 0
  | .other false :: rest => initialized rest
  | _ => false

def incoming : List Before → Nat → Nat
  | .literal v :: _, _ => v
  | .other false :: rest, old => incoming rest old
  | _, old => old

theorem startsZero (rows : List Before) (old : Nat) (ok : initialized rows = true) :
    incoming rows old = 0 := by
  induction rows with
  | nil => simp [initialized] at ok
  | cons first rest ih =>
    cases first with
    | literal v => simpa [initialized, incoming] using ok
    | barrier => simp [initialized] at ok
    | other join =>
      cases join with
      | true => simp [initialized] at ok
      | false => exact ih ok

/-- The first direct jump to a non-callable target records its source.
A second jump erases that source and leaves the join bit set. -/
def record (state : Bool × Option Nat) (pc : Nat) : Bool × Option Nat :=
  (true, if state.1 then none else some pc)

def unique (callable : Bool) (origins : List Nat) : Option Nat :=
  (origins.foldl record (callable, none)).2

theorem joined (origins : List Nat) (old : Option Nat) :
    origins.foldl record (true, old) = (true, if origins.isEmpty then old else none) := by
  induction origins generalizing old with
  | nil => rfl
  | cons pc rest ih =>
    rw [List.foldl_cons]
    simpa [record] using ih none

theorem singleBack (callable : Bool) (origins : List Nat) (pc : Nat) :
    unique callable origins = some pc ↔ callable = false ∧ origins = [pc] := by
  unfold unique
  cases origins with
  | nil => simp
  | cons a rest =>
    rw [List.foldl_cons]
    cases callable <;> cases rest <;> simp [record, joined, List.foldl_cons]

/-- Entry checks on the scan results for this particular loop. -/
structure Entry (w : Loop) (k : Nat) (rows : List Before) (callable : Bool)
    (origins : List Nat) : Prop where
  shape : valid w = true
  index : Moves.allowed k
  window : rows.length = min 32 w.head
  init : initialized rows = true
  back : unique callable origins = some w.tail

variable {w : Loop} {k old j price dst pc : Nat} {rows : List Before}
variable {callable : Bool} {origins : List Nat}

theorem entryFacts (entry : Entry w k rows callable origins) :
    rows.length ≤ 32 ∧ incoming rows old = 0 ∧ callable = false ∧ origins = [w.tail] := by
  rw [entry.window]
  exact ⟨Nat.min_le_left _ _, startsZero _ _ entry.init, (singleBack _ _ _).mp entry.back⟩

/-- The reverse walk returns the register at the arithmetic reply. It
cannot follow a value through r0, even if a prior copy writes r0. -/
def source : List Moves.Copy → Nat → Option Nat
  | [], k => some k
  | c :: cs, k =>
    if c.dst = k then
      if c.src = 0 then none else source cs c.src
    else source cs k

theorem traced (r : Moves.Reg) (cs : List Moves.Copy) (k a : Nat) (nz : k ≠ 0)
    (found : source cs k = some a) : Moves.eval r cs k = r a := by
  induction cs generalizing k with
  | nil => simp [source] at found; simp [Moves.eval, found]
  | cons c cs ih =>
    by_cases hit : c.dst = k
    · by_cases zero : c.src = 0
      · simp [source, hit, zero] at found
      · simp [source, hit, zero] at found
        simpa [Moves.eval, Moves.assign, hit, nz, zero, Moves.put] using ih c.src zero found
    · simp [source, hit] at found
      by_cases zero : c.dst = 0
      · simpa [Moves.eval, Moves.assign, zero] using ih k nz found
      · simpa [Moves.eval, Moves.assign, zero, Moves.put, Ne.symm hit] using ih k nz found

theorem followsReply (cs : List Moves.Copy) (k : Nat) :
    source cs k = some 10 ↔ Moves.tracks cs k = true := by
  induction cs generalizing k with
  | nil => simp [source, Moves.tracks]
  | cons c cs ih =>
    by_cases hit : c.dst = k
    · by_cases zero : c.src = 0 <;> simp [source, Moves.tracks, hit, zero, ih]
    · simp [source, Moves.tracks, hit, ih]

theorem delayed (r : Moves.Reg) (cs : List Moves.Copy) (nz : k ≠ 0)
    (found : Moves.tracks cs k = true) :
    Moves.eval (Moves.reply r k) cs k = r k + 1 := by
  rw [traced _ _ _ _ nz ((followsReply _ _).mpr found), Moves.actual]

/-- A completed body path. Ordinary operations can include non-taken
branches. Taken breaks are handled by `Visit.leave` before the backedge. -/
inductive Action where
  | ordinary (op : Moves.Op)
  | change (copies : List Moves.Copy)
  | forbidden

def check (k : Nat) : Bool → List Action → Bool
  | advanced, [] => advanced
  | advanced, .ordinary op :: rest => Moves.preserves k [op] && check k advanced rest
  | advanced, .change cs :: rest => !advanced && Moves.tracks cs k && check k true rest
  | _, .forbidden :: _ => false

def run (k : Nat) : Moves.Reg → List Action → Moves.Reg
  | r, [] => r
  | r, .ordinary op :: rest => run k (Moves.applyOps r [op]) rest
  | r, .change cs :: rest => run k (Moves.eval (Moves.reply r k) cs) rest
  | r, .forbidden :: _ => r

theorem fold (saved : Moves.allowed k) (body : List Action) (r : Moves.Reg) (done : Bool)
    (admitted : check k done body = true) :
    run k r body k = r k + (if done then 0 else 1) := by
  induction body generalizing r done with
  | nil => simp [check] at admitted; simp [run, admitted]
  | cons a rest ih =>
    cases a with
    | forbidden => simp [check] at admitted
    | ordinary op =>
      simp only [check, Bool.and_eq_true] at admitted
      rw [run, ih _ _ admitted.2, Moves.saved _ saved _ _ admitted.1]
    | change cs =>
      simp [check] at admitted
      rw [run, ih _ _ admitted.2, delayed _ _ (Moves.distinct saved).1 admitted.1.2]
      simp [admitted.1.1]

/-- Different iterations may carry different scratch values and bodies. -/
def transition (k n : Nat) : Advance :=
  fun i j => ∃ r : Moves.Reg, ∃ body, r k = i ∧ Moves.guardRegs r k n 10 ≠ 0 ∧
    check k false body = true ∧ run k (Moves.guardRegs r k n) body k = j

theorem advances {i n : Nat} (saved : Moves.allowed k) (taken : transition k n i j) :
    i < n ∧ j = i + 1 := by
  obtain ⟨r, body, rfl, guard, passed, rfl⟩ := taken
  have actual := Moves.tested k n saved r
  rw [fold saved _ _ _ passed, actual.1]
  exact ⟨actual.2.mp guard, rfl⟩

theorem unit {n : Nat} (saved : Moves.allowed k) : UnitStep n (transition k n) := by
  intro i j _ taken
  exact (advances saved taken).2

theorem finite {n : Nat} (saved : Moves.allowed k) (f : Nat → Nat)
    (all : ∀ i, transition k n (f i) (f (i + 1))) : False := by
  apply no_infinite_backs (unit saved) f
  intro i
  exact ⟨(advances saved (all i)).1, all i⟩

variable {choice : Choice} {stop : Stop} {t u : Plan}

theorem prefixCost (entry : Entry w k rows callable origins)
    (quote : w.shape.checked w.count = some price)
    (visit : Visit w choice (transition k w.count) (incoming rows old) j stop t) :
    FlowBudget.Fits (measure t) price ∧ j ≤ w.count ∧ (stop.budget = .exit → j = w.count) := by
  rw [startsZero rows old entry.init] at visit
  have step := unit (n := w.count) entry.index
  have view := project visit
  exact ⟨view.prefixFits step (Nat.le_refl _) quote, (view.heads step (Nat.zero_le _)).2⟩

/-- A genuine taken break reaches the guard exit before count exhaustion.
Charge its own prefix and a separately bounded continuation exactly once. -/
theorem earlyExit {cost : Nat} (entry : Entry w k rows callable origins)
    (quote : w.shape.checked w.count = some price)
    (visit : Visit w choice (transition k w.count) (incoming rows old) j (.out dst (some pc)) t)
    (exitFits : FlowBudget.Fits (measure u) cost) :
    dst = w.dst ∧ j < w.count ∧ FlowBudget.Fits (measure (.seq t u)) (price + cost) := by
  have paid := (prefixCost entry quote visit).1
  rw [startsZero rows old entry.init] at visit
  have facts := terminal entry.shape (unit entry.index) visit (Nat.zero_le _) rfl
  exact ⟨facts.1, (facts.2.2.2 pc rfl).2.2.1, compose paid exitFits⟩

/-- Conditional progress still needs successful guards and a successful
break or complete body at each smaller index. -/
theorem exits (entry : Entry w k rows callable origins)
    (ready : Ready w choice (transition k w.count)) :
    ∃ last kind plan, Visit w choice (transition k w.count) (incoming rows old) last
      (.out w.dst kind) plan := by
  rw [startsZero rows old entry.init]
  exact progress entry.shape (unit entry.index) ready (Nat.zero_le _)

end Kotodama.CountedBudget
