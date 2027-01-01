import CubicMap

/-!
The three cubic images in the packet. The two free offsets act on X
and V−R. At all query points U−L has a unique compatible offset.
This establishes consistency and cancellation at fixed query data,
pads and offsets. It assumes no security property of any hash.
In particular it makes no assertion that the private inputs are
remainders of either committed coefficient vector.
-/
namespace Gap.Image
open Lean.Grind
open Common (Extension Row eval modulus monic point)
open CubicMap (add applyMap)

variable {E K : Type} [Field E] [Field K]

structure Query (E : Type) where
  u : E
  v : E
  a : E
  b : E
  scale : Row E
  step : Row E
  n : Nat
  y : E

structure Triple (E : Type) where
  x : Row E
  u : Row E
  v : Row E

def sub (x y : Row E) : Row E :=
  ((x.1.1-y.1.1,x.1.2-y.1.2),(x.2.1-y.2.1,x.2.2-y.2.2))

variable (e : Extension E K) (q : Query E)

def divisor := modulus e q.u q.v q.a q.b

def atQueries (p : K → Prop) :=
  p (e.up q.u) ∧ p (e.up q.v) ∧ p (point e q.a q.b)

def packet (l r dx dv : Row E) (s : Triple E) : Triple E where
  x := add s.x dx
  u := add (sub s.u l)
    (sub (applyMap (divisor e q) q.scale dx) (applyMap (divisor e q) q.step dv))
  v := add (sub s.v r) dv

def privateAt (l r : Row E) (s : Triple E) (t : K) :=
  eval e q.scale t * eval e s.x t - eval e s.u t + eval e l t -
    eval e q.step t * (eval e s.v t - eval e r t) = t^q.n * e.up q.y

def publicAt (z : Triple E) (t : K) :=
  eval e q.scale t * eval e z.x t - eval e z.u t -
    eval e q.step t * eval e z.v t = t^q.n * e.up q.y

def valid (l r : Row E) (s : Triple E) := atQueries e q (privateAt e q l r s)
def check (z : Triple E) := atQueries e q (publicAt e q z)

/-- Only the two free coordinates of the private-to-public map are
    compared directly. Both sets of three equation checks are retained. -/
def opens (l r dx dv : Row E) (s z : Triple E) :=
  valid e q l r s ∧ check e q z ∧ z.x = add s.x dx ∧ z.v = add (sub s.v r) dv

private theorem add_eval (x y : Row E) (t : K) :
    eval e (add x y) t = eval e x t + eval e y t := by
  simp only [eval,add,e.add]
  grind

private theorem sub_eval (x y : Row E) (t : K) :
    eval e (sub x y) t = eval e x t - eval e y t := by
  simp only [eval,sub,e.sub]
  grind

/-- Repeated squaring in the quartic algebra. After k stages the
    two cubics represent T^(2^k) and the reverse weight product G. -/
def powers (m : Row E) (r : Nat → E) : Nat → Row E × Row E
  | 0 => (CubicMap.indeterminate, ((1,0),(0,0)))
  | k+1 =>
    let (w,g) := powers m r k
    (applyMap m w w, CubicMap.nextG m w g (r k))

def weight (r : Nat → E) (t : K) : Nat → K
  | 0 => 1
  | k+1 => weight r t k * (e.up (r k) + (1-e.up (r k))*t^(2^k))

private theorem liftOne : e.up 1 = 1 := by
  have nz : e.up 1 ≠ 0 := fun h => by
    have := e.inject (h.trans e.zero.symm)
    grind
  have inv := Field.mul_inv_cancel nz
  have h := e.mul 1 1
  rw [show (1:E)*1 = 1 by grind] at h
  grind

private theorem ind_eval (t : K) : eval e CubicMap.indeterminate t = t := by
  simp only [eval,CubicMap.indeterminate,e.zero,liftOne]
  grind

private theorem scaled_eval (f : Row E) (a : E) (t : K) :
    eval e (CubicMap.scaled f a) t = eval e f t * e.up a := by
  simp only [eval,CubicMap.scaled,e.mul]
  grind

