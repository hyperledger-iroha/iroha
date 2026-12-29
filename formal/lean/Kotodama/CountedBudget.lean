import Kotodama.LoopProgress

/-!
# Counted-loop entry, progress and execution budget

Refines the decoded scan in `koto/gas/counted.rs`. The preheader rows are
listed nearest first. The scanner takes at most 32 rows. Assume faithful
decoding of words, branches, literal integers, writes and callable positions,
a four-word test, an unconditional backedge and a complete enumeration
of direct transfers in scan order including duplicates. Absence of indirect
or unlisted side entry remains a separate obligation.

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

/-- At each word, the callable bit and every direct incoming source in scan
order, preserving duplicates. This includes the test, body and tail. -/
abbrev Edges := Nat → Bool × List Nat

/-- Accepted setup operands. A copy is ADDI with immediate zero.
A literal records the destination and the admitted nonnegative integer. -/
inductive SetupWord where
  | copy (dst src : Nat)
  | literal (dst value : Nat)
  | intAdd
  | intSub
  | other

/-- Necessary conditions projected from the reviewed Rust entry and join
scans. First find the nearest index write, barrier or intermediate join.
A zero literal on the index itself can be a join. -/
def rustInit (rows : List Before) : Bool :=
  match rows.find? (fun row => match row with
      | .other join => join
      | _ => true) with
  | some (.literal n) => n == 0
  | _ => false

def rustRecord (state : Bool × Option Nat) (pc : Nat) : Bool × Option Nat :=
  (true, if !state.1 then some pc else none)

def scanned (edges : Edges) (pc : Nat) : Bool × Option Nat :=
  (edges pc).2.foldl rustRecord ((edges pc).1, none)

def rustScan (w : Loop) (k : Nat) (pre : List Before) (edges : Edges) : Prop :=
  ¬ (w.tail ≥ w.size ∨ w.tail < w.head + 11) ∧
  (∀ i, w.head + 1 ≤ i → i ≤ w.tail → (scanned edges i).1 ≠ true) ∧
  ((2 ≤ k ∧ k ≤ 9) ∨ (16 ≤ k ∧ k ≤ 30)) ∧
  rustInit (pre.take 32) = true ∧
  ¬ (w.dst ≤ w.tail ∨ w.dst ≥ w.size) ∧
  (∀ row ∈ w.body, ∀ dest, row.branch = some dest → dest = w.dst) ∧
  (scanned edges w.head).2 = some w.tail

def rustCopy : Option Nat → Moves.Copy → Option Nat
  | none, _ => none
  | some reg, move =>
    if move.dst = reg then
      if move.src = 0 then none else some move.src
    else some reg

def rustIncrement (k : Nat) (copies : List Moves.Copy) (offset : Nat)
    (word : Nat → SetupWord) : Prop :=
  copies.foldl rustCopy (some k) = some 10 ∧
  word 0 = .intAdd ∧ offset ≥ 5 ∧
  word 5 = .copy 10 k ∧ word 4 = .literal 11 1 ∧
  word 3 = .copy 12 0 ∧ word 2 = .copy 13 0 ∧ word 1 = .copy 14 0

theorem initScan (rows : List Before) : rustInit rows = initialized rows := by
  induction rows with
  | nil => rfl
  | cons row rest ih =>
    cases row with
    | literal _ => rfl
    | barrier => rfl
    | other join => cases join <;> first | rfl | exact ih

theorem recordScan : rustRecord = record := by
  funext state pc
  cases state with
  | mk joinedBefore _ => cases joinedBefore <;> rfl

theorem clearTarget (edges : Edges) (pc : Nat) (clear : (scanned edges pc).1 ≠ true) :
    edges pc = (false, []) := by
  unfold scanned at clear
  rw [recordScan] at clear
  cases h : edges pc with
  | mk callable sources =>
    rw [h] at clear
    cases sources with
    | nil => cases callable <;> simp_all
    | cons source rest => simp [List.foldl_cons, record, joined] at clear

