import Std

/-!
A fixed common prefix determines the raw coefficient and challenge
functions. At that prefix, a uniform list of independent extension-field
mask pairs gives a uniform list of transmitted pairs. Conditioning on a
commitment to the masks, or releasing other observations of them, requires
a separate argument.
-/
namespace PadRounds
open Lean.Grind
open scoped Classical

/-- The rightmost pair is the most recent. On the wire this pair contains
    the constant and the coefficient of degree two. -/
def Tape (K : Type) : Nat → Type
  | 0 => Unit
  | i+1 => Tape K i × (K × K)

abbrev Raw (K : Type) := (i : Nat) → Tape K i → K × K
abbrev Coin (K : Type) := (i : Nat) → Tape K (i+1) → K

variable {K : Type} [Field K]

def weight (total i : Nat) : K := (2 : K) ^ (total - (i+1))

private theorem nz (h : (2 : K) ≠ 0) (total i : Nat) :
    (weight total i : K) ≠ 0 := by
  unfold weight
  induction total - (i+1) with
  | zero => rw [Semiring.pow_zero]; grind
  | succ n ih => rw [Semiring.pow_succ]; grind

def addPad (raw pad : K × K) (s acc : K) : K × K :=
  (raw.1 + s * (acc - (pad.1 + pad.2)/2), raw.2 + s * pad.2)

def takePad (raw msg : K × K) (s acc : K) : K × K :=
  let b := (msg.2 - raw.2) / s
  let a := 2 * (acc - (msg.1 - raw.1) / s) - b
  (a,b)

def next (acc r : K) (pad : K × K) : K :=
  acc + pad.1 * (r - 1/2) + pad.2 * (r*r - 1/2)

/-- Evaluate the quadratic after reconstructing the omitted linear term
    from the required sum of both endpoints. -/
def foldAt (total : K) (pair : K × K) (r : K) : K :=
  pair.1 + r * (total - 2*pair.1 - pair.2 + r*pair.2)

/-- The shift of the carried claim is exactly the scaled accumulated mask. -/
theorem foldStep (h : (2 : K) ≠ 0) (raw pad : K × K) (s acc total r : K) :
    foldAt (total + 2*s*acc) (addPad raw pad s acc) r =
      foldAt total raw r + s * next acc r pad := by
  unfold foldAt addPad next
  dsimp only
  grind

private theorem undo (h : (2 : K) ≠ 0) (raw pad : K × K) {s : K} (hs : s ≠ 0)
    (acc : K) : takePad raw (addPad raw pad s acc) s acc = pad := by
  apply Prod.ext <;> simp only [takePad,addPad] <;> grind

private theorem redo (h : (2 : K) ≠ 0) (raw msg : K × K) {s : K} (hs : s ≠ 0)
    (acc : K) : addPad raw (takePad raw msg s acc) s acc = msg := by
  apply Prod.ext <;> simp only [takePad,addPad] <;> grind

variable (total : Nat) (raw : Raw K) (coin : Coin K)

/-- Transmit the next masked pair, then derive the next challenge. -/
def send : (n : Nat) → Tape K n → Tape K n × K
  | 0, _ => ((), 0)
  | i+1, (p,pad) =>
    let (t,acc) := send i p
    let q := addPad (raw i t) pad (weight total i) acc
    ((t,q), next acc (coin i (t,q)) pad)

/-- Invert a transcript using only the given raw oracle and past messages. -/
def recover : (n : Nat) → Tape K n → Tape K n × K
  | 0, _ => ((), 0)
  | i+1, (t,q) =>
    let (p,acc) := recover i t
    let pad := takePad (raw i t) q (weight total i) acc
    ((p,pad), next acc (coin i (t,q)) pad)

variable (h : (2 : K) ≠ 0)
include h

theorem inverse (n : Nat) (p : Tape K n) :
    recover total raw coin n (send total raw coin n p).1 =
      (p, (send total raw coin n p).2) := by
  induction n with
  | zero => cases p; rfl
  | succ i ih =>
    obtain ⟨p,pad⟩ := p
    simp only [send,recover,ih,undo h _ _ (nz h total i)]

theorem forward (n : Nat) (t : Tape K n) :
    send total raw coin n (recover total raw coin n t).1 =
      (t, (recover total raw coin n t).2) := by
  induction n with
  | zero => cases t; rfl
  | succ i ih =>
    obtain ⟨t,q⟩ := t
    simp only [send,recover,ih,redo h _ _ (nz h total i)]

theorem single (n : Nat) (p t : Tape K n) :
    (send total raw coin n p).1 = t ↔ p = (recover total raw coin n t).1 := by
  constructor
  · rintro rfl
    rw [inverse total raw coin h]
  · rintro rfl
    rw [forward total raw coin h]

/-- A permutation of the whole mask domain, hence equality of counts for
    every deterministic observation of the complete public packet. -/
theorem perm (n : Nat) (all : List (Tape K n)) (once : all.Nodup)
    (full : ∀ x, x ∈ all) :
    (all.map (fun p => (send total raw coin n p).1)).Perm all := by
  apply List.perm_iff_count.mpr
  intro t
  have hh : ∀ p : Tape K n,
      ((send total raw coin n p).1 == t) = (p == (recover total raw coin n t).1) := by
    intro p
    apply Bool.eq_iff_iff.mpr
    simp only [beq_iff_eq]
    exact single total raw coin h n p t
  rw [List.count_eq_countP, List.countP_map]
  change all.countP (fun p => (send total raw coin n p).1 == t) = _
  simp only [hh, ← List.count_eq_countP]
  rw [once.count, once.count, if_pos (full _), if_pos (full _)]

/-- The two-round specialization allows distinct witnesses and an
    arbitrary deterministic observation of the transcript. -/
theorem two (raw' : Raw K) (all : List (Tape K 2)) (once : all.Nodup)
    (full : ∀ x, x ∈ all) {V : Type} (obs : Tape K 2 → V) :
    (all.map (fun p => obs (send 2 raw coin 2 p).1)).Perm
      (all.map (fun p => obs (send 2 raw' coin 2 p).1)) := by
  have left := (perm 2 raw coin h 2 all once full).map obs
  have right := (perm 2 raw' coin h 2 all once full).map obs
  simpa only [List.map_map, Function.comp_def] using left.trans right.symm

#print axioms PadRounds.foldStep
#print axioms PadRounds.inverse
#print axioms PadRounds.forward
#print axioms PadRounds.two
end PadRounds
