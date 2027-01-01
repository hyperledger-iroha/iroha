import LowRank

/-!
High-bit-first evaluation of the multilinear extension of a physical
LowRank.kernel table. Index bit i has value 2^i. The coordinates r i of
the kernel and the coordinates x i of the query both use this indexing.

The evolving state contains one shared weight and three lane values.
A lane z has point z.t, initial value z.a and coefficient z.b. The factors
z.t^(2^i) and sparse r z.t i are independent of x and can be tabulated
from low to high. The scan reads x (k-1), ..., x 0 in the opposite order.
Only arithmetic identities are at issue. No commitment, authentication,
randomness, distinctness of points or nonvanishing hypotheses are used.
-/
namespace Gap.Branch
open Lean.Grind LowRank
variable {K : Type} [Field K]

structure State (K : Type) where
  g : K
  u : K
  v : K
  t : K

def initial (u v t : Channel K) : State K := ⟨1,u.a,v.a,t.a⟩

/-- The reversed prefix evaluation G_i is exactly the existing product
    with factors r j + (1-r j) * z^(2^j) over j < i. -/
theorem factor (r : Nat → K) (z : K) (i : Nat) :
    h (chi r i) z (2^i) = sparse r z i := sparse_eq r z i

/-- A forward pass prepares the two constants at each bit. Both updates
    use the previous power of z. The first row is (z,1). -/
def prepare (r : Nat → K) (z : K) : Nat → K × K
  | 0 => (z,1)
  | i+1 =>
    let row := prepare r z i
    (row.1*row.1, (r i + (1-r i)*row.1)*row.2)

theorem prepared (r : Nat → K) (z : K) (i : Nat) :
    prepare r z i = (z^(2^i : Nat), sparse r z i) := by
  induction i with
  | zero => rw [prepare,sparse,Nat.pow_zero,Semiring.pow_one]
  | succ i ih =>
    rw [prepare,ih,sparse,Nat.pow_succ,Nat.mul_two,Semiring.pow_add]

def weight (ri b g : K) : K := ((1-b)*(1-ri)+b*ri)*g

def advance (r : Nat → K) (i : Nat) (b g l : K) (z : Channel K) :=
  (1+b*(z.t^(2^i : Nat)-1))*l + b*(1-r i)*g*z.b*sparse r z.t i

theorem advance_prepared (r : Nat → K) (i : Nat) (b g l : K) (z : Channel K) :
    let row := prepare r z.t i
    advance r i b g l z = (1+b*(row.1-1))*l + b*(1-r i)*g*z.b*row.2 := by
  simp only [prepared,advance]

/-- All three lanes use the incoming value of g. -/
def transition (r : Nat → K) (i : Nat) (b : K) (u v t : Channel K)
    (s : State K) : State K :=
  ⟨weight (r i) b s.g, advance r i b s.g s.u u,
   advance r i b s.g s.v v, advance r i b s.g s.t t⟩

def scan (r x : Nat → K) (c : K) (u v t : Channel K) : Nat → State K → K
  | 0, s => c*s.g + s.u + s.v + s.t
  | i+1, s => scan r x c u v t i (transition r i (x i) u v t s)

def evaluate (r x : Nat → K) (k : Nat) (c : K) (u v t : Channel K) :=
  scan r x c u v t k (initial u v t)

/-- Contribution of one channel if the remaining low bits select j. -/
def slot (w : Nat → K) (g l : K) (z : Channel K) (j : Nat) :=
  l*z.t^j + g*z.b*h w z.t j

/-- Table indexed by the i unprocessed bits for a fixed incoming state. -/
def table (r : Nat → K) (i : Nat) (c : K) (u v t : Channel K) (s : State K) (j : Nat) :=
  let w := chi r i
  c*s.g*w j + slot w s.g s.u u j + slot w s.g s.v v j + slot w s.g s.t t j

theorem initial_table (r : Nat → K) (k : Nat) (c : K) (u v t : Channel K) :
    table r k c u v t (initial u v t) = kernel (chi r k) c u v t := by
  funext j
  simp only [table,initial,slot,kernel,lane]
  grind

