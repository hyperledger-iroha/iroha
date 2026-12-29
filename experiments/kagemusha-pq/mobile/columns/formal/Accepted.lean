import ResponseBox

/-!
A deterministic draw for a fixed public prefix. The challenge can depend
arbitrarily on the mask image and may fail. The accepted output contains
both the challenge and the bounded response.
-/
namespace ColumnFold.FS
open ColumnFold.Box
variable {I C M : Type}

abbrev Vec (I : Type) := I → Int
def Source (r : Vec I) := ∀ i, InBox (B+J) (r i)
def Fits (z : Vec I) := ∀ i, InBox B (z i)
def plusVec (r d : Vec I) : Vec I := fun i => r i + d i
def minusVec (z d : Vec I) : Vec I := fun i => z i - d i

theorem addSub (r d : Vec I) : minusVec (plusVec r d) d = r := by
  funext i
  exact Int.add_sub_cancel (r i) (d i)

theorem subAdd (z d : Vec I) : plusVec (minusVec z d) d = z := by
  funext i
  exact Int.sub_add_cancel (z i) (d i)

/-- All functions fixed by the public prefix. A failed draw is explicit. -/
structure Public (I C M : Type) where
  image : Vec I → M
  draw : M → Option C
  residual : C → Vec I → M

/-- Each satisfying input supplies a shift family. Reconstruction is
    required only for candidates inside the two prescribed boxes. -/
structure Input (p : Public I C M) where
  delta : C → Vec I
  bound : ∀ c i, -J ≤ delta c i ∧ delta c i ≤ J
  rebuild : ∀ r c, Source r → Fits (plusVec r (delta c)) →
    p.residual c (plusVec r (delta c)) = p.image r

variable {p : Public I C M}

def Accept (x : Input p) (r : Vec I) (c : C) : Prop :=
  Source r ∧ p.draw (p.image r) = some c ∧ Fits (plusVec r (x.delta c))

