import Kotodama.FlowBudget

/-!
# Loop budgets for the Kotodama CLI

This refines the Continue rows from koto/gas/counted.rs and page.rs.
Assume faithful decoding, unique entry at an initialized zero index, no
side entries, stable saved registers and prices that cover each local
measurement. A successful guard enters the body exactly below the fixed
count. The body includes its direct backedge. Successful checked INT_ADD
increments the represented integer by one. The page uses modular ADD on
a saved unit and a successful scan's selected count from r12.

A cut can stop before a word or inside a locally bounded word. It cannot
take the exit edge. A trap includes early refusal. Page summaries in the
CLI cover net charges on normal return only. Applying physical replay to
a page requires separate reserve bounds for each word and outcome.
-/
namespace Kotodama.LoopBudget
open Kotodama.FlowBudget Kotodama.NativeGas

structure Shape where
  test : List Nat
  body : List Nat

def Shape.iter (s : Shape) := s.test.sum + s.body.sum
def Shape.price (s : Shape) (n : Nat) := s.iter * n + s.test.sum

/-- All summands are natural numbers. A successful iteration sum bounds
each intermediate sum. A zero coefficient cannot hide an overflow. -/
def Shape.checked (s : Shape) (n : Nat) : Option Nat :=
  if s.iter ≤ ceiling ∧ n ≤ ceiling ∧ s.iter * n ≤ ceiling ∧ s.price n ≤ ceiling
  then some (s.price n) else none

theorem Shape.breakdown (s : Shape) :
    (s.test ++ s.body).sum = s.iter := List.sum_append

theorem Shape.unroll (s : Shape) (n : Nat) :
    s.price (n + 1) = s.iter + s.price n := by
  rw [price, price, Nat.mul_succ]
  omega

theorem Shape.mono {a b : Nat} (s : Shape) (le : a ≤ b) :
    s.price a ≤ s.price b :=
  Nat.add_le_add_right (Nat.mul_le_mul_left _ le) _

theorem Shape.admitted {s : Shape} {n b : Nat} (eq : s.checked n = some b) :
    b = s.price n ∧ s.iter ≤ ceiling ∧ n ≤ ceiling ∧
    s.iter * n ≤ ceiling ∧ b ≤ ceiling := by
  unfold checked at eq
  split at eq
  · cases eq
    exact ⟨rfl, by assumption⟩
  · contradiction

theorem Shape.intermediate {s : Shape} {n b : Nat} (eq : s.checked n = some b)
    {done next : List Nat} (parts : s.test ++ s.body = done ++ next) :
    done.sum ≤ ceiling := by
  have h := (admitted eq).2.1
  rw [← s.breakdown, parts, List.sum_append] at h
  omega

inductive End where
  | cut | trap | exit
  deriving DecidableEq

def End.ok : End → Bool
  | .trap => false
  | _ => true

def idle : Plan := .one ⟨0, 0, true⟩ (Nat.le_refl _)

/-- Arbitrary nested Plan per word. The cut and fault constructors may
account for just a prefix of that word's work, at its local price. -/
inductive Slice : List Nat → End → Plan → Prop where
  | done : Slice [] .exit idle
  | pause {ps} : Slice ps .cut idle
  | partialWord {p ps t} (bounded : FlowBudget.Fits (measure t) p) (ok : (measure t).ok = true) :
      Slice (p::ps) .cut t
  | fault {p ps t} (bounded : FlowBudget.Fits (measure t) p) (bad : (measure t).ok = false) :
      Slice (p::ps) .trap t
  | step {p ps e t u} (bounded : FlowBudget.Fits (measure t) p) (ok : (measure t).ok = true)
      (tail : Slice ps e u) : Slice (p::ps) e (.seq t u)

theorem seqOK {t : Plan} (ok : (measure t).ok = true) (u : Plan) :
    (measure (.seq t u)).ok = (measure u).ok := by
  simp only [Kotodama.FlowBudget.measure, thenDo, ok, if_true]

