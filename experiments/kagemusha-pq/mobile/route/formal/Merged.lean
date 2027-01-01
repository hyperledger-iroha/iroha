import Panel
import Branch

/-!
Field model of the merged scan in functional.rs project(). All input
coordinates, sites and lane coefficients are interpreted in one field K.
The high scan visits bits 19 through 6. The second state follows the
fixed row of the panel, taking one at bits 19 through 7 and zero at bit 6.
Subtract the scaled second state before scanning bits 5 through 0 once.

The result is an identity for arbitrary field coordinates. It assumes
the supplied panel value where stated, and says nothing about source
authentication, transcript generation or circuit compilation.
-/
namespace Gap.Merged
open Lean.Grind
open LowRank (Channel kernel)
open Branch (State initial scan transition)
variable {K : Type} [Field K]

/-- The forward pass carries the power of the site and the prefix already
    multiplied by the coefficient of the strict high evaluation. -/
def prepare (r : Nat → K) (z : Channel K) : Nat → K × K
  | 0 => (z.t,z.b)
  | i+1 =>
    let old := prepare r z i
    let jump := old.1 - 1
    let carry := old.2 * (1-r i)
    (old.1*old.1,old.2+carry*jump)

def data (r : Nat → K) (i : Nat) (z : Channel K) :=
  let row := prepare r z i
  (row.1-1,row.2*(1-r i))

theorem prepared (r : Nat → K) (z : Channel K) (i : Nat) :
    prepare r z i = (z.t^(2^i : Nat),z.b*sparse r z.t i) := by
  induction i with
  | zero => rw [prepare,sparse,Nat.pow_zero,Semiring.pow_one]; grind
  | succ i ih =>
    rw [prepare,ih,sparse,Nat.pow_succ,Nat.mul_two,Semiring.pow_add]
    simp only [Prod.mk.injEq]
    grind

theorem data_eq (r : Nat → K) (i : Nat) (z : Channel K) :
    data r i z = (z.t^(2^i : Nat)-1,z.b*sparse r z.t i*(1-r i)) := by
  rw [data,prepared]

def lane (r : Nat → K) (i : Nat) (b g l : K) (z : Channel K) :=
  let pair := data r i z
  let selected := b*g
  l + (l*pair.1)*b + selected*pair.2

def step (r : Nat → K) (i : Nat) (b : K) (u v t : Channel K) (s : State K) : State K :=
  let inv := 1-r i
  let delta := r i-inv
  let selected := b*s.g
  ⟨selected*delta+s.g*inv, lane r i b s.g s.u u,
   lane r i b s.g s.v v, lane r i b s.g s.t t⟩

private theorem lane_eq (r : Nat → K) (i : Nat) (b g l : K) (z : Channel K) :
    lane r i b g l z = Branch.advance r i b g l z := by
  simp only [lane,data_eq,Branch.advance]
  grind

theorem step_eq (r : Nat → K) (i : Nat) (b : K) (u v t : Channel K) (s : State K) :
    step r i b u v t s = transition r i b u v t s := by
  simp only [step,transition,Branch.weight,lane_eq,State.mk.injEq]
  grind

/-- Above bit 6 the fixed branch uses the incoming high weight. -/
def fixedLane (r : Nat → K) (i : Nat) (g l : K) (z : Channel K) :=
  let pair := data r i z
  l + (pair.2*g + l*pair.1)

def fixedOne (r : Nat → K) (i : Nat) (u v t : Channel K) (s : State K) : State K :=
  ⟨s.g*r i,fixedLane r i s.g s.u u,fixedLane r i s.g s.v v,fixedLane r i s.g s.t t⟩

def fixedZero (r : Nat → K) (i : Nat) (s : State K) : State K :=
  ⟨s.g*(1-r i),s.u,s.v,s.t⟩

theorem fixed_one (r : Nat → K) (i : Nat) (u v t : Channel K) (s : State K) :
    fixedOne r i u v t s = transition r i 1 u v t s := by
  rw [← step_eq]
  simp only [fixedOne,fixedLane,step,lane,State.mk.injEq]
  grind

theorem fixed_zero (r : Nat → K) (i : Nat) (u v t : Channel K) (s : State K) :
    fixedZero r i s = transition r i 0 u v t s := by
  rw [← step_eq]
  simp only [fixedZero,step,lane,State.mk.injEq]
  grind

/-- Remove the panel path from all four incoming coordinates. -/
def remove (a : K) (s p : State K) : State K :=
  ⟨s.g-a*p.g,s.u-a*p.u,s.v-a*p.v,s.t-a*p.t⟩

