import FastpqDecodedStorage

/-! Successful record copies between the Norito typed slot, the opening
plan temporaries, the two Result values and verify_decoded's argument.
FastpqDecodeObject checks the copy sites against the linked instructions.
This projection tracks the bytes transferred by memcpy. It does not
execute the validators or the allocator. -/

-- Rust: crates/fastpq_prover/src/backend/deep_proof.rs::pub(super) fn decode(
-- Rust: crates/fastpq_prover/src/backend/deep_proof.rs::fn new(queries: &[usize])
-- Rust: crates/fastpq_prover/src/backend/deep_engine.rs::fn verify_committed(
namespace Fastpq.Security.DecodeMoves
open ReturnBytes (Memory copy load)
open BodyArguments (entrySP closureSP proofSlot)
open DecodedHeap (header)
set_option maxRecDepth 16384
set_option maxHeartbeats 2000000

structure Transfer where
  src : Nat
  dst : Nat
  size : Nat
  deriving DecidableEq, Repr

def decoderSP := closureSP - 0x18a0
def noritoSP := decoderSP - 0x3f0
def takeSP := noritoSP - 0x30 - 0x160
def checkSP := decoderSP - 0x2a90
def plansSP := checkSP - 0x11e0

def inputProof := decoderSP + 0x4a8
def inputPlans := decoderSP + 0xb28
def decodedResult := closureSP + 0xab8
def assembled := decoderSP + 0x11c0

/-- All lists are in execution order. The two Try helpers first move
the success payload to a private temporary. The option take also moves
the replacement value into the old slot. -/
def canonical : List Transfer :=
  [⟨noritoSP+0x38,noritoSP+0x288,304⟩,
   ⟨noritoSP+0x288,takeSP+0x10,304⟩,
   ⟨takeSP-0x170+0x20,noritoSP+0x288,304⟩,
   ⟨takeSP+0x10,takeSP-0x1e0+0x30,304⟩,
   ⟨takeSP-0x1e0+0x30,inputProof,304⟩]

def opening : List Transfer :=
  let p := plansSP
  let s := p-0x190+0x40
  [⟨p+0x1f0,s,96⟩,⟨s,p+0x188,96⟩,⟨p+0x188,p+0x2b8,96⟩,⟨p+0x2b8,p+0x120,96⟩,
   ⟨p+0x120,p+0xc08,96⟩,⟨p+0x330,p+0xc68,120⟩,⟨p+0x3a8,p+0xce0,480⟩,
   ⟨p+0xf30,s,96⟩,⟨s,p+0xec8,96⟩,⟨p+0xec8,p+0xff8,96⟩,
   ⟨p+0xc08,p+0x8f0,96⟩,⟨p+0xc68,p+0x950,120⟩,
   ⟨p+0xce0,p+0x9c8,480⟩,⟨p+0xff8,p+0xba8,96⟩,
   ⟨p+0x8f0,checkSP+0xea0,792⟩]

def preflight : List Transfer :=
  let p := checkSP
  [⟨p+0xea0,p-0x440+0x38,792⟩,⟨p-0x440+0x38,p+0xb88,792⟩,
   ⟨p+0xb88,p+0x1220,792⟩,⟨p+0x1220,p+0x870,792⟩,
   ⟨p+0x870,p+0x2200,792⟩,⟨p+0x2200,inputPlans,792⟩]

def construction : List Transfer :=
  let d := decoderSP
  [⟨inputProof,d-0x250+0x40,304⟩,⟨d-0x250+0x40,d+0x378,304⟩,
   ⟨d+0x378,d+0x660,304⟩,⟨d+0x660,d+0x248,304⟩,
   ⟨inputPlans,d-0x440+0x38,792⟩,⟨d-0x440+0x38,d+0x810,792⟩,
   ⟨d+0x810,d+0xea8,792⟩,⟨d+0x248,d+0x1608,304⟩,
   ⟨d+0x1608,assembled,304⟩,⟨d+0xea8,assembled+304,792⟩,
   ⟨assembled,decodedResult,1096⟩]

def continuation : List Transfer :=
  let c := closureSP
  [⟨decodedResult,c-0x570+0x38,1096⟩,⟨c-0x570+0x38,c+0x670,1096⟩,
   ⟨c+0x670,c+0xf68,1096⟩,⟨c+0xf68,proofSlot,1096⟩]

def aligned (x : Transfer) : Bool :=
  decide (x.src % 8 = 0 ∧ x.dst % 8 = 0 ∧ 0 < x.size ∧ x.size % 8 = 0 ∧
    (x.src + x.size ≤ x.dst ∨ x.dst + x.size ≤ x.src) ∧
    x.src+x.size ≤ entrySP ∧ x.dst+x.size ≤ entrySP)

/-- Preflight is called between the two Result unwrappings in the
decoder. Its output is live only after the first four proof moves. -/
def allMoves :=
  canonical ++ construction.take 4 ++ opening ++ preflight ++
    construction.drop 4 ++ continuation

theorem layout :
    allMoves.all aligned = true ∧
    assembled+1096 = decoderSP+0x1608 ∧ proofSlot+1096 = closureSP+0x670 := by
  decide +kernel

/-- Evaluate writes newest first, so a source is always read in the
state preceding the call. -/
def replay (m : Memory) : List Transfer → Memory
  | [] => m
  | x :: xs => copy (replay m xs) x.src x.dst x.size

def execute (xs : List Transfer) (m : Memory) := replay m xs.reverse

def move (m : Memory) := execute (construction ++ continuation) m

/-- Follow an interval backwards through the writes. An interval
partially covered by a write needs separate proofs for the two pieces. -/
def origin : List Transfer → Nat → Nat → Option Nat
  | [], p, _ => some p
  | x :: xs, p, n =>
    if x.dst ≤ p ∧ p+n ≤ x.dst+x.size then origin xs (x.src+(p-x.dst)) n
    else if p+n ≤ x.dst ∨ x.dst+x.size ≤ p then origin xs p n
    else none

private theorem hit {α : Type} {p : Prop} [Decidable p] {a b : α} (h : p) :
    (if p then a else b) = a := by simp [h]

private theorem miss {α : Type} {p : Prop} [Decidable p] {a b : α} (h : ¬p) :
    (if p then a else b) = b := by simp [h]

theorem origin_ok (m : Memory) (xs : List Transfer) (dst src n : Nat)
    (h : origin xs dst n = some src) (i : Nat) (hi : i < n) :
    replay m xs (dst+i) = m (src+i) := by
  induction xs generalizing dst with
  | nil => cases h; rfl
  | cons x xs ih =>
    rw [origin] at h
    rw [replay,copy]
    split at h
    · rw [hit (by omega),show x.src+(dst+i-x.dst) = x.src+(dst-x.dst)+i by omega]
      exact ih _ h
    · split at h
      · rw [miss (by omega)]
        exact ih _ h
      · contradiction

theorem outside (m : Memory) (xs : List Transfer) (ok : xs.all aligned = true)
    (i : Nat) (hi : entrySP ≤ i) : execute xs m i = m i := by
  have bounds : ∀ x ∈ xs.reverse, x.dst+x.size ≤ entrySP := by
    intro x mem
    have h := List.all_eq_true.mp ok x (List.mem_reverse.mp mem)
    simp only [aligned,decide_eq_true_eq] at h
    exact h.2.2.2.2.2.2
  unfold execute
  generalize xs.reverse = ys at *
  induction ys with
  | nil => rfl
  | cons x ys ih =>
    have le := bounds x (by simp)
    rw [replay,copy,miss (by omega)]
    exact ih fun y hy => bounds y (List.mem_cons_of_mem _ hy)

theorem proof_byte (m : Memory) (i : Nat) (hi : i < 304) :
    move m (proofSlot+i) = m (inputProof+i) :=
  origin_ok m (construction ++ continuation).reverse proofSlot inputProof 304 rfl i hi

theorem plans_byte (m : Memory) (i : Nat) (hi : i < 792) :
    move m (proofSlot+304+i) = m (inputPlans+i) :=
  origin_ok m (construction ++ continuation).reverse (proofSlot+304) inputPlans 792 rfl i hi

theorem heap_byte (m : Memory) (i : Nat) (hi : entrySP ≤ i) : move m i = m i :=
  outside m (construction ++ continuation) (by decide +kernel) i hi

theorem load_eq (m n : Memory) (p q k : Nat)
    (eq : ∀ i < k, m (p+i) = n (q+i)) : load m p k = load n q k := by
  induction k generalizing p q with
  | zero => rfl
  | succ k ih =>
    have head := eq 0 (by omega)
    simp only [Nat.add_zero] at head
    have rest := ih (p+1) (q+1) (by
      intro i hi
      rw [Nat.add_assoc,Nat.add_assoc]
      exact eq _ (by omega))
    rw [load,load,head,rest]

theorem header_eq (m n : Memory) (p q : Nat)
    (eq : ∀ i < 24, m (p+i) = n (q+i)) : header m p = header n q := by
  have word (j : Nat) (hj : j+8 ≤ 24) : ReportDrop.word m (p+j) = ReportDrop.word n (q+j) := by
    unfold ReportDrop.word
    rw [load_eq m n (p+j) (q+j) 8 (by
      intro i hi
      rw [Nat.add_assoc,Nat.add_assoc]
      exact eq _ (by omega))]
  have first := word 0 (by decide)
  simp only [Nat.add_zero] at first
  unfold header
  rw [first,word 8 (by decide),word 16 (by decide)]

theorem proof_header (m : Memory) (i : Nat) (hi : i+24 ≤ 304) :
    header (move m) (proofSlot+i) = header m (inputProof+i) := by
  apply header_eq
  intro j hj
  rw [Nat.add_assoc,Nat.add_assoc]
  exact proof_byte _ _ (by omega)

theorem plans_header (m : Memory) (i : Nat) (hi : i+24 ≤ 792) :
    header (move m) (proofSlot+(304+i)) = header m (inputPlans+i) := by
  rw [← Nat.add_assoc]
  apply header_eq
  intro j hj
  rw [Nat.add_assoc (proofSlot+304) i j,Nat.add_assoc inputPlans i j]
  exact plans_byte m (i+j) (by omega)

theorem heap_header (m : Memory) (i : Nat) (hi : entrySP ≤ i) :
    header (move m) i = header m i :=
  header_eq _ _ _ _ fun j _ => heap_byte _ _ (by omega)

/-- Input records after the producer calls have filled their own slots.
The multiproof Results have an eight-byte tag. Their payloads start at
the first vector header, at +0x1f0 and +0xf30 respectively. -/
inductive Piece where
  | deep | initial | indices | rounds | terminal
  deriving DecidableEq, Repr

def piece : Piece → Transfer
  | .deep => ⟨noritoSP+0x38,proofSlot,304⟩
  | .initial => ⟨plansSP+0x1f0,proofSlot+304,96⟩
  | .indices => ⟨plansSP+0x330,proofSlot+400,120⟩
  | .rounds => ⟨plansSP+0x3a8,proofSlot+520,480⟩
  | .terminal => ⟨plansSP+0xf30,proofSlot+1000,96⟩

theorem provenance (x : Piece) :
    origin allMoves.reverse (piece x).dst (piece x).size = some (piece x).src := by
  cases x <;> decide +kernel

theorem piece_byte (m : Memory) (x : Piece) (i : Nat) (hi : i < (piece x).size) :
    execute allMoves m ((piece x).dst+i) = m ((piece x).src+i) :=
  origin_ok m allMoves.reverse _ _ _ (provenance x) i hi

theorem piece_header (m : Memory) (x : Piece) (i : Nat) (hi : i+24 ≤ (piece x).size) :
    header (execute allMoves m) ((piece x).dst+i) = header m ((piece x).src+i) := by
  apply header_eq
  intro j hj
  rw [Nat.add_assoc, Nat.add_assoc]
  exact piece_byte m x (i+j) (by omega)

def owner (offset : Nat) : Piece :=
  if offset < 304 then .deep else if offset < 400 then .initial
  else if offset < 520 then .indices else if offset < 1000 then .rounds else .terminal

def contained (t : DecodedRecipe.Task) : Bool :=
  let p := proofSlot+t.field.offset
  let x := piece (owner t.field.offset)
  decide (x.dst ≤ p ∧ p+24 ≤ x.dst+x.size)

theorem descriptors :
    (DecodedRecipe.proof ++ DecodedRecipe.plans).all contained = true := by decide +kernel

theorem restored (m : Memory) (t : DecodedRecipe.Task)
    (mem : t ∈ DecodedRecipe.proof ++ DecodedRecipe.plans) :
    let p := proofSlot+t.field.offset
    let x := piece (owner t.field.offset)
    header (execute allMoves m) p = header m (x.src+(p-x.dst)) := by
  have h := List.all_eq_true.mp descriptors t mem
  simp only [contained,decide_eq_true_eq] at h
  dsimp only
  have eq := piece_header m (owner t.field.offset)
    (proofSlot+t.field.offset-(piece (owner t.field.offset)).dst) (by omega)
  rw [Nat.add_sub_of_le h.1] at eq
  exact eq

end Fastpq.Security.DecodeMoves