theorem Slice.outcome {ps e t} (run : Slice ps e t) :
    (measure t).ok = e.ok := by
  induction run with
  | done | pause => rfl
  | partialWord _ ok => exact ok
  | fault _ bad => exact bad
  | step _ ok _ ih => rw [seqOK ok, ih]

theorem Slice.covered {ps e t} (run : Slice ps e t) :
    FlowBudget.Fits (measure t) ps.sum := by
  induction run with
  | done | pause => exact ⟨Nat.le_refl 0, Nat.zero_le _⟩
  | partialWord h _ | fault h _ =>
    rw [List.sum_cons]
    exact increase h (Nat.le_add_right _ _)
  | step h _ _ ih =>
    rw [List.sum_cons]
    exact compose h ih

abbrev Advance := Nat → Nat → Prop
def UnitStep (n : Nat) (adv : Advance) : Prop :=
  ∀ i j, i < n → adv i j → j = i + 1

/-- The common checked-head invariant. The final index records the last
head reached by completed backedges. The fixed count n can be smaller
than the static cap. -/
inductive Run (s : Shape) (n : Nat) (adv : Advance) : Nat → Nat → End → Plan → Prop where
  | testing {i e t} (test : Slice s.test e t) (halt : e ≠ .exit) :
      Run s n adv i i e t
  | leave {i t} (ge : n ≤ i) (test : Slice s.test .exit t) :
      Run s n adv i i .exit t
  | interrupted {i e g b} (lt : i < n) (test : Slice s.test .exit g)
      (body : Slice s.body e b) (halt : e ≠ .exit) :
      Run s n adv i i e (.seq g b)
  | back {i k j e g b u} (lt : i < n) (test : Slice s.test .exit g)
      (body : Slice s.body .exit b) (advanced : adv i k)
      (tail : Run s n adv k j e u) :
      Run s n adv i j e (.seq (.seq g b) u)

variable {s : Shape} {n cap i j bound : Nat} {adv : Advance} {e : End} {t : Plan}

theorem Run.outcome (run : Run s n adv i j e t) : (measure t).ok = e.ok := by
  induction run with
  | testing g _ | leave _ g => exact g.outcome
  | interrupted _ g b _ => rw [seqOK g.outcome, b.outcome]
  | back _ g b _ _ ih =>
    rw [seqOK (Eq.trans (seqOK g.outcome _) b.outcome), ih]

theorem rank (step : UnitStep n adv) (lt : i < n) (advanced : adv i j) :
    j ≤ n ∧ n - i = (n - j) + 1 ∧ n - j < n - i := by
  have eq := step i j lt advanced
  omega

theorem no_infinite_backs (step : UnitStep n adv) (f : Nat → Nat)
    (all : ∀ k, f k < n ∧ adv (f k) (f (k + 1))) : False := by
  have ge : ∀ k, k ≤ f k := by
    intro k
    induction k with
    | zero => exact Nat.zero_le _
    | succ k ih =>
      rw [step _ _ (all k).1 (all k).2]
      exact Nat.succ_le_succ ih
  exact Nat.not_lt_of_le (ge n) (all n).1

theorem Run.heads (run : Run s n adv i j e t) (step : UnitStep n adv) (checked : i ≤ n) :
    i ≤ j ∧ j ≤ n ∧ (e = .exit → j = n) := by
  induction run with
  | testing g halt | interrupted _ g _ halt =>
    exact ⟨Nat.le_refl _, checked, fun h => (halt h).elim⟩
  | leave ge g => exact ⟨Nat.le_refl _, checked, fun _ => Nat.le_antisymm checked ge⟩
  | @back i k j e g b u lt test body advanced tail ih =>
    have eq := step i k lt advanced
    have h := ih (by omega)
    exact ⟨by omega, h.2⟩

/-- Prefix theorem before static weakening. Even a partially charged last
word, a trap in the final test and a cut just after the last backedge fit. -/
theorem Run.remaining (run : Run s n adv i j e t) (step : UnitStep n adv) :
    FlowBudget.Fits (measure t) (s.price (n - i)) := by
  induction run with
  | testing g _ | leave _ g =>
    exact increase g.covered (Nat.le_add_left _ _)
  | @interrupted i e g b lt test body halt =>
    rw [show n - i = (n - (i + 1)) + 1 by omega, Shape.unroll]
    exact increase (compose test.covered body.covered) (Nat.le_add_right s.iter _)
  | @back i k j e g b u lt test body advanced tail ih =>
    rw [(rank step lt advanced).2.1, Shape.unroll]
    exact compose (compose test.covered body.covered) ih

