/-! Translation validation for FASTPQ normal-return control flow.

The input is a typed projection of rustc blocks. Each register holds the
success bit of a Result or ControlFlow, or the zero test of a comparison.
Nonbranching operations on data (including drops) take their normal edge.
A site names the callee result at that point, including the round index.
The compiler carries symbolic registers, the interpreter carries concrete
bits. Neither treats a missing register or exhausted fuel as rejection. -/

-- Rust: crates/fastpq_prover/src/backend/deep_engine.rs::fn verify_bound(
-- Rust: crates/fastpq_prover/src/backend/deep_proof.rs::impl DecodedProof {
-- Rust: crates/norito/src/lib.rs::fn decode_canonical_with_limits<

namespace Fastpq.Security.MirTranslation

inductive Site where
  | enter | callbackBody | policy | decoder | decoded | binding | bound
  | size | canonical | count | shape
  | first | dummy | row | alpha | quotient | z | answers | lambda
  | root | beta | last | challenge | queries
  | plans | geometry | ood | authenticate | chains
  | slot | value | header | outer | inner | payload | read | flags | compression
  | badCompression | badEncoding | badTag | dropped | typed | populated | reencode | finish | plain | schema | archive
  | verified | standard | archiveLimit | explicitLimit | slice | length | padding | crc

/-- Stored success bits keep the same polarity through Try::branch,
map_err and a zero discriminant test. An exhausted zip has tag zero. -/
inductive Block where
  | jump (pc : Nat)
  | call (site : Site) (dst pc : Nat)
  | relay (src dst pc : Nat)
  | write (b : Bool) (pc : Nat)
  | next (dst pc : Nat)
  | switch (src yes no : Nat)
  | compare (site : Site) (yes no : Nat)
  | ret
  | invalid

abbrev Code := Nat → Block
abbrev Inputs := Site → Nat → Bool
abbrev Bank (α : Type) := Nat → Option α

def put {α : Type} (m : Bank α) (dst : Nat) (v : Option α) : Bank α :=
  fun k => if k = dst then v else m k

/-- The five mutable challenge slots are zipped with 0u8.. .
The sixth call has no slot and returns None. -/
def run (p : Code) (x : Inputs) : Nat → Nat → Nat → Bank Bool → Option Bool
  | 0, _, _, _ => none
  | n+1, pc, i, m =>
    match p pc with
    | .jump k => run p x n k i m
    | .call s d k => run p x n k i (put m d (some (x s i)))
    | .relay a d k => run p x n k i (put m d (m a))
    | .write b k => run p x n k i (put m 0 (some b))
    | .next d k => run p x n k (i+1) (put m d (some (decide (5 ≤ i))))
    | .switch a y z => (m a).bind fun b => run p x n (if b then y else z) i m
    | .compare s y z => run p x n (if x s i then y else z) i m
    | .ret => m 0
    | .invalid => none

inductive Bit where
  | lit (b : Bool)
  | ask (s : Site) (i : Nat)

def Bit.eval (x : Inputs) : Bit → Bool
  | .lit b => b
  | .ask s i => x s i

inductive Tree where
  | stuck
  | done (v : Bit)
  | test (s : Site) (i : Nat) (yes no : Tree)

/-- Propagate known conditions during lowering, including the iterator bound. -/
def select : Option Bit → Tree → Tree → Tree
  | none, _, _ => .stuck
  | some (.lit b), yes, no => if b then yes else no
  | some (.ask s i), yes, no => .test s i yes no

def lower (p : Code) : Nat → Nat → Nat → Bank Bit → Tree
  | 0, _, _, _ => .stuck
  | n+1, pc, i, m =>
    match p pc with
    | .jump k => lower p n k i m
    | .call s d k => lower p n k i (put m d (some (.ask s i)))
    | .relay a d k => lower p n k i (put m d (m a))
    | .write b k => lower p n k i (put m 0 (some (.lit b)))
    | .next d k => lower p n k (i+1) (put m d (some (.lit (decide (5 ≤ i)))))
    | .switch a y z => select (m a) (lower p n y i m) (lower p n z i m)
    | .compare s y z => .test s i (lower p n y i m) (lower p n z i m)
    | .ret => ((m 0).map Tree.done).getD .stuck
    | .invalid => .stuck

def Tree.eval (x : Inputs) : Tree → Option Bool
  | .stuck => none
  | .done b => some (b.eval x)
  | .test s i y z => if x s i then y.eval x else z.eval x

def readBank (x : Inputs) (m : Bank Bit) : Bank Bool := fun r => (m r).map (Bit.eval x)

theorem read_put (x : Inputs) (m : Bank Bit) (r : Nat) (b : Option Bit) :
    readBank x (put m r b) = put (readBank x m) r (b.map (Bit.eval x)) := by
  funext k
  simp only [readBank,put]
  split <;> rfl

/-- Every lowered decision has the same result as register execution,
including ill-formed or cyclic code and every fuel bound. -/
theorem correct (p : Code) (x : Inputs) (n pc i : Nat) (m : Bank Bit) :
    (lower p n pc i m).eval x = run p x n pc i (readBank x m) := by
  induction n generalizing pc i m with
  | zero => rfl
  | succ n ih =>
    rw [lower,run]
    cases p pc with
    | invalid => rfl
    | ret => simp only [readBank]; cases m 0 <;> rfl
    | jump => exact ih _ _ _
    | call | relay | write | next => simp only [ih,read_put]; rfl
    | compare s y z => simp only [Tree.eval,ih]; cases x s i <;> rfl
    | switch a y z =>
      change (select (m a) _ _).eval x =
        ((m a).map (Bit.eval x)).bind _
      cases m a with
      | none => rfl
      | some v =>
        cases v with
        | lit b => cases b <;> exact ih _ _ _
        | ask s j =>
          simp only [select,Tree.eval,Bit.eval,Option.map_some,Option.bind_some,ih]
          cases x s j <;> rfl

abbrev start (p : Code) (x : Inputs) := run p x 256 0 0 (fun _ => none)
def compile (p : Code) := lower p 256 0 0 (fun _ => none)

theorem execute (p : Code) (x : Inputs) : start p x = (compile p).eval x :=
  (correct p x 256 0 0 (fun _ => none)).symm

end Fastpq.Security.MirTranslation
