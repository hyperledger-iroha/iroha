import StackDiagonal
import Scoped

/-!
Finite count in a conditional interactive model. Each test fixes its
source, late vectors and packet before the four uniform draws. The two
auxiliary polynomials may depend arbitrarily on those draws but are
fixed before the uniform evaluation point. The main event also checks the final
upper coefficient. The unrestricted event drops only that condition.
Both events test the actual evaluations of the polynomials.

The counting argument does not establish that a proof authenticates
these values or this chronology. It supplies no Fiat–Shamir, hiding,
binding, implementation or recursive composition guarantee.
-/
namespace Gap.JointDiagonal
open Lean.Grind
open LayoutTest (Test Draw grid draws hits)
open StackDiagonal (Batch)
open Scalar (Quartic quarticSize)
variable {F E K : Type} [Field F] [Field E] [Field K]

def width : Nat := 2^20

/-- The work of the earlier reduction is a named hypothesis. Its dot
    uses exactly the layout table, with no change to the stored sources. -/
structure Plan (p : Test F E K) where
  occupied : Nat
  cut : Ranges.cutOK occupied
  mask : p.forbid = Interval.exclude (occupied+72)
  weight : K → K → Nat → K
  target : K → K → K
  base : ∀ ρ σ, dot (Scoped.table p) (weight ρ σ) (2^22) - target ρ σ =
    p.a.early ρ + σ*p.a.late ρ

/-- The prover's last message, before evaluating at z. -/
structure Halves (K : Type) where
  lower : Nat → K
  upper : Nat → K

private theorem zero_dot (w : Nat → K) (m : Nat) :
    dot (fun _ => 0) w m = 0 := by
  induction m with
  | zero => rfl
  | succ m ih => rw [dot,ih]; grind

/-- The second block (index one) in the stack is an all-zero filler.
    Read the three actual blocks of one common amended weight. -/
theorem unstack (y u v w : Nat → K) :
    dot (Stack.four 20 y (fun _ => 0) u v) w (2^22) =
      dot y w width + dot u (fun j => w (2^21+j)) width +
      dot v (fun j => w (2^21+2^20+j)) width := by
  let pad := fun j => w (2^20+j)
  let lo := fun j => w (2^21+j)
  let hi := fun j => w (2^21+2^20+j)
  have parts : w = Stack.four 20 w pad lo hi := by
    funext j
    simp only [Stack.four,Stack.join,lo,hi,pad]
    split <;> split <;> apply congrArg w <;> omega
  have both := Stack.four_dot 20 y (fun _ => 0) u v w pad lo hi
  rw [←parts,zero_dot] at both
  unfold width
  rw [both]
  dsimp only [lo,hi]
  grind

namespace Plan
variable {p : Test F E K} (a : Plan p)

def rhs (d : Draw K) := a.target d.1.1 d.1.2

def batch (d : Draw K) : Batch K :=
  let w := Scoped.amend (a.weight d.1.1 d.1.2) a.occupied d.2.1 d.2.2
  ⟨p.a.first.source,fun j => p.a.first.p.e.up (p.a.U j),
    fun j => p.a.first.p.e.up (p.a.V j),w,
    fun j => w (2^21+j), fun j => w (2^21+2^20+j)⟩

theorem agreement (d : Draw K) :
    (p.a.first.p.publicCheck ∧ (a.batch d).dots width = a.rhs d) ↔ p.accepts d := by
  have eq := Scoped.pass p a.cut a.mask (a.weight d.1.1 d.1.2) (a.rhs d)
    d.1.1 d.1.2 d.2.1 d.2.2 (a.base d.1.1 d.1.2)
  unfold Scoped.table at eq
  rw [unstack] at eq
  exact eq

def unrestricted (d : Draw K) (h : Halves K) (z : K) :=
  p.a.first.p.publicCheck ∧ (a.batch d).pass width h.lower h.upper (a.rhs d) z

theorem unrestricted_row (space : Quartic K) (d : Draw K) (h : Halves K)
    (fail : ¬p.accepts d) :
    (hits space.outcomes (a.unrestricted d h)).length ≤ 2*width := by
  by_cases pub : p.a.first.p.publicCheck
  · have wrong : a.rhs d ≠ (a.batch d).dots width :=
      fun eq => fail ((a.agreement d).mp ⟨pub,eq.symm⟩)
    exact (a.batch d).unrestricted_bound width wrong
      (List.Pairwise.filter _ space.distinct)
      (fun u hu => ((space.success_iff (a.unrestricted d h) u).mp hu).2)
  · simp [unrestricted,pub,hits]
    rw [List.filter_eq_nil_iff.mpr (by simp)]
    exact Nat.zero_le _