theorem Run.prefixFits (run : Run s n adv i j e t) (step : UnitStep n adv)
    (safe : n ≤ cap) (quote : s.checked cap = some bound) :
    FlowBudget.Fits (measure t) bound := by
  rw [(Shape.admitted quote).1]
  exact increase (run.remaining step) (s.mono (Nat.le_trans (Nat.sub_le _ _) safe))

theorem Run.replayFits (run : Run s n adv i j e t) (step : UnitStep n adv)
    (safe : n ≤ cap) (quote : s.checked cap = some bound)
    {start limit : Nat} (balance : start ≤ limit) (valid : limit ≤ ceiling) (funded : bound ≤ start) :
    Funded t start ∧ start - (measure t).spend + (measure t).spend = start ∧
      replay limit t start = ⟨start - (measure t).spend, if e.ok then .success else .trap⟩ := by
  have fit := run.prefixFits step safe quote
  have pay := (funded_iff t start).mpr (Nat.le_trans fit.2 funded)
  refine ⟨pay, (metered fit valid balance funded).2, ?_⟩
  rw [replay_exact t balance valid pay, run.outcome]

/-- A real failed plan suppresses even an unaffordable suffix. -/
theorem abort (run : Run s n adv i j .trap t) (u : Plan) :
    measure (.seq t u) = measure t ∧ ∀ start, Funded (.seq t u) start ↔ Funded t start := by
  have h : measure (.seq t u) = measure t := prefix_failed _ _ run.outcome
  refine ⟨h, fun start => ?_⟩
  rw [funded_iff, h, funded_iff]

/-- The single node used by FlowBudget.Trace has exactly the measurement
of the expanded Plan. -/
def pack (t : Plan) := Plan.one (measure t) (consistent t)

theorem pack_equiv (t : Plan) {start limit : Nat}
    (balance : start ≤ limit) (valid : limit ≤ ceiling) (paid : Funded t start) :
    replay limit (pack t) start = replay limit t start := by
  have eq : measure (pack t) = measure t := rfl
  have also : Funded (pack t) start := by
    rw [funded_iff, eq, ← funded_iff]
    exact paid
  rw [replay_exact _ balance valid also, replay_exact _ balance valid paid, eq]

variable {code : Code} {own table : Price} {pc dst : Nat} {u : Plan}

theorem graph_stop (run : Run s n adv 0 j .trap t) (step : UnitStep n adv)
    (safe : n ≤ cap) (quote : s.checked cap = some (own pc)) :
    Trace code own pc (pack t) :=
  .stop (run.prefixFits step safe quote) (.inl run.outcome)

theorem graph_continue (run : Run s n adv 0 j .exit t) (step : UnitStep n adv)
    (safe : n ≤ cap) (quote : s.checked cap = some (own pc))
    (edge : code pc = .next dst) (suffix : Trace code own dst u) :
    Trace code own pc (.seq (pack t) u) :=
  .step (run.prefixFits step safe quote) run.outcome (.inl edge) suffix

theorem expanded_path (run : Run s n adv 0 j .exit t) (step : UnitStep n adv)
    (safe : n ≤ cap) (quote : s.checked cap = some (own pc))
    (closed : Closed code own table) (edge : code pc = .next dst) (suffix : Trace code own dst u) :
    j = n ∧ FlowBudget.Fits (measure (.seq t u)) (table pc) :=
  ⟨(run.heads step (Nat.zero_le _)).2.2 rfl,
   path (m := .seq (pack t) u) closed (graph_continue run step safe quote edge suffix)⟩

/-- Successful checked INT_ADD on the represented natural and literal one.
The equality is a premise about decoded mathematical integer values. A
trapping addition terminates inside a Slice, before the next head. -/
def counted : Advance := fun i j => j = i + 1