/-- The preheader lists every earlier word, nearest first. The four test
words and branch destinations come from the decoded loop. No assumption
about saved register choice, unique entry or common exit is needed. -/
theorem recognized (pre : List Before) (edges : Edges)
    (width : w.test.length = 4) (length : pre.length = w.head)
    (accepted : rustScan w k pre edges) :
    Entry w k (pre.take 32) (edges w.head).1 (edges w.head).2 ∧
    ∀ i, w.head < i → i ≤ w.tail → edges i = (false, []) := by
  obtain ⟨bounds, clear, saved, init, exit, branches, back⟩ := accepted
  unfold scanned at back
  rw [recordScan] at back
  refine ⟨⟨?_, ?_, ?_, ?_, back⟩, ?_⟩
  · simp only [valid, Bool.and_eq_true, decide_eq_true_eq, List.all_eq_true]
    refine ⟨by omega, ?_⟩
    intro row member
    cases h : row.branch with
    | none => exact Or.inl rfl
    | some d => exact Or.inr (congrArg some (branches row member d h))
  · unfold Moves.allowed
    omega
  · simp [List.length_take, length]
  · exact (initScan _).symm.trans init
  · intro i after before
    exact clearTarget _ _ (clear i (by omega) before)

/-- A successful decoded scan gives a zero initial counter and one backedge.
Any taken body break lands strictly beyond the backedge at the guard exit. -/
theorem scannedExit (pre : List Before) (edges : Edges)
    (width : w.test.length = 4) (length : pre.length = w.head)
    (accepted : rustScan w k pre edges) (old : Nat) :
    incoming (pre.take 32) old = 0 ∧ (edges w.head).1 = false ∧
    (edges w.head).2 = [w.tail] ∧
    ∀ pc dst b, Taken w pc dst b → w.tail < dst ∧ dst = w.dst := by
  have entry := (recognized pre edges width length accepted).1
  obtain ⟨_, start, cold, back⟩ := entryFacts (old := old) entry
  refine ⟨start, cold, back, ?_⟩
  intro pc dst b taken
  obtain ⟨_, _, beyond, _, same⟩ := selected entry.shape taken
  exact ⟨beyond, same⟩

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

theorem lostSource (cs : List Moves.Copy) : cs.foldl rustCopy none = none := by
  induction cs with
  | nil => rfl
  | cons _ _ ih => exact ih

/-- Once a backwards copy reads zero the value cannot be recovered. -/
theorem traceScan (cs : List Moves.Copy) (k : Nat) :
    cs.foldl rustCopy (some k) = source cs k := by
  induction cs generalizing k with
  | nil => rfl
  | cons c cs ih =>
    by_cases hit : c.dst = k
    · by_cases zero : c.src = 0 <;> simp [source, rustCopy, hit, zero, lostSource, ih]
    · simp [source, rustCopy, hit, ih]

def operand (r : Moves.Reg) : SetupWord → Option Moves.Reg
  | .copy d s => some (Moves.assign r ⟨d, s⟩)
  | .literal d n => some (if d = 0 then r else Moves.put r d n)
  | _ => none

/-- Word 0 is the arithmetic syscall. Each positive index counts backwards
from the syscall. Execute the five setup words in program order. -/
def setupAt (r : Moves.Reg) (word : Nat → SetupWord) : Option Moves.Reg := do
  let a ← operand r (word 5)
  let b ← operand a (word 4)
  let c ← operand b (word 3)
  let d ← operand c (word 2)
  operand d (word 1)

/-- From the decoded increment guard, derive the trapping setup and the
checked action. The final equality assumes a successful arithmetic reply. -/
theorem recognizedIncrement (r : Moves.Reg) (copies : List Moves.Copy) (offset : Nat)
    (word : Nat → SetupWord) (saved : Moves.allowed k)
    (accepted : rustIncrement k copies offset word) :
    5 ≤ offset ∧ word 0 = .intAdd ∧ setupAt r word = some (Moves.args r k) ∧
    check k false [.change copies] = true ∧
    Moves.eval (Moves.reply r k) copies k = (r k).succ := by
  obtain ⟨found, op, bound, lhs, rhs, a, b, mode⟩ := accepted
  rw [traceScan] at found
  have tracks := (followsReply copies k).mp found
  have nz := (Moves.distinct saved).1
  refine ⟨bound, op, ?_, ?_, delayed r copies nz tracks⟩
  · simp [setupAt, lhs, rhs, a, b, mode, operand, Moves.args, Moves.assign, nz]
  · simp [check, tracks]

