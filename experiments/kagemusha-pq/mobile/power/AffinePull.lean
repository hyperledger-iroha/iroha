import Std

/-!
An affine readout of a sequence of overwriting assignments. The backward
program uses only coefficients and indices. Every word passed to the
forward reader may be arbitrary. The private and scratch names are separate.
-/
namespace AffinePull
open Lean.Grind

/-- Finite enumeration, used to give a precise meaning to a dot product. -/
structure Domain (I : Type) where
  keys : List I
  once : keys.Nodup
  all : ∀ i, i ∈ keys

variable {K I J : Type} [Field K]

/-- Fixed order is significant only for the definition. -/
def sum (v : I → K) : List I → K
  | [] => 0
  | i :: is => v i + sum v is

def dot (d : Domain I) (a b : I → K) := sum (fun i => a i * b i) d.keys

private theorem zadd (x : K) : 0 + x = x := by grind

theorem sum_zero (l : List I) : sum (fun _ => (0:K)) l = 0 := by
  induction l with
  | nil => rfl
  | cons i is ih => rw [sum, ih, Semiring.add_zero]

theorem sum_plus (l : List I) (a b : I → K) :
    sum (fun i => a i + b i) l = sum a l + sum b l := by
  induction l with
  | nil => simp only [sum, Semiring.add_zero]
  | cons i is ih => simp only [sum,ih]; grind

theorem sum_times (l : List I) (a : I → K) (t : K) :
    sum (fun i => t * a i) l = t * sum a l := by
  induction l with
  | nil => simp only [sum, Semiring.mul_zero]
  | cons i is ih => simp only [sum,ih]; grind

theorem sum_append (s t : List I) (a : I → K) :
    sum a (s++t) = sum a s + sum a t := by
  induction s with
  | nil => simp only [List.nil_append, sum, zadd]
  | cons i is ih => rw [List.cons_append,sum,ih,sum]; grind

theorem sum_map (s : List I) (a : J → K) (f : I → J) :
    sum a (s.map f) = sum (fun i => a (f i)) s := by
  induction s with
  | nil => rfl
  | cons i is ih => rw [List.map_cons,sum,ih,sum]

variable [DecidableEq I]

def atKey (j : I) (x : K) (i : I) : K := if i = j then x else 0

theorem sum_single (s : List I) (p : s.Nodup) (j : I) (v : K) :
    sum (atKey j v) s = if j ∈ s then v else 0 := by
  induction s with
  | nil => simp [sum]
  | cons i is ih =>
    obtain ⟨hi,hd⟩ := List.nodup_cons.mp p
    rw [sum, ih hd]
    by_cases h : i = j
    · subst i
      simp [atKey,hi,Semiring.add_zero]
    · have hj := Ne.symm h
      simp [atKey,h,hj,zadd]

theorem pick (d : Domain I) (j : I) (x : I → K) :
    dot d (atKey j 1) x = x j := by
  have h : (fun i => atKey j (1:K) i * x i) = atKey j (x j) := by
    funext i
    by_cases e : i = j <;> simp [atKey,e,Semiring.one_mul,Semiring.zero_mul]
  rw [dot,h,sum_single d.keys d.once,if_pos (d.all j)]

structure Form (I K : Type) where
  w : I → K
  c : K

def const (x : K) : Form I K := ⟨fun _ => 0, x⟩

def slot (j : I) : Form I K := ⟨atKey j 1, 0⟩

def add (a b : Form I K) : Form I K := ⟨fun i => a.w i + b.w i, a.c + b.c⟩

def scale (t : K) (a : Form I K) : Form I K := ⟨fun i => t * a.w i, t * a.c⟩

def eval (d : Domain I) (a : Form I K) (x : I → K) := a.c + dot d a.w x

omit [DecidableEq I] in
theorem zeroEval (d : Domain I) (x : I → K) (z : K) :
    eval d (const z) x = z := by
  simp only [eval,const,dot,Semiring.zero_mul,sum_zero,Semiring.add_zero]

theorem slotEval (d : Domain I) (x : I → K) (j : I) :
    eval d (slot j) x = x j := by
  simp only [eval,slot,pick,zadd]

omit [DecidableEq I] in
theorem addEval (d : Domain I) (x : I → K) (a b : Form I K) :
    eval d (add a b) x = eval d a x + eval d b x := by
  simp only [eval,dot,add,Semiring.right_distrib,sum_plus]
  grind

omit [DecidableEq I] in
theorem scaleEval (d : Domain I) (x : I → K) (a : Form I K) (t : K) :
    eval d (scale t a) x = t * eval d a x := by
  simp only [eval,dot,scale,Semiring.mul_assoc,sum_times]
  grind

/-- Read the old value before overwriting it, including for self-references. -/
def write (x : I → K) (j : I) (v : K) := fun i => if i = j then v else x i

def reverseWrite (j : I) (a y : Form I K) :=
  add y (scale (y.w j) (add a (scale (-1) (slot j))))

theorem replace (d : Domain I) (x : I → K) (j : I) (v : K) (y : Form I K) :
    eval d y (write x j v) = eval d y x + y.w j * (v - x j) := by
  have h : (fun i => y.w i * write x j v i) =
           (fun i => y.w i * x i + atKey j (y.w j * (v - x j)) i) := by
    funext i
    by_cases e : i = j
    · subst i
      simp only [write,atKey]
      grind
    · simp only [write,atKey,if_neg e,Semiring.add_zero]
  simp only [eval,dot,h,sum_plus,sum_single d.keys d.once,if_pos (d.all j)]
  grind

theorem pullWrite (d : Domain I) (x : I → K) (j : I) (a y : Form I K) :
    eval d (reverseWrite j a y) x = eval d y (write x j (eval d a x)) := by
  rw [replace]
  simp only [reverseWrite,addEval,scaleEval,slotEval]
  grind

/-- Imperative affine code. A report adds a scalar to the readout.
    The payload of a set instruction is read before its output is changed. -/
inductive Op (I K : Type) where
  | set (j : I) (a : Form I K)
  | report (a : Form I K)

def run (d : Domain I) : List (Op I K) → (I → K) → Form I K → K
  | [], x, y => eval d y x
  | .set j a :: ops, x, y => run d ops (write x j (eval d a x)) y
  | .report a :: ops, x, y => eval d a x + run d ops x y

def pull : List (Op I K) → Form I K → Form I K
  | [], y => y
  | .set j a :: ops, y => reverseWrite j a (pull ops y)
  | .report a :: ops, y => add a (pull ops y)

theorem pullRun (d : Domain I) (x : I → K) (y : Form I K) (ops : List (Op I K)) :
    eval d (pull ops y) x = run d ops x y := by
  induction ops generalizing x with
  | nil => rfl
  | cons op ops ih =>
    cases op with
    | set j a => rw [pull,pullWrite,ih,run]
    | report a => rw [pull,addEval,ih,run]

theorem compose (a b : List (Op I K)) (y : Form I K) :
    pull (a ++ b) y = pull a (pull b y) := by
  induction a with
  | nil => rfl
  | cons h t ih => cases h <;> simp only [List.cons_append,pull,ih]

#print axioms pullWrite
#print axioms pullRun
#print axioms compose
end AffinePull