theorem powers_eval (m : Row E) (r : Nat → E) (t : K) (root : monic e m t = 0) (k : Nat) :
    eval e (powers m r k).1 t = t^(2^k) ∧
    eval e (powers m r k).2 t = weight e r t k := by
  induction k with
  | zero =>
    rw [powers, weight,ind_eval]
    simp only [eval,e.zero,liftOne,Nat.pow_zero]
    grind
  | succ k ih =>
    simp only [powers,weight,CubicMap.nextG,add_eval,scaled_eval,
      CubicMap.map_eval e m t root,ih.1,ih.2,e.sub,liftOne]
    rw [Nat.pow_succ,Nat.mul_two,Semiring.pow_add]
    grind

/-- Query parameters in coefficient form, suitable for applying the
    two shifts in packet. Here n = 2^k and y is the claimed pivot. -/
def query (u v a b y : E) (r : Nat → E) (k : Nat) : Query E :=
  let m := modulus e u v a b
  let (w,g) := powers m r k
  ⟨u,v,a,b,CubicMap.shift m g,CubicMap.shift m w,2^k,y⟩

theorem weights (u v a b y : E) (r : Nat → E) (k : Nat) :
    let d := query e u v a b y r k
    atQueries e d (fun t =>
      eval e d.scale t = t*weight e r t k ∧ eval e d.step t = t^(d.n+1)) := by
  have atRoot (t : K) (root : monic e (modulus e u v a b) t = 0) :
      let d := query e u v a b y r k
      eval e d.scale t = t*weight e r t k ∧ eval e d.step t = t^(d.n+1) := by
    have p := powers_eval e _ r t root k
    simp only [query,CubicMap.shift_eval e _ t _ root,p.1,p.2,Semiring.pow_succ]
    grind
  refine ⟨atRoot _ ?_,atRoot _ ?_,atRoot _ ?_⟩ <;>
    simp only [query,Common.factor] <;> grind

theorem pointwise (l r dx dv : Row E) (s : Triple E) (t : K)
    (root : monic e (divisor e q) t = 0) :
    publicAt e q (packet e q l r dx dv s) t ↔ privateAt e q l r s t := by
  simp only [publicAt,privateAt,packet,add_eval,sub_eval,CubicMap.map_eval e _ t root]
  grind

theorem equations (l r dx dv : Row E) (s : Triple E) :
    check e q (packet e q l r dx dv s) ↔ valid e q l r s := by
  have roots : atQueries e q (fun t => monic e (divisor e q) t = 0) := by
    refine ⟨?_,?_,?_⟩ <;> simp only [divisor,Common.factor] <;> grind
  unfold check valid atQueries
  rw [pointwise e q l r dx dv s _ roots.1, pointwise e q l r dx dv s _ roots.2.1,
    pointwise e q l r dx dv s _ roots.2.2]

private def coeffs (c : Row E) := [c.1.1,c.1.2,c.2.1,c.2.2]

private theorem read_coeffs (c : Row E) (t : K) :
    Common.readRow e (coeffs c) t = eval e c t := by
  simp only [coeffs,Common.read_cons,eval]
  have nil : Common.readRow e [] t = 0 := rfl
  rw [nil]
  grind

private theorem determined (diff : q.u ≠ q.v) (high : q.b ≠ 0) (x y : Row E)
    (h : atQueries e q (fun t => eval e x t = eval e y t)) : x = y := by
  have get (z : Row E) (p : atQueries e q (fun t => eval e z t = eval e y t)) :
      z = Common.reduceRow (divisor e q) (coeffs y) := by
    apply Common.unique e q.u q.v q.a q.b diff high
    · exact p.1.trans (read_coeffs e y _).symm
    · exact p.2.1.trans (read_coeffs e y _).symm
    · exact p.2.2.trans (read_coeffs e y _).symm
  exact (get x h).trans (get y ⟨rfl,rfl,rfl⟩).symm

/-- At admissible points the third public row is a function of the
    first and last public rows and the query alone. -/
theorem forced (diff : q.u ≠ q.v) (high : q.b ≠ 0) (z w : Triple E)
    (hz : check e q z) (hw : check e q w) (hx : z.x = w.x) (hv : z.v = w.v) :
    z = w := by
  have atOne (t : K) (a : publicAt e q z t) (b : publicAt e q w t) :
      eval e z.u t = eval e w.u t := by
    unfold publicAt at a b
    rw [hx,hv] at a
    grind
  have hu := determined e q diff high z.u w.u
    ⟨atOne _ hz.1 hw.1,atOne _ hz.2.1 hw.2.1,atOne _ hz.2.2 hw.2.2⟩
  cases z
  cases w
  congr

