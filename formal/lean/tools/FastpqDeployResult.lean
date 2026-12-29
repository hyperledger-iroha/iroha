import Std

/-! Normal return from the deploy-profile quantity verifier in the
arm64 archive built at e3ab3bf1dc1a. The byte model starts when the
nested verify call returns into %10. Slots %0, %8, %9 and %10 are
disjoint. Loads and stores use the same byte order. The outer word
is defined on entry, as is the inner discriminant when branched on.
An absent byte is unwritten storage, with no particular bit value.

TODO: derive the definedness, layouts, disjoint allocation and normal
return of the nested call, and relate this IR to the linked image. -/

-- Rust: crates/fastpq_prover/src/backend/offline_compact/execution_effect.rs::pub fn verify_quantity_ordinary_artifact(
-- Rust: crates/fastpq_prover/src/backend/offline_compact.rs::impl From<ArtifactError> for VerificationError
namespace Fastpq.Security.DeployResult
set_option maxHeartbeats 1400000
set_option maxRecDepth 8192

abbrev Image := Nat → Option UInt8
abbrev Store := Nat → Image

def initial (old inner : Image) : Store :=
  fun s => if s = 0 then old else if s = 10 then inner else fun _ => none

/-- The SSA numbers also name temporary byte strings. A scalar load
places its representation in a fresh SSA slot. A store copies those
bytes out. Constant GEPs are represented by offsets on the moves. -/
inductive Op where
  | move (dst first src start size : Nat)
  | minus (dst first size : Nat)
  | clear (slot : Nat)
  deriving DecidableEq, Repr

def put (m : Store) (slot start size : Nat) (data : Image) : Store :=
  fun s => if s = slot then
    fun i => if start ≤ i ∧ i < start + size then data (i - start) else m s i
  else m s

def step (m : Store) : Op → Store
  | .move dst first src start size =>
    put m dst first size (fun i => m src (start + i))
  | .minus dst first size => put m dst first size (fun _ => some 255)
  | .clear slot => fun s => if s = slot then fun _ => none else m s

def exec (m : Store) (ops : List Op) : Store := ops.foldl step m

def entry : List Op := [.move 11 0 10 0 8]

def b13 : List Op :=
  [.move 15 0 10 8 2, .move 9 0 10 10 102, .clear 10, .clear 8]

def b18 : List Op := [.move 8 0 9 0 102]

def b19 : List Op := [.move 8 6 9 6 96]

def b22 : List Op :=
  [.move 0 8 15 0 2, .move 0 10 8 0 102, .minus 0 0 8, .clear 8]

def b25 : List Op :=
  [.move 27 0 10 8 2, .move 9 0 10 10 102, .move 0 112 10 112 360, .clear 10,
   .move 0 10 9 0 102, .move 0 0 11 0 8, .move 0 8 27 0 2]

def ones (x : Image) (offset width : Nat) : Prop :=
  ∀ j : Fin width, x (offset + j.val) = some 255

instance (x : Image) (offset width : Nat) : Decidable (ones x offset width) := by
  unfold ones
  infer_instance

/-- Branch target sequence and final memory at ret void. -/
def run (old inner : Image) : List Nat × Store :=
  let x := exec (initial old inner) entry
  if ones (x 11) 0 8 then
    let y := exec x b13
    if ones (y 15) 0 2 then ([7,13,19,22,33],exec (exec y b19) b22)
    else ([7,13,18,22,33],exec (exec y b18) b22)
  else ([7,25,33],exec x b25)

theorem outer (old inner : Image) :
    ones (exec (initial old inner) entry 11) 0 8 ↔ ones inner 0 8 := by
  unfold ones
  simp [exec,entry,step,put,initial]

theorem nested (old inner : Image) :
    ones (exec (exec (initial old inner) entry) b13 15) 0 2 ↔ ones inner 8 2 := by
  unfold ones
  simp [exec,entry,b13,step,put,initial]

theorem whole (old inner : Image) (tag : ¬ ones inner 0 8) :
    (run old inner).1 = [7,25,33] ∧
    ∀ i, (run old inner).2 0 i = if i < 472 then inner i else old i := by
  simp only [run,outer,tag,ite_false,true_and]
  intro i
  simp [exec,entry,b25,step,put,initial]
  repeat' first | rfl | omega | split
  all_goals congr 1 <;> omega

theorem ordinary (old inner : Image) (tag : ones inner 0 8) (kind : ¬ ones inner 8 2) :
    (run old inner).1 = [7,13,18,22,33] ∧
    ∀ i, (run old inner).2 0 i = if i < 112 then inner i else old i := by
  simp only [run,outer,nested,tag,kind,ite_false,ite_true,true_and]
  intro i
  simp [exec,entry,b13,b18,b22,step,put,initial]
  by_cases head : i < 8
  · have byte : inner i = some 255 := by simpa using tag ⟨i,head⟩
    simp [head,byte,show i < 112 by omega]
  · repeat' first | rfl | omega | split
    all_goals congr 1 <;> omega

theorem exceptional (old inner : Image) (tag : ones inner 0 8) (kind : ones inner 8 2) :
    (run old inner).1 = [7,13,19,22,33] ∧
    ∀ i, (run old inner).2 0 i =
      if i < 112 then (if 10 ≤ i ∧ i < 16 then none else inner i) else old i := by
  simp only [run,outer,nested,tag,kind,ite_true,true_and]
  intro i
  simp [exec,entry,b13,b19,b22,step,put,initial]
  by_cases head : i < 8
  · have byte : inner i = some 255 := by simpa using tag ⟨i,head⟩
    simp [head,byte,show i < 112 by omega,show ¬ 10 ≤ i by omega]
  · repeat' first | rfl | omega | split
    all_goals congr 1 <;> omega

def extent : Nat → Nat
  | 0 | 10 => 472
  | 8 | 9 => 102
  | 11 => 8
  | 15 | 27 => 2
  | _ => 0

/-- Bounds of the concrete scalar registers, scratch slots and result.
Each transfer reads and writes different slots. -/
def valid : Op → Bool
  | .move dst first src start size =>
    dst != src && first + size ≤ extent dst && start + size ≤ extent src
  | .minus dst first size => first + size ≤ extent dst
  | .clear s => 0 < extent s

theorem bounded : (entry ++ b13 ++ b18 ++ b19 ++ b22 ++ b25).all valid = true := by
  decide +kernel

/-- In little endian the !range metadata permits all ones or an
unsigned value below 2^63. The second branch needs a defined i16
only on the all-ones path. Padding in the other layouts is unconstrained. -/
def defined (x : Image) :=
  (∀ i, i < 8 → (x i).isSome = true) ∧
  (ones x 0 8 ∨ ∃ b, x 7 = some b ∧ b.toNat < 128) ∧
  (ones x 0 8 → ∀ i, 8 ≤ i → i < 10 → (x i).isSome = true)

theorem header (old inner : Image) (i : Nat) (lt : i < 10) :
    (run old inner).2 0 i = inner i := by
  by_cases tag : ones inner 0 8
  · by_cases kind : ones inner 8 2
    · rw [(exceptional old inner tag kind).2]
      simp [show i < 112 by omega,show ¬ 10 ≤ i by omega]
    · rw [(ordinary old inner tag kind).2]
      simp [show i < 112 by omega]
  · rw [(whole old inner tag).2]
    simp [show i < 472 by omega]

theorem preserved (old inner : Image) :
    let out := (run old inner).2 0
    (ones out 0 8 ↔ ones inner 0 8) ∧ (ones out 8 2 ↔ ones inner 8 2) ∧
    (defined out ↔ defined inner) := by
  intro out
  have a : ones out 0 8 ↔ ones inner 0 8 := by
    apply forall_congr'
    intro j
    rw [show out (0+j.val) = inner (0+j.val) from header old inner _ (by omega)]
  have b : ones out 8 2 ↔ ones inner 8 2 := by
    apply forall_congr'
    intro j
    rw [show out (8+j.val) = inner (8+j.val) from header old inner _ (by omega)]
  refine ⟨a,b,?_⟩
  have first : ∀ i, i < 10 → out i = inner i := header old inner
  unfold defined
  rw [a,first 7 (by decide)]
  constructor <;> rintro ⟨ok,bound,after⟩
  · refine ⟨fun i h => ?_,bound,fun v i l h => ?_⟩
    · rw [← first i (by omega)]; exact ok i h
    · rw [← first i h]; exact after v i l h
  · refine ⟨fun i h => ?_,bound,fun v i l h => ?_⟩
    · rw [first i (by omega)]; exact ok i h
    · rw [first i h]; exact after v i l h

#print axioms outer
#print axioms nested
#print axioms whole
#print axioms ordinary
#print axioms exceptional
#print axioms bounded
#print axioms header
#print axioms preserved
end Fastpq.Security.DeployResult