theorem counted_step (n : Nat) : UnitStep n counted := by
  intro i j _ h
  exact h

theorem counted_range (literal : n ≤ ceiling) (lt : i < n) (ok : counted i j) :
    j ≤ ceiling ∧ n - j < n - i :=
  ⟨Nat.le_trans (rank (counted_step n) lt ok).1 literal, (rank (counted_step n) lt ok).2.2⟩

theorem counted_prefix (quote : s.checked n = some bound) (run : Run s n counted 0 j e t) :
    FlowBudget.Fits (measure t) bound ∧ j ≤ n ∧ (e = .exit → j = n) :=
  ⟨run.prefixFits (counted_step n) (Nat.le_refl _) quote,
   (run.heads (counted_step n) (Nat.zero_le _)).2⟩

/-- Successful examination on a fresh request. Stop when selected reaches
the request or examined reaches 64. Tombstones increase only examined. -/
inductive Scan (request : Nat) : Nat → Nat → Prop where
  | empty (valid : 1 ≤ request ∧ request ≤ 64) : Scan request 0 0
  | examine {selected examined} (earlier : Scan request selected examined)
      (notFull : selected ≠ request) (notDone : examined ≠ 64) (present : Bool) :
      Scan request (selected + if present then 1 else 0) (examined + 1)

def pageCap : Option Nat → Nat
  | none => 64
  | some request => min request 64

variable {request examined : Nat} {literal : Option Nat}

theorem Scan.bounds (h : Scan request n examined) :
    1 ≤ request ∧ request ≤ 64 ∧ n ≤ request ∧ n ≤ examined ∧ examined ≤ 64 := by
  induction h with
  | empty valid => omega
  | examine _ _ _ present ih =>
    cases present <;> simp only [if_true, Bool.false_eq_true, if_false] <;> omega

/-- r12 is selected on successful publication. Only a dominating literal
that agrees with the actual request licenses a smaller limit. -/
theorem Scan.selectedCap (h : Scan request n examined)
    (dominates : literal = none ∨ literal = some request) :
    n ≤ pageCap literal := by
  have b := h.bounds
  rcases dominates with rfl | rfl <;> simp only [pageCap] <;> omega

def page : Advance := fun i j => j = (i + 1) % (2^64)

/-- BGE sees nonnegative signed values at every checked page head. -/
theorem page_range (h : Scan request n examined) (checked : i ≤ n) :
    i < 2^63 ∧ n < 2^63 := by
  have b := h.bounds
  omega

theorem page_step (maxCount : n ≤ 64) : UnitStep n page := by
  intro i j lt h
  exact Eq.trans h (Nat.mod_eq_of_lt (by omega))

/-- Requires physical word bounds for this prefix, including its outcome.
Returned prices alone do not supply this premise for the physical Plan. -/
theorem page_prefix (scan : Scan request n examined)
    (dominates : literal = none ∨ literal = some request)
    (quote : s.checked (pageCap literal) = some bound) (run : Run s n page 0 j e t) :
    FlowBudget.Fits (measure t) bound ∧ j ≤ n ∧ (e = .exit → j = n) := by
  have b := scan.bounds
  have step := page_step (show n ≤ 64 by omega)
  exact ⟨run.prefixFits step (scan.selectedCap dominates) quote,
         (run.heads step (Nat.zero_le _)).2⟩

/-- The returned-page analysis uses per-word prices for the
debit projection of a normally returning plan, including explicit Err. -/
theorem page_returned (scan : Scan request n examined)
    (dominates : literal = none ∨ literal = some request)
    (quote : s.checked (pageCap literal) = some bound)
    (run : Run s n page 0 j .exit (debits t)) :
    (measure t).ok = true ∧ (measure t).spend ≤ bound ∧ j = n := by
  have h := page_prefix scan dominates quote run
  have ok := run.outcome
  rw [net_exact] at h ok
  exact ⟨ok, h.1.2, h.2.2 rfl⟩