private theorem lower (r : Nat → K) (i j : Nat) (hj : j < 2^i) :
    chi r (i+1) j = (1-r i)*chi r i j := by
  rw [chi,extend,if_pos hj]

private theorem upper (r : Nat → K) (i j : Nat) :
    chi r (i+1) (2^i+j) = r i*chi r i j := by
  rw [chi,extend,if_neg (by omega),Nat.add_sub_cancel_left]

/-- In the lower half every weight has the same factor 1-r i. The
    boundary j = 2^i is included for the next identity. -/
theorem lower_h (r : Nat → K) (z : K) (i j : Nat) (hj : j ≤ 2^i) :
    h (chi r (i+1)) z j = (1-r i)*h (chi r i) z j := by
  have e := split_h (chi r (i+1)) (chi r i) (1-r i) z 0 (2^i)
    (fun n hn => by rw [Nat.zero_add,lower r i n hn]) j hj
  rw [Nat.zero_add,start] at e
  grind

/-- In the upper half the lower block contributes its entire reversed
    prefix shifted by the number j of upper positions already consumed. -/
theorem upper_h (r : Nat → K) (z : K) (i j : Nat) (hj : j ≤ 2^i) :
    h (chi r (i+1)) z (2^i+j) =
      z^j*((1-r i)*sparse r z i) + r i*h (chi r i) z j := by
  rw [split_h _ (chi r i) (r i) z (2^i) (2^i) (fun n _ => upper r i n) j hj,
      lower_h r z i _ (Nat.le_refl _),factor]

private theorem weight_step (r : Nat → K) (i j : Nat) (hj : j < 2^i) (c g b : K) :
    c*weight (r i) b g*chi r i j =
      (1-b)*(c*g*chi r (i+1) j) + b*(c*g*chi r (i+1) (2^i+j)) := by
  rw [lower r i j hj,upper,weight]
  grind

private theorem lane_step (r : Nat → K) (i j : Nat) (hj : j < 2^i)
    (g l b : K) (z : Channel K) :
    slot (chi r i) (weight (r i) b g) (advance r i b g l z) z j =
      (1-b)*slot (chi r (i+1)) g l z j +
      b*slot (chi r (i+1)) g l z (2^i+j) := by
  unfold slot
  rw [lower_h r _ i j (Nat.le_of_lt hj),upper_h r _ i j (Nat.le_of_lt hj),
      Semiring.pow_add,weight,advance]
  grind

/-- One transition gives the exact interpolation between the two halves
    at an arbitrary field coordinate b, for every remaining index j. -/
theorem table_step (r : Nat → K) (i j : Nat) (hj : j < 2^i)
    (b c : K) (u v t : Channel K) (s : State K) :
    table r i c u v t (transition r i b u v t s) j =
      (1-b)*table r (i+1) c u v t s j +
      b*table r (i+1) c u v t s (2^i+j) := by
  simp only [table,transition]
  rw [weight_step r i j hj, lane_step r i j hj, lane_step r i j hj, lane_step r i j hj]
  grind

/-- Pointwise interpolation commutes with the existing Gap.mle on the
    unprocessed bits. Agreement is required only inside the cube. -/
private theorem mle_mix (x : Nat → K) (i : Nat) (b : K) (f lo hi : Nat → K)
    (eq : ∀ j, j < 2^i → f j = (1-b)*lo j + b*hi j) :
    mle x i f = (1-b)*mle x i lo + b*mle x i hi := by
  induction i generalizing f lo hi with
  | zero => exact eq 0 (by decide)
  | succ i ih =>
    rw [Nat.pow_succ,Nat.mul_two] at eq
    have left := ih f lo hi (fun j hj => eq j (by omega))
    have right := ih (fun j => f (2^i+j)) (fun j => lo (2^i+j)) (fun j => hi (2^i+j))
      (fun j hj => eq (2^i+j) (by omega))
    simp only [mle,left,right]
    grind

theorem invariant (r x : Nat → K) (k : Nat) (c : K) (u v t : Channel K) (s : State K) :
    scan r x c u v t k s = mle x k (table r k c u v t s) := by
  induction k generalizing s with
  | zero =>
    simp only [scan,mle,table,slot,chi,start,Semiring.pow_zero]
    grind
  | succ i ih =>
    rw [scan,ih,mle]
    exact mle_mix x i (x i) _ _ _ (fun j hj => table_step r i j hj (x i) c u v t s)

