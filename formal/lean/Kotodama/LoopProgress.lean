import Kotodama.LoopBudget

/-!
# Progress and common exits for counted loops

Models `koto/gas/counted.rs` after instruction and literal admission. Assume
a unique entry at index zero, no side entries, one unconditional backedge
to the guard, and no body transfers except branches to the guard's exit.
PCs are word indices. Price slices must cover the actual charged words.
A returned-only slice covers debits and gives no peak reservation bound.

`Moves` works on immutable mathematical integer values. It assumes the exact
guard and trapping INT_ADD setup, preservation of saved operands by numeric
calls, and an uninterrupted suffix of ADDI copies with immediate zero.
A taken break may precede or follow the index write. Only a successful
backedge must advance the index. A failed numeric call ends its slice.
-/
namespace Kotodama.LoopProgress
open Kotodama.LoopBudget Kotodama.FlowBudget Kotodama.NativeGas

namespace Moves

abbrev Reg := Nat → Nat

def put (r : Reg) (d v : Nat) : Reg := fun k => if k = d then v else r k

/-- Preserve the comparison and the represented counter. This is the
successful projection of ADDI r10, index, 0 followed by LDLIT r11 and INT_LT. -/
def guardRegs (r : Reg) (index count : Nat) : Reg :=
  let a := put r 10 (r index)
  let b := put a 11 count
  put b 10 (if b 10 < b 11 then 1 else 0)

/-- Exact scratch setup for a checked increment. Register zero reads zero.
A successful arithmetic callback publishes a fresh integer and status zero. -/
def args (r : Reg) (k : Nat) : Reg :=
  let a := put r 10 (r k)
  let b := put a 11 1
  put (put (put b 12 0) 13 0) 14 0

theorem trapping (r : Reg) (k : Nat) :
    args r k 10 = r k ∧ args r k 11 = 1 ∧
    args r k 12 = 0 ∧ args r k 13 = 0 ∧ args r k 14 = 0 := by
  simp [args, put]

structure Copy where
  dst : Nat
  src : Nat

def allowed (k : Nat) := (2 ≤ k ∧ k ≤ 9) ∨ (16 ≤ k ∧ k ≤ 30)

theorem distinct {k : Nat} (valid : allowed k) :
    k ≠ 0 ∧ k ≠ 10 ∧ k ≠ 11 ∧ k ≠ 12 ∧ k ≠ 13 ∧ k ≠ 14 ∧ k ≠ 15 := by
  unfold allowed at valid
  omega

def assign (r : Reg) (c : Copy) : Reg :=
  if c.dst = 0 then r else put r c.dst (if c.src = 0 then 0 else r c.src)

/-- Copies run in program order. The recognizer lists them in reverse order,
starting at the sole index write and walking back to the INT_ADD reply. -/
def eval (r : Reg) : List Copy → Reg
  | [] => r
  | c :: cs => assign (eval r cs) c

/-- The list ends at a validated INT_ADD. No other instruction can be
crossed by the reverse walk. Reads of r0 cannot carry the result. -/
def tracks : List Copy → Nat → Bool
  | [], k => k == 10
  | c :: cs, k =>
    if c.dst = k then c.src != 0 && tracks cs c.src else tracks cs k

theorem provenance (r : Reg) (cs : List Copy) (k : Nat)
    (valid : k ≠ 0) (pass : tracks cs k = true) : eval r cs k = r 10 := by
  induction cs generalizing k with
  | nil =>
    simp [tracks] at pass
    simp [eval, pass]
  | cons c cs ih =>
    by_cases same : c.dst = k
    · simp [tracks, same] at pass
      simpa [eval, assign, same, valid, put, pass.1] using ih _ pass.1 pass.2
    · have skip : tracks cs k = true := by simpa [tracks, same] using pass
      by_cases zero : c.dst = 0
      · simpa [eval, assign, zero] using ih k valid skip
      · simpa [eval, assign, put, zero, Ne.symm same] using ih k valid skip

