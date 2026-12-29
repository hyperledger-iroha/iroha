import WeightedView

/-!
The inactive all-ones row holds one independent extension-field pad per
wire. Earlier raw round coefficients may depend on every one of those
pads. The argument is conditional on a common fixed prefix with uniform
independent pads. It excludes the commitment and opening from the view.
-/
namespace Weighted
open Setup Lean.Grind
open scoped Classical
variable {K : Type} [Field K]

def spike : (n : Nat) → K → Table K n
  | 0, u, _ => u
  | n+1, u, (b,i) => if b then spike n u i else 0

def weight : (n : Nat) → Vec K n → K
  | 0, _ => 1
  | n+1, (x,r) => x * weight n r

def guarded : (n : Nat) → Vec K n → Prop
  | 0, _ => True
  | n+1, (x,r) => x ≠ 0 ∧ guarded n r

theorem nonzero (n : Nat) (r : Vec K n) : weight n r ≠ 0 ↔ guarded n r := by
  induction n with
  | zero => rw [weight,guarded]; grind
  | succ n ih =>
    obtain ⟨x,r⟩ := r
    rw [weight,guarded,← ih]
    grind

theorem value (n : Nat) (r : Vec K n) (u : K) :
    mle n (spike n u) r = weight n r * u := by
  induction n with
  | zero => simp only [mle,dot,total,spike,chi,weight]; grind
  | succ n ih =>
    obtain ⟨x,r⟩ := r
    have h : mle n (fun _ => (0 : K)) r = 0 :=
      start n (fun _ => 0) r (fun _ => rfl)
    rw [mle_next,weight]
    change (1-x)*mle n (fun _ => 0) r + x*mle n (spike n u) r = _
    rw [ih,h]
    grind

theorem wireValue (n : Nat) (r : Vec K n) (u : K) (base : Table K n) :
    mle n (fun i => base i + spike n u i) r = mle n base r + weight n r * u := by
  rw [mle_add,value]

def wires (w : Nat) (c : K) (v u : Vec K w) :=
  blend (fun x y => x + c*y) w v u

def recoverWires (w : Nat) (c : K) (v y : Vec K w) :=
  blend (fun x z => (z-x)*c⁻¹) w v y

theorem unpad (w : Nat) (c : K) (v u : Vec K w) (nz : c ≠ 0) :
    recoverWires w c v (wires w c v u) = u := by
  unfold wires recoverWires
  induction w with
  | zero => cases u; rfl
  | succ w ih =>
    cases v; cases u
    simp only [blend,ih]
    have h := Field.mul_inv_cancel nz
    exact Prod.ext (by dsimp; grind) rfl

theorem repad (w : Nat) (c : K) (v y : Vec K w) (nz : c ≠ 0) :
    wires w c v (recoverWires w c v y) = y := by
  unfold wires recoverWires
  induction w with
  | zero => cases y; rfl
  | succ w ih =>
    cases v; cases y
    simp only [blend,ih]
    have h := Field.mul_inv_cancel nz
    exact Prod.ext (by dsimp; grind) rfl

abbrev Bundle (K : Type) (d n w : Nat) := Tape K d n × Vec K w

variable {d n w : Nat} (s : Vec K w → Strategy K d n) (c : Coins K d n)
    (v : Vec K n → Vec K w)

/-- The raw strategy may depend on the entire vector of wire pads. -/
def release (a : Bundle K d n w) : Bundle K d n w :=
  let m := send d n (s a.2) c a.1
  let r := points d n c m
  (m, wires w (weight n r) (v r) a.2)

def invert (m : Bundle K d n w) : Bundle K d n w :=
  let r := points d n c m.1
  let u := recoverWires w (weight n r) (v r) m.2
  (recover d n (s u) c m.1, u)

theorem retape (m : Bundle K d n w) (h : guarded n (points d n c m.1)) :
    release s c v (invert s c v m) = m := by
  simp only [release,invert,resend,repad _ _ _ _ ((nonzero _ _).mpr h)]

theorem original (a : Bundle K d n w)
    (h : guarded n (points d n c (release s c v a).1)) :
    invert s c v (release s c v a) = a := by
  simp only [release] at h
  simp only [release,invert,unpad _ _ _ _ ((nonzero _ _).mpr h),unsend]

/-- A complete guarded wire and coefficient transcript has precisely
    one preimage, regardless of the witness and the private wire values. -/
theorem fiber (a m : Bundle K d n w) (h : guarded n (points d n c m.1)) :
    release s c v a = m ↔ a = invert s c v m := by
  constructor
  · rintro rfl; rw [original s c v a h]
  · rintro rfl; rw [retape s c v m h]

/-- Count a particular transmitted transcript. A failed guard aborts
    without a transcript. Additional deterministic rejection rules can
    only remove transcripts. -/
theorem one (all : List (Bundle K d n w)) (once : all.Nodup) (full : ∀ a, a ∈ all)
    (m : Bundle K d n w) :
    all.countP (fun a => decide (guarded n (points d n c m.1) ∧ release s c v a = m)) =
      if guarded n (points d n c m.1) then 1 else 0 := by
  by_cases h : guarded n (points d n c m.1)
  · have eq (a : Bundle K d n w) :
        decide (guarded n (points d n c m.1) ∧ release s c v a = m) =
        (a == invert s c v m) := by
      apply Bool.eq_iff_iff.mpr
      simp only [decide_eq_true_eq,beq_iff_eq,h,true_and,fiber s c v a m h]
    simp only [eq,← List.count_eq_countP]
    rw [once.count,if_pos (full _),if_pos h]
  · simp [h]

#print axioms nonzero
#print axioms value
#print axioms wireValue
#print axioms unpad
#print axioms repad
#print axioms retape
#print axioms original
#print axioms fiber
#print axioms one
end Weighted