theorem linear_step (r : Nat → K) (i : Nat) (b a : K) (u v t : Channel K) (s p : State K) :
    transition r i b u v t (remove a s p) =
      remove a (transition r i b u v t s) (transition r i b u v t p) := by
  simp only [transition,remove,Branch.weight,Branch.advance,State.mk.injEq]
  grind

/-- Any number of remaining coordinates shares one linear scan. -/
theorem linear_scan (r b : Nat → K) (cut : Nat) (a c : K)
    (u v t : Channel K) (s p : State K) :
    scan r b c u v t cut (remove a s p) =
      scan r b c u v t cut s - a*scan r b c u v t cut p := by
  induction cut generalizing s p with
  | zero => simp only [scan,remove]; grind
  | succ i ih =>
    simp only [scan,linear_step,ih]

/-- The low scan, with the exact arithmetic of the general branch. -/
def low (r b : Nat → K) (u v t : Channel K) : Nat → State K → K
  | 0, s => s.g+s.u+s.v+s.t
  | i+1, s => low r b u v t i (step r i (b i) u v t s)

theorem low_eq (r b : Nat → K) (u v t : Channel K) (i : Nat) (s : State K) :
    low r b u v t i s = scan r b 1 u v t i s := by
  induction i generalizing s with
  | zero => simp only [low,scan]; grind
  | succ i ih => rw [low,step_eq,ih,scan]

structure Prefix (K : Type) where
  live : State K
  pinned : State K
  path : K

/-- The extra n bits above bit 6 are consumed in descending order.
    Bit 6 itself is processed in the base case, before subtraction. -/
def high (r b : Nat → K) (u v t : Channel K) : Nat → Prefix K → Prefix K
  | 0, p =>
    ⟨step r 6 (b 6) u v t p.live, fixedZero r 6 p.pinned, p.path*(1-b 6)⟩
  | n+1, p =>
    let i := 7+n
    high r b u v t n
      ⟨step r i (b i) u v t p.live, fixedOne r i u v t p.pinned, p.path*b i⟩

def select (b : Nat → K) (n : Nat) :=
  chi (fun j => b (6+j)) (n+1) (2^(n+1)-2)

theorem select_zero (b : Nat → K) : select b 0 = 1-b 6 := by
  change extend (fun _ => (1:K)) 1 (b 6) 0 = _
  rw [extend,if_pos (by decide)]
  grind

theorem select_next (b : Nat → K) (n : Nat) :
    select b (n+1) = b (7+n)*select b n := by
  have le : 2 ≤ 2^(n+1) := Nat.pow_le_pow_right (by decide : 2 > 0) (show 1 ≤ n+1 by omega)
  unfold select
  rw [chi,extend,Nat.pow_succ 2 (n+1),Nat.mul_two,if_neg (by omega)]
  simp only [show 6+(n+1) = 7+n by omega,
    show 2^(n+1)+2^(n+1)-2-2^(n+1) = 2^(n+1)-2 by omega]

private theorem scan_pin (r b : Nat → K) (c : K) (u v t : Channel K)
    (n : Nat) (hn : n ≤ 6) (s : State K) :
    scan r (Panel.pin b) c u v t n s = scan r b c u v t n s := by
  induction n generalizing s with
  | zero => rfl
  | succ n ih =>
    rw [scan,scan,Panel.pin,if_pos (by omega),ih (by omega)]

private theorem scan_next (r b : Nat → K) (c : K) (u v t : Channel K)
    (n : Nat) (s : State K) :
    scan r b c u v t (n+1) s =
      scan r b c u v t n (transition r n (b n) u v t s) := rfl

/-- For any incoming states this pass produces the ordinary scan,
    the pinned scan and the correct selector. The two low scans here
    describe the semantics and are merged in project_eq. -/
theorem high_eq (r b : Nat → K) (c : K) (u v t : Channel K) (n : Nat) (p : Prefix K) :
    let out := high r b u v t n p
    scan r b c u v t 6 out.live = scan r b c u v t (7+n) p.live ∧
    scan r b c u v t 6 out.pinned = scan r (Panel.pin b) c u v t (7+n) p.pinned ∧
    out.path = p.path*select b n := by
  induction n generalizing p with
  | zero =>
    dsimp only [high,Nat.add_zero]
    refine ⟨?_,?_,?_⟩
    · rw [step_eq,scan_next r b c u v t 6]
    · have h6 : Panel.pin b 6 = 0 := by simp [Panel.pin]
      rw [fixed_zero r 6 u v t,scan_next r (Panel.pin b) c u v t 6,h6,
          scan_pin r b c u v t 6 (by decide)]
    · rw [select_zero]
  | succ n ih =>
    let q : Prefix K :=
      ⟨step r (7+n) (b (7+n)) u v t p.live, fixedOne r (7+n) u v t p.pinned, p.path*b (7+n)⟩
    have a := ih q
    dsimp only [q] at a
    dsimp only [high,Nat.add_succ]
    refine ⟨a.1.trans ?_,a.2.1.trans ?_,a.2.2.trans ?_⟩
    · rw [step_eq,scan_next r b c u v t (7+n)]
    · have hs : Panel.pin b (7+n) = 1 := by
        rw [Panel.pin,if_neg (by omega),if_neg (by omega)]
      rw [fixed_one,scan_next r (Panel.pin b) c u v t (7+n),hs]
    · rw [select_next]
      grind

