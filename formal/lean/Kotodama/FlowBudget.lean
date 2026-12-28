import Kotodama.DirectBudget

/-! # Path bounds for the Kotodama CLI

This model starts with a priced dependency graph from
`crates/kotodama_toolchain/src/bin/koto/gas.rs`. It assumes correct decoding,
summaries for any counted loops or scans, checked arithmetic and faithful
host measurements. A normal-return certificate can supply net charges
without bounding peak reservations. The trap and sufficient-funding
results require bounds on actual reservations for the selected outcome.

A step may trap before reaching its successor. The reservation and actual
debit are distinct, including when the error has an explicit price. -/
namespace Kotodama.FlowBudget
open Kotodama.NativeGas Kotodama.CallBudget

structure Meter where
  reserve : Nat
  spend : Nat
  ok : Bool
  deriving DecidableEq, Repr

def thenDo (x y : Meter) : Meter :=
  if x.ok then ⟨max x.reserve (x.spend + y.reserve), x.spend + y.spend, y.ok⟩
  else x

def Fits (x : Meter) (price : Nat) := x.spend ≤ x.reserve ∧ x.reserve ≤ price

theorem compose {x y : Meter} {a b : Nat} (first : Fits x a) (second : Fits y b) :
    Fits (thenDo x y) (a + b) := by
  unfold Fits at *
  unfold thenDo
  split
  · dsimp only
    omega
  · omega

theorem prefix_failed (x y : Meter) (bad : x.ok = false) :
    thenDo x y = x := by simp [thenDo, bad]

theorem enough {x y : Meter} {a b start : Nat} (first : Fits x a) (second : Fits y b)
    (funded : a + b ≤ start) :
    x.reserve ≤ start ∧ y.reserve ≤ start - x.spend ∧
    (x.ok = true → (start - (thenDo x y).spend = start - x.spend - y.spend)) := by
  unfold Fits at *
  refine ⟨by omega, by omega, ?_⟩
  intro ok
  simp [thenDo, ok, Nat.sub_sub]

theorem metered {m : Meter} {price start limit : Nat} (bounds : Fits m price)
    (valid : limit ≤ ceiling) (balance : start ≤ limit) (funded : price ≤ start) :
    settle limit start m.reserve m.spend m.ok =
      ⟨start - m.spend, if m.ok then .success else .trap⟩ ∧
    start - m.spend + m.spend = start := by
  exact ⟨refund balance valid (Nat.le_trans bounds.2 funded) bounds.1 m.ok,
         Nat.sub_add_cancel (Nat.le_trans bounds.1 (Nat.le_trans bounds.2 funded))⟩

theorem native (call : Call) : Fits ⟨quote call, (prices call).sum, true⟩ (quote call) :=
  ⟨(covers call).1, Nat.le_refl _⟩

theorem nested {calls : List Call} {frames : List Frame} {start last : Nat}
    (ran : Executes calls frames start last) (valid : start ≤ ceiling) :
    Fits ⟨start, start - last, true⟩ start ∧
    chainPeak calls frames ≤ start ∧ start - last = chainNet calls frames := by
  have h := necessary ran valid
  exact ⟨⟨Nat.sub_le _ _, Nat.le_refl _⟩, h.1, by omega⟩

theorem prep {start price : Nat} {fee : Option Nat} (charge : fee.getD 0 ≤ price) :
    Fits ⟨fee.getD 0, start - (prepareError start fee).balance, false⟩ price := by
  have eq := (prepare_refused (available := start) fee).2
  exact ⟨by simp only [eq]; split <;> omega, charge⟩

/-- A finite execution tree. A failed left child suppresses the right subtree.
Only locally bounded measurements are admitted. -/
inductive Plan where
  | one (m : Meter) (bounded : m.spend ≤ m.reserve)
  | seq (left right : Plan)

def measure : Plan → Meter
  | .one m _ => m
  | .seq l r => thenDo (measure l) (measure r)

/-- Reserve, debit and refund at each step, passing the actual remaining
balance to the next operation. -/
def replay (limit : Nat) : Plan → Nat → Result
  | .one m _, start => settle limit start m.reserve m.spend m.ok
  | .seq l r, start =>
    let first := replay limit l start
    if first.outcome = .success then replay limit r first.balance else first

def Funded : Plan → Nat → Prop
  | .one m _, start => m.reserve ≤ start
  | .seq l r, start =>
    Funded l start ∧ ((measure l).ok = true → Funded r (start - (measure l).spend))

theorem consistent (t : Plan) : (measure t).spend ≤ (measure t).reserve := by
  induction t with
  | one m h => exact h
  | seq l r ih jh =>
    exact (compose (x := measure l) (y := measure r)
      ⟨ih, Nat.le_refl _⟩ ⟨jh, Nat.le_refl _⟩).1