/-- Check the public predicate and upper endpoint as well as the equation.
    Zero is among the possible evaluation points. -/
def pass (d : Draw K) (h : Halves K) (z : K) :=
  p.a.first.p.publicCheck ∧ h.upper (width-1) = 0 ∧
    (a.batch d).pass width h.lower h.upper (a.rhs d) z

theorem one_row (space : Quartic K) (d : Draw K) (h : Halves K) (fail : ¬p.accepts d) :
    (hits space.outcomes (a.pass d h)).length ≤ 2*width-1 := by
  let xs := space.successes (a.pass d h)
  have ok : ∀ z ∈ xs, a.pass d h z := fun z hz => (space.success_iff _ z).mp hz
  by_cases nonempty : ∃ z, z ∈ xs
  · obtain ⟨z,hz⟩ := nonempty
    obtain ⟨pub,last,_⟩ := ok z hz
    have wrong : a.rhs d ≠ (a.batch d).dots width :=
      fun eq => fail ((a.agreement d).mp ⟨pub,eq.symm⟩)
    exact (a.batch d).all_bound width (by decide) last wrong
      (List.Pairwise.filter _ space.distinct) (fun u hu => (ok u hu).2.2)
  · change xs.length ≤ _
    cases hx : xs with
    | nil => exact Nat.zero_le _
    | cons z zs => exact False.elim (nonempty ⟨z,by rw [hx]; simp⟩)

end Plan

private theorem grid_size {X Y : Type} (xs : List X) (ys : List Y) :
    (grid xs ys).length = xs.length * ys.length := by
  induction xs with
  | nil => simp [grid]
  | cons x xs ih =>
    simp only [grid,List.flatMap_cons,List.length_append,List.length_map,
      List.length_cons,Nat.succ_mul] at ih ⊢
    omega

private theorem parts {X Y : Type} (x : X) (xs : List X) (ys : List Y)
    (event : X → Y → Prop) :
    (hits (grid (x::xs) ys) (fun s => event s.1 s.2)).length =
      (hits ys (event x)).length + (hits (grid xs ys) (fun s => event s.1 s.2)).length := by
  simp only [hits,grid,List.flatMap_cons,List.filter_append,List.length_append,
    List.filter_map,List.length_map,Function.comp_def]

private theorem max_hits {X : Type} (xs : List X) (event : X → Prop) :
    (hits xs event).length ≤ xs.length := List.length_filter_le _ _

/-- Outside the exceptional first draws a row has at most m hits.
    An exceptional row is charged the remaining size, so its total
    charge is exactly the full row even if the two events overlap. -/
private theorem conditional {X Y : Type} (xs : List X) (ys : List Y) (m : Nat)
    (mark : X → Prop) (event : X → Y → Prop)
    (thin : ∀ x, ¬mark x → (hits ys (event x)).length ≤ m) :
    (hits (grid xs ys) (fun s => event s.1 s.2)).length ≤
      xs.length*m + (hits xs mark).length*(ys.length-m) := by
  induction xs with
  | nil => simp [hits,grid]
  | cons x xs ih =>
    rw [parts,List.length_cons,Nat.succ_mul]
    by_cases h : mark x
    · have len : (hits (x::xs) mark).length = (hits xs mark).length+1 := by simp [hits,h]
      rw [len,Nat.succ_mul]
      have := max_hits ys (event x)
      omega
    · have len : hits (x::xs) mark = hits xs mark := by simp [hits,h]
      rw [len]
      have := thin x h
      omega

def total5 := LayoutTest.volume * quarticSize

def degree := 2*width-1

def budget (d : Nat) := LayoutTest.volume * d + LayoutTest.bound * (quarticSize-d)
def limit := budget degree

def samples (space : Quartic K) := grid (draws space) space.outcomes

omit [Field K] in
theorem population (space : Quartic K) : (samples space).length = total5 := by
  rw [samples,grid_size,LayoutTest.population,space.cardinal]
  rfl

/-- Arbitrary dependence on all four initial challenges is permitted. -/
theorem count {p : Test F E K} (a : Plan p) (space : Quartic K) (bad : p.bad)
    (h : Draw K → Halves K) :
    (hits (samples space) (fun s => a.pass s.1 (h s.1) s.2)).length ≤ limit := by
  have le := conditional (draws space) space.outcomes degree p.accepts
    (fun d => a.pass d (h d)) (fun d => a.one_row space d (h d))
  rw [LayoutTest.population,space.cardinal] at le
  exact Nat.le_trans le (Nat.add_le_add_left (Nat.mul_le_mul_right _ (p.count space bad)) _)

