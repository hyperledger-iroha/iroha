import Fastpq.Security.FiatShamir

/-! Appendix C.3. In a response character coordinate, one XOR read acts
on a cell by a reflection, a sign, and the same reflection. Derive the
two layers per physical read, including the norm and marked mass at their
interface. A workspace change may regroup coordinates between reads. -/

-- Rust: crates/fastpq_prover/src/backend/deep_binding.rs::fn challenge_owned(
-- Rust: crates/fastpq_prover/src/backend/deep_binding.rs::fn commit_digest(
-- Rust: crates/fastpq_prover/src/backend/deep_engine.rs::fn verify_bound(
-- Rust: crates/fastpq_isi/src/compact_challenge.rs::fn tape_bytes(

namespace Fastpq.Security.XorQuery
open Std Lean.Grind Hybrid Quantum Oracle CompressedCell FiatShamir
attribute [local instance] Semiring.natCast
variable {R : Type} [CommRing R] {o : Alphabet} {p : Parser o}

private theorem sum_perm {xs ys : List Nat} (h : xs.Perm ys) (g : Nat → R) :
    total xs g = total ys g := by
  induction h with
  | nil => rfl
  | cons _ _ ih => rw [total,total,ih]
  | swap => simp only [total]; grind only
  | trans _ _ ih jh => exact ih.trans jh

private theorem sum_map {A B : Type} (xs : List A) (f : A → B) (g : B → R) :
    total (xs.map f) g = total xs (fun x => g (f x)) := by
  induction xs with
  | nil => rfl
  | cons _ _ ih => rw [List.map_cons,total,total,ih]

private theorem translate {n y : Nat} (h : y < 2^n) :
    ((List.range (2^n)).map (· ^^^ y)).Perm (List.range (2^n)) := by
  have inv (x : Nat) : x ^^^ y ^^^ y = x := by rw [Nat.xor_assoc,Nat.xor_self,Nat.xor_zero]
  have nd : ((List.range (2^n)).map (· ^^^ y)).Nodup := by
    apply List.Pairwise.map _ _ List.nodup_range
    intro a b ne eq
    exact ne (by rw [← inv a,eq,inv])
  apply List.perm_iff_count.mpr
  intro x
  have same : x ∈ ((List.range (2^n)).map (· ^^^ y)) ↔ x ∈ List.range (2^n) := by
    simp only [List.mem_map,List.mem_range]
    constructor
    · rintro ⟨z,hz,rfl⟩
      exact Nat.xor_lt_two_pow hz h
    · exact fun hx => ⟨_,Nat.xor_lt_two_pow hx h,inv x⟩
  rw [nd.count,List.nodup_range.count]
  simp only [same]

/-- Unnormalized Walsh coefficient. The common normalization factor
cancels in the identity for a response-register translation. -/
def walsh (n : Nat) (χ : Nat → Bool) (w : Nat → R) :=
  total (List.range (2^n)) (fun i => if χ i then -w i else w i)

theorem xor_sign {n y : Nat} (h : y < 2^n) (χ : Nat → Bool)
    (character : ∀ a b, χ (a ^^^ b) = (χ a ^^ χ b)) (w : Nat → R) :
    walsh n χ (fun i => w (i ^^^ y)) =
      if χ y then -walsh n χ w else walsh n χ w := by
  unfold walsh
  rw [← sum_perm (translate h) (fun i => if χ i then -w (i ^^^ y) else w (i ^^^ y)),sum_map]
  have neg (xs : List Nat) (f : Nat → R) : total xs (fun i => -f i) = -total xs f := by
    induction xs with
    | nil => simp only [total]; grind only
    | cons _ _ ih => rw [total,total,ih]; grind only
  split
  next s =>
    rw [← neg]
    congr 1
    funext i
    rw [character,s,Nat.xor_assoc,Nat.xor_self,Nat.xor_zero]
    cases χ i <;> simp <;> grind only
  next s =>
    congr 1
    funext i
    rw [character,Nat.xor_assoc,Nat.xor_self,Nat.xor_zero]
    cases e : χ y <;> simp_all

abbrev CellBlock (R : Type) := Block R (Option Nat)

/-- The second reflection takes its input from this very same cell.
The extension of an XOR query to the empty index has sign +1. -/
def second (χ : CellBlock R → Nat → Bool) (b : CellBlock R) : CellBlock R :=
  { b with input := fun i => if i.any (χ b) then -reflect b.xs b.axis b.input i
                             else reflect b.xs b.axis b.input i }

theorem intermediate (χ : CellBlock R → Nat → Bool) (blocks : List (CellBlock R)) :
    total (blocks.map (second χ)) Block.initial = total blocks Block.final := by
  rw [sum_map]
  congr 1
  funext b
  exact diagonal b.xs b.flag _ (fun i => i.any (χ b))

/-- Before read n+1 the other occupied addresses come from at most n
earlier reads. Keeping the actual table here ties both reflections to
the same two-sided insertion test. -/
def Located (p : Parser o) (n : Nat) (b : CellBlock R) : Prop :=
  ∃ (a : Address) (d : Table), Reachable Address n (d.map Prod.fst) ∧
    b.xs = basis o a ∧ b.flag = CompressedCell.flag (frontierTest p) d a ∧ Axis o a b.axis

theorem identified {n t : Nat} (lt : n < t) {b : CellBlock R} (ok : Located p n b) :
    Identified o (frontierTest p) t b := by
  obtain ⟨a,d,seen,x,f,v⟩ := ok
  have le := seen.sparse
  rw [List.length_map] at le
  exact ⟨a,d,Nat.lt_of_le_of_lt le lt,x,f,v⟩

/-- Each read fixes the address and the remaining coordinates of a
normalized direct sum. Only total marked mass crosses workspace changes. -/
inductive Reads (R : Type) [CommRing R] (p : Parser o) : Nat → R → Prop where
  | start : Reads R p 0 0
  | read {n} (bs : List (CellBlock R)) (χ : CellBlock R → Nat → Bool)
      (norm : total bs (fun b => mass b.xs b.input) = 1)
      (cells : ∀ b ∈ bs, Located p n b)
      (prev : Reads R p n (total bs Block.initial)) :
      Reads R p (n+1) (total (bs.map (second χ)) Block.final)

variable [LE R] [LT R] [LawfulOrderLT R] [IsLinearOrder R] [OrderedRing R]

private theorem on_blocks {A : Type} {u v : A → R} (xs : List A)
    (same : ∀ x ∈ xs, u x = v x) : total xs u = total xs v :=
  le_antisymm (on_support _ (fun i hi => le_of_eq (same i hi)))
    (on_support _ (fun i hi => le_of_eq (same i hi).symm))

theorem layers {n t : Nat} {q : R} (run : Reads R p n q) (bound : n ≤ t) :
    Layers R p t (2*n) q := by
  induction run with
  | start => exact .initial
  | @read n bs χ norm cells _ ih =>
    have first := Layers.step (t := t) bs norm
      (fun b hb => identified (Nat.lt_of_succ_le bound) (cells b hb)) (ih (by omega))
    rw [← intermediate χ] at first
    rw [Nat.mul_succ]
    refine .step _ ?_ ?_ first
    · rw [sum_map,← norm]
      apply on_blocks
      intro b hb
      obtain ⟨a,d,_,xs,_,v⟩ := cells b hb
      have unit : mass b.xs b.axis = 1 := xs.symm ▸ CompressedCell.unit v
      rw [← isometry unit b.input]
      unfold mass
      congr 1
      funext i
      simp only [second]
      split <;> grind only
    · intro b hb
      obtain ⟨x,hx,rfl⟩ := List.mem_map.mp hb
      obtain ⟨a,d,h,xs,f,v⟩ := identified (Nat.lt_of_succ_le bound) (cells x hx)
      exact ⟨a,d,h,xs,f,v⟩

open CompressedRecord
abbrev Row (R : Type) := Record R Index

/-- Reading the classical record partitions the coordinates. Selecting
only accepting false records discards the other orthogonal summands. -/
structure Partition (R : Type) [CommRing R] (q : R) (selected : List (Row R)) where
  all : List (Row R)
  normalized : total all (fun r => mass r.xs r.input) = 1
  marked : total all Record.flagged = q
  kept : selected.Sublist all

private theorem monotone {A : Type} {xs ys : List A} (sub : xs.Sublist ys)
    (f : A → R) (pos : ∀ a, 0 ≤ f a) : total xs f ≤ total ys f := by
  induction sub with
  | slnil => exact le_refl _
  | cons a _ ih => rw [total]; have := pos a; grind
  | cons_cons a _ ih => rw [total,total]; grind

variable {q : R} {rs : List (Row R)}

theorem Partition.unit (h : Partition R q rs) :
    total rs (fun r => mass r.xs r.input) ≤ 1 := by
  rw [← h.normalized]
  exact monotone h.kept _ (fun r => positive _ _)

theorem Partition.sub (h : Partition R q rs) : total rs Record.flagged ≤ q := by
  rw [← h.marked]
  exact monotone h.kept _ (fun r => positive _ _)

end Fastpq.Security.XorQuery