theorem funded_iff (t : Plan) (start : Nat) :
    Funded t start ↔ (measure t).reserve ≤ start := by
  induction t generalizing start with
  | one m h => rfl
  | seq l r ih jh =>
    have localBound := consistent l
    rw [Funded, ih, jh, measure]
    cases good : (measure l).ok <;> simp [thenDo, good] <;> omega

/-- The summary is equivalent to paying every locally bounded step, with
the first trap cutting the computation short even in a nested child. -/
theorem replay_exact (t : Plan) {start limit : Nat}
    (balance : start ≤ limit) (valid : limit ≤ ceiling) (paid : Funded t start) :
    replay limit t start =
      ⟨start - (measure t).spend, if (measure t).ok then .success else .trap⟩ := by
  induction t generalizing start with
  | one m h => exact refund balance valid paid h m.ok
  | seq l r ih jh =>
    rw [Funded] at paid
    rw [replay, ih balance paid.1, measure]
    cases h : (measure l).ok with
    | false => simp [thenDo, h]
    | true =>
      have rest := jh (start := start - (measure l).spend) (by omega) (paid.2 h)
      simp [thenDo, h, rest, Nat.sub_sub]

inductive Flow where
  | ret
  | next (n : Nat)
  | branch (left right : Nat)
  | call (child resume : Nat)

abbrev Price := Nat → Nat
abbrev Code := Nat → Flow
/-- A conditional takes one edge. A returning call takes both edges. -/
def rest (table : Price) : Flow → Nat
  | .ret => 0
  | .next n => table n
  | .branch l r => max (table l) (table r)
  | .call child resume => table child + table resume

/-- Use the reachable priced subgraph, extended by zero-cost returns
outside it. This assumption cannot admit unpriced dependencies as zero. -/
def Closed (code : Code) (own table : Price) :=
  ∀ pc, table pc = own pc + rest table (code pc)

/-- The static call site includes result validation. The runtime charges
it after the body returns. Preserve that order and allow either phase to
trap. Never assume that the whole static boundary was debited at entry. -/
def frame (enter body leave : Plan) : Plan := .seq enter (.seq body leave)

theorem frame_price {enter body leave : Plan} {boundary inner : Nat}
    (splitPrice : (measure enter).reserve + (measure leave).reserve ≤ boundary)
    (child : Fits (measure body) inner) :
    Fits (measure (frame enter body leave)) (boundary + inner) := by
  have first : Fits (measure enter) (measure enter).reserve := ⟨consistent enter, Nat.le_refl _⟩
  have last : Fits (measure leave) (measure leave).reserve := ⟨consistent leave, Nat.le_refl _⟩
  have total := compose first (compose child last)
  exact ⟨total.1, Nat.le_trans total.2 (by omega)⟩

theorem returned_charge (enter body leave : Plan)
    (ok : (measure enter).ok = true) (returned : (measure body).ok = true) :
    (measure (frame enter body leave)).spend =
      (measure enter).spend + (measure body).spend + (measure leave).spend ∧
    (measure (frame enter body leave)).ok = (measure leave).ok := by
  simp [frame, measure, thenDo, ok, returned, Nat.add_assoc]

theorem child_trap (enter body leave : Plan) (trapped : (measure body).ok = false) :
    measure (frame enter body leave) = measure (.seq enter body) := by
  simp [frame, measure, prefix_failed _ _ trapped]

/-- The selected dynamic path, including an early stop in a child.
This relation asserts local instruction bounds, never the root bound. -/
inductive Trace (code : Code) (own : Price) : Nat → Plan → Prop where
  | stop {pc m} (localPrice : Fits m (own pc)) (done : m.ok = false ∨ code pc = .ret) :
      Trace code own pc (.one m localPrice.1)
  | step {pc n m t} (localPrice : Fits m (own pc)) (ok : m.ok = true)
      (edge : code pc = .next n ∨ (∃ r, code pc = .branch n r) ∨ (∃ l, code pc = .branch l n))
      (next : Trace code own n t) : Trace code own pc (.seq (.one m localPrice.1) t)
  | abort {pc c r m t} (localPrice : Fits m (own pc)) (ok : m.ok = true)
      (edge : code pc = .call c r) (child : Trace code own c t) (trapped : (measure t).ok = false) :
      Trace code own pc (.seq (.one m localPrice.1) t)
  | invalidResult {pc c r enter t leave}
      (splitPrice : (measure enter).reserve + (measure leave).reserve ≤ own pc)
      (ok : (measure enter).ok = true) (edge : code pc = .call c r)
      (child : Trace code own c t) (returned : (measure t).ok = true)
      (bad : (measure leave).ok = false) : Trace code own pc (frame enter t leave)
  | call {pc c r enter t leave u}
      (splitPrice : (measure enter).reserve + (measure leave).reserve ≤ own pc)
      (ok : (measure enter).ok = true) (edge : code pc = .call c r)
      (child : Trace code own c t) (returned : (measure t).ok = true)
      (checked : (measure leave).ok = true) (resume : Trace code own r u) :
      Trace code own pc (.seq (frame enter t leave) u)

