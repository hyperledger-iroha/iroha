import Std

/-!
Horner evaluation at distinct nodes preserves the uniform distribution
of a low coefficient block, even after adding any fixed tail contribution.
A fixed contribution here can represent x^28 times the higher part of the
polynomial. No assertion is made about a posterior distribution given roots.
-/
namespace PadNodes
open Lean.Grind
open scoped Classical
variable {K : Type} [Field K] {n : Nat}

abbrev Block (K : Type) (n : Nat) := Fin n → K

def drop (v : Block K (n+1)) : Block K n := fun i => v i.succ

def push (a : K) (v : Block K n) : Block K (n+1) := Fin.cases a v

omit [Field K] in
private theorem eta (v : Block K (n+1)) : push (v 0) (drop v) = v := by
  funext i
  cases i using Fin.cases <;> rfl

def horner : (n : Nat) → Block K n → K → K
  | 0, _, _ => 0
  | n+1, p, x => p 0 + x * horner n (drop p) x

/-- Form the polynomial y + (X-z) q(X). -/
def build : (n : Nat) → K → K → Block K n → Block K (n+1)
  | 0, _, y, _ => fun _ => y
  | n+1, z, y, q => push (y - z*q 0) (build n z (q 0) (drop q))

theorem evaluate (n : Nat) (z y : K) (q : Block K n) (x : K) :
    horner (n+1) (build n z y q) x = y + (x-z)*horner n q x := by
  induction n generalizing y with
  | zero => simp only [horner,build]; grind
  | succ n ih =>
    change y - z*q 0 + x * horner (n+1) (build n z (q 0) (drop q)) x = _
    rw [ih, horner]
    grind

private theorem decompose (n : Nat) (z : K) (p : Block K (n+1)) :
    ∃ y q, p = build n z y q := by
  induction n with
  | zero =>
    refine ⟨p 0, Fin.elim0, ?_⟩
    funext i
    have hi : i = 0 := by omega
    rw [hi]
    rfl
  | succ n ih =>
    obtain ⟨a,b,h⟩ := ih (drop p)
    refine ⟨p 0 + z*a, push a b, ?_⟩
    change p = push (p 0 + z*a - z*a) (build n z a b)
    rw [← h, show p 0 + z*a - z*a = p 0 from by grind, eta]

def distinct (x : Block K n) : Prop := ∀ i j, x i = x j → i = j

omit [Field K] in
private theorem tailDistinct (x : Block K (n+1)) (h : distinct x) :
    distinct (drop x) := by
  intro i j e
  exact Fin.succ_inj.mp (h _ _ e)

private theorem diff (x : Block K (n+1)) (h : distinct x) (i : Fin n) :
    x i.succ - x 0 ≠ 0 := by
  intro e
  have eq : x i.succ = x 0 := by grind
  exact Fin.succ_ne_zero i (h _ _ eq)

def fit : (n : Nat) → Block K n → Block K n → Block K n
  | 0, _, _ => Fin.elim0
  | n+1, x, y => build n (x 0) (y 0) (fit n (drop x)
      (fun i => (y i.succ - y 0) / (x i.succ - x 0)))

theorem interpolate (n : Nat) (x : Block K n) (h : distinct x) (y : Block K n)
    (i : Fin n) : horner n (fit n x y) (x i) = y i := by
  induction n with
  | zero => exact Fin.elim0 i
  | succ n ih =>
    rw [fit, evaluate]
    cases i using Fin.cases with
    | zero => grind
    | succ i =>
      have a := ih (drop x) (tailDistinct x h)
        (fun j => (y j.succ - y 0) / (x j.succ - x 0)) i
      unfold drop at a
      unfold drop
      rw [a]
      have nz := diff x h i
      grind