/-- Different iterations may carry different scratch values and bodies. -/
def transition (k n : Nat) : Advance :=
  fun i j => ∃ r : Moves.Reg, ∃ body, r k = i ∧ Moves.guardRegs r k n 10 ≠ 0 ∧
    check k false body = true ∧ run k (Moves.guardRegs r k n) body k = j

/-- Translate the ordinary operations on either side of the increment
without changing their order or the value of the advance flag. -/
theorem ordinarySegment (ops : List Moves.Op) (rest : List Action) (r : Moves.Reg)
    (done : Bool) (safe : Moves.preserves k ops = true) :
    check k done (ops.map Action.ordinary ++ rest) = check k done rest ∧
    run k r (ops.map Action.ordinary ++ rest) = run k (Moves.applyOps r ops) rest := by
  induction ops generalizing r with
  | nil => simp [Moves.applyOps]
  | cons op ops ih =>
    have step : Moves.preserves k [op] = true ∧ Moves.preserves k ops = true := by
      cases op <;> simp_all only [Moves.preserves, Bool.and_eq_true, and_self]
    have next := ih (Moves.applyOps r [op]) step.2
    have same : Moves.applyOps (Moves.applyOps r [op]) ops = Moves.applyOps r (op :: ops) := by
      cases op <;> rfl
    simpa only [List.map_cons, List.cons_append, check, run, step.1, Bool.true_and, same] using next

/-- A completed guard, decoded setup and copy walk give a transition of
the counted budget model. Ordinary operations may differ on every visit.
Execution of the arithmetic call is assumed successful here. -/
theorem recognizedTransition {i j n offset : Nat} {word : Nat → SetupWord}
    {pre post : List Moves.Op} {copies : List Moves.Copy} (saved : Moves.allowed k)
    (before : Moves.preserves k pre = true) (after : Moves.preserves k post = true)
    (accepted : rustIncrement k copies offset word)
    (taken : Moves.step k n pre copies post i j) :
    transition k n i j := by
  obtain ⟨r, counter, guard, result⟩ := taken
  let start := Moves.guardRegs r k n
  let args := Moves.applyOps start pre
  let reply := Moves.eval (Moves.reply args k) copies
  let tail := post.map Action.ordinary
  let body := pre.map Action.ordinary ++ .change copies :: tail
  have first := ordinarySegment pre (.change copies :: tail) start false before
  have last := ordinarySegment post [] reply true after
  simp only [List.append_nil] at last
  have pass := (recognizedIncrement args copies offset word saved accepted).2.2.2.1
  refine ⟨r, body, counter, guard, ?_, ?_⟩
  · rw [first.1]
    simp only [check, tail, last.1]
    simpa only [check] using pass
  · rw [first.2, run, last.2, run]
    exact result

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

/-- With successful local steps, a checked quote and a closed price graph,
a decoded scan has an exiting visit. At full funding the continuation pays
its own spend exactly once and determines the final success or trap. -/
theorem scannedProgress {code : Code} {own total : Price} (pre : List Before) (edges : Edges)
    (width : w.test.length = 4) (length : pre.length = w.head)
    (accepted : rustScan w k pre edges) (old : Nat)
    (ready : Ready w choice (transition k w.count))
    (quote : w.shape.checked w.count = some (own w.head))
    (closed : Closed code own total) (edge : code w.head = .next w.dst)
    (range : total w.head ≤ Kotodama.NativeGas.ceiling) :
    ∃ last kind t,
      Visit w choice (transition k w.count) (incoming (pre.take 32) old) last (.out w.dst kind) t ∧
      ∀ suffix, Trace code own w.dst suffix →
        Funded (.seq t suffix) (total w.head) ∧
        replay (total w.head) (.seq t suffix) (total w.head) =
          ⟨total w.head - (measure t).spend - (measure suffix).spend,
           if (measure suffix).ok then .success else .trap⟩ := by
  have entry := (recognized pre edges width length accepted).1
  obtain ⟨last, kind, t, visit⟩ := exits (old := old) entry ready
  refine ⟨last, kind, t, visit, ?_⟩
  rw [startsZero _ old entry.init] at visit
  intro suffix trace
  exact paysOnce entry.shape (unit entry.index) quote closed edge visit trace range

end Kotodama.CountedBudget