theorem increase {x : Meter} {a b : Nat} (ok : Fits x a) (le : a ≤ b) : Fits x b :=
  ⟨ok.1, Nat.le_trans ok.2 le⟩

theorem path {code : Code} {own table : Price} {pc : Nat} {m : Plan}
    (closed : Closed code own table) (trace : Trace code own pc m) : Fits (measure m) (table pc) := by
  induction trace with
  | @stop p x f _ =>
    rw [closed p]
    exact increase f (Nat.le_add_right _ _)
  | @step p n x t f _ edge _ ih =>
    rw [closed p]
    apply increase (compose f ih)
    rcases edge with h | ⟨r,h⟩ | ⟨l,h⟩ <;> rw [h, rest] <;> omega
  | @abort p c r x t f _ edge _ _ ih =>
    rw [closed p, edge, rest]
    exact increase (compose f ih) (by omega)
  | @invalidResult p c r enter t leave splitPrice _ edge _ _ _ child =>
    rw [closed p, edge, rest]
    exact increase (frame_price splitPrice child) (by omega)
  | @call p c r enter t leave u splitPrice _ edge _ _ _ _ child resume =>
    rw [closed p, edge, rest, ← Nat.add_assoc]
    exact compose (frame_price splitPrice child) resume

theorem execution {code : Code} {own table : Price} {pc start limit : Nat} {t : Plan}
    (closed : Closed code own table) (trace : Trace code own pc t)
    (funded : table pc ≤ start) (valid : limit ≤ ceiling) (balance : start ≤ limit)
    (effects : List Nat) (accepted : Bool) :
    let out := replay limit t start
    out.balance + (measure t).spend = start ∧ out.outcome ≠ .quoteExceeded ∧
    publish out accepted effects = (if (measure t).ok && accepted then effects else []) := by
  have bound := path closed trace
  have paid := (funded_iff t start).mpr (Nat.le_trans bound.2 funded)
  have cost := (metered bound valid balance funded).2
  dsimp only
  rw [replay_exact t balance valid paid]
  cases h : (measure t).ok <;> cases accepted <;> simp [publish, cost]

/-- A successful trace must have covered all its actual reservations,
even if the published prices bound only charges after refund. -/
theorem success_funded (t : Plan) {start limit : Nat}
    (balance : start ≤ limit) (valid : limit ≤ ceiling)
    (success : (replay limit t start).outcome = .success) : Funded t start := by
  induction t generalizing start with
  | one m h =>
    rw [Funded]
    apply Nat.le_of_not_gt
    intro short
    rw [replay, insufficient_reserve short] at success
    contradiction
  | seq l r ih jh =>
    rw [replay] at success
    by_cases first : (replay limit l start).outcome = .success
    · have paid := ih balance first
      rw [if_pos first, replay_exact l balance valid paid] at success
      exact ⟨paid, fun _ => jh (by omega) success⟩
    · simp only [if_neg first] at success
      exact (first success).elim

/-- For a net-only certificate use each measured debit as the *synthetic*
reservation. Never replay this projection as the physical meter. -/
def debits : Plan → Plan
  | .one m _ => .one ⟨m.spend, m.spend, m.ok⟩ (Nat.le_refl _)
  | .seq l r => .seq (debits l) (debits r)

theorem net_exact (t : Plan) :
    measure (debits t) = ⟨(measure t).spend, (measure t).spend, (measure t).ok⟩ := by
  induction t with
  | one m h => rfl
  | seq l r ih jh =>
    cases h : (measure l).ok <;> simp [debits, measure, thenDo, ih, jh, h]

/-- Returned-scope prices apply to net charges. They say nothing about
whether a smaller starting budget would have been sufficient to return. -/
theorem returned_net {code : Code} {own table : Price} {pc start limit : Nat} {t : Plan}
    (closed : Closed code own table) (prices : Trace code own pc (debits t))
    (balance : start ≤ limit) (valid : limit ≤ ceiling)
    (success : (replay limit t start).outcome = .success) :
    (measure t).reserve ≤ start ∧
    (replay limit t start).balance + (measure t).spend = start ∧
    (measure t).spend ≤ table pc := by
  have paid := success_funded t balance valid success
  have peak := (funded_iff t start).mp paid
  have bounded := (path closed prices).2
  rw [net_exact] at bounded
  rw [replay_exact t balance valid paid]
  exact ⟨peak, Nat.sub_add_cancel (Nat.le_trans (consistent t) peak), bounded⟩