/-- Returned scope with a suffix that may itself include calls. This
conclusion is about net spend. Settlement assumes actual physical success. -/
theorem page_returned_path
    (scan : Scan request n examined) (dominates : literal = none ∨ literal = some request)
    (quote : s.checked (pageCap literal) = some (own pc))
    (run : Run s n page 0 j .exit (debits t))
    (closed : Closed code own table) (edge : code pc = .next dst)
    (suffix : Trace code own dst (debits u))
    {start limit : Nat} (balance : start ≤ limit) (valid : limit ≤ ceiling)
    (actual : (replay limit (.seq t u) start).outcome = .success) :
    j = n ∧ (measure (.seq t u)).spend ≤ table pc ∧
    (replay limit (.seq t u) start).balance + (measure (.seq t u)).spend = start := by
  have b := scan.bounds
  have step := page_step (show n ≤ 64 by omega)
  have h := expanded_path run step (scan.selectedCap dominates) quote closed edge suffix
  have fit : FlowBudget.Fits (measure (debits (.seq t u))) (table pc) := h.2
  rw [net_exact] at fit
  have paid := success_funded (.seq t u) balance valid actual
  have peak := (funded_iff _ _).mp paid
  refine ⟨h.1, fit.2, ?_⟩
  rw [replay_exact _ balance valid paid]
  exact Nat.sub_add_cancel (Nat.le_trans (consistent _) peak)

/-- A fully charged word and a full list give attainable witnesses.
No claim is made that every host quote can be tight simultaneously. -/
def paidWord (p : Nat) (ok : Bool := true) : Plan :=
  .one ⟨p, p, ok⟩ (Nat.le_refl _)

def full : List Nat → Plan
  | [] => idle
  | p::ps => .seq (paidWord p) (full ps)

theorem full_slice (ps : List Nat) : Slice ps .exit (full ps) := by
  induction ps with
  | nil => exact .done
  | cons p ps ih => exact .step ⟨Nat.le_refl _, Nat.le_refl _⟩ rfl ih

theorem full_exact (ps : List Nat) : measure (full ps) = ⟨ps.sum, ps.sum, true⟩ := by
  induction ps with
  | nil => rfl
  | cons p ps ih =>
    simp only [full, paidWord, Kotodama.FlowBudget.measure, ih, thenDo, if_true, List.sum_cons]
    rw [Nat.max_eq_right (Nat.le_add_right _ _)]

def allPaid (s : Shape) : Nat → Plan
  | 0 => full s.test
  | k + 1 => .seq (.seq (full s.test) (full s.body)) (allPaid s k)

theorem allPaid_run (advance : ∀ a, a < n → adv a (a + 1)) (s : Shape) (i k : Nat)
    (remaining : n = i + k) : Run s n adv i n .exit (allPaid s k) := by
  induction k generalizing i with
  | zero =>
    have eq : n = i := by omega
    subst i
    exact .leave (Nat.le_refl _) (full_slice _)
  | succ k ih =>
    exact .back (by omega) (full_slice _) (full_slice _) (advance i (by omega)) (ih (i + 1) (by omega))

theorem allPaid_tight (s : Shape) (k : Nat) :
    measure (allPaid s k) = ⟨s.price k, s.price k, true⟩ := by
  induction k with
  | zero => simp only [allPaid, full_exact, Shape.price, Nat.mul_zero, Nat.zero_add]
  | succ k ih =>
    simp only [allPaid, Kotodama.FlowBudget.measure, full_exact, ih, thenDo, if_true, Shape.unroll]
    rw [Nat.max_eq_right (Nat.le_add_right _ _), Nat.max_eq_right (Nat.le_add_right _ _)]
    rfl

/-- Removing a positive final test or any positive work from this budget
would leave a legal local execution underfunded. -/
theorem tight (short : bound < s.price n) :
    Run s n counted 0 n .exit (allPaid s n) ∧ ¬ Funded (allPaid s n) bound := by
  refine ⟨allPaid_run (adv := counted) (n := n) (fun _ _ => rfl) s 0 n (by omega), ?_⟩
  rw [funded_iff, allPaid_tight]
  exact Nat.not_le_of_lt short

/-! ## Boundary cases and counterexamples -/