set_option exponentiation.threshold 320 in
theorem numerical :
    degree = 2097151 ∧ (2^20+2)+degree = 3145729 ∧ limit * 2^234 < total5 := by
  decide +kernel

set_option exponentiation.threshold 320 in
theorem uniform {p : Test F E K} (a : Plan p) (space : Quartic K) (bad : p.bad)
    (h : Draw K → Halves K) :
    (hits (samples space) (fun s => a.pass s.1 (h s.1) s.2)).length * 2^234 <
      (samples space).length := by
  rw [population]
  exact Nat.lt_of_le_of_lt (Nat.mul_le_mul_right _ (count a space bad h)) numerical.2.2

private theorem product {X Y : Type} (xs : List X) (ys : List Y)
    (f : X → Prop) (g : Y → Prop) :
    (hits (grid xs ys) (fun s => f s.1 ∧ g s.2)).length =
      (hits xs f).length * (hits ys g).length := by
  induction xs with
  | nil => simp [hits,grid]
  | cons x xs ih =>
    rw [parts x xs ys (fun x y => f x ∧ g y),ih]
    by_cases h : f x
    · have eq : (fun y => f x ∧ g y) = g := by funext y; simp [h]
      have len : (hits (x::xs) f).length = (hits xs f).length+1 := by simp [hits,h]
      rw [eq,len,Nat.succ_mul,Nat.add_comm]
    · simp [hits,h]

abbrev Two (K : Type) := Draw K × Draw K

/-- Both responses may read both parents' initial challenge tuples. -/
abbrev Strategy (K : Type) := Two K → Halves K × Halves K

def tests {p q : Test F E K} (a : Plan p) (b : Plan q) (h : Strategy K)
    (x : Two K) (z : K × K) :=
  a.pass x.1 (h x).1 z.1 ∧ b.pass x.2 (h x).2 z.2

def samples10 (space : Quartic K) :=
  grid (grid (draws space) (draws space)) (grid space.outcomes space.outcomes)

omit [Field K] in
theorem population10 (space : Quartic K) :
    (samples10 space).length = total5 * total5 := by
  rw [samples10,grid_size,grid_size,grid_size,LayoutTest.population,space.cardinal]
  unfold total5 LayoutTest.volume
  ac_rfl

/-- If the earlier equations do not both hold, project successful
    pairs of points onto a failing side. The other point is unrestricted. -/
private theorem pair_projection {p q : Test F E K}
    (space : Quartic K) (x : Two K) (d : Nat) (f g : K → Prop)
    (left : ¬p.accepts x.1 → (hits space.outcomes f).length ≤ d)
    (right : ¬q.accepts x.2 → (hits space.outcomes g).length ≤ d)
    (fail : ¬LayoutTest.joint p q x.1 x.2) :
    (hits (grid space.outcomes space.outcomes) (fun z => f z.1 ∧ g z.2)).length ≤
      d * quarticSize := by
  have top (w : K → Prop) : (hits space.outcomes w).length ≤ quarticSize :=
    Nat.le_trans (max_hits _ _) (Nat.le_of_eq space.cardinal)
  rw [product]
  by_cases old : p.accepts x.1
  · have other : ¬q.accepts x.2 := fun ok => fail ⟨old,ok⟩
    rw [Nat.mul_comm]
    exact Nat.mul_le_mul (right other) (top _)
  · exact Nat.mul_le_mul (left old) (top _)

theorem row_pair {p q : Test F E K} (a : Plan p) (b : Plan q)
    (space : Quartic K) (h : Strategy K) (x : Two K)
    (fail : ¬LayoutTest.joint p q x.1 x.2) :
    (hits (grid space.outcomes space.outcomes) (tests a b h x)).length ≤
      degree * quarticSize :=
  pair_projection space x degree _ _ (a.one_row space x.1 (h x).1)
    (b.one_row space x.2 (h x).2) fail

private theorem regroup (v q e d : Nat) :
    v*v*(d*q) + e*v*(q*q-d*q) = (v*d + e*(q-d))*(v*q) := by
  rw [←Nat.sub_mul,Nat.add_mul]
  congr 1 <;> ac_rfl

