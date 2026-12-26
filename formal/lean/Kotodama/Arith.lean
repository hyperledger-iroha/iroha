import Kotodama.Syntax

/-!
# Polynomial arithmetic

The operations the checker evaluates. They are written with the natural number operations the Lean
kernel accelerates, and matched on constructors only, so that kernel reduction stays fast.
-/

namespace Kotodama

noncomputable section

/-! ## Integers -/

/-- `if b then x else y`, as one recursor for the kernel. -/
macro "ite' " b:term:max x:term:max y:term:max : term => `(@Bool.rec (fun _ => _) $y $x $b)

/-- `m - n`. -/
def isub (m n : Nat) : Int :=
  ite' (Nat.ble n m) (.ofNat (Nat.sub m n)) (.negSucc (Nat.sub n (Nat.succ m)))

/-- `-n`. -/
def inegNat (n : Nat) : Int := isub 0 n

/-- Sum. -/
def iadd (a b : Int) : Int :=
  @Int.rec (fun _ => Int)
    (fun m => @Int.rec (fun _ => Int) (fun n => .ofNat (Nat.add m n))
      (fun n => isub m (Nat.succ n)) b)
    (fun m => @Int.rec (fun _ => Int) (fun n => isub n (Nat.succ m))
      (fun n => .negSucc (Nat.succ (Nat.add m n))) b) a

/-- Product. -/
def imul (a b : Int) : Int :=
  @Int.rec (fun _ => Int)
    (fun m => @Int.rec (fun _ => Int) (fun n => .ofNat (Nat.mul m n))
      (fun n => inegNat (Nat.mul m (Nat.succ n))) b)
    (fun m => @Int.rec (fun _ => Int) (fun n => inegNat (Nat.mul (Nat.succ m) n))
      (fun n => .ofNat (Nat.mul (Nat.succ m) (Nat.succ n))) b) a

/-- Negation. -/
def ineg (a : Int) : Int :=
  @Int.rec (fun _ => Int) (fun n => inegNat n) (fun n => .ofNat (Nat.succ n)) a

/-- `c = 0`. -/
def isZero (c : Int) : Bool :=
  @Int.rec (fun _ => Bool) (fun n => Nat.beq n 0) (fun _ => false) c

/-- `0 ≤ c`. -/
def isNonneg (c : Int) : Bool :=
  @Int.rec (fun _ => Bool) (fun _ => true) (fun _ => false) c

/-- `0 < c`. -/
def isPos (c : Int) : Bool :=
  @Int.rec (fun _ => Bool) (fun n => Nat.ble 1 n) (fun _ => false) c

/-- Absolute value. -/
def iabs (c : Int) : Nat :=
  @Int.rec (fun _ => Nat) (fun n => n) (fun n => Nat.succ n) c

/-! ## Booleans, lists, bit sets -/

/-- Conjunction over a list. -/
def allB {α : Type} (p : α → Bool) (as : List α) : Bool :=
  @List.rec α (fun _ => Bool) true (fun a _ ih => ite' (p a) ih false) as

/-- Disjunction over a list. -/
def anyB {α : Type} (p : α → Bool) (as : List α) : Bool :=
  @List.rec α (fun _ => Bool) false (fun a _ ih => ite' (p a) true ih) as

/-- Membership in a bit set. -/
def mem (s i : Nat) : Bool := Nat.beq (Nat.land (Nat.shiftRight s i) 1) 1

/-- The bit set with one more member. -/
def insert (s i : Nat) : Nat := Nat.lor s (Nat.shiftLeft 1 i)

/-- The bit set of a list. -/
def mask (as : List Nat) : Nat :=
  @List.rec Nat (fun _ => Nat) 0 (fun a _ ih => insert ih a) as

/-- Decisions about one more node. The members are in the bits from 64 on. The lower bits only make
different sets look different to the hash tables of the kernel, which use the low bits of a
number. -/
def put (s i : Nat) : Nat :=
  Nat.xor (Nat.lor s (Nat.shiftLeft 1 (Nat.add i 64)))
    (Nat.mod (Nat.mul (Nat.succ i) 11400714819323198485) 18446744073709551616)

/-- Whether the node is decided. -/
def has (s i : Nat) : Bool := mem s (Nat.add i 64)

/-- `k n`, with `n` evaluated first. -/
def force (n : Nat) (k : Nat → Bool) : Bool :=
  @Nat.rec (fun _ => Bool) (k 0) (fun m _ => k (Nat.succ m)) n

/-- Lookup. -/
def Tree.get {α : Type} (t : Tree α) : Nat → α :=
  @Tree.rec α (fun _ => Nat → α) (fun a _ => a)
    (fun mid _ _ l r i => ite' (Nat.ble mid i) (r i) (l i)) t

/-! ## Polynomials -/

/-- Order of monomials. -/
def cmpMono (as : List Nat) : List Nat → Ordering :=
  @List.rec Nat (fun _ => List Nat → Ordering)
    (fun bs => @List.rec Nat (fun _ => Ordering) .eq (fun _ _ _ => .lt) bs)
    (fun a _ ih bs => @List.rec Nat (fun _ => Ordering) .gt
      (fun b bs _ => ite' (Nat.beq a b) (ih bs) (ite' (Nat.ble a b) .lt .gt)) bs) as

/-- Insertion into a sorted list. -/
def insMono (a : Nat) (as : List Nat) : List Nat :=
  @List.rec Nat (fun _ => List Nat) [a]
    (fun b bs ih => ite' (Nat.ble a b) (a :: b :: bs) (b :: ih)) as

/-- Product of monomials. -/
def mulMono (m n : List Nat) : List Nat :=
  @List.rec Nat (fun _ => List Nat) n (fun a _ ih => insMono a ih) m

namespace IPoly

/-- Add a constant. -/
def addConst (k : Int) (p : IPoly) : IPoly :=
  @IPoly.rec (fun _ => IPoly) (fun c => .const (iadd k c)) (fun c m _ ih => .cons c m ih) p

/-- `c·m + p + q`, where `add` adds `p`. -/
def addMono (c : Int) (m : List Nat) (add : IPoly → IPoly) (q : IPoly) : IPoly :=
  @IPoly.rec (fun _ => IPoly) (fun k => .cons c m (add (.const k)))
    (fun d n s ih => @Ordering.rec (fun _ => IPoly) (.cons c m (add (.cons d n s)))
      (.cons (iadd c d) m (add s)) (.cons d n ih) (cmpMono m n)) q

/-- Sum. -/
def add (p : IPoly) : IPoly → IPoly :=
  @IPoly.rec (fun _ => IPoly → IPoly) (fun k => addConst k) (fun c m _ ih => addMono c m ih) p

/-- Multiplication by a constant. -/
def smul (k : Int) (p : IPoly) : IPoly :=
  @IPoly.rec (fun _ => IPoly) (fun c => .const (imul k c)) (fun c m _ ih => .cons (imul k c) m ih) p

/-- Negation. -/
def neg (p : IPoly) : IPoly :=
  @IPoly.rec (fun _ => IPoly) (fun c => .const (ineg c)) (fun c m _ ih => .cons (ineg c) m ih) p

/-- Multiplication by `c·m`. -/
def mulTerm (c : Int) (m : List Nat) (p : IPoly) : IPoly :=
  @IPoly.rec (fun _ => IPoly) (fun k => .cons (imul c k) m (.const (.ofNat 0)))
    (fun d n _ ih => add (.cons (imul c d) (mulMono m n) (.const (.ofNat 0))) ih) p

/-- Product. -/
def mul (p q : IPoly) : IPoly :=
  @IPoly.rec (fun _ => IPoly) (fun k => smul k q) (fun c m _ ih => add (mulTerm c m q) ih) p

/-- The value of a polynomial without (nonzero) monomials. -/
def asConst (p : IPoly) : Option Int :=
  @IPoly.rec (fun _ => Option Int) (fun c => some c) (fun c _ _ ih => ite' (isZero c) ih none) p

/-- Whether the polynomial is zero. -/
def isNull (p : IPoly) : Bool :=
  @IPoly.rec (fun _ => Bool) (fun c => isZero c) (fun c _ _ ih => ite' (isZero c) ih false) p

/-- Absolute value of the first nonzero coefficient, or zero. -/
def lead (p : IPoly) : Nat :=
  @IPoly.rec (fun _ => Nat) (fun _ => 0) (fun c _ _ ih => ite' (isZero c) ih (iabs c)) p

/-- Greatest common divisor of the coefficients. -/
def gcd (p : IPoly) : Nat :=
  @IPoly.rec (fun _ => Nat) (fun _ => 0) (fun c _ _ ih => Nat.gcd (iabs c) ih) p

/-- The constant. -/
def cst (p : IPoly) : Int :=
  @IPoly.rec (fun _ => Int) (fun c => c) (fun _ _ _ ih => ih) p

/-- Whether every term is in the bit set. -/
def allIn (s : Nat) (p : IPoly) : Bool :=
  @IPoly.rec (fun _ => Bool) (fun _ => true) (fun _ m _ ih => ite' (allB (mem s) m) ih false) p

/-- One term. -/
def term (i : Nat) : IPoly := .cons (.ofNat 1) [i] (.const (.ofNat 0))

end IPoly

namespace Poly

/-- The constant zero. -/
def zero : Poly := ⟨.const (.ofNat 0), 0⟩

/-- One term. -/
def term (i : Nat) : Poly := ⟨.term i, 0⟩

/-- A positive multiple of `p - q`. -/
def diff (p q : Poly) : IPoly :=
  bif Nat.beq p.dm q.dm then p.num.add q.num.neg
  else (p.num.smul (.ofNat (Nat.succ q.dm))).add (q.num.smul (.negSucc p.dm))

/-- `p = q`. -/
def same (p q : Poly) : Bool := (diff p q).isNull

/-- `d / (dm + 1)` with `d = (m + 1)(n + 1)`. -/
def mulDm (m n : Nat) : Nat := Nat.add (Nat.mul m (Nat.succ n)) n

/-- Sum. -/
def add (p q : Poly) : Poly :=
  bif Nat.beq p.dm q.dm then ⟨p.num.add q.num, p.dm⟩
  else ⟨(p.num.smul (.ofNat (Nat.succ q.dm))).add (q.num.smul (.ofNat (Nat.succ p.dm))),
    mulDm p.dm q.dm⟩

/-- Product. -/
def mul (p q : Poly) : Poly := ⟨p.num.mul q.num, mulDm p.dm q.dm⟩

/-- Multiplication by an integer. -/
def smul (k : Int) (p : Poly) : Poly := ⟨p.num.smul k, p.dm⟩

/-- Integer coefficients, and every term is in the bit set. -/
def allIn (s : Nat) (p : Poly) : Bool := ite' (Nat.beq p.dm 0) (p.num.allIn s) false

end Poly

/-- Pairwise equality of tuples. -/
def sameAll : List Poly → List Poly → Bool
  | [], [] => true
  | p :: ps, q :: qs => bif p.same q then sameAll ps qs else false
  | _, _ => false

end

end Kotodama