private def sample : Shape := ⟨[2], [1]⟩
private def first : Plan := .seq (full [2]) (full [1])

-- Even zero iterations must pay the test. A checkpoint at index three
-- of four still needs one complete iteration and a final test.
example : Run sample 0 counted 0 0 .exit (full [2]) ∧ sample.checked 0 = some 2 :=
  ⟨.leave (by decide) (full_slice _), by decide⟩
example {t} (run : Run sample 4 counted 3 4 .exit t) : FlowBudget.Fits (measure t) 5 :=
  run.remaining (counted_step _)
example : ¬ Funded (allPaid sample 1) 4 := (tight (s := sample) (n := 1) (by decide)).2

-- Cuts inside an iteration and immediately before the last test.
example : Run sample 1 counted 0 0 .cut (.seq (full [2]) (paidWord 1)) :=
  .interrupted (by decide) (full_slice _) (.partialWord ⟨by decide, by decide⟩ rfl) (by decide)
example : Run sample 1 counted 0 1 .cut (.seq first idle) :=
  .back (by decide) (full_slice _) (full_slice _) rfl (.testing .pause (by decide))

-- A refusal refunds its reserve. A trap in the last test suppresses the suffix.
private def early : Plan := .seq (full [2]) (.one ⟨1, 0, false⟩ (by decide))
private def late : Plan := .seq first (paidWord 2 false)
example : Run sample 1 counted 0 0 .trap early :=
  .interrupted (by decide) (full_slice _) (.fault ⟨by decide, by decide⟩ rfl) (by decide)
example : Run sample 1 counted 0 1 .trap late :=
  .back (by decide) (full_slice _) (full_slice _) rfl
    (.testing (.fault ⟨Nat.le_refl _, Nat.le_refl _⟩ rfl) (by decide))
example : measure early = ⟨3, 2, false⟩ ∧ replay 5 early 5 = ⟨3, .trap⟩ ∧
    replay 5 (.seq late (paidWord 1000)) 5 = ⟨0, .trap⟩ ∧
    replay 5 late 4 = ⟨1, .trap⟩ := by decide

-- Two tombstones and a present key yield r12 = 1 and r13 = 3.
-- The middle word refunds ten units. The five-unit net cannot fund it.
private def refunding : Plan :=
  .seq (.seq (full [2]) (.seq (.one ⟨11, 1, true⟩ (by decide)) idle)) (full [2])
example : (measure refunding).spend ≤ 5 := by
  have scan : Scan 1 1 3 :=
    .examine (.examine (.examine (.empty (by decide)) (by decide) (by decide) false)
      (by decide) (by decide) false) (by decide) (by decide) true
  have run : Run sample 1 page 0 1 .exit (debits refunding) :=
    allPaid_run (n := 1) (adv := page) (fun a lt => (Nat.mod_eq_of_lt (by omega)).symm)
      sample 0 1 rfl
  exact (page_returned (literal := some 1) (bound := 5) scan (.inr rfl) (by decide) run).2.1
example : measure refunding = ⟨13, 5, true⟩ ∧
    replay 13 refunding 5 = ⟨3, .trap⟩ ∧ replay 13 refunding 13 = ⟨8, .success⟩ := by decide
example (h : Scan 0 n examined ∨ Scan 65 n examined) : False := by
  rcases h with h | h <;> have bad := h.bounds <;> omega
example : Run sample 64 page 0 64 .exit (allPaid sample 64) :=
  allPaid_run (n := 64) (adv := page) (fun a lt => (Nat.mod_eq_of_lt (by omega)).symm)
    sample 0 64 rfl

-- The exact ceiling is valid. Overflow of the final test, product or
-- iteration sum must reject, including the zero-iteration case.
example : (Shape.mk [1] [ceiling - 2]).checked 1 = some ceiling ∧
    (Shape.mk [1] [ceiling - 1]).checked 1 = none ∧
    (Shape.mk [1] [ceiling / 2]).checked 2 = none ∧
    (Shape.mk [1] [ceiling]).checked 0 = none := by decide

end Kotodama.LoopBudget