/-- Prior successful body instructions. Their computed values are arbitrary.
Taking the exit, faults and failed comparisons are not successful backedges. -/
inductive Op where
  | write (dst value : Nat)
  | numeric (result status : Nat)
  | fallthrough

def preserves (k : Nat) : List Op → Bool
  | [] => true
  | .write d _ :: xs => d != k && preserves k xs
  | .numeric .. :: xs | .fallthrough :: xs => preserves k xs

def applyOps : Reg → List Op → Reg
  | r, [] => r
  | r, .write d v :: xs => applyOps (put r d v) xs
  | r, .numeric a b :: xs => applyOps (put (put r 10 a) 11 b) xs
  | r, .fallthrough :: xs => applyOps r xs

theorem saved (k : Nat) (valid : allowed k) (r : Reg) (ops : List Op)
    (pass : preserves k ops = true) : applyOps r ops k = r k := by
  obtain ⟨_, a, b, _⟩ := distinct valid
  induction ops generalizing r with
  | nil => rfl
  | cons op ops ih =>
    cases op with
    | write d v =>
      simp [preserves] at pass
      rw [applyOps, ih _ pass.2]
      simp [put, Ne.symm pass.1]
    | numeric x y =>
      rw [applyOps, ih _ pass]
      simp [put, a, b]
    | fallthrough => exact ih _ pass

theorem tested (k n : Nat) (valid : allowed k) (r : Reg) :
    guardRegs r k n k = r k ∧ (guardRegs r k n 10 ≠ 0 ↔ r k < n) := by
  obtain ⟨_, a, b, _⟩ := distinct valid
  simp [guardRegs, put, a, b]

def reply (r : Reg) (k : Nat) : Reg :=
  let a := args r k
  put (put a 10 (a 10 + a 11)) 11 0

theorem actual (k : Nat) (r : Reg) : reply r k 10 = r k + 1 := by
  simp [reply, args, put]

/-- Successful projection of one full iteration. The counter register is
preserved outside the checked increment and its copy sequence. -/
def step (k n : Nat) (pre : List Op) (copies : List Copy) (post : List Op) : Advance :=
  fun i j => ∃ r : Reg, r k = i ∧ guardRegs r k n 10 ≠ 0 ∧
    applyOps (eval (reply (applyOps (guardRegs r k n) pre) k) copies) post k = j

theorem progress {k n : Nat} {pre post : List Op} {cs : List Copy}
    (valid : allowed k) (preProof : preserves k pre = true)
    (flow : tracks cs k = true) (postProof : preserves k post = true) :
    UnitStep n (step k n pre cs post) := by
  rintro i j _ ⟨r, rfl, _, rfl⟩
  rw [saved _ valid _ _ postProof, provenance _ _ _ (distinct valid).1 flow,
    actual, saved _ valid _ _ preProof, (tested k n valid r).1]

theorem finite {k n : Nat} {pre post : List Op} {cs : List Copy}
    (valid : allowed k) (preProof : preserves k pre = true)
    (flow : tracks cs k = true) (postProof : preserves k post = true)
    (f : Nat → Nat) (all : ∀ i, step k n pre cs post (f i) (f (i + 1))) : False := by
  apply no_infinite_backs (progress valid preProof flow postProof) f
  intro i
  refine ⟨?_, all i⟩
  obtain ⟨r, eq, take, _⟩ := all i
  rw [← eq]
  exact (tested k n valid r).2.mp take

/-- Computed scratch values and copy lists may vary between iterations.
Every completed backedge must supply its own preservation evidence. -/
def checkedStep (k n : Nat) : Advance := fun i j =>
  ∃ pre copies post, preserves k pre = true ∧ tracks copies k = true ∧
    preserves k post = true ∧ step k n pre copies post i j

theorem checkedUnit {k n : Nat} (valid : allowed k) : UnitStep n (checkedStep k n) := by
  rintro i j lt ⟨pre, copies, post, before, flow, after, taken⟩
  exact progress valid before flow after i j lt taken

end Moves