theorem unique (n : Nat) (x : Block K n) (h : distinct x) (p q : Block K n)
    (eq : ∀ i, horner n p (x i) = horner n q (x i)) : p = q := by
  induction n with
  | zero => exact funext (fun i => Fin.elim0 i)
  | succ n ih =>
    obtain ⟨u,a,rfl⟩ := decompose n (x 0) p
    obtain ⟨v,b,rfl⟩ := decompose n (x 0) q
    simp only [evaluate] at eq
    have uv : u = v := by have e := eq 0; grind
    have ab : a = b := by
      apply ih (drop x) (tailDistinct x h)
      intro i
      have e := eq i.succ
      have nz := diff x h i
      unfold drop
      grind
    rw [uv, ab]

def samples (x fixed p : Block K n) : Block K n :=
  fun i => horner n p (x i) + fixed i

theorem perm (x fixed : Block K n) (h : distinct x) (all : List (Block K n))
    (once : all.Nodup) (full : ∀ p, p ∈ all) :
    (all.map (samples x fixed)).Perm all := by
  have one : (all.map (samples x fixed)).Nodup := by
    unfold List.Nodup at *
    apply List.pairwise_map.mpr
    refine once.imp ?_
    intro p q ne eq
    apply ne
    apply unique n x h
    intro i
    have e := congrFun eq i
    unfold samples at e
    grind
  apply List.perm_iff_count.mpr
  intro y
  have mem : y ∈ all.map (samples x fixed) := by
    let t : Block K n := fun i => y i - fixed i
    refine List.mem_map.mpr ⟨fit n x t, full _, ?_⟩
    funext i
    rw [samples,interpolate n x h]
    unfold t
    grind
  rw [one.count,once.count,if_pos mem,if_pos (full _)]

/-- Complete the Horner pass after evaluating the high coefficient tail. -/
def finish : (n : Nat) → Block K n → K → K → K
  | 0, _, _, hi => hi
  | n+1, lo, x, hi => lo 0 + x * finish n (drop lo) x hi

theorem split (n : Nat) (lo : Block K n) (x hi : K) :
    finish n lo x hi = horner n lo x + x^n * hi := by
  induction n with
  | zero => rw [finish,horner,Semiring.pow_zero]; grind
  | succ n ih => rw [finish,horner,ih,Semiring.pow_succ]; grind

/-- Every 28-word output has the same count as every 28-word input. -/
theorem quartetPads (x fixed : Block K 28) (h : distinct x)
    (all : List (Block K 28)) (once : all.Nodup) (full : ∀ p, p ∈ all) :
    (all.map (samples x fixed)).Perm all :=
  perm x fixed h all once full

/-- The implementation uses the low 23 bits of leaf 4i, in reverse
    order. Raising the point to its fourth power multiplies the exponent
    by four. The two low zero bits leave this exponent below 2^23. -/
def reverse : Nat → Nat → Nat
  | 0, _ => 0
  | m+1, k => (k%2) * 2^m + reverse m (k/2)

def exponent (i : Fin 28) := reverse 23 (4*i.val) * 4

theorem range : ∀ i : Fin 28, exponent i < 2^23 := by decide

theorem indices : ∀ i j : Fin 28, exponent i = exponent j → i = j := by decide

theorem nodes (shift w : K) (nz : shift ≠ 0)
    (primitive : ∀ a b : Nat, a < 2^23 → b < 2^23 → w^a = w^b → a=b) :
    distinct (fun i : Fin 28 => (shift * w^(reverse 23 (4*i.val)))^4) := by
  have power (a : Nat) : (shift * w^a)^4 = shift^4 * w^(a*4) := by
    rw [show a*4=a+a+a+a from by omega]
    simp only [Semiring.pow_add]
    grind
  intro i j e
  dsimp only at e
  rw [power,power] at e
  apply indices
  apply primitive _ _ (range i) (range j)
  unfold exponent
  grind

#print axioms PadNodes.split
#print axioms PadNodes.nodes
#print axioms PadNodes.evaluate
#print axioms PadNodes.interpolate
#print axioms PadNodes.unique
#print axioms PadNodes.quartetPads
end PadNodes