/-- Compose the argument-record ceiling, result allocation and other
additive prefix work with a priced path. A preflight checks capacity
without consuming the quote again. Record work is a separate fee input.
This is the fee basis even when the transaction discards the effects.
Whether the controller can collect a charge is a separate question. -/
theorem direct {code : Code} {own table : Price} {pc : Nat} {t : Plan}
    (closed : Closed code own table) (trace : Trace code own pc t)
    {enter leave : Plan} {boundary : Nat}
    (splitPrice : (measure enter).reserve + (measure leave).reserve ≤ boundary)
    (rate : DirectBudget.Tariff) (shape : DirectBudget.Arguments.Shape)
    {signed blockWork actual resultWords pre recordGas : Nat}
    (valid : DirectBudget.Arguments.Valid shape)
    (plan : actual ≤ DirectBudget.Arguments.quote shape)
    (words : resultWords ≤ 8192)
    (range : min signed blockWork ≤ ceiling)
    (funded : 3465034 + 65536 + pre + boundary + table pc ≤ min signed blockWork) :
    let budget := min signed blockWork
    let before := DirectBudget.Arguments.chargeBefore actual resultWords pre
    let root := frame enter t leave
    let out := replay budget root (budget - before)
    DirectBudget.Arguments.quote shape ≤ budget ∧ before ≤ budget ∧
    Funded root (budget - before) ∧
    DirectBudget.amount rate (before + (measure root).spend + recordGas) +
      rate.gasRate * (signed - budget + out.balance) =
        DirectBudget.amount rate (signed + recordGas) := by
  have peak := (frame_price splitPrice (path closed trace)).2
  let root := frame enter t leave
  change (measure root).reserve ≤ boundary + table pc at peak
  have cost := consistent root
  have bound := DirectBudget.Arguments.maximum shape valid
  let before := DirectBudget.Arguments.chargeBefore actual resultWords pre
  have first : before + (boundary + table pc) ≤ min signed blockWork := by
    dsimp only [before, DirectBudget.Arguments.chargeBefore]
    omega
  have paid := (funded_iff root (min signed blockWork - before)).mpr (by omega)
  have result := replay_exact root (Nat.sub_le _ _) range paid
  dsimp only
  refine ⟨by omega, Nat.le_trans (Nat.le_add_right _ _) first, paid, ?_⟩
  rw [result]
  have basis := DirectBudget.ceiling_refund rate (signed := signed) (blockWork := blockWork)
    (remaining := min signed blockWork - before - (measure root).spend) recordGas (by omega)
  rw [show min signed blockWork - (min signed blockWork - before - (measure root).spend) =
        before + (measure root).spend by omega] at basis
  exact basis

-- A 16-unit early refusal cannot be justified by a 15-unit reservation.
example : ¬ Fits ⟨15, 16, false⟩ 16 := by simp [Fits]

-- The initial peak exceeds the net. The failed second step suppresses the third.
private def stopped : Plan :=
  .seq (.one ⟨10, 1, true⟩ (by decide))
    (.seq (.one ⟨8, 8, false⟩ (by decide)) (.one ⟨20, 20, true⟩ (by decide)))

example : measure stopped = ⟨10, 9, false⟩ ∧
    replay 10 stopped 10 = ⟨1, .trap⟩ ∧ replay 10 stopped 9 = ⟨9, .trap⟩ := by decide
-- A child refunds nine units before result checking. Charging the four
-- units at entry would incorrectly require fifteen units at the peak.
private def checkResult (ok : Bool) : Plan := .one ⟨4, 4, ok⟩ (Nat.le_refl _)
private def beginFrame : Plan := .one ⟨1, 1, true⟩ (by decide)
private def refunding : Plan := .one ⟨10, 1, true⟩ (by decide)

example : measure (frame beginFrame refunding (checkResult true)) = ⟨11, 6, true⟩ ∧
    replay 11 (.seq (frame beginFrame refunding (checkResult false)) beginFrame) 11 =
      ⟨5, .trap⟩ ∧
    measure (frame beginFrame stopped (checkResult true)) = ⟨11, 10, false⟩ := by decide

-- A normal return refunds nine units. One unit covers the charge but
-- cannot fund the original reservation.
example : measure (debits refunding) = ⟨1, 1, true⟩ ∧
    replay 10 refunding 10 = ⟨9, .success⟩ ∧ replay 10 refunding 1 = ⟨1, .trap⟩ := by decide

end Kotodama.FlowBudget