/-- The original circuit uses thirteen bits above bit 6, the pivot
    coefficient 1 and an arbitrary local panel evaluation. -/
def project (r b : Nat → K) (u v t : Channel K) (panel : K) :=
  let start := initial u v t
  let out := high r b u v t 13 ⟨start,start,1⟩
  low r b u v t 6 (remove out.path out.live out.pinned) + panel*out.path

private theorem combine (a b s p : K) : a - s*b + p*s = a + s*(p-b) := by grind

/-- The merged scan is the original multilinear evaluation with the old
    panel contribution removed and the supplied value inserted. -/
theorem project_eq (r b : Nat → K) (u v t : Channel K) (panel : K) :
    let w := kernel (chi r 20) 1 u v t
    project r b u v t panel =
      mle b 20 w + Panel.selector b * (panel - mle (Panel.pin b) 20 w) := by
  let init := initial u v t
  let p : Prefix K := ⟨init,init,1⟩
  let out := high r b u v t 13 p
  have live : scan r b 1 u v t 6 out.live = Branch.evaluate r b 20 1 u v t :=
    (high_eq r b 1 u v t 13 p).1
  have pin : scan r b 1 u v t 6 out.pinned = Branch.evaluate r (Panel.pin b) 20 1 u v t :=
    (high_eq r b 1 u v t 13 p).2.1
  have path : out.path = Panel.selector b := by
    have h : out.path = 1 * Panel.selector b := (high_eq r b 1 u v t 13 p).2.2
    exact h.trans (Semiring.one_mul _)
  change low r b u v t 6 (remove out.path out.live out.pinned) + panel*out.path = _
  rw [low_eq,linear_scan,live,pin,path,Branch.extension,Branch.extension,combine]

theorem replacement (r b : Nat → K) (u v t : Channel K) (a : Nat → K) :
    project r b u v t (mle b 6 a) =
      mle b 20 (Panel.put (kernel (chi r 20) 1 u v t) a) := by
  rw [project_eq,Panel.replace_mle]

/-- For the 29 weights, padding removes the upper half and supplies
    the factor 1-b[5]. This is precisely Panel.extension after merging. -/
theorem extension (r b : Nat → K) (u v t : Channel K) (c : Nat → K) :
    project r b u v t ((1-b 5)*mle b 5 (Panel.padded c)) =
      mle b 20 (Panel.W (kernel (chi r 20) 1 u v t) c) := by
  rw [project_eq,Panel.extension]
  rfl

/-- One pass of the adjacent-pair fold used by the circuit. -/
def pairs (d : K) (a : Nat → K) (j : Nat) :=
  a (2*j) + (a (2*j+1)-a (2*j))*d

def fold (b : Nat → K) : Nat → (Nat → K) → K
  | 0, a => a 0
  | n+1, a => fold (fun i => b (i+1)) n (pairs (b 0) a)

/-- Folding bit zero first agrees with the high-first Gap.mle. -/
private theorem pairs_eq (b : Nat → K) (n : Nat) (a : Nat → K) :
    mle (fun i => b (i+1)) n (pairs (b 0) a) = mle b (n+1) a := by
  induction n generalizing a with
  | zero =>
    simp only [mle,pairs,Nat.mul_zero,Nat.pow_zero,Nat.zero_add,Nat.add_zero]
    grind
  | succ n ih =>
    have shift :
        (fun j => pairs (b 0) a (2^n+j)) = pairs (b 0) (fun j => a (2^(n+1)+j)) := by
      funext j
      simp only [pairs,Nat.mul_add,Nat.pow_succ,Nat.mul_two,Nat.two_mul,Nat.add_assoc]
    rw [mle,mle,shift,ih,ih]

theorem fold_eq (b : Nat → K) (n : Nat) (a : Nat → K) : fold b n a = mle b n a := by
  induction n generalizing a b with
  | zero => rfl
  | succ n ih => rw [fold,ih,pairs_eq]

/-- The circuit test directly supplies a 64-entry panel folded at the
    six low coordinates. Only its first 29 weights can be nonzero. -/
