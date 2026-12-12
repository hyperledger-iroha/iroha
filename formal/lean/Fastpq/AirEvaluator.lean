import Fastpq.OpeningPrivacy
import Fastpq.ColumnLayout

/-! Arithmetic of the fixed transfer AIR after canonical decoding. Hash slots use the
supplied topologically ordered compiled ledger. The SMT slots use the source equations
and their fixed offsets. The q77 verifier weights every slot with its own challenge. -/

-- Rust: crates/fastpq_prover/src/backend/air_expression.rs::enum Node
-- Rust: crates/fastpq_prover/src/backend/compact_hash_quotient.rs::fn evaluate_masks_with_scratch<
-- Rust: crates/fastpq_prover/src/backend/compact_hash_quotient.rs::fn canonical_inputs<
-- Rust: crates/fastpq_prover/src/backend/compact_hash_quotient.rs::fn mask_values<
-- Rust: crates/fastpq_prover/src/backend/compact_hash_quotient.rs::fn evaluate<F: IntegerAirField>(&self, prefixes:
-- Rust: crates/fastpq_prover/src/backend/compact_public_columns.rs::const PUBLIC_COLUMNS:
-- Rust: crates/fastpq_prover/src/backend/compact_public_columns.rs::fn reconstruct_at<
-- Rust: crates/fastpq_prover/src/backend/compact_smt_quotient.rs::fn input_bit<
-- Rust: crates/fastpq_prover/src/backend/compact_smt_quotient.rs::fn input_limb<
-- Rust: crates/fastpq_prover/src/backend/compact_smt_quotient.rs::fn numerators<
-- Rust: crates/fastpq_prover/src/backend/compact_transfer_air.rs::fn combined_slots<
-- Rust: crates/fastpq_prover/src/backend/deep_geometry.rs::fn check_ood(
-- Rust: crates/fastpq_prover/src/backend/deep_masked_quotient.rs::fn build(

-- Rust: crates/fastpq_prover/src/backend/compact_hash_quotient.rs::const PERIOD:
-- Rust: crates/fastpq_prover/src/backend/compact_hash_quotient.rs::const LOCAL_SLOTS:
-- Rust: crates/fastpq_prover/src/backend/compact_hash_quotient.rs::const TRANSITION_SLOTS:
-- Rust: crates/fastpq_prover/src/backend/compact_hash_quotient.rs::fn compile()
-- Rust: crates/fastpq_prover/src/gadgets/compact_trace_columns.rs::fn hash_row_cells<
-- Rust: crates/fastpq_prover/src/gadgets/compact_trace_columns.rs::fn hash_row_from_cells<
-- Rust: crates/fastpq_prover/src/gadgets/compact_trace_columns.rs::fn smt_row_from_cells<
-- Rust: crates/fastpq_prover/src/backend/compact_smt_quotient.rs::fn port_mask(
-- Rust: crates/fastpq_prover/src/backend/compact_smt_quotient.rs::const RESIDUE_COUNT:
-- Rust: crates/fastpq_prover/src/backend/compact_smt_quotient.rs::const FIXED_COLUMN_COUNT:
-- Rust: crates/fastpq_prover/src/backend/compact_smt_quotient.rs::const NODE_DOMAIN:
-- Rust: crates/fastpq_prover/src/backend/compact_smt_quotient.rs::const EXPORT_PHASE:
-- Rust: crates/fastpq_prover/src/backend/compact_smt_quotient.rs::const PORT_MASKS:
-- Rust: crates/fastpq_prover/src/backend/compact_smt_quotient.rs::const OLD_EXPORT:
-- Rust: crates/fastpq_prover/src/backend/compact_smt_quotient.rs::const NEW_EXPORT:
-- Rust: crates/fastpq_prover/src/backend/compact_smt_quotient.rs::const SIBLING_FREE:
-- Rust: crates/fastpq_prover/src/backend/compact_smt_quotient.rs::const UPDATE_RESET:
-- Rust: crates/fastpq_prover/src/backend/compact_smt_quotient.rs::const FINAL_ROW:
-- Rust: crates/fastpq_prover/src/backend/compact_smt_quotient.rs::const LEAF_ROWS:
-- Rust: crates/fastpq_prover/src/backend/compact_smt_quotient.rs::const OLD_ROOT_ROWS:
-- Rust: crates/fastpq_prover/src/backend/compact_smt_quotient.rs::const FINAL_EXPORT:
-- Rust: crates/fastpq_prover/src/backend/compact_smt_quotient.rs::const FIRST_ROW:
-- Rust: crates/fastpq_prover/src/backend/compact_smt_quotient.rs::const OLD_LEAVES:
-- Rust: crates/fastpq_prover/src/backend/compact_smt_quotient.rs::const NEW_LEAVES:
-- Rust: crates/fastpq_prover/src/backend/compact_smt_quotient.rs::const DOMAIN_SLOT:
-- Rust: crates/fastpq_prover/src/backend/compact_smt_quotient.rs::const MARKER_SLOT:
-- Rust: crates/fastpq_prover/src/backend/compact_smt_quotient.rs::const PORT_SLOT:
-- Rust: crates/fastpq_prover/src/backend/compact_smt_quotient.rs::const LEAF_SLOT:
-- Rust: crates/fastpq_prover/src/backend/compact_smt_quotient.rs::const SOURCE_ROOT_SLOT:
-- Rust: crates/fastpq_prover/src/backend/compact_smt_quotient.rs::const OLD_ROOT_SLOT:
-- Rust: crates/fastpq_prover/src/backend/compact_smt_quotient.rs::const FINAL_ROOT_SLOT:
-- Rust: crates/fastpq_prover/src/backend/compact_smt_quotient.rs::const START_CARRY_SLOT:
-- Rust: crates/fastpq_prover/src/backend/compact_smt_quotient.rs::const OLD_CARRY_SLOT:
-- Rust: crates/fastpq_prover/src/backend/compact_smt_quotient.rs::const NEW_CARRY_SLOT:
-- Rust: crates/fastpq_prover/src/backend/compact_smt_quotient.rs::const SIBLING_CARRY_SLOT:

namespace Fastpq.AirEvaluator
open Lean.Grind Fastpq.OpeningPrivacy
attribute [local instance] Semiring.natCast
variable {F : Type u} {K : Type v} [Field F] [Field K]

/-- The verifier collects local hash, transition hash, then SMT residues. -/
def ordered (localSlots : Fin 597 → A) (edges : Fin 83 → A) (smt : Fin 243 → A) : List A :=
  List.ofFn localSlots ++ List.ofFn edges ++ List.ofFn smt

theorem ordered_map (f : A → A') (l : Fin 597 → A) (e : Fin 83 → A) (s : Fin 243 → A) :
    ordered (f ∘ l) (f ∘ e) (f ∘ s) = (ordered l e s).map f := by
  simp only [ordered, List.map_append, List.map_ofFn]

/-- Each alpha belongs to the residue at the same index. -/
def mix (alphas residues : List K) : K :=
  (residues.zip alphas).foldl (fun z p => z + p.1 * p.2) 0

/-- The producer multiplies each extension coefficient by a base residue. -/
def mixBase (m : Map F K) (alphas : List K) (residues : List F) : K :=
  (residues.zip alphas).foldl (fun z p => z + p.2 * m.apply p.1) 0

theorem mixBase_eq (m : Map F K) (alphas : List K) (residues : List F) :
    mixBase m alphas residues = mix alphas (residues.map m.apply) := by
  suffices h : ∀ (a : List K) (r : List F) (v : K),
      (r.zip a).foldl (fun z p => z + p.2 * m.apply p.1) v =
      ((r.map m.apply).zip a).foldl (fun z p => z + p.1 * p.2) v from h _ _ _
  intro a r
  induction r generalizing a with
  | nil => simp
  | cons c r ih =>
    cases a with
    | nil => simp
    | cons b a =>
      intro v
      simp only [List.zip_cons_cons, List.map_cons, List.foldl_cons, CommSemiring.mul_comm b]
      exact ih _ _

private theorem mapSub (m : Map F K) (a b : F) : m.apply (a-b) = m.apply a - m.apply b := by
  have h := m.add (a-b) b
  rw [show a-b+b = a by grind] at h
  grind

private theorem mapNat (m : Map F K) (n : Nat) : m.apply (n:F) = (n:K) := by
  induction n with
  | zero => simpa only [Semiring.natCast_zero] using m.zero
  | succ n ih => simp only [Semiring.natCast_succ, m.add, ih, m.one]

private theorem mapSum (m : Map F K) (f : I → F) (xs : List I) (v : F) :
    xs.foldl (fun z i => z + m.apply (f i)) (m.apply v) =
      m.apply (xs.foldl (fun z i => z + f i) v) := by
  induction xs generalizing v with
  | nil => rfl
  | cons i xs ih => simp only [List.foldl_cons, ← m.add, ih]

/-- Runtime values of verifier-known columns at both points, and of the fixed
phase and sparse selectors at the current point. -/
structure Inputs (A : Type u) where
  publicCurrent : Fin 41 → A
  publicNext : Fin 41 → A
  phases : Fin 512 → A
  sparse : Fin 49 → A

def Inputs.map (s : Inputs A) (f : A → A') : Inputs A' :=
  ⟨f ∘ s.publicCurrent, f ∘ s.publicNext, f ∘ s.phases, f ∘ s.sparse⟩

/-- Inverse of the retained projection. The omitted index intervals are
32..35, 53..63, and 276..301, all inclusive. -/
def reconstruct (r : Fin 301 → A) (p : Fin 41 → A) (i : Fin 342) : A :=
  PublicColumns.reconstruct p r i

theorem reconstruct_map (f : A → A') (r : Fin 301 → A) (p : Fin 41 → A) (i : Fin 342) :
    reconstruct (f ∘ r) (f ∘ p) i = f (reconstruct r p i) :=
  congrFun (PublicColumns.reconstruct_map f p r) i

def hashInput (cur next : Fin 342 → A) (i : Fin 620) : A :=
  if h : i.val < 310 then cur ⟨i.val, by omega⟩ else next ⟨i.val-310, by omega⟩

/-- The index of each arithmetic operand precedes its consumer in the emitted graph. -/
inductive Node (n : Nat) where
  | constant (word : UInt64)
  | input (i : Fin 620)
  | add (a b : Fin n)
  | sub (a b : Fin n)
  | mul (a b : Fin n)

inductive Program : Nat → Type where
  | empty : Program 0
  | emit {n} (p : Program n) (node : Node n) : Program (n+1)

private inductive Cell (A : Type u) where
  | literal (w : UInt64)
  | value (x : A)

private def Cell.read : Cell F → F
  | .literal w => (w.toNat:F)
  | .value x => x

private def Cell.map (f : A → A') : Cell A → Cell A'
  | .literal w => .literal w
  | .value x => .value (f x)

private theorem mapRead (m : Map F K) (v : Cell F) : (v.map m.apply).read = m.apply v.read := by
  cases v with
  | literal w => exact (mapNat m w.toNat).symm
  | value => rfl

/-- The two constant-operand fast paths scale the other operand by the embedded word. -/
private def product : Cell F → Cell F → F
  | .literal w, b => b.read * (w.toNat:F)
  | a, .literal w => a.read * (w.toNat:F)
  | .value a, .value b => a*b

private theorem product_spec (a b : Cell F) : product a b = a.read*b.read := by
  cases a <;> cases b <;> simp only [product, Cell.read] <;> apply CommSemiring.mul_comm

private def step (input : Fin 620 → F) (reg : Fin n → Cell F) : Node n → Cell F
  | .constant w => .literal w
  | .input i => .value (input i)
  | .add i j => .value ((reg i).read + (reg j).read)
  | .sub i j => .value ((reg i).read - (reg j).read)
  | .mul i j => .value (product (reg i) (reg j))

private def registers (input : Fin 620 → F) : {n : Nat} → Program n → Fin n → Cell F
  | _, .empty => Fin.elim0
  | _, .emit p n => let prev := registers input p; Fin.lastCases (step input prev n) prev

private def directStep (input : Fin 620 → F) (prev : Fin n → F) : Node n → F
  | .constant w => (w.toNat : F)
  | .input i => input i
  | .add i j => prev i + prev j
  | .sub i j => prev i - prev j
  | .mul i j => prev i * prev j

/-- Interpret the source nodes using ordinary field operations at every register. -/
def Program.denote (input : Fin 620 → F) : {n : Nat} → Program n → Fin n → F
  | _, .empty => Fin.elim0
  | _, .emit p node => let prev := denote input p; Fin.lastCases (directStep input prev node) prev

/-- The compiled evaluator takes the base-scalar path whenever a multiplication
operand was emitted as a literal. -/
def Program.execute (input : Fin 620 → F) (p : Program n) (i : Fin n) : F :=
  (registers input p i).read

theorem graph_correct (input : Fin 620 → F) (p : Program n) (i : Fin n) :
    Program.execute input p i = Program.denote input p i := by
  induction p with
  | empty => exact i.elim0
  | emit p node ih =>
    induction i using Fin.lastCases with
    | cast j => simpa only [Program.execute, Program.denote, registers, Fin.lastCases_castSucc] using ih j
    | last =>
      simp only [Program.execute, Program.denote, registers, Fin.lastCases_last]
      cases node <;> simp only [step, directStep, Cell.read, product_spec, ← ih, Program.execute]

private theorem step_map (m : Map F K) (input : Fin 620 → F) (r : Fin n → Cell F) (node : Node n) :
    step (m.apply ∘ input) (fun i => (r i).map m.apply) node = (step input r node).map m.apply := by
  cases node <;> simp only [step, product_spec, mapRead, Function.comp_apply] <;>
    simp only [Cell.map, m.add, mapSub, m.mul]

private theorem registers_map (m : Map F K) (input : Fin 620 → F) (p : Program n) (i : Fin n) :
    registers (m.apply ∘ input) p i = (registers input p i).map m.apply := by
  induction p with
  | empty => exact i.elim0
  | emit p node ih =>
    induction i using Fin.lastCases with
    | last => simp only [registers, Fin.lastCases_last]; rw [funext ih, step_map]
    | cast i => simpa only [registers, Fin.lastCases_castSucc] using ih i

abbrev Run := Fin 513 × Fin 513

/-- Compiled concrete ledger data. Hash slots record pairs of expression and mask IDs.
Each mask is a sequence of half-open phase runs in the 512-phase cycle. -/
structure Ledger where
  count : Nat
  program : Program count
  masks : List (List Run)
  localTerms : Fin 597 → List (Fin count × Fin masks.length)
  edgeTerms : Fin 83 → List (Fin count × Fin masks.length)

def phasePrefix (phases : Fin 512 → F) (i : Fin 513) : F :=
  ((List.finRange 512).take i.val).foldl (fun z j => z + phases j) 0

def maskValue (phases : Fin 512 → F) (runs : List Run) : F :=
  runs.foldl (fun s r => s + (phasePrefix phases r.2 - phasePrefix phases r.1)) 0

private theorem mask_map (m : Map F K) (phases : Fin 512 → F) (runs : List Run) :
    maskValue (m.apply ∘ phases) runs = m.apply (maskValue phases runs) := by
  have h (i : Fin 513) : phasePrefix (m.apply ∘ phases) i = m.apply (phasePrefix phases i) := by
    simpa only [phasePrefix, Function.comp_apply, m.zero] using
      (mapSum m phases ((List.finRange 512).take i.val) 0)
  simp only [maskValue, h, ← mapSub]
  simpa only [m.zero] using mapSum m (fun r : Run => phasePrefix phases r.2 - phasePrefix phases r.1) runs 0

def slot (l : Ledger) (input : Fin 620 → F) (phases : Fin 512 → F)
    (terms : List (Fin l.count × Fin l.masks.length)) : F :=
  terms.foldl (fun s t => s + (registers input l.program t.1).read * maskValue phases l.masks[t.2]) 0

private theorem slot_map (m : Map F K) (l : Ledger) (input : Fin 620 → F) (phases : Fin 512 → F)
    (terms : List (Fin l.count × Fin l.masks.length)) :
    slot l (m.apply ∘ input) (m.apply ∘ phases) terms = m.apply (slot l input phases terms) := by
  simp only [slot, registers_map, mapRead, mask_map, ← m.mul]
  simpa only [m.zero] using mapSum m
    (fun t : Fin l.count × Fin l.masks.length =>
      (registers input l.program t.1).read * maskValue phases l.masks[t.2]) terms 0

/-- The two digest values read as public word constants by the SMT equations. -/
structure Statement where
  oldRoot : Fin 8 → UInt32
  newRoot : Fin 8 → UInt32

inductive Expr where
  | literal (n : Nat)
  | cur (i : Fin 342)
  | next (i : Fin 342)
  | phase (i : Fin 512)
  | known (i : Fin 49)
  | plus (a b : Expr)
  | minus (a b : Expr)
  | times (a b : Expr)

private instance : Add Expr := ⟨Expr.plus⟩
private instance : Sub Expr := ⟨Expr.minus⟩
private instance : Mul Expr := ⟨Expr.times⟩

def interpret (s : Inputs F) (c n : Fin 342 → F) : Expr → F
  | .literal v => (v:F)
  | .cur i => c i
  | .next i => n i
  | .phase i => s.phases i
  | .known i => s.sparse i
  | .plus a b => interpret s c n a + interpret s c n b
  | .minus a b => interpret s c n a - interpret s c n b
  | .times a b => interpret s c n a * interpret s c n b

private theorem interpret_map (m : Map F K) (s : Inputs F) (c n : Fin 342 → F) (e : Expr) :
    interpret (s.map m.apply) (m.apply ∘ c) (m.apply ∘ n) e = m.apply (interpret s c n e) := by
  induction e <;> simp only [interpret, mapNat, m.add, mapSub, m.mul, *] <;> rfl

def inputBit (row : Fin 342 → Expr) (byte : Fin 24) (bit : Fin 8) : Expr :=
  row ⟨80+8*byte.val+bit.val, by omega⟩

def limbBit (offset : Fin 24) (bit : Fin 32) : Expr :=
  let b := offset.val + bit.val/8
  let row := if b < 24 then Expr.cur else Expr.next
  inputBit row ⟨b%24, by omega⟩ ⟨bit.val%8, by omega⟩

def pack (offset : Fin 24) (p : Expr × Nat) (bit : Fin 32) : Expr × Nat :=
  (p.1 + limbBit offset bit * Expr.literal p.2, p.2+p.2)

/-- The 32-bit little-endian window can cross from the current row into the next. -/
def inputLimb (offset : Fin 24) : Expr :=
  ((List.finRange 32).foldl (pack offset) (.literal 0, 1)).1

/-- Folding literal weights while constructing expressions agrees with the Rust
loop which starts at one and doubles the weight inside the field on every step. -/
private theorem inputLimb_spec (s : Inputs F) (c n : Fin 342 → F) (o : Fin 24) :
    interpret s c n (inputLimb o) = ((List.finRange 32).foldl (fun (p : F × F) bit =>
      (p.1 + interpret s c n (limbBit o bit)*p.2, p.2+p.2)) (0,1)).1 := by
  have loop (bits : List (Fin 32)) (e : Expr) (w : Nat) :
      interpret s c n ((bits.foldl (pack o) (e,w)).1) =
        (bits.foldl (fun (p : F × F) bit => (p.1 + interpret s c n (limbBit o bit)*p.2, p.2+p.2))
          (interpret s c n e, (w:F))).1 := by
    induction bits generalizing e w with
    | nil => rfl
    | cons b bits ih =>
      simp only [List.foldl_cons, pack]
      rw [ih, Semiring.natCast_add]
      rfl
  simpa only [inputLimb, interpret, Semiring.natCast_zero, Semiring.natCast_one]
    using loop (List.finRange 32) (.literal 0) 1

def portConstraint (port : Fin 2) (limb : Fin 8) : Expr :=
  let start := 19 + 32*port.val + 4*limb.val
  let phase := start/24
  have hp : phase < 4 := by dsimp [phase, start]; omega
  let mask (source : Fin 3) := Expr.known ⟨12*port.val+3*phase+source.val, by omega⟩
  Expr.phase ⟨phase, by omega⟩ * inputLimb ⟨start%24, by omega⟩ -
    mask 0 * Expr.cur ⟨310+limb.val, by omega⟩ -
    mask 1 * Expr.cur ⟨318+limb.val, by omega⟩ -
    mask 2 * Expr.cur ⟨326+limb.val, by omega⟩

/-- Stable slot indices of compact_smt_quotient::numerators, including the
83-byte node tag, two marker bits, child ports, root and carry constraints. -/
def smtExpr (s : Statement) (slotId : Fin 243) : Expr :=
  let i := slotId.val
  if i = 0 then
    let executing := (List.finRange 408).foldl (fun e p =>
      e + Expr.phase ⟨p.val, by omega⟩) (Expr.literal 0)
    executing * (Expr.cur 300 - Expr.literal 83)
  else if h : i < 153 then
    let byte := (i-1)/8
    let bit := (i-1)%8
    have tagSize : "fastpq:v1:smt:node|".toList.length = 19 := by decide
    let tag := ("fastpq:v1:smt:node|".toList[byte]'(by rw [tagSize]; dsimp [byte]; omega)).toNat
    Expr.phase 0 * (inputBit .cur ⟨byte, by dsimp [byte]; omega⟩ ⟨bit, by dsimp [bit]; omega⟩ -
      Expr.literal ((tag >>> bit) % 2))
  else if i < 155 then
    let marker := if i = 153 then 50 else 82
    Expr.phase ⟨marker/24, by dsimp [marker]; split <;> decide⟩ *
      (inputBit .cur ⟨marker%24, by omega⟩ 0 - Expr.literal 1)
  else if h : i < 171 then
    portConstraint ⟨(i-155)/8, by omega⟩ ⟨(i-155)%8, by omega⟩
  else
    let limb : Fin 8 := ⟨(i-171)%8, by omega⟩
    let old : Fin 342 := ⟨310+limb.val, by omega⟩
    let newChild : Fin 342 := ⟨318+limb.val, by omega⟩
    let sibling : Fin 342 := ⟨326+limb.val, by omega⟩
    let root : Fin 342 := ⟨334+limb.val, by omega⟩
    let digest : Fin 342 := ⟨302+limb.val, by omega⟩
    let edge := Expr.literal 1 - Expr.known 28
    let ordinary := edge - Expr.known 27
    if i < 179 then Expr.known 29 * Expr.cur old - Expr.known ⟨33+limb.val, by omega⟩
    else if i < 187 then Expr.known 29 * Expr.cur newChild - Expr.known ⟨41+limb.val, by omega⟩
    else if i < 195 then Expr.known 32 * (Expr.cur root - Expr.literal (s.oldRoot limb).toNat)
    else if i < 203 then Expr.known 30 * (Expr.cur old - Expr.cur root)
    else if i < 211 then Expr.known 31 * Expr.cur digest + Expr.known 28 * Expr.cur newChild -
      (Expr.known 31 + Expr.known 28) * Expr.literal (s.newRoot limb).toNat
    else if i < 219 then edge * Expr.next root - ordinary * Expr.cur root - Expr.known 27 * Expr.cur newChild
    else if i < 227 then ordinary * (Expr.next old - Expr.cur old) +
      Expr.known 24 * (Expr.cur old - Expr.cur digest)
    else if i < 235 then ordinary * (Expr.next newChild - Expr.cur newChild) +
      Expr.known 25 * (Expr.cur newChild - Expr.cur digest)
    else (Expr.literal 1 - Expr.known 26) * (Expr.next sibling - Expr.cur sibling)

/-- The ordered complete AIR vector on two retained openings and the fixed columns. -/
def residues (l : Ledger) (statement : Statement) (s : Inputs F) (c n : Fin 301 → F) : List F :=
  let cur := reconstruct c s.publicCurrent
  let next := reconstruct n s.publicNext
  let hash := slot l (hashInput cur next) s.phases
  ordered (hash ∘ l.localTerms) (hash ∘ l.edgeTerms) (interpret s cur next ∘ smtExpr statement)

theorem residues_length (l : Ledger) (statement : Statement) (s : Inputs F) (c n : Fin 301 → F) :
    (residues l statement s c n).length = 923 := by
  simp only [residues, ordered, List.length_append, List.length_ofFn]

/-- Every slot, including fixed-mask multiplications and public SMT constants,
commutes with the embedding of the base field. -/
theorem residues_map (m : Map F K) (l : Ledger) (statement : Statement) (s : Inputs F)
    (c n : Fin 301 → F) :
    residues l statement (s.map m.apply) (m.apply ∘ c) (m.apply ∘ n) =
      (residues l statement s c n).map m.apply := by
  let cur := reconstruct c s.publicCurrent
  let next := reconstruct n s.publicNext
  have hc : reconstruct (m.apply ∘ c) (m.apply ∘ s.publicCurrent) = m.apply ∘ cur :=
    funext (fun i => reconstruct_map _ _ _ i)
  have hn : reconstruct (m.apply ∘ n) (m.apply ∘ s.publicNext) = m.apply ∘ next :=
    funext (fun i => reconstruct_map _ _ _ i)
  have inputs : hashInput (m.apply ∘ cur) (m.apply ∘ next) = m.apply ∘ hashInput cur next := by
    funext i
    simp only [hashInput, Function.comp_apply]
    split <;> rfl
  unfold residues
  simp only [Inputs.map, hc, hn, inputs, ← ordered_map]
  congr 1
  · funext i; exact slot_map m l _ _ _
  · funext i; exact slot_map m l _ _ _
  · funext i; exact interpret_map m s cur next _

/-- For all 923 in-order challenge coefficients, the numerator produced by
evaluating a base-field stripe agrees with the extension-field verifier at the
embedded rows and fixed data. -/
theorem numerator_eq (m : Map F K) (l : Ledger) (statement : Statement) (s : Inputs F)
    (c n : Fin 301 → F) (alphas : Fin 923 → K) :
    mixBase m (List.ofFn alphas) (residues l statement s c n) =
      mix (List.ofFn alphas) (residues l statement (s.map m.apply) (m.apply ∘ c) (m.apply ∘ n)) := by
  rw [mixBase_eq, residues_map]

end Fastpq.AirEvaluator