/-- The test includes its BEQ. The body excludes the backedge. A branch
records the decoded target regardless of the dynamic condition. -/
structure Word where
  price : Nat
  branch : Option Nat
  deriving DecidableEq

structure Loop where
  size : Nat
  head : Nat
  dst : Nat
  count : Nat
  test : List Nat
  body : List Word
  back : Nat

def Loop.first (w : Loop) := w.head + 4
def Loop.tail (w : Loop) := w.first + w.body.length
def Loop.shape (w : Loop) : LoopBudget.Shape :=
  ⟨w.test, w.body.map Word.price ++ [w.back]⟩

/-- A decoded branch within the body must use the very same destination
as the terminating guard. Link, join, initialization, increment and
backedge checks are separate obligations on the decoded input. -/
def valid (w : Loop) : Bool :=
  decide (w.test.length = 4 ∧ w.head + 11 ≤ w.tail ∧ w.tail < w.dst ∧ w.dst < w.size) &&
  w.body.all (fun word => decide (word.branch = none ∨ word.branch = some w.dst))

/-- The actual first taken body branch, or none when all fall through.
A successful guard exit does not consult this relation. -/
abbrev Choice := Nat → Option Nat → Prop

/-- End the charged body prefix with a successful, taken branch. The rest
can be empty but the terminal backedge is always absent. -/
structure Taken (w : Loop) (pc dst : Nat) (b : Plan) : Prop where
  split : ∃ before price after, w.body = before ++ ⟨price, some dst⟩ :: after ∧
    pc = w.first + before.length ∧
    Slice (before.map Word.price ++ [price]) .exit b

variable {w : Loop} {i k j pc dst cap : Nat} {b g t u : Plan}
variable {choice : Choice} {adv : Advance}

theorem selected (ok : valid w = true) (taken : Taken w pc dst b) :
    w.first ≤ pc ∧ pc < w.tail ∧ w.tail < dst ∧ dst < w.size ∧ dst = w.dst := by
  obtain ⟨before, q, after, eq, atPc, _⟩ := taken.split
  simp only [valid, Bool.and_eq_true, decide_eq_true_eq, List.all_eq_true] at ok
  have m : (⟨q, some dst⟩ : Word) ∈ w.body := by rw [eq]; simp
  have same : dst = w.dst := by simpa using ok.2 _ m
  have h : pc < w.tail := by
    simp only [Loop.tail, eq, List.length_append, List.length_cons, atPc]
    omega
  subst dst
  exact ⟨by omega, h, ok.1.2.2.1, ok.1.2.2.2, rfl⟩

theorem priceLeft (taken : Taken w pc dst b) :
    (measure b).ok = true ∧ (measure b).reserve + w.back ≤ w.shape.body.sum := by
  obtain ⟨before, q, after, eq, _, paid⟩ := taken.split
  refine ⟨paid.outcome, ?_⟩
  have h := paid.covered.2
  simp only [Loop.shape, eq, List.map_append, List.map_cons, List.sum_append, List.sum_cons,
    List.sum_nil] at h ⊢
  omega

/-- Embed the measured prefix into LoopBudget's cut judgment
for its budget only. This never licenses jumping from an arbitrary cut. -/
theorem clipSlice {ps : List Nat} {e : End} (run : Slice ps e b) (suffix : List Nat) :
    Slice (ps ++ suffix) (if e = .exit then .cut else e) b := by
  induction run with
  | done => exact .pause
  | pause => exact .pause
  | partialWord h ok => exact .partialWord h ok
  | fault h bad => exact .fault h bad
  | step h ok _ ih => exact .step h ok ih

theorem asCut (taken : Taken w pc dst b) : Slice w.shape.body .cut b := by
  obtain ⟨before, q, after, eq, _, paid⟩ := taken.split
  have clipped := clipSlice paid (after.map Word.price ++ [w.back])
  simpa [Loop.shape, eq, List.append_assoc] using clipped

/-- The optional index distinguishes a body branch from the guard. -/
inductive Stop where
  | stopped (e : End)
  | out (dst : Nat) (branch : Option Nat)

