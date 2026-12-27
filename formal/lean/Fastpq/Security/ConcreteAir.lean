import Fastpq.Security.StatementVerifier

/-! Import the compiler's register stream and the ungrouped equation
indices of all 512 phases. Each instruction is checked against its
actual predecessor count. The degree cache certifies the same program
whose operands and phase selections the importer returns. -/

-- Rust: crates/fastpq_prover/src/backend/air_expression.rs::enum Node
-- Rust: crates/fastpq_prover/src/backend/air_expression.rs::impl Builder {
-- Rust: crates/fastpq_prover/src/backend/compact_hash_quotient.rs::fn compile()
-- Rust: crates/fastpq_prover/src/backend/compact_hash_quotient.rs::fn group_phase<
-- Rust: crates/fastpq_prover/src/backend/compact_hash_quotient.rs::fn evaluate_masks_with_scratch<
-- Rust: crates/fastpq_prover/src/backend/compact_transfer_air.rs::fn evaluate_at<
-- Rust: crates/fastpq_prover/src/backend/compact_transfer_air.rs::fn combined_slots<
-- Rust: crates/fastpq_prover/src/gadgets/compact_blake2b_air.rs::fn local_residues<
-- Rust: crates/fastpq_prover/src/gadgets/compact_blake2b_air.rs::fn transition_residues<
-- Rust: crates/fastpq_prover/src/gadgets/compact_trace_columns.rs::fn hash_row_from_cells<

namespace Fastpq.Security.ConcreteAir
open Lean.Grind AirEvaluator HashLedger
attribute [local instance] Semiring.natCast

inductive Op where
  | literal (value : UInt64)
  | input (column : Nat)
  | add (left right : Nat)
  | sub (left right : Nat)
  | mul (left right : Nat)
  deriving DecidableEq, Repr

def encode : Node n → Op
  | .constant w => .literal w
  | .input i => .input i.val
  | .add a b => .add a.val b.val
  | .sub a b => .sub a.val b.val
  | .mul a b => .mul a.val b.val

def operands : {n : Nat} → Program n → List Op
  | _,.empty => []
  | _,.emit p op => operands p ++ [encode op]

private def index (n k : Nat) : Option (Fin n) :=
  if h : k < n then some ⟨k,h⟩ else none

def readNode (n : Nat) : Op → Option (Node n)
  | .literal w => some (.constant w)
  | .input i => (index 620 i).map Node.input
  | .add a b => do return .add (← index n a) (← index n b)
  | .sub a b => do return .sub (← index n a) (← index n b)
  | .mul a b => do return .mul (← index n a) (← index n b)

theorem read_exact {n : Nat} {op : Op} {node : Node n} (h : readNode n op = some node) :
    encode node = op := by
  cases op <;> simp only [readNode,index,bind,pure] at h
  all_goals repeat' split at h
  all_goals first | contradiction | cases h; rfl

/-- The degree vector grows with the typed graph, one entry per node. -/
structure Builder where
  count : Nat
  code : Program count
  degrees : Vector Nat count
  exactDegree : ∀ i : Fin count, degrees[i.val] = QuadraticLedger.degree code i

def empty : Builder := ⟨0,.empty,#v[],fun i => i.elim0⟩

def emit (b : Builder) (node : Node b.count) : Builder where
  count := b.count+1
  code := .emit b.code node
  degrees := b.degrees.push (QuadraticLedger.step (fun i => b.degrees[i.val]) node)
  exactDegree := by
    intro i
    induction i using Fin.lastCases with
    | cast j =>
      simp only [Fin.val_castSucc,Vector.getElem_push_lt j.isLt,QuadraticLedger.degree,
        Fin.lastCases_castSucc,b.exactDegree]
    | last =>
      simp only [Fin.val_last,Vector.getElem_push_eq,QuadraticLedger.degree,
        Fin.lastCases_last,b.exactDegree]

def append (b : Builder) (op : Op) := (readNode b.count op).map (emit b)

theorem built (xs : List Op) (b c : Builder) (ok : xs.foldlM append b = some c) :
    operands c.code = operands b.code ++ xs := by
  induction xs generalizing b with
  | nil => cases ok; simp
  | cons op xs ih =>
    rw [List.foldlM_cons] at ok
    obtain ⟨b',a,tail⟩ := Option.bind_eq_some_iff.mp ok
    obtain ⟨node,h,rfl⟩ := Option.map_eq_some_iff.mp a
    rw [ih _ tail]
    simp only [emit,operands,read_exact h,List.append_assoc,List.singleton_append]

def maximum (b : Builder) :=
  (List.finRange b.count).foldl (fun d i => max d b.degrees[i.val]) 0

theorem maximum_exact (b : Builder) : maximum b = QuadraticLedger.maxDegree b.code := by
  simp only [maximum,QuadraticLedger.maxDegree,b.exactDegree]

/-- One row per phase, with local slots first. Zero marks a missing
expression. Every other entry is one plus the interned expression ID. -/
abbrev Sheet := Array Nat

def position (s : Slot) (p : Fin 512) :=
  p.val * 680 + s.elim (fun i => i.val) (fun i => 597 + i.val)

def selectedId (n : Nat) (sheet : Sheet) : Equations n := fun s p =>
  match sheet[position s p]? with
  | some (id+1) => index n id
  | _ => none

def referenceId (x : Option (Fin n)) := x.elim 0 (fun i => i.val + 1)

def slots : List Slot := (List.finRange 597).map Sum.inl ++ (List.finRange 83).map Sum.inr

def matchesSheet (eqs : Equations n) (sheet : Sheet) : Bool :=
  decide (sheet.size = 512*680) && slots.all (fun s => (List.finRange 512).all fun p =>
    sheet[position s p]? == some (referenceId (eqs s p)))

theorem phase_exact {eqs : Equations n} {sheet : Sheet} (ok : matchesSheet eqs sheet = true)
    (s : Slot) (p : Fin 512) :
    sheet[position s p]? = some (referenceId (eqs s p)) := by
  have mem : s ∈ slots := by cases s <;> simp [slots]
  exact beq_iff_eq.mp (List.all_eq_true.mp (List.all_eq_true.mp
    (Bool.and_eq_true_iff.mp ok).2 s mem) p (List.mem_finRange p))

def load (ops : List Op) (sheet : Sheet) : Option StatementVerifier.Program := do
  let b ← ops.foldlM append empty
  let eqs := selectedId b.count sheet
  if h : maximum b = 2 then
    if matchesSheet eqs sheet then
      return ⟨b.count,b.code,(maximum_exact b).symm.trans h,eqs⟩
    else none
  else none

theorem loaded {ops : List Op} {sheet : Sheet} {h : StatementVerifier.Program}
    (ok : load ops sheet = some h) :
    operands h.code = ops ∧ QuadraticLedger.maxDegree h.code = 2 ∧
      sheet.size = 512*680 ∧ ∀ s p,
      sheet[position s p]? = some (referenceId (h.equations s p)) := by
  unfold load at ok
  obtain ⟨b,run,tail⟩ := Option.bind_eq_some_iff.mp ok
  dsimp only at tail
  split at tail
  · split at tail
    · next valid =>
      cases tail
      exact ⟨built _ _ _ run,(maximum_exact b).symm.trans (by assumption),
        of_decide_eq_true (Bool.and_eq_true_iff.mp valid).1,phase_exact valid⟩
    · contradiction
  · contradiction

/-- The same forward register loop works with exact field operations
and with a concrete modular arithmetic implementation for replay. -/
structure Arithmetic (A : Type) where
  literal : UInt64 → A
  add : A → A → A
  sub : A → A → A
  mul : A → A → A

def execute (a : Arithmetic A) (input : Fin 620 → A) (prev : Vector A n) : Node n → A
  | .constant w => a.literal w
  | .input i => input i
  | .add i j => a.add prev[i.val] prev[j.val]
  | .sub i j => a.sub prev[i.val] prev[j.val]
  | .mul i j => a.mul prev[i.val] prev[j.val]

def registers (a : Arithmetic A) (input : Fin 620 → A) :
    {n : Nat} → Program n → Vector A n
  | _,.empty => #v[]
  | _,.emit p node =>
    let prev := registers a input p
    prev.push (execute a input prev node)

def value (a : Arithmetic A) (reg : Vector A n) (weights : Fin 512 → A) (row : Selected n) : A :=
  (List.finRange 512).foldr (fun p sum => a.add
    ((row p).elim (a.literal 0) (fun i => a.mul reg[i.val] (weights p))) sum) (a.literal 0)

variable {F : Type} [Field F]
def field : Arithmetic F := ⟨fun w => (w.toNat : F),(· + ·),(· - ·),(· * ·)⟩

theorem register_exact (input : Fin 620 → F) (p : Program n) (i : Fin n) :
    (registers field input p)[i.val] = Program.denote input p i := by
  induction p with
  | empty => exact i.elim0
  | emit p op ih =>
    induction i using Fin.lastCases with
    | cast j =>
      simp only [registers,Fin.val_castSucc,Vector.getElem_push_lt j.isLt,
        Program.denote,Fin.lastCases_castSucc,ih]
    | last =>
      simp only [registers,Fin.val_last,Vector.getElem_push_eq,Program.denote,Fin.lastCases_last]
      cases op <;> simp only [execute,ih] <;> rfl

theorem slot_exact (input : Fin 620 → F) (weights : Fin 512 → F)
    (p : Program n) (eqs : Equations n) (s : Slot) :
    evaluateSlot (compile p eqs) input weights s =
      value field (registers field input p) weights (eqs s) := by
  rw [compiled_slot]
  unfold value
  simp only [register_exact]
  have zero : (field : Arithmetic F).literal 0 = 0 := Semiring.natCast_zero
  rw [zero]
  rfl

/-- Keep the 243 SMT equations in their original order. Compute the hash
prefix by direct phase summation over the ungrouped expression array. -/
def evaluate (p : Program n) (sheet : Sheet) (statement : Statement)
    (fixed : Inputs F) (cur next : Fin 301 → F) :=
  let regs := registers field (hashInputs fixed cur next) p
  let hash := fun s => value field regs fixed.phases (selectedId n sheet s)
  let current := reconstruct cur fixed.publicCurrent
  let following := reconstruct next fixed.publicNext
  ordered (hash ∘ Sum.inl) (hash ∘ Sum.inr)
    (interpret fixed current following ∘ smtExpr statement)

omit [Field F] in
private theorem ordered_eq {a b : Fin 597 → F} {c d : Fin 83 → F} {u : Fin 243 → F}
    (localEq : ∀ i, a i = b i) (edgeEq : ∀ i, c i = d i) :
    ordered a c u = ordered b d u := by rw [funext localEq,funext edgeEq]

set_option maxRecDepth 8192 in
set_option maxHeartbeats 1500000 in
theorem residues_exact {ops : List Op} {sheet : Sheet} {h : StatementVerifier.Program}
    (ok : load ops sheet = some h) (statement : Statement)
    (fixed : Inputs F) (cur next : Fin 301 → F) :
    residues (compile h.code h.equations) statement fixed cur next =
      evaluate h.code sheet statement fixed cur next := by
  have eqs : h.equations = selectedId h.count sheet := by
    unfold load at ok
    obtain ⟨b,_,tail⟩ := Option.bind_eq_some_iff.mp ok
    dsimp only at tail
    split at tail
    · split at tail
      · cases tail; rfl
      · contradiction
    · contradiction
  rw [eqs]
  let input := hashInputs fixed cur next
  let eq := selectedId h.count sheet
  have atSlot := slot_exact input fixed.phases h.code eq
  unfold residues evaluate
  dsimp only
  apply ordered_eq
  · intro i
    have result := atSlot (.inl i)
    simp only [evaluateSlot,lookupTerms,Sum.elim_inl,input,eq] at result
    exact result
  · intro i
    have result := atSlot (.inr i)
    simp only [evaluateSlot,lookupTerms,Sum.elim_inr,input,eq] at result
    exact result

open FieldRealization FixedColumnGeometry
noncomputable section

def Pointwise (v : Verifier.Profile Base Extension) (p : Program n)
    (sheet : Sheet) (s : SmtFixedRows.Statement) :=
  ∃ r : Extension → Fin 301 → Extension,
    (∀ x : Base, ∀ i, ∃ b, v.m.apply b = r (v.m.apply x) i) ∧
    ∀ x : Base, x^65536 = 1 →
      ∀ y ∈ evaluate p sheet s.roots (StatementVerifier.inputs v s (v.m.apply x))
        (r (v.m.apply x)) (r (v.m.apply (rotation : Base)*v.m.apply x)), y = 0

theorem predicate {ops : List Op} {sheet : Sheet} {h : StatementVerifier.Program}
    (ok : load ops sheet = some h) (v : Verifier.Profile Base Extension)
    (profile : List UInt8) (s : StatementBinding.Source) :
    Compiled.Satisfiable v.m (StatementVerifier.pub profile h (StatementBinding.label profile s)) ↔
      Pointwise v h.code sheet s.fixed.statement := by
  rw [StatementVerifier.predicate]
  simp only [StatementVerifier.Satisfiable,Pointwise,residues_exact ok] <;> rfl

end
end Fastpq.Security.ConcreteAir
