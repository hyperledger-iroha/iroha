import BlockMask

/-!
The 18 new base words and the eight original cubic coefficients map
bijectively to (delta, X, U, V) at two quadratic points and one quartic
point, for fixed draws. This gives one preimage per view even when
delta is fixed. The conclusion does not condition on hash outputs,
public commitments, or adaptively selected draws.
-/
namespace Gap.BlockMask
open Lean.Grind
open JointMask (Sample Triple Vec)

variable {F E K : Type} [Field F] [Field E] [Field K]
abbrev Batch (E K : Type) := Triple E K
abbrev Masks (F : Type) := Block F × Vec F
abbrev View (E K : Type) := E × Batch E K × Batch E K × Batch E K

def nz (a : Batch E K) := a.1 ≠ 0 ∧ a.2.1 ≠ 0 ∧ a.2.2 ≠ 0

def aff (a b p : Batch E K) : Batch E K :=
  (b.1 + a.1 * p.1, b.2.1 + a.2.1 * p.2.1, b.2.2 + a.2.2 * p.2.2)

def back (a b x : Batch E K) : Batch E K :=
  ((x.1 - b.1) / a.1, (x.2.1 - b.2.1) / a.2.1, (x.2.2 - b.2.2) / a.2.2)

def plus (a b : Batch E K) : Batch E K :=
  (a.1 + b.1, a.2.1 + b.2.1, a.2.2 + b.2.2)

def minus (a b : Batch E K) : Batch E K :=
  (a.1 - b.1, a.2.1 - b.2.1, a.2.2 - b.2.2)

private theorem div_left (a b p : E) (h : a ≠ 0) : (b + a*p - b) / a = p := by
  have z := Field.mul_inv_cancel h
  rw [Field.div_eq_mul_inv]
  grind

private theorem div_right (a b x : E) (h : a ≠ 0) : b + a*((x-b)/a) = x := by
  have z := Field.div_mul_cancel (x := x-b) h
  grind

private theorem decode (a b p : Batch E K) (h : nz a) : back a b (aff a b p) = p := by
  simp only [back, aff, div_left _ _ _ h.1, div_left _ _ _ h.2.1, div_left _ _ _ h.2.2]

private theorem encode (a b x : Batch E K) (h : nz a) : aff a b (back a b x) = x := by
  simp only [back, aff, div_right _ _ _ h.1, div_right _ _ _ h.2.1, div_right _ _ _ h.2.2]

/-- Fixed contributions. At a point t use shift=t^s, top equal to the
    basis weight of the upper bits, prev=hist w t s, tg=t G(t), and
    target d=t^n y(d). The pivot may depend on the low fold d. -/
structure Fixed (E K : Type) where
  shift : Batch E K
  top : Batch E K
  prev : Batch E K
  x0 : Batch E K
  v0 : Batch E K
  tg : Batch E K
  target : E → Batch E K

variable (s : Sample F E K)

def combined (b : Vec F) : Batch E K :=
  (JointMask.pad s.toE s.n s.u b, JointMask.pad s.toE s.n s.v b,
   JointMask.pad s.toK s.n s.t b)

def cubic (up : F → E) (t : E) (b : Vec F) :=
  up (b 4) + t*(up (b 5) + t*(up (b 6) + t*up (b 7)))

def rightPad (b : Vec F) : Batch E K :=
  (cubic s.toE s.u b, cubic s.toE s.v b, cubic s.toK s.t b)

def step : Batch E K := (s.u^(s.n+1), s.v^(s.n+1), s.t^(s.n+1))

theorem pads_bijective (B : JointMask.Mat F) (h : JointMask.checked s.matrix B)
    (faithful : Function.Injective s.coords) :
    Function.Injective (combined s) ∧ Function.Surjective (combined s) := by
  have h8 := s.masked_bijective B h (fun _ => 0)
  have eq (b : Vec F) : s.masked (fun _ => 0) b = s.coords (combined s b) := by
    funext i
    change 0 + s.coords (combined s b) i = _
    grind
  constructor
  · intro a b hab
    apply h8.1
    rw [eq, eq, hab]
  · intro y
    obtain ⟨b, hb⟩ := h8.2 (s.coords y)
    exact ⟨b, faithful ((eq b).symm.trans hb)⟩

