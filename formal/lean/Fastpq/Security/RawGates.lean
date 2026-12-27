import Fastpq.Security.RawExecution
import Fastpq.Security.Workspace

/-! Appendix C.5. Physical operations in the ideal oracle experiment.
An oracle answer is XORed into a finite register. A common, newer write
takes precedence in both experiments. A hidden write is visible only in
the original experiment and only at its matching address. The addresses
and retained openings come from the producer and verifier named below.
The quantum gates describe the observer, not instructions executed by Rust. -/

-- Rust: crates/fastpq_prover/src/backend/deep_prover.rs::fn build_unobserved<
-- Rust: crates/fastpq_prover/src/backend/deep_prover.rs::fn open_quotient_masks(
-- Rust: crates/fastpq_prover/src/backend/deep_binding.rs::fn prepare_parent(
-- Rust: crates/fastpq_prover/src/backend/deep_engine.rs::fn walk_chains(

namespace Fastpq.Security.RawOperations
open Std Lean.Grind Hybrid RawExperiment RawTargets OpeningView QuerySampler
noncomputable section
variable {R I X Y C : Type} [CommRing R] {xs : List X} {ys : List Y}

/-- Rectangular matrices allow the preparation and final gates to add
coordinates. The only tests on the entries are finite column products. -/
structure Matrix (R : Type) [CommRing R] (xs : List X) (ys : List Y) where
  entries : Y → X → R
  columns : Workspace.Columns xs ys entries

def Matrix.gate (m : Matrix R xs ys) := m.columns.gate

def compose {is : List I} (a : Evolution R is xs) (b : Evolution R xs ys) :
    Evolution R is ys where
  run u := b.run (a.run u)
  add u v j := by rw [funext (a.add u v),b.add]
  norm u := (b.norm _).trans (a.norm u)

def execute (step : Nat → Matrix R xs xs) : List Nat → Evolution R xs xs
  | [] => ⟨id, fun _ _ _ => rfl, fun _ => rfl⟩
  | i :: is => compose (step i).gate (execute step is)

/-- Each segment uses its own basis. Before the cut the gates cannot
inspect the fresh draw. After it, they may depend on the whole draw. -/
structure Front (R : Type) [CommRing R] (xs : List X) where
  prepare : Matrix R [()] xs
  earlier : Nat → Matrix R xs xs
  localGate : Nat → Matrix R xs xs

structure Back (R C : Type) [CommRing R] (xs : List X) (ys : List Y) where
  localGate : C → Nat → Matrix R xs xs
  later : C → Nat → Matrix R xs xs
  finish : C → Matrix R xs ys

def Front.run (f : Front R xs) (head i : Nat) :=
  compose (compose f.prepare.gate (execute f.earlier (List.range' 0 head)))
    (execute f.localGate (List.range' 0 i))

def Back.run (f : Back R C xs ys) (i n tail : Nat) (c : C) :=
  compose (execute (f.localGate c) (List.range' (i+1) (n-(i+1))))
    (compose (execute (f.later c) (List.range' 0 tail)) (f.finish c).gate)

theorem Front.unit (f : Front R xs) (head i : Nat) :
    mass xs ((f.run head i).run (fun _ => 1)) = 1 := by
  rw [Evolution.norm]
  simp only [mass,total]
  grind only

variable {bits width : Nat}

abbrev Wire (width bits : Nat) := Fin width × BitVec bits

def words (bits : Nat) := (List.finRange (2^bits)).map BitVec.ofFin

def wires (width bits : Nat) :=
  (List.finRange width).flatMap fun w => (words bits).map (w,·)

private theorem all_words (x : BitVec bits) : x ∈ words bits :=
  List.mem_map.mpr ⟨x.toFin,List.mem_finRange _,BitVec.ofFin_toFin _⟩

private theorem distinct : (words bits).Nodup := by
  apply List.Pairwise.map (R := Ne)
  · intro i j ne h
    exact ne (congrArg BitVec.toFin h)
  · apply List.pairwise_iff_getElem.mpr
    intro i j hi hj lt
    simp only [List.getElem_finRange,ne_eq]
    intro eq
    exact Nat.ne_of_lt lt (congrArg Fin.val eq)

theorem xor_words (v : BitVec bits) : ((words bits).map (· ^^^ v)).Perm (words bits) := by
  have twice (j : BitVec bits) : j ^^^ v ^^^ v = j := by
    rw [BitVec.xor_assoc,BitVec.xor_self,BitVec.xor_zero]
  have nd : ((words bits).map (· ^^^ v)).Nodup := by
    apply List.Pairwise.map _ _ distinct
    intro i j ne eq
    exact ne (by rw [← twice i,eq,twice])
  apply List.perm_iff_count.mpr
  intro x
  have mem : x ∈ (words bits).map (· ^^^ v) :=
    List.mem_map.mpr ⟨_,all_words (x ^^^ v),twice x⟩
  rw [nd.count,distinct.count,if_pos mem,if_pos (all_words x)]

def xorRead (value : Fin width → BitVec bits) (x : Wire width bits) : Wire width bits :=
  (x.1,x.2 ^^^ value x.1)

theorem xor_twice (value : Fin width → BitVec bits) (x : Wire width bits) :
    xorRead value (xorRead value x) = x := by
  simp only [xorRead,BitVec.xor_assoc,BitVec.xor_self,BitVec.xor_zero]

theorem xor_permutation (value : Fin width → BitVec bits) :
    ((wires width bits).map (xorRead value)).Perm (wires width bits) := by
  unfold wires
  induction List.finRange width with
  | nil => exact .refl _
  | cons w ws ih =>
    rw [List.flatMap_cons,List.map_append]
    apply List.Perm.append _ ih
    have h := (xor_words (value w)).map (w,·)
    rw [List.map_map] at h ⊢
    exact h

variable {B K : Type} [Field B] [Field K] [IsCharP B modulus] [IsCharP K modulus]
  [DecidableEq B] [DecidableEq K] {h : Hidden B K} {t : K}

/-- All work, including the classical address, is indexed by one coordinate.
The response register is separate. A missing hidden entry can encode a
batch not reached or a mismatch in another part of an address. -/
structure Lookup (h : Hidden B K) (width bits : Nat) where
  guess : Fin width → Guess h
  original : Fin width → BitVec bits
  hidden : Nat × Pads B → Fin width → Option (BitVec bits)
  overlay : Fin width → Option (BitVec bits)

variable (l : Lookup h width bits)

def Lookup.answer (t : K) (switched : Bool) (c : Nat × Pads B) (w : Fin width) :=
  match l.overlay w with
  | some v => v
  | none =>
    if switched || !(l.guess w).matchAt h t c then l.original w
    else (l.hidden c w).getD (l.original w)

theorem Lookup.overlay_wins (t : K) (c : Nat × Pads B) (w : Fin width)
    {v : BitVec bits} (newer : l.overlay w = some v) (b : Bool) :
    l.answer t b c w = v := by simp only [answer,newer]

theorem Lookup.changed (t : K) (c : Nat × Pads B) (x : Wire width bits)
    (diff : xorRead (l.answer t false c) x ≠ xorRead (l.answer t true c) x) :
    (l.guess x.1).matchAt h t c = true := by
  cases eq : (l.guess x.1).matchAt h t c
  · exact False.elim (diff (by simp only [xorRead,answer,eq,Bool.not_false,Bool.or_true]))
  · rfl

/-- A query comes with gates in execution order and a classical projector.
There are no assumptions on a permutation, an edited state or its norm. -/
structure Read (R : Type) [CommRing R] (h : Hidden B K) where
  width : Nat
  bits : Nat
  Out : Type
  ys : List Out
  lookup : Lookup h width bits
  front : Front R (wires width bits)
  back : Back R (Nat × Pads B) (wires width bits) ys
  accept : Out → Bool

def Read.patch (r : Read R h) (t : K) (head i n tail : Nat) : Patch R h t where
  Idx := Wire r.width r.bits
  Out := r.Out
  xs := wires r.width r.bits
  ys := r.ys
  state := (r.front.run head i).run (fun _ => 1)
  unit := r.front.unit head i
  options := List.ofFn r.lookup.guess
  key x := ⟨r.lookup.guess x.1,List.mem_ofFn.mpr ⟨x.1,rfl⟩⟩
  pull b c := xorRead (r.lookup.answer t b c)
  perm _ _ := xor_permutation _
  changed c x diff _ := r.lookup.changed t c x diff
  suffix := r.back.run i n tail
  accept := r.accept

variable {m : OpeningPrivacy.Map B K} {q : Nat}

/-- A complete enumeration of the sparse register automatically contains
all swapped coordinates. A spare register starts at frequency zero. -/
structure Swap (R : Type) [CommRing R] (m : OpeningPrivacy.Map B K) (q : Nat) where
  Coin : Type
  Addr : Type
  samples : List Coin
  pos : 0 < samples.length
  unique : samples.Nodup
  target : Addr → Target B K Coin samples
  extra : Addr → Coin → Bool
  Work : Type
  Value : Type
  zero : Value
  xs : List (RawSwap.Register Work Addr Value zero q)
  distinct : xs.Nodup
  full : ∀ x, x ∈ xs
  Out : Type
  ys : List Out
  front : Front R (RawSwap.before xs)
  back : Back R Coin xs ys
  accept : Out → Bool

def Swap.branch (s : Swap R m q) (head i n tail : Nat) : Branch R m q where
  Coin := s.Coin
  Addr := s.Addr
  xs := s.samples
  pos := s.pos
  nd := s.unique
  target := s.target
  extra := s.extra
  gate := RawSwap.Gate.ofPrefix s.xs s.distinct (fun _ _ _ => s.full _) s.ys
    (s.front.run head i) (s.back.run i n tail) s.accept

end
end Fastpq.Security.RawOperations