def Kept (x : Input p) := {r : Vec I // ∃ c, Accept x r c}

/-- The accepted public pairs do not refer to a choice of satisfying input. -/
def Pair (p : Public I C M) :=
  {q : C × Vec I // Fits q.2 ∧ p.draw (p.residual q.1 q.2) = some q.1}

variable {x : Input p}

theorem uniqueCoin {r : Vec I} {a b : C} (ha : Accept x r a) (hb : Accept x r b) :
    a = b :=
  Option.some.inj (ha.2.1.symm.trans hb.2.1)

/-- Read the coin from a successful draw, without a default challenge. -/
def coin (r : Kept x) : C :=
  (p.draw (p.image r.val)).get (by
    obtain ⟨c,_,hc,_⟩ := r.property
    simp only [hc, Option.isSome_some])

theorem selected (r : Kept x) : Accept x r.val (coin r) := by
  obtain ⟨c,hc⟩ := r.property
  have h : coin r = c := by
    unfold coin
    exact Option.get_of_eq_some _ hc.2.1
  rw [h]
  exact hc

def emit (r : Kept x) : Pair p :=
  ⟨(coin r,plusVec r.val (x.delta (coin r))),by
    obtain ⟨src,draw,ok⟩ := selected r
    exact ⟨ok,by rw [x.rebuild _ _ src ok,draw]⟩⟩

theorem restore (x : Input p) (q : Pair p) :
    Accept x (minusVec q.val.2 (x.delta q.val.1)) q.val.1 := by
  have src : Source (minusVec q.val.2 (x.delta q.val.1)) :=
    fun i => unshift _ _ (x.bound _ i) (q.property.1 i)
  have ok : Fits (plusVec (minusVec q.val.2 (x.delta q.val.1)) (x.delta q.val.1)) := by
    rw [subAdd]
    exact q.property.1
  exact ⟨src,by rw [←x.rebuild _ _ src ok,subAdd]; exact q.property.2,ok⟩

def recoverMask (x : Input p) (q : Pair p) : Kept x :=
  ⟨minusVec q.val.2 (x.delta q.val.1),q.val.1,restore x q⟩

theorem left (x : Input p) : Function.LeftInverse (recoverMask x) emit := by
  intro r
  apply Subtype.ext
  exact addSub r.val (x.delta (coin r))

theorem right (x : Input p) : Function.RightInverse (recoverMask x) emit := by
  intro q
  have h : coin (recoverMask x q) = q.val.1 :=
    uniqueCoin (selected (recoverMask x q)) (restore x q)
  apply Subtype.ext
  change (coin (recoverMask x q),
    plusVec (minusVec q.val.2 (x.delta q.val.1)) (x.delta (coin (recoverMask x q)))) = q.val
  rw [h,subAdd]

theorem fiber (x : Input p) (q : Pair p) :
    ∃ r : Kept x, emit r = q ∧ ∀ u : Kept x, emit u = q → u = r := by
  refine ⟨recoverMask x q,right x q,?_⟩
  intro u hu
  rw [←hu,left x u]

def exchange (y : Input p) (r : Kept x) : Kept y := recoverMask y (emit r)

theorem samePair (y : Input p) (r : Kept x) : emit (exchange y r) = emit r :=
  right y (emit r)

theorem sameImage (y : Input p) (r : Kept x) : p.image (exchange y r).val = p.image r.val := by
  have h (a : Input p) (t : Kept a) :
      p.residual (emit t).val.1 (emit t).val.2 = p.image t.val :=
    a.rebuild _ _ (selected t).1 (selected t).2.2
  rw [←h y (exchange y r),samePair,h x r]

theorem exchangeBack (y : Input p) (r : Kept x) : exchange x (exchange y r) = r := by
  exact congrArg (recoverMask x) (samePair y r) |>.trans (left x r)

/-- An inner mask in the symmetric box passes the range test for every
    challenge, including one obtained from the image of that same mask. -/
def Inner (r : Vec I) := ∀ i, InBox (B-J) (r i)

theorem innerRange (x : Input p) {r : Vec I} (hr : Inner r) (c : C) :
    Source r ∧ Fits (plusVec r (x.delta c)) := by
  constructor
  · intro i
    have h := hr i
    unfold InBox J at *
    omega
  · intro i
    have h := hr i
    have b := x.bound c i
    unfold plusVec InBox at *
    omega

theorem innerKept (x : Input p) {r : Vec I} {c : C} (hr : Inner r)
    (draw : p.draw (p.image r) = some c) : Accept x r c := by
  have h := innerRange x hr c
  exact ⟨h.1,draw,h.2⟩

/-- Nonnegative byte products permit a larger asymmetric inner interval. -/
def ByteInner (r : Vec I) := ∀ i, -B ≤ r i ∧ r i < B-J

theorem byteRange (x : Input p) (pos : ∀ c i, 0 ≤ x.delta c i)
    {r : Vec I} (hr : ByteInner r) (c : C) :
    Source r ∧ Fits (plusVec r (x.delta c)) := by
  constructor
  · intro i
    have h := hr i
    unfold InBox J at *
    omega
  · intro i
    have h := hr i
    have b := x.bound c i
    have lo := pos c i
    unfold plusVec InBox at *
    omega

theorem widths :
    B = 140737488355328 ∧ J = 66585600 ∧
    2*(B+J) = 281475109881856 ∧ 2*(B-J) = 281474843539456 ∧
    2*B-J = 281474910125056 ∧ 16*9344 = 149504 := by decide

#print axioms addSub
#print axioms subAdd
#print axioms uniqueCoin
#print axioms selected
#print axioms restore
#print axioms left
#print axioms right
#print axioms fiber
#print axioms samePair
#print axioms sameImage
#print axioms exchangeBack
#print axioms innerRange
#print axioms innerKept
#print axioms byteRange
#print axioms widths
end ColumnFold.FS