def Stop.budget : Stop → End
  | .stopped e => e
  | .out _ none => .exit
  | .out _ (some _) => .cut

/-- The terminal index j is the last head reached. It does not mean
the value in a register after a partial body. The branch can follow
other writes. Only a completed backedge advances to another head. -/
inductive Visit (w : Loop) (choice : Choice) (adv : Advance) :
    Nat → Nat → Stop → Plan → Prop where
  | testStop {i : Nat} {e : End} {g : Plan} (test : Slice w.test e g) (halt : e ≠ .exit) :
      Visit w choice adv i i (.stopped e) g
  | exhausted {i : Nat} {g : Plan} (ge : w.count ≤ i) (test : Slice w.test .exit g) :
      Visit w choice adv i i (.out w.dst none) g
  | bodyStop {i : Nat} {e : End} {g b : Plan} (lt : i < w.count) (test : Slice w.test .exit g)
      (body : Slice w.shape.body e b) (halt : e ≠ .exit) :
      Visit w choice adv i i (.stopped e) (.seq g b)
  | leave {i : Nat} {g b : Plan} {pc dst : Nat} (lt : i < w.count) (test : Slice w.test .exit g)
      (which : choice i (some pc)) (take : Taken w pc dst b) :
      Visit w choice adv i i (.out dst (some pc)) (.seq g b)
  | back {i k j : Nat} {g b : Plan} {e : Stop} {u : Plan}
      (lt : i < w.count) (test : Slice w.test .exit g)
      (which : choice i none) (body : Slice w.shape.body .exit b)
      (step : adv i k) (tail : Visit w choice adv k j e u) :
      Visit w choice adv i j e (.seq (.seq g b) u)

variable {endAt : Stop} {kind : Option Nat}

theorem project (run : Visit w choice adv i j endAt t) :
    Run w.shape w.count adv i j endAt.budget t := by
  induction run with
  | testStop test halt => exact .testing test halt
  | exhausted ge test => exact .leave ge test
  | bodyStop lt test body halt => exact .interrupted lt test body halt
  | leave lt test which take => exact .interrupted lt test (asCut take) (by simp [Stop.budget])
  | back lt test _ body step _ ih => exact .back lt test body step ih

/-- Any locally justified prefix fits the complete loop quote. -/
theorem prefixes (step : UnitStep w.count adv) (quote : w.shape.checked w.count = some cap)
    (run : Visit w choice adv i j endAt t) (atHead : i ≤ w.count) :
    FlowBudget.Fits (measure t) cap ∧ i ≤ j ∧ j ≤ w.count ∧ (measure t).ok = endAt.budget.ok := by
  have h := project run
  have bounds := h.heads step atHead
  exact ⟨h.prefixFits step (Nat.le_refl _) quote, bounds.1, bounds.2.1, h.outcome⟩

/-- Discharge the unit-step premise with the reverse register walk. -/
theorem copyPrefixes (allowed : Moves.allowed k)
    (quote : w.shape.checked w.count = some cap)
    (run : Visit w choice (Moves.checkedStep k w.count) 0 j endAt t) :
    FlowBudget.Fits (measure t) cap ∧ j ≤ w.count ∧ (measure t).ok = endAt.budget.ok := by
  have h := prefixes (Moves.checkedUnit allowed) quote run (Nat.zero_le _)
  exact ⟨h.1, h.2.2⟩