theorem exact_image (diff : q.u ≠ q.v) (high : q.b ≠ 0) (l r dx dv : Row E) (s z : Triple E) :
    opens e q l r dx dv s z ↔ valid e q l r s ∧ z = packet e q l r dx dv s := by
  constructor
  · rintro ⟨vs,hz,hx,hv⟩
    exact ⟨vs, forced e q diff high _ _ hz ((equations e q l r dx dv s).mpr vs) hx hv⟩
  · rintro ⟨vs,rfl⟩
    exact ⟨vs,(equations e q l r dx dv s).mpr vs,rfl,rfl⟩

private theorem cancel (r d : Row E) {x y : Row E}
    (h : add (sub x r) d = add (sub y r) d) : x = y := by
  simp only [add,sub,Prod.mk.injEq] at h
  apply Prod.ext <;> apply Prod.ext <;> grind

private theorem cancelFree (d : Row E) {x y : Row E}
    (h : add x d = add y d) : x = y := by
  simp only [add,Prod.mk.injEq] at h
  apply Prod.ext <;> apply Prod.ext <;> grind

/-- At fixed offsets and pads all three rows cancel, including the
    offset implicitly enforced by the public equation. -/
theorem binding (diff : q.u ≠ q.v) (high : q.b ≠ 0) (l r dx dv : Row E) (s t z : Triple E)
    (hs : opens e q l r dx dv s z) (ht : opens e q l r dx dv t z) : s = t := by
  have eq := ((exact_image e q diff high l r dx dv s z).mp hs).2.symm.trans
    ((exact_image e q diff high l r dx dv t z).mp ht).2
  have hx : s.x = t.x := cancelFree dx (congrArg Triple.x eq)
  have hu : s.u = t.u := cancel l _ (congrArg Triple.u eq)
  have hv : s.v = t.v := cancel r dv (congrArg Triple.v eq)
  cases s
  cases t
  congr


/-- Reconstruct the complete public triple from the two free cubics
    and the public input alone. The supplied cubic w represents T^n. -/
def complete (w x v : Row E) : Triple E where
  x := x
  u := sub (applyMap (divisor e q) q.scale x)
      (add (applyMap (divisor e q) q.step v) (CubicMap.scaled w q.y))
  v := v

theorem complete_check (w x v : Row E)
    (hw : atQueries e q (fun t => eval e w t = t^q.n)) :
    check e q (complete e q w x v) := by
  have atRoot (t : K) (root : monic e (divisor e q) t = 0) (h : eval e w t = t^q.n) :
      publicAt e q (complete e q w x v) t := by
    simp only [publicAt,complete,sub_eval,add_eval,CubicMap.map_eval e _ t root,scaled_eval,h]
    grind
  refine ⟨atRoot _ ?_ hw.1, atRoot _ ?_ hw.2.1, atRoot _ ?_ hw.2.2⟩ <;>
    simp only [divisor,Common.factor] <;> grind

/-- The third image is deterministic post-processing of the first
    two free images. No mask or pad is needed by this calculation. -/
theorem recover (u v a b y : E) (r : Nat → E) (k : Nat)
    (diff : u ≠ v) (high : b ≠ 0) (z : Triple E) :
    let m := modulus e u v a b
    let d := query e u v a b y r k
    check e d z ↔ z = complete e d (powers m r k).1 z.x z.v := by
  let m := modulus e u v a b
  let d := query e u v a b y r k
  have w : atQueries e d (fun t => eval e (powers m r k).1 t = t^d.n) := by
    have atRoot (t : K) (h : monic e m t = 0) := (powers_eval e m r t h k).1
    refine ⟨atRoot _ ?_,atRoot _ ?_,atRoot _ ?_⟩ <;>
      simp only [m,d,query,Common.factor] <;> grind
  have h := complete_check e d (powers m r k).1 z.x z.v w
  constructor
  · intro hz
    exact forced e d diff high z _ hz h rfl rfl
  · intro eq
    exact (congrArg (check e d) eq).mpr h

end Gap.Image

#print axioms Gap.Image.powers_eval
#print axioms Gap.Image.weights
#print axioms Gap.Image.pointwise
#print axioms Gap.Image.equations
#print axioms Gap.Image.forced
#print axioms Gap.Image.exact_image
#print axioms Gap.Image.binding
#print axioms Gap.Image.complete_check
#print axioms Gap.Image.recover
