import Common

/-!
One coefficient stream for the three masked tests. Packing is into the
E-vector space E × E × K. Each parent keeps its own such space. A list
of coefficient-weight pairs specifies a linear form, not a wire format.
The rows are private, with X and the cubics already embedded in E.
-/
namespace Gap.PackedClaim
open Lean.Grind
open Common (Extension Row readRow reduceRow modulus eval point)

variable {E K : Type} [Field E] [Field K]

abbrev Pack (E K : Type) := E × E × K

def add (x y : Pack E K) : Pack E K :=
  (x.1 + y.1, x.2.1 + y.2.1, x.2.2 + y.2.2)

variable (e : Extension E K)

def scale (a : E) (w : Pack E K) : Pack E K :=
  (a*w.1, a*w.2.1, e.up a*w.2.2)

theorem linear (a b x y : E) (w : Pack E K) :
    scale e (a*x + b*y) w = add (scale e a (scale e x w)) (scale e b (scale e y w)) := by
  simp only [scale, add, e.add, e.mul, Prod.mk.injEq]
  grind

def dot : List (E × Pack E K) → Pack E K
  | [] => (0,0,0)
  | (x,w)::xs => add (scale e x w) (dot xs)

theorem append (xs ys : List (E × Pack E K)) :
    dot e (xs ++ ys) = add (dot e xs) (dot e ys) := by
  induction xs with
  | nil =>
    rw [List.nil_append,dot]
    generalize dot e ys = z
    obtain ⟨a,b,c⟩ := z
    simp only [add, Prod.mk.injEq]
    grind
  | cons a xs ih =>
    obtain ⟨x,w⟩ := a
    simp only [List.cons_append,dot,ih,add,Prod.mk.injEq]
    grind

def base (t : E) : List E → E
  | [] => 0
  | x::xs => base t xs * t + x

theorem liftBase (z : E) (xs : List E) :
    e.up (base z xs) = readRow e xs (e.up z) := by
  induction xs with
  | nil => exact e.zero
  | cons x xs ih => rw [base,e.add,e.mul,ih,Common.read_cons]

def values (z : Pack E K) (xs : List E) : Pack E K :=
  (base z.1 xs, base z.2.1 xs, readRow e xs z.2.2)

def cubic (c : Row E) (z : E) :=
  c.1.1 + z*(c.1.2 + z*(c.2.1 + z*c.2.2))

/-- A private cubic represents the packed evaluations precisely when
    it is the remainder of this particular coefficient list. -/
theorem remainder (u v a b : E) (diff : u ≠ v) (high : b ≠ 0)
    (xs : List E) (c : Row E) :
    (cubic c u, cubic c v, eval e c (point e a b)) = values e (u,v,point e a b) xs ↔
      c = reduceRow (modulus e u v a b) xs := by
  have eq (r : Row E) (z : E) :
      cubic r z = base z xs ↔ eval e r (e.up z) = readRow e xs (e.up z) := by
    have h : e.up (cubic r z) = eval e r (e.up z) := by simp only [cubic,eval,e.add,e.mul]
    rw [← h, ← liftBase]
    exact ⟨congrArg e.up, fun h => e.inject h⟩
  simp only [values, Prod.mk.injEq, eq]
  constructor
  · rintro ⟨hu,hv,ht⟩
    exact Common.unique e u v a b diff high xs c hu hv ht
  · rintro rfl
    obtain ⟨hu,hv,ht,_⟩ := Common.common e u v a b xs
    exact ⟨hu,hv,ht⟩

/-- Compute each geometric progression in its own field. -/
def advance (w z : Pack E K) : Pack E K :=
  (w.1*z.1, w.2.1*z.2.1, w.2.2*z.2.2)

def block (z : Pack E K) : Pack E K → List E → List (E × Pack E K)
  | _, [] => []
  | w, x::xs => (x,w)::block z (advance w z) xs

theorem weighted (z w : Pack E K) (xs : List E) :
    dot e (block z w xs) = advance w (values e z xs) := by
  induction xs generalizing w with
  | nil =>
    simp only [block,dot,values,base,advance,readRow,List.reverse_nil,List.foldl_nil,Prod.mk.injEq]
    grind
  | cons x xs ih =>
    rw [block,dot,ih]
    simp only [add,scale,advance,values,base,Common.read_cons,Prod.mk.injEq]
    grind

structure Rows (E : Type) where
  x : List E
  u : List E
  v : List E
  l : List E
  r : List E

/-- The caller fixes the points and the corresponding G values. -/
structure Query (E K : Type) where
  z : Pack E K
  g : Pack E K
  n : Nat
  y : E

def power (z : Pack E K) (n : Nat) : Pack E K := (z.1^n, z.2.1^n, z.2.2^n)

def stream (q : Query E K) (s : Rows E) :=
  let z := q.z
  let d := power z (q.n+1)
  block z (advance z q.g) s.x ++ block z (-1,-1,-1) s.u ++
    block z (-d.1,-d.2.1,-d.2.2) s.v ++ block z (1,1,1) s.l ++ block z d s.r

private theorem block_length (z w : Pack E K) (xs : List E) :
    (block z w xs).length = xs.length := by
  induction xs generalizing w with
  | nil => rfl
  | cons x xs ih => rw [block,List.length_cons,ih,List.length_cons]

theorem stream_length (q : Query E K) (s : Rows E)
    (hx : s.x.length = q.n) (hu : s.u.length = q.n) (hv : s.v.length = q.n)
    (hl : s.l.length = 4) (hr : s.r.length = 4) :
    (stream q s).length = 3*q.n + 8 := by
  simp only [stream,List.length_append,block_length,hx,hu,hv,hl,hr]
  omega

def target (q : Query E K) := scale e q.y (power q.z q.n)

def passes {A : Type} [Field A] (n : Nat) (t g y x u v l r : A) :=
  t*g*x - u - t^(n+1)*v + l + t^(n+1)*r = t^n*y

def checks (q : Query E K) (s : Rows E) :=
  let atEnd (z g : E) := passes q.n z g q.y (base z s.x) (base z s.u)
    (base z s.v) (base z s.l) (base z s.r)
  let atTower := fun a => readRow e a q.z.2.2
  atEnd q.z.1 q.g.1 ∧ atEnd q.z.2.1 q.g.2.1 ∧
    passes q.n q.z.2.2 q.g.2.2 (e.up q.y) (atTower s.x) (atTower s.u)
      (atTower s.v) (atTower s.l) (atTower s.r)

private theorem signs {A : Type} [Field A] (n : Nat) (t g y x u v l r : A) :
    t*g*x + -1*u + -(t^(n+1))*v + 1*l + t^(n+1)*r = y*t^n ↔
      passes n t g y x u v l r := by
  unfold passes
  grind

theorem exact_stream (q : Query E K) (s : Rows E) :
    dot e (stream q s) = target e q ↔ checks e q s := by
  simp only [stream,append,weighted,add,advance,power,values,target,scale,
    Prod.mk.injEq,signs,checks]

theorem parents (p q : Query E K) (r s : Rows E) :
    (dot e (stream p r), dot e (stream q s)) = (target e p, target e q) ↔
      checks e p r ∧ checks e q s := by
  rw [Prod.mk.injEq,exact_stream,exact_stream]

end Gap.PackedClaim

#print axioms Gap.PackedClaim.linear
#print axioms Gap.PackedClaim.remainder
#print axioms Gap.PackedClaim.stream_length
#print axioms Gap.PackedClaim.exact_stream
#print axioms Gap.PackedClaim.parents