variable (c : Fixed E K)

/-- In U the V term is subtracted. The opposite signs undo the
    cumulative effect of both cubics when solving for their coefficients. -/
def offset (d : E) (x v : Batch E K) :=
  minus (aff c.tg (0,0,0) x) (aff (step s) (c.target d) v)

def baseV (b : Vec F) (p : Batch E K) := aff c.prev (plus c.v0 (rightPad s b)) p

def output (a : Low E K) (b : Vec F) : View E K :=
  let x := aff c.shift c.x0 a.1
  let v := aff c.top (baseV s c b a.1) a.2.1
  let u := plus (offset s c a.2.2 x v) (combined s b)
  (a.2.2, x, u, v)

/-- An inverse uses the given delta and X to handle the low part.
    The combined equation fixes the two cubics before H is solved. -/
def recover (inv : Batch E K → Vec F) (view : View E K) : Low E K × Vec F :=
  let (d,x,u,v) := view
  let b := inv (minus u (offset s c d x v))
  let p := back c.shift c.x0 x
  let h := back c.top (baseV s c b p) v
  ((p,h,d), b)

private theorem remove (x y : Batch E K) : minus (plus x y) x = y := by
  obtain ⟨a,b,c⟩ := y
  simp only [minus, plus, Prod.mk.injEq]
  grind

private theorem restore (x y : Batch E K) : plus x (minus y x) = y := by
  obtain ⟨a,b,c⟩ := y
  simp only [minus, plus, Prod.mk.injEq]
  grind

theorem triangular (inv : Batch E K → Vec F)
    (left : ∀ b, inv (combined s b) = b) (right : ∀ y, combined s (inv y) = y)
    (hs : nz c.shift) (ha : nz c.top) :
    (∀ a b, recover s c inv (output s c a b) = (a,b)) ∧
    (∀ y, output s c (recover s c inv y).1 (recover s c inv y).2 = y) := by
  constructor
  · intro a b
    simp only [output, recover, remove, left, decode _ _ _ hs, decode _ _ _ ha]
  · rintro ⟨d,x,u,v⟩
    simp only [recover, output, encode _ _ _ hs, encode _ _ _ ha, right, restore]

def observe (w : Nat → E) (lift : E → K) (m : Masks F) : View E K :=
  output s c (low s w lift m.1) m.2

/-- The witness is unique for any prescribed delta and all nine
    evaluations. The only rank hypotheses are the two matrix checks. -/
theorem unique_preimage (w : Nat → E) (lift : E → K)
    (B : JointMask.Mat F)
    (h18 : pivots (matrix s w lift) all) (h8 : JointMask.checked s.matrix B)
    (faithful : Function.Injective s.coords) (hs : nz c.shift) (ha : nz c.top)
    (d : E) (x u v : Batch E K) :
    ∃ m : Masks F, observe s c w lift m = (d,x,u,v) ∧
      ∀ z, observe s c w lift z = (d,x,u,v) → z = m := by
  obtain ⟨inj, sur⟩ := low_bijective s w lift faithful h18
  obtain ⟨pinj, psur⟩ := pads_bijective s B h8 faithful
  let inv := fun y => Classical.choose (psur y)
  have right : ∀ y, combined s (inv y) = y := fun y => Classical.choose_spec (psur y)
  have left : ∀ b, inv (combined s b) = b := fun b => pinj (right _)
  obtain ⟨dec, enc⟩ := triangular s c inv left right hs ha
  let y := (d,x,u,v)
  obtain ⟨p,hp⟩ := sur (recover s c inv y).1
  refine ⟨(p,(recover s c inv y).2), ?_, ?_⟩
  · change output s c (low s w lift p) _ = y
    rw [hp, enc]
  · rintro ⟨q,b⟩ h
    change output s c (low s w lift q) b = y at h
    have r := dec (low s w lift q) b
    rw [h] at r
    have qp : q = p := inj ((congrArg Prod.fst r).symm.trans hp.symm)
    exact Prod.ext qp (congrArg Prod.snd r).symm

end Gap.BlockMask

#print axioms Gap.BlockMask.pads_bijective
#print axioms Gap.BlockMask.triangular
#print axioms Gap.BlockMask.unique_preimage