private theorem compose {p q : Test F E K}
    (space : Quartic K) (bad : p.bad ∨ q.bad) (d : Nat) (event : Two K → K × K → Prop)
    (row : ∀ x, ¬LayoutTest.joint p q x.1 x.2 →
      (hits (grid space.outcomes space.outcomes) (event x)).length ≤ d*quarticSize) :
    (hits (samples10 space) (fun s => event s.1 s.2)).length ≤ budget d * total5 := by
  have le := conditional (grid (draws space) (draws space))
    (grid space.outcomes space.outcomes) (d*quarticSize)
    (fun x => LayoutTest.joint p q x.1 x.2) event row
  have earlier := LayoutTest.joint_count p q space bad
  rw [grid_size,grid_size,LayoutTest.population,space.cardinal] at le
  let v := LayoutTest.volume
  let qsz := quarticSize
  have upper := Nat.add_le_add_left
    (Nat.mul_le_mul_right (qsz*qsz-d*qsz) earlier) (v*v*(d*qsz))
  exact Nat.le_trans le (Nat.le_trans upper (Nat.le_of_eq (regroup v qsz LayoutTest.bound d)))

/-- Uniform product of eight old draws and two fresh final points.
    One bad parent suffices. The two failure probabilities are never
    multiplied, even when the same strategy produces both responses. -/
theorem joint_count {p q : Test F E K} (a : Plan p) (b : Plan q)
    (space : Quartic K) (bad : p.bad ∨ q.bad) (h : Strategy K) :
    (hits (samples10 space) (fun s => tests a b h s.1 s.2)).length ≤ limit*total5 :=
  compose space bad degree (tests a b h) (row_pair a b space h)

set_option exponentiation.threshold 320 in
theorem joint_uniform {p q : Test F E K} (a : Plan p) (b : Plan q)
    (space : Quartic K) (bad : p.bad ∨ q.bad) (h : Strategy K) :
    (hits (samples10 space) (fun s => tests a b h s.1 s.2)).length * 2^234 <
      (samples10 space).length := by
  rw [population10]
  apply Nat.lt_of_le_of_lt (Nat.mul_le_mul_right _ (joint_count a b space bad h))
  rw [Nat.mul_right_comm]
  exact Nat.mul_lt_mul_of_pos_right numerical.2.2 (by decide +kernel)

/-- An arbitrary degree-(n-1) upper array costs one extra root per row. -/
theorem unrestricted_count {p : Test F E K} (a : Plan p) (space : Quartic K) (bad : p.bad)
    (h : Draw K → Halves K) :
    (hits (samples space) (fun s => a.unrestricted s.1 (h s.1) s.2)).length ≤
      budget (2*width) := by
  have le := conditional (draws space) space.outcomes (2*width) p.accepts
    (fun d => a.unrestricted d (h d)) (fun d => a.unrestricted_row space d (h d))
  rw [LayoutTest.population,space.cardinal] at le
  exact Nat.le_trans le (Nat.add_le_add_left (Nat.mul_le_mul_right _ (p.count space bad)) _)

def unrestricted_tests {p q : Test F E K} (a : Plan p) (b : Plan q) (h : Strategy K)
    (x : Two K) (z : K × K) :=
  a.unrestricted x.1 (h x).1 z.1 ∧ b.unrestricted x.2 (h x).2 z.2

theorem unrestricted_joint_count {p q : Test F E K} (a : Plan p) (b : Plan q)
    (space : Quartic K) (bad : p.bad ∨ q.bad) (h : Strategy K) :
    (hits (samples10 space) (fun s => unrestricted_tests a b h s.1 s.2)).length ≤
      budget (2*width)*total5 :=
  compose space bad (2*width) (unrestricted_tests a b h)
    (fun x => pair_projection space x (2*width) _ _ (a.unrestricted_row space x.1 (h x).1)
      (b.unrestricted_row space x.2 (h x).2))

set_option exponentiation.threshold 320 in
theorem unrestricted_numerical :
    (2^20+2)+2*width = 3145730 ∧ budget (2*width)*2^234 < total5 ∧
      budget (2*width)*total5*2^234 < total5*total5 := by
  decide +kernel

end Gap.JointDiagonal

#print axioms Gap.JointDiagonal.unstack
#print axioms Gap.JointDiagonal.Plan.agreement
#print axioms Gap.JointDiagonal.Plan.one_row
#print axioms Gap.JointDiagonal.Plan.unrestricted_row
#print axioms Gap.JointDiagonal.population
#print axioms Gap.JointDiagonal.count
#print axioms Gap.JointDiagonal.numerical
#print axioms Gap.JointDiagonal.uniform
#print axioms Gap.JointDiagonal.population10
#print axioms Gap.JointDiagonal.row_pair
#print axioms Gap.JointDiagonal.joint_count
#print axioms Gap.JointDiagonal.joint_uniform
#print axioms Gap.JointDiagonal.unrestricted_count
#print axioms Gap.JointDiagonal.unrestricted_joint_count
#print axioms Gap.JointDiagonal.unrestricted_numerical
