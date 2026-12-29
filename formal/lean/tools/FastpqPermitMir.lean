import FastpqWritePermits

/-! Execute the basic-block projection of four rustc MIR methods of Core's
quantity plan. fastpq_permit_mir.py matches complete bodies, including the
drop flags, assertion targets and unwind edges. The projection retains
the cursor, return discriminant, comparison results, permit and closure
ownership. Slices and equality calls have value semantics. The model of a
borrow assumes a unique live reference to each cursor field.
TODO: derive these call and ownership contracts from Rust memory and
prove rustc lowering from source to these bodies and from here to native code. -/
-- Rust: crates/iroha_core/src/state/fastpq_quantity_write_plan.rs::fn consume_matching(
-- Rust: crates/iroha_core/src/state/fastpq_quantity_write_plan.rs::pub(super) fn applied(
-- Rust: crates/iroha_core/src/state/fastpq_quantity_write_plan.rs::impl<K, Q> Drop for QuantityWritePermit<'_, K, Q> {
-- Rust: crates/iroha_core/src/state/fastpq_quantity_write_plan.rs::pub(super) fn finish(
namespace Fastpq.Security.PermitMir
open WritePermits (Cursor Error Write Attempt Probe)
set_option maxHeartbeats 500000
set_option maxRecDepth 8192

inductive Block where
  | entry (no yes : Nat)
  | length (next unwind : Nat)
  | equal (no yes : Nat)
  | exhausted (next : Nat)
  | inBounds (next unwind : Nat)
  | key (next unwind : Nat)
  | branch (no yes : Nat)
  | before (next unwind : Nat)
  | after (next unwind : Nat)
  | mismatch (next : Nat)
  | borrow (next : Nat)
  | owns (no yes : Nat)
  | ret
  | resume
  | dropKey (next : Nat)
  | cleanKey (next : Nat)
  | increment (next unwind : Nat)
  | applyDrop (next : Nat)
  | cleanPermit (next : Nat)
  | applied (no yes : Nat)
  | poison (next : Nat)
  | failed (no yes : Nat)
  | errMismatch (next : Nat)
  | unequal (no yes : Nat)
  | incomplete (next : Nat)
  | okDrop (next : Nat)
  | dropPlan (next : Nat)
  | cleanPlan (next : Nat)

def consumeCode : List Block :=
  [.entry 1 3,
   .length 2 19,
   .equal 4 3,
   .exhausted 14,
   .length 5 19,
   .inBounds 6 19,
   .key 7 19,
   .branch 12 8,
   .before 9 19,
   .branch 10 12,
   .after 11 19,
   .branch 13 12,
   .mismatch 14,
   .borrow 15,
   .owns 15 17,
   .ret,
   .resume,
   .dropKey 15,
   .cleanKey 16,
   .owns 16 18]

def applyCode : List Block :=
  [.increment 1 3,
   .applyDrop 2,
   .ret,
   .cleanPermit 4,
   .resume]

def dropCode : List Block :=
  [.applied 1 2,
   .poison 2,
   .ret]

def finishCode : List Block :=
  [.failed 2 1,
   .errMismatch 6,
   .length 3 8,
   .unequal 5 4,
   .incomplete 6,
   .okDrop 7,
   .dropPlan 7,
   .ret,
   .cleanPlan 9,
   .resume]

/-- A missing response unwinds at that call. Destructors for the captured
predicate and the plan are assumed to return without side effects on the cursor. -/
structure Calls where
  length : Option Nat
  key : Option Bool
  neBefore : Option Bool
  neAfter : Option Bool

inductive Tag where
  | ok
  | error (e : Error)
  | borrowed
  | unwind
  deriving DecidableEq

structure Registers where
  state : Cursor
  tag : Tag := .ok
  owns : Bool := false
  applied : Bool := false
  test : Bool := false
  count : Nat := 0

def init (s : Cursor) : Registers := {state := s}

def poison (s : Cursor) : Cursor := {s with failed := true}

abbrev Answer := Cursor × Tag

inductive Next where
  | done (result : Answer)
  | jump (label : Nat) (state : Registers)
  | release (label : Nat) (state : Registers)

/-- Decode one block. Cleanup and application both run the permit destructor. -/
def tick (a : Calls) (instr : Block) (r : Registers) : Next :=
    let s := r.state
    match instr with
    | .ret => .done (s,r.tag)
    | .resume => .done (s,.unwind)
    | (.entry no yes) => .jump (if s.failed then yes else no) {r with owns := true}
    | (.length next unwind) =>
      match a.length with
      | none => .jump unwind r
      | some n => .jump next {r with count := n}
    | (.equal no yes) => .jump (if s.consumed = r.count then yes else no) r
    | (.inBounds next unwind) => .jump (if s.consumed < r.count then next else unwind) r
    | (.key next unwind) =>
      match a.key with
      | none => .jump unwind {r with owns := false}
      | some b => .jump next {r with owns := false, test := b}
    | (.before next unwind) =>
      match a.neBefore with
      | none => .jump unwind r
      | some b => .jump next {r with test := b}
    | (.after next unwind) =>
      match a.neAfter with
      | none => .jump unwind r
      | some b => .jump next {r with test := b}
    | (.branch no yes) => .jump (if r.test then yes else no) r
    | (.owns no yes) => .jump (if r.owns then yes else no) r
    | (.dropKey next) | (.cleanKey next) => .jump next {r with owns := false}
    | (.exhausted next) => .jump next {r with state := poison s,tag := .error .exhausted}
    | (.mismatch next) => .jump next {r with state := poison s,tag := .error .mismatch}
    | (.borrow next) => .jump next {r with tag := .borrowed,applied := false}
    | (.increment next unwind) =>
      .jump (if s.consumed+1 < 2^64 then next else unwind) r
    | (.applyDrop next) => .release next {r with state := ⟨s.consumed+1,s.failed⟩,applied := true}
    | (.cleanPermit next) => .release next r
    | (.applied no yes) => .jump (if r.applied then yes else no) r
    | (.poison next) => .jump next {r with state := poison s}
    | (.failed no yes) => .jump (if s.failed then yes else no) r
    | (.errMismatch next) => .jump next {r with tag := .error .mismatch}
    | (.unequal no yes) => .jump (if s.consumed ≠ r.count then yes else no) r
    | (.incomplete next) => .jump next {r with tag := .error .incomplete}
    | (.okDrop next) => .jump next {r with tag := .ok}
    | (.dropPlan next) | (.cleanPlan next) => .jump next r

/-- Out-of-fuel or a nonexistent label fails the interpreter. Rust unwind
is an explicit result. The argument is constant across both slice borrows. -/
def run (a : Calls) : Nat → List Block → Nat → Registers → Option Answer
  | 0,_,_,_ => none
  | fuel+1,code,pc,r =>
    match code[pc]? with
    | none => none
    | some op => match tick a op r with
      | .done result => some result
      | .jump k v => run a fuel code k v
      | .release k v =>
        (run a fuel dropCode 0 v).bind fun out => run a fuel code k {v with state := out.1}

def silent : Calls := ⟨none,none,none,none⟩

theorem dropped (s : Cursor) :
    run silent 4 dropCode 0 (init s) = some (poison s,.ok) := by rfl

theorem acknowledged (s : Cursor) (fit : s.consumed+1 < 2^64) :
    run silent 6 applyCode 0 (init s) = some (⟨s.consumed+1,s.failed⟩,.ok) := by
  rw [run]
  change run silent 5 applyCode (if s.consumed+1 < 2^64 then 1 else 3) (init s) = _
  simp only [fit,↓reduceIte]
  rfl

theorem overflow (s : Cursor) (bad : ¬s.consumed+1 < 2^64) :
    run silent 6 applyCode 0 (init s) = some (poison s,.unwind) := by
  rw [run]
  change run silent 5 applyCode (if s.consumed+1 < 2^64 then 1 else 3) (init s) = _
  simp only [bad,↓reduceIte]
  rfl

variable {n i : Nat}

/-- The count read and the indexing assertion use separate slice borrows.
If the cursor is past the end, rustc's bounds assertion takes its cleanup edge. -/
theorem probe {k b a : Option Bool} (lt : i < n) :
    run ⟨some n,k,b,a⟩ 17 consumeCode 0 (init ⟨i,false⟩) =
      some (match k with
      | none => (⟨i,false⟩,.unwind)
      | some false => (⟨i,true⟩,.error .mismatch)
      | some true => match b with
        | none => (⟨i,false⟩,.unwind)
        | some true => (⟨i,true⟩,.error .mismatch)
        | some false => match a with
          | none => (⟨i,false⟩,.unwind)
          | some true => (⟨i,true⟩,.error .mismatch)
          | some false => (⟨i,false⟩,.borrowed)) := by
  change run ⟨some n,k,b,a⟩ 14 consumeCode (if i = n then 3 else 4)
    {state := ⟨i,false⟩,owns := true,count := n} = _
  simp only [Nat.ne_of_lt lt,↓reduceIte]
  change run ⟨some n,k,b,a⟩ 12 consumeCode (if i < n then 6 else 19)
    {state := ⟨i,false⟩,owns := true,count := n} = _
  simp only [lt,↓reduceIte]
  rcases k with _ | (_|_)
  · rfl
  · rfl
  rcases b with _ | (_|_)
  · rfl
  case some.true => rfl
  rcases a with _ | (_|_) <;> rfl

theorem past_end (bad : n < i) :
    run ⟨some n,none,none,none⟩ 17 consumeCode 0 (init ⟨i,false⟩) =
      some (⟨i,false⟩,.unwind) := by
  change run ⟨some n,none,none,none⟩ 14 consumeCode (if i = n then 3 else 4)
    {state := ⟨i,false⟩,owns := true,count := n} = _
  simp only [Nat.ne_of_gt bad,↓reduceIte]
  change run ⟨some n,none,none,none⟩ 12 consumeCode (if i < n then 6 else 19)
    {state := ⟨i,false⟩,owns := true,count := n} = _
  simp only [Nat.not_lt.mpr (Nat.le_of_lt bad),↓reduceIte]
  rfl

theorem missing_slice (i : Nat) :
    run silent 17 consumeCode 0 (init ⟨i,false⟩) = some (⟨i,false⟩,.unwind) ∧
    run silent 9 finishCode 0 (init ⟨i,false⟩) = some (⟨i,false⟩,.unwind) :=
  ⟨rfl,rfl⟩

theorem end_of_plan (n : Nat) (k b a : Option Bool) :
    run ⟨some n,k,b,a⟩ 17 consumeCode 0 (init ⟨n,false⟩) =
      some (⟨n,true⟩,.error .exhausted) := by
  change run ⟨some n,k,b,a⟩ 14 consumeCode (if n = n then 3 else 4)
    {state := ⟨n,false⟩,owns := true,count := n} = _
  simp only [↓reduceIte]
  rfl

theorem sticky (args : Calls) (i : Nat) :
    run args 17 consumeCode 0 (init ⟨i,true⟩) = some (⟨i,true⟩,.error .exhausted) := rfl

variable {K : Type} [DecidableEq K]
def arguments (ws : List (Write K)) (s : Cursor) (w : Write K) : Calls :=
  let atCursor := ws[s.consumed]?
  ⟨some ws.length,atCursor.map fun r => decide (r.key = w.key),
    atCursor.map fun r => decide (r.before ≠ w.before),
    atCursor.map fun r => decide (r.after ≠ w.after)⟩

def answer : Probe K → Answer
  | .refused e s => (s,.error e)
  | .borrowed _ j => (⟨j,false⟩,.borrowed)

def takePermit (ws : List (Write K)) (s : Cursor) (w : Write K) :=
  run (arguments ws s w) 17 consumeCode 0 (init s)

variable {ws : List (Write K)} {s : Cursor}

theorem consumed (w : Write K) (bound : s.consumed ≤ ws.length) :
    takePermit ws s w = some (answer (WritePermits.consume ws s w)) := by
  obtain ⟨j,failed⟩ := s
  cases failed with
  | true => rfl
  | false =>
    change j ≤ ws.length at bound
    rcases Nat.eq_or_lt_of_le bound with last | lt
    · subst j
      unfold takePermit arguments
      rw [end_of_plan]
      simp [WritePermits.consume,WritePermits.matching,answer]
    · unfold takePermit arguments
      rw [probe lt]
      by_cases key : ws[j].key = w.key
      · by_cases b : ws[j].before = w.before
        · by_cases a : ws[j].after = w.after <;>
            simp [WritePermits.consume,WritePermits.matching,answer,
              List.getElem?_eq_getElem lt,key,b,a]
        · simp [WritePermits.consume,WritePermits.matching,answer,
            List.getElem?_eq_getElem lt,key,b]
      · simp [WritePermits.consume,WritePermits.matching,answer,
          List.getElem?_eq_getElem lt,key]

/-- A failed acquisition leaves its poison in the plan. On a successful
borrow the owner either calls applied or drops the outstanding permit. -/
def one (ws : List (Write K)) (s : Cursor) (act : Attempt K) : Option Cursor := do
  let (u,t) ← takePermit ws s act.write
  match t with
  | .error _ => some u
  | .borrowed =>
    let (v,r) ← run silent 6 (if act.applied then applyCode else dropCode) 0 (init u)
    match r with
    | .ok => some v
    | _ => none
  | _ => none

theorem advance {a : Attempt K} (width : ws.length < 2^64) (bound : s.consumed ≤ ws.length) :
    one ws s a = some (WritePermits.step ws s a) := by
  unfold one
  rw [consumed a.write bound]
  unfold WritePermits.step
  cases h : WritePermits.consume ws s a.write with
  | refused e u => rfl
  | borrowed w j =>
    have lt : j < ws.length := by
      unfold WritePermits.consume WritePermits.matching at h
      split at h
      · contradiction
      split at h
      · contradiction
      next hit =>
        split at h
        · cases h
          exact (List.getElem?_eq_some_iff.mp hit).choose
        · contradiction
    cases a.applied with
    | false => rfl
    | true =>
      have ack := acknowledged (⟨j,false⟩ : Cursor) (by simp;omega)
      change (run silent 6 applyCode 0 (init ⟨j,false⟩)).bind
        (fun p => match p.2 with | .ok => some p.1 | _ => none) = _
      rw [ack]
      rfl

def steps (ws : List (Write K)) (s : Cursor) : List (Attempt K) → Option Cursor
  | [] => some s
  | a::rest => (one ws s a).bind fun u => steps ws u rest

theorem simulation (width : ws.length < 2^64) (bound : s.consumed ≤ ws.length)
    (xs : List (Attempt K)) : steps ws s xs = some (WritePermits.run ws s xs) := by
  induction xs generalizing s with
  | nil => rfl
  | cons a xs ih =>
    rw [steps,advance width bound,Option.bind_some,WritePermits.run]
    exact ih (WritePermits.bounded bound [a])

def status : Option Error → Tag
  | none => .ok
  | some e => .error e

def finish (n : Nat) (s : Cursor) :=
  run {silent with length := some n} 9 finishCode 0 (init s)

omit [DecidableEq K] in
theorem finished (writes : List (Write K)) (s : Cursor) :
    finish writes.length s = some (s,status (WritePermits.finish writes s)) := by
  obtain ⟨j,failed⟩ := s
  cases failed with
  | true => rfl
  | false =>
    change run {silent with length := some writes.length} 6 finishCode
      (if j ≠ writes.length then 4 else 5)
      {state := ⟨j,false⟩,count := writes.length} = _
    by_cases eq : j = writes.length <;> simp [WritePermits.finish,eq] <;> rfl

def decision (ws : List (Write K)) (xs : List (Attempt K)) : Bool :=
  match (steps ws WritePermits.start xs).bind (finish ws.length) with
  | some (_,.ok) => true
  | _ => false

theorem agreement (xs : List (Attempt K)) (width : ws.length < 2^64) :
    decision ws xs = WritePermits.accepted ws xs := by
  unfold decision WritePermits.accepted
  rw [simulation width (Nat.zero_le _) xs,Option.bind_some,finished ws]
  cases WritePermits.finish ws (WritePermits.run ws WritePermits.start xs) <;> rfl

theorem accepted {xs : List (Attempt K)} (width : ws.length < 2^64) :
    decision ws xs = true ↔ xs.map Attempt.write = ws ∧ ∀ a ∈ xs, a.applied = true := by
  rw [agreement xs width,WritePermits.accepted_iff]

end Fastpq.Security.PermitMir