/-- On a break reserve neither the backedge nor any later iteration or
final test. This strengthens a plain bound by the static loop price. -/
theorem saved (step : UnitStep w.count adv)
    (run : Visit w choice adv i j endAt t) (hit : endAt = .out dst (some pc)) :
    (measure t).reserve + w.back + w.shape.price (w.count - (j + 1)) ≤
      w.shape.price (w.count - i) := by
  induction run with
  | testStop | exhausted | bodyStop => cases hit
  | @leave i g b pc dst lt test which take =>
    rw [show w.count - i = w.count - (i + 1) + 1 by omega, LoopBudget.Shape.unroll]
    have testPrice := test.covered.2
    have bodyPrice := (priceLeft take).2
    change _ ≤ w.test.sum + w.shape.body.sum + _
    change (thenDo (measure g) (measure b)).reserve + _ + _ ≤ _
    have h : (measure g).ok = true := test.outcome
    have consistentTest := consistent g
    simp only [thenDo, h, if_true]
    omega
  | @back i k j g b e u lt test _ body advanced tail ih =>
    rw [(rank step lt advanced).2.1, LoopBudget.Shape.unroll]
    have left : FlowBudget.Fits (measure (.seq g b)) w.shape.iter := compose test.covered body.covered
    have good : (measure (.seq g b)).ok = true := Eq.trans (seqOK test.outcome _) body.outcome
    have rest := ih hit
    change (thenDo (measure (.seq g b)) (measure u)).reserve + _ + _ ≤ _
    simp only [thenDo, good, if_true]
    unfold FlowBudget.Fits at left
    omega

theorem terminal (ok : valid w = true) (step : UnitStep w.count adv)
    (run : Visit w choice adv i j endAt t) (atHead : i ≤ w.count) (done : endAt = .out dst kind) :
    dst = w.dst ∧ (measure t).ok = true ∧
    (kind = none → j = w.count) ∧
    (∀ pc, kind = some pc → w.first ≤ pc ∧ pc < w.tail ∧ j < w.count ∧ choice j (some pc)) := by
  induction run with
  | testStop | bodyStop => contradiction
  | exhausted ge test =>
    cases done
    exact ⟨rfl, test.outcome, fun _ => Nat.le_antisymm atHead ge, by simp⟩
  | leave lt test which take =>
    cases done
    have h := selected ok take
    exact ⟨h.2.2.2.2, Eq.trans (seqOK test.outcome _) (priceLeft take).1, by simp,
      fun _ eq => by cases eq; exact ⟨h.1, h.2.1, lt, which⟩⟩
  | back lt test _ body advanced _ ih =>
    have h := ih (rank step lt advanced).1 done
    exact ⟨h.1, Eq.trans (seqOK (Eq.trans (seqOK test.outcome _) body.outcome) _) h.2.1, h.2.2⟩

theorem noInfinite (step : UnitStep w.count adv) (f : Nat → Nat)
    (backs : ∀ k, f k < w.count ∧ adv (f k) (f (k + 1))) : False :=
  no_infinite_backs step f backs

/-- Conditional progress in the decoded model. Each reached head needs a
successful test and, below the cap, either a successful break or a complete
iteration. This is an existence statement under these local hypotheses. -/
def Ready (w : Loop) (choice : Choice) (adv : Advance) : Prop :=
  (∀ i, i ≤ w.count → ∃ g, Slice w.test .exit g) ∧
  (∀ i, i < w.count →
     (∃ pc dst b, choice i (some pc) ∧ Taken w pc dst b) ∨
     (∃ k b, choice i none ∧ Slice w.shape.body .exit b ∧ adv i k))

theorem progress (ok : valid w = true) (step : UnitStep w.count adv)
    (ready : Ready w choice adv) (atHead : i ≤ w.count) :
    ∃ j kind t, Visit w choice adv i j (.out w.dst kind) t := by
  generalize eq : w.count - i = fuel
  induction fuel generalizing i with
  | zero =>
    obtain ⟨g, test⟩ := ready.1 i atHead
    exact ⟨i, none, g, .exhausted (by omega) test⟩
  | succ fuel ih =>
    have lt : i < w.count := by omega
    obtain ⟨g, test⟩ := ready.1 i atHead
    rcases ready.2 i lt with ⟨pc, dst, b, which, take⟩ | ⟨k, b, which, body, advances⟩
    · have same := (selected ok take).2.2.2.2
      subst dst
      exact ⟨i, some pc, _, .leave lt test which take⟩
    · have h := rank step lt advances
      obtain ⟨j, kind, t, tail⟩ := ih h.1 (by omega)
      exact ⟨j, kind, _, .back lt test which body advances tail⟩