/-- Exact multilinear extension of the physical kernel for any query x.
    The pivot coefficient c can in particular be 1. -/
theorem extension (r x : Nat → K) (k : Nat) (c : K) (u v t : Channel K) :
    evaluate r x k c u v t = mle x k (kernel (chi r k) c u v t) := by
  rw [evaluate,invariant,initial_table]

/-- Explicit equality to the dot product with the query's Boolean basis. -/
theorem extension_dot (r x : Nat → K) (k : Nat) (c : K) (u v t : Channel K) :
    evaluate r x k c u v t = dot (kernel (chi r k) c u v t) (chi x k) (2^k) := by
  rw [extension,mle_eq]

def coordinates (b : Nat → Bool) (i : Nat) : K := if b i then 1 else 0

def index (b : Nat → Bool) : Nat → Nat
  | 0 => 0
  | i+1 => if b i then 2^i+index b i else index b i

theorem index_bound (b : Nat → Bool) (k : Nat) : index b k < 2^k := by
  induction k with
  | zero => exact Nat.zero_lt_one
  | succ i ih =>
    rw [index,Nat.pow_succ,Nat.mul_two]
    split <;> omega

private theorem at_bits (b : Nat → Bool) (k : Nat) (f : Nat → K) :
    mle (coordinates b) k f = f (index b k) := by
  induction k generalizing f with
  | zero => rfl
  | succ i ih =>
    rw [mle,ih,ih,index]
    cases e : b i <;> simp only [coordinates,e,Bool.false_eq_true,if_false,if_true] <;> grind

/-- On every Boolean input the same scan selects the physical weight. -/
theorem boolean (r : Nat → K) (bits : Nat → Bool) (k : Nat) (c : K) (u v t : Channel K) :
    evaluate r (coordinates bits) k c u v t = kernel (chi r k) c u v t (index bits k) := by
  rw [extension,at_bits]

theorem index_testBit (j k : Nat) : index j.testBit k = j % 2^k := by
  induction k with
  | zero => simp only [index,Nat.pow_zero,Nat.mod_one]
  | succ i ih =>
    rw [index,ih,Nat.mod_pow_succ,Nat.testBit_eq_decide_div_mod_eq]
    rcases Nat.mod_two_eq_zero_or_one (j/2^i) with h0|h1
    · simp [h0]
    · simp [h1,Nat.add_comm]

/-- Canonical little-endian bit extraction covers every physical index. -/
theorem physical (r : Nat → K) (k j : Nat) (hj : j < 2^k)
    (c : K) (u v t : Channel K) :
    evaluate r (coordinates j.testBit) k c u v t = kernel (chi r k) c u v t j := by
  rw [boolean,index_testBit,Nat.mod_eq_of_lt hj]

/-- Pairing with an arbitrary source vector gives the original packing. -/
theorem scan_packing (source r : Nat → K) (k : Nat) (c : K) (u v t : Channel K) :
    let w := chi r k
    let n := 2^k
    dot source (fun j => evaluate r (coordinates j.testBit) k c u v t) n =
      c*mle r k source + value source w n u + value source w n v + value source w n t := by
  dsimp only
  rw [← LowRank.packing source r k c u v t,dot_total,dot_total]
  apply total_congr
  intro j hj
  dsimp only
  rw [physical r k j hj]

end Gap.Branch

#print axioms Gap.Branch.factor
#print axioms Gap.Branch.prepared
#print axioms Gap.Branch.advance_prepared
#print axioms Gap.Branch.initial_table
#print axioms Gap.Branch.lower_h
#print axioms Gap.Branch.upper_h
#print axioms Gap.Branch.table_step
#print axioms Gap.Branch.invariant
#print axioms Gap.Branch.extension
#print axioms Gap.Branch.extension_dot
#print axioms Gap.Branch.index_bound
#print axioms Gap.Branch.boolean
#print axioms Gap.Branch.index_testBit
#print axioms Gap.Branch.physical
#print axioms Gap.Branch.scan_packing