theorem folded (r b : Nat → K) (u v t : Channel K) (c : Nat → K) :
    project r b u v t (fold b 6 (Panel.padded c)) =
      mle b 20 (Panel.W (kernel (chi r 20) 1 u v t) c) := by
  rw [fold_eq,Panel.padded_mle,extension]

private theorem mle_scale (b : Nat → K) (n : Nat) (d : K) (x y : Nat → K)
    (eq : ∀ j, j < 2^n → x j = y j*d) : mle b n x = mle b n y*d := by
  induction n generalizing x y with
  | zero => exact eq 0 (by decide)
  | succ n ih =>
    rw [Nat.pow_succ,Nat.mul_two] at eq
    have left := ih x y (fun j hj => eq j (by omega))
    have right := ih (fun j => x (2^n+j)) (fun j => y (2^n+j))
      (fun j hj => eq (2^n+j) (by omega))
    simp only [mle,left,right]
    grind

/-- The compact panel input in offsets(). Its final sixteen-word tail
    contains the thirteen remaining weights and three zeros. -/
def compact (b h c : Nat → K) (ω ρ : K) :=
  let a := fold (fun i => b (i+1)) 2 h * (b 0*(ω-1)+1) * ((ρ-1)*b 3+1)
  let tail := fold b 4 (fun j => Panel.padded c (16+j))
  (a+(tail-a)*b 4)*(1-b 5)

private theorem mle_next (b : Nat → K) (n : Nat) (x : Nat → K) :
    mle b (n+1) x = (1-b n)*mle b n x + b n*mle b n (fun j => x (2^n+j)) := rfl

/-- The first eight weights are four adjacent pairs (h j,h j*ω).
    The next eight equal the first eight multiplied by ρ. These are
    explicit equations, including when a coefficient vanishes. -/
theorem compact_eq (b h c : Nat → K) (ω ρ : K)
    (head : ∀ j, j < 4 → c (2*j) = h j ∧ c (2*j+1) = h j*ω)
    (next : ∀ j, j < 8 → c (8+j) = c j*ρ) :
    compact b h c ω ρ = (1-b 5)*mle b 5 (Panel.padded c) := by
  have low : mle b 3 (Panel.padded c) =
      fold (fun i => b (i+1)) 2 h * (b 0*(ω-1)+1) := by
    rw [← pairs_eq b 2,fold_eq]
    apply mle_scale
    intro j hj
    obtain ⟨he,ho⟩ := head j hj
    rw [pairs,Panel.padded,if_pos (by omega),Panel.padded,if_pos (by omega),he,ho]
    grind
  have upper : mle b 3 (fun j => Panel.padded c (2^3+j)) =
      mle b 3 (Panel.padded c)*ρ := by
    apply mle_scale
    intro j hj
    rw [Panel.padded,if_pos (by omega),Panel.padded,if_pos (by omega)]
    exact next j hj
  have first : mle b 4 (Panel.padded c) =
      fold (fun i => b (i+1)) 2 h * (b 0*(ω-1)+1) * ((ρ-1)*b 3+1) := by
    rw [mle_next b 3,upper,low]
    grind
  dsimp only [compact]
  rw [mle_next b 4,first,fold_eq b 4,show (2:Nat)^4 = 16 by decide]
  grind

theorem compact_projection (r b : Nat → K) (u v t : Channel K) (h c : Nat → K) (ω ρ : K)
    (head : ∀ j, j < 4 → c (2*j) = h j ∧ c (2*j+1) = h j*ω)
    (next : ∀ j, j < 8 → c (8+j) = c j*ρ) :
    project r b u v t (compact b h c ω ρ) =
      mle b 20 (Panel.W (kernel (chi r 20) 1 u v t) c) := by
  rw [compact_eq b h c ω ρ head next,extension]

end Gap.Merged

#print axioms Gap.Merged.prepared
#print axioms Gap.Merged.data_eq
#print axioms Gap.Merged.step_eq
#print axioms Gap.Merged.fixed_one
#print axioms Gap.Merged.fixed_zero
#print axioms Gap.Merged.linear_step
#print axioms Gap.Merged.linear_scan
#print axioms Gap.Merged.low_eq
#print axioms Gap.Merged.select_zero
#print axioms Gap.Merged.select_next
#print axioms Gap.Merged.high_eq
#print axioms Gap.Merged.project_eq
#print axioms Gap.Merged.replacement
#print axioms Gap.Merged.extension
#print axioms Gap.Merged.fold_eq
#print axioms Gap.Merged.folded
#print axioms Gap.Merged.compact_eq
#print axioms Gap.Merged.compact_projection