variable {code : Code} {own total : Price}

/-- Both successful exits use the single Continue edge in the price graph.
The exit may follow other blocks that are not part of this visit. -/
theorem continued (ok : valid w = true) (step : UnitStep w.count adv)
    (quote : w.shape.checked w.count = some (own w.head))
    (closed : Closed code own total) (edge : code w.head = .next w.dst)
    (run : Visit w choice adv 0 j (.out dst kind) t) (suffix : Trace code own dst u) :
    dst = w.dst ∧ Trace code own w.head (.seq (pack t) u) ∧
    total w.head = w.shape.price w.count + total w.dst ∧
    FlowBudget.Fits (measure (.seq t u)) (total w.head) := by
  have good := terminal ok step run (Nat.zero_le _) rfl
  have localFit := (project run).prefixFits step (Nat.le_refl _) quote
  have actual : code w.head = .next dst := by rw [good.1, edge]
  have tr : Trace code own w.head (.seq (pack t) u) :=
    .step localFit good.2.1 (.inl actual) suffix
  refine ⟨good.1, tr, ?_, path (m := .seq (pack t) u) closed tr⟩
  rw [closed w.head, edge, rest, (LoopBudget.Shape.admitted quote).1]

theorem paysOnce (ok : valid w = true) (step : UnitStep w.count adv)
    (quote : w.shape.checked w.count = some (own w.head))
    (closed : Closed code own total) (edge : code w.head = .next w.dst)
    (run : Visit w choice adv 0 j (.out dst kind) t) (suffix : Trace code own dst u)
    (range : total w.head ≤ ceiling) :
    Funded (.seq t u) (total w.head) ∧
    replay (total w.head) (.seq t u) (total w.head) =
      ⟨total w.head - (measure t).spend - (measure u).spend,
       if (measure u).ok then .success else .trap⟩ := by
  have done := (terminal ok step run (Nat.zero_le _) rfl).2.1
  have pay := (funded_iff _ _).mpr (continued ok step quote closed edge run suffix).2.2.2.2
  refine ⟨pay, ?_⟩
  rw [replay_exact _ (Nat.le_refl _) range pay]
  simp only [Kotodama.FlowBudget.measure, thenDo, done, if_true, Nat.sub_sub]

theorem stops (step : UnitStep w.count adv)
    (quote : w.shape.checked w.count = some (own w.head))
    (closed : Closed code own total)
    (run : Visit w choice adv 0 j (.stopped .trap) t) (suffix : Plan)
    (range : total w.head ≤ ceiling) :
    Trace code own w.head (pack t) ∧ measure (.seq t suffix) = measure t ∧
    replay (total w.head) (.seq t suffix) (total w.head) =
      ⟨total w.head - (measure t).spend, .trap⟩ := by
  have projected : Run w.shape w.count adv 0 j .trap t := project run
  have stop := graph_stop (code := code) projected step (Nat.le_refl _) quote
  have cut := abort projected suffix
  have pay := (funded_iff t _).mpr (path closed stop).2
  refine ⟨stop, cut.1, ?_⟩
  rw [replay_exact _ (Nat.le_refl _) range ((cut.2 _).mpr pay), cut.1, projected.outcome]
  rfl

/-- Normal-return pricing is applied to the debit projection only. -/
theorem returnedNet (ok : valid w = true) (step : UnitStep w.count adv)
    (quote : w.shape.checked w.count = some (own w.head))
    (closed : Closed code own total) (edge : code w.head = .next w.dst)
    (run : Visit w choice adv 0 j (.out dst kind) (debits t))
    (suffix : Trace code own dst (debits u)) :
    (measure (.seq t u)).spend ≤ total w.head := by
  have h := (continued ok step quote closed edge run suffix).2.2.2.2
  change (measure (debits (.seq t u))).reserve ≤ total w.head at h
  rwa [net_exact] at h

end Kotodama.LoopProgress
