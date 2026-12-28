import Cube

/-!
Rank reduction of bilinear forms. The bit removed at each step is the
least significant bit. The two sent entries are the traces of the
even-odd and odd-even submatrices, in that order.
-/
namespace RankFold
open Setup Lean.Grind
variable {K : Type} [Field K]

abbrev Mat (K : Type) (n : Nat) := Bits n → Bits n → K
abbrev Tape (K : Type) (n : Nat) := Vec (K × K) n

def diag (n : Nat) (m : Mat K n) := total n fun i => m i i

def cross (n : Nat) (m : Mat K (n+1)) : K × K :=
  (total n (fun i => m (false,i) (true,i)),
   total n (fun i => m (true,i) (false,i)))

def updateY (y : K) (p : K × K) (r : K) := p.1 + r*y + r*r*p.2

def step (n : Nat) (m : Mat K (n+1)) (r : K) : Mat K n :=
  fun i j =>
    m (false,i) (true,j) + r*(m (false,i) (false,j) + m (true,i) (true,j)) +
    r*r*m (true,i) (false,j)

theorem update (n : Nat) (m : Mat K (n+1)) (r : K) :
    updateY (diag (n+1) m) (cross n m) r = diag n (step n m r) := by
  simp only [diag,total,updateY,cross,step,← total_add,← total_scale]

/-- Actual row and column folds for a matrix of inner products. -/
abbrev Rows (K : Type) (n k : Nat) := Bits n → Table K k

def matrix (n k : Nat) (a b : Rows K n k) : Mat K n :=
  fun i j => dot k (a i) (b j)

def left (n k : Nat) (a : Rows K (n+1) k) (r : K) : Rows K n k :=
  fun i t => a (false,i) t + r*a (true,i) t

def right (n k : Nat) (b : Rows K (n+1) k) (r : K) : Rows K n k :=
  fun i t => b (true,i) t + r*b (false,i) t

theorem bilinear (n k : Nat) (a b : Rows K (n+1) k) (r : K) :
    step n (matrix (n+1) k a b) r = matrix n k (left n k a r) (right n k b r) := by
  funext i j
  simp only [step,matrix,dot,left,right,← total_add,← total_scale]
  congr 1
  funext t
  grind

def allLeft (k : Nat) : (n : Nat) → Rows K n k → Vec K n → Table K k
  | 0, a, _ => a ()
  | n+1, a, (r,rs) => allLeft k n (left n k a r) rs

def allRight (k : Nat) : (n : Nat) → Rows K n k → Vec K n → Table K k
  | 0, b, _ => b ()
  | n+1, b, (r,rs) => allRight k n (right n k b r) rs

def record : (n : Nat) → Mat K n → Vec K n → Tape K n
  | 0, _, _ => ()
  | n+1, m, (r,rs) => (cross n m, record n (step n m r) rs)

def read : (n : Nat) → K → Tape K n → Vec K n → K
  | 0, y, _, _ => y
  | n+1, y, (p,ps), (r,rs) => read n (updateY y p r) ps rs

theorem terminal (n k : Nat) (a b : Rows K n k) (r : Vec K n) :
    let m := matrix n k a b
    read n (diag n m) (record n m r) r =
      dot k (allLeft k n a r) (allRight k n b r) := by
  dsimp only
  induction n with
  | zero => rfl
  | succ n ih =>
    obtain ⟨r,rs⟩ := r
    rw [record,read,update,bilinear,allLeft,allRight,ih]

/-- A spike has value v at the all-zero pair and vanishes elsewhere. -/
def spike : (n : Nat) → K → Mat K n
  | 0, v, _, _ => v
  | n+1, v, (a,i), (b,j) => if a || b then 0 else spike n v i j

theorem spike_sum (n : Nat) (v : K) : diag n (spike n v) = v := by
  have zero (n : Nat) : total n (fun _ => (0:K)) = 0 := by
    induction n with
    | zero => rfl
    | succ n ih => rw [total,ih,Semiring.add_zero]
  induction n with
  | zero => rfl
  | succ n ih =>
    simp only [diag,total,spike,Bool.or_self,Bool.false_eq_true,if_false,if_true,
        zero,Semiring.add_zero]
    exact ih

theorem spike_add (n : Nat) (x y : K) (i j : Bits n) :
    spike n (x+y) i j = spike n x i j + spike n y i j := by
  induction n with
  | zero => rfl
  | succ n ih =>
    obtain ⟨a,i⟩ := i
    obtain ⟨b,j⟩ := j
    simp only [spike]
    split
    · rw [Semiring.add_zero]
    · exact ih _ _

theorem spike_scale (n : Nat) (x y : K) (i j : Bits n) :
    spike n (x*y) i j = x * spike n y i j := by
  induction n with
  | zero => rfl
  | succ n ih =>
    obtain ⟨a,i⟩ := i
    obtain ⟨b,j⟩ := j
    simp only [spike]
    split
    · rw [Semiring.mul_zero]
    · exact ih _ _

/-- Initially acc=0 and scale=1. At a low bit disagreement we write
only the current pair. At agreement on zero, recurse on the higher bits.
This places the pair exactly at (0,2^i) and (2^i,0). -/
def addPads : (n : Nat) → K → K → Tape K n → Mat K n
  | 0, acc, _, _, _, _ => acc
  | n+1, acc, scale, (_,ps), (false,i), (false,j) => addPads n acc scale ps i j
  | n+1, _, scale, (p,_), (false,i), (true,j) => spike n (scale*p.1) i j
  | n+1, _, scale, (p,_), (true,i), (false,j) => spike n (scale*p.2) i j
  | _+1, _, _, _, (true,_), (true,_) => 0

def masked (n : Nat) (m : Mat K n) (acc scale : K) (p : Tape K n) : Mat K n :=
  fun i j => m i j + addPads n acc scale p i j

theorem unchanged (n : Nat) (m : Mat K n) (acc scale : K) (p : Tape K n) :
    diag n (masked n m acc scale p) = diag n m + acc := by
  have zero (n : Nat) : total n (fun _ => (0:K)) = 0 := by
    induction n with
    | zero => rfl
    | succ n ih => rw [total,ih,Semiring.add_zero]
  have pads : diag n (addPads n acc scale p) = acc := by
    clear m
    induction n with
    | zero => rfl
    | succ n ih =>
      obtain ⟨x,xs⟩ := p
      simp only [diag,total,addPads,zero,Semiring.add_zero]
      exact ih xs
  unfold masked diag
  unfold diag at pads
  rw [total_add,pads]

def shift (scale : K) (raw p : K × K) :=
  (raw.1 + scale*p.1,raw.2 + scale*p.2)

theorem reveal (n : Nat) (m : Mat K (n+1)) (acc scale : K) (p : K × K) (ps : Tape K n) :
    cross n (masked (n+1) m acc scale (p,ps)) = shift scale (cross n m) p := by
  have spikeSum (v : K) : total n (fun i => spike n v i i) = v := spike_sum n v
  simp only [cross,masked,shift,addPads,total_add,spikeSum]

private theorem carry_step (n : Nat) (i j : Bits n) (p : Tape K n)
    (acc scale r x : K) :
    addPads n (r*acc+x) (scale*r) p i j =
      r * addPads n acc scale p i j + spike n x i j := by
  induction n with
  | zero => rfl
  | succ n ih =>
    obtain ⟨a,i⟩ := i
    obtain ⟨b,j⟩ := j
    obtain ⟨q,p⟩ := p
    cases a <;> cases b
    · exact ih i j p
    all_goals simp only [addPads,spike,Bool.or_self,Bool.false_or,Bool.or_false,if_true,
      Semiring.add_zero,Semiring.mul_zero]
    all_goals
      have swap (v : K) : scale*r*v=r*(scale*v) := by grind
      rw [swap,spike_scale]

def carry (acc scale r : K) (p : K × K) :=
  r*acc + (scale*p.1 + r*r*(scale*p.2))

theorem propagate (n : Nat) (m : Mat K (n+1)) (acc scale r : K) (p : K × K) (ps : Tape K n) :
    step n (masked (n+1) m acc scale (p,ps)) r =
      masked n (step n m r) (carry acc scale r p) (scale*r) ps := by
  funext i j
  unfold step masked carry
  simp only [addPads]
  rw [carry_step,spike_add,spike_scale n (r*r)]
  grind

def perturb : (n : Nat) → K → K → Tape K n → Vec K n → K
  | 0, acc, _, _, _ => acc
  | n+1, acc, scale, (p,ps), (r,rs) =>
      perturb n (carry acc scale r p) (scale*r) ps rs

theorem correction (n : Nat) (m : Mat K n) (acc scale : K) (p : Tape K n) (rs : Vec K n) :
    read n (diag n m + acc) (record n (masked n m acc scale p) rs) rs =
      read n (diag n m) (record n m rs) rs + perturb n acc scale p rs := by
  induction n generalizing acc scale with
  | zero => rfl
  | succ n ih =>
    obtain ⟨x,xs⟩ := p
    obtain ⟨r,rs⟩ := rs
    rw [record,record,read,read,reveal,propagate,update]
    have row : updateY (diag (n+1) m + acc) (shift scale (cross n m) x) r =
        diag n (step n m r) + carry acc scale r x := by
      rw [← update]
      unfold updateY shift carry
      dsimp only
      grind
    rw [row,ih,perturb]

theorem rank16 (k : Nat) (a b : Rows K 4 k) (p : Tape K 4) (rs : Vec K 4) :
    let m := matrix 4 k a b
    read 4 (diag 4 m) (record 4 (masked 4 m 0 1 p) rs) rs =
      dot k (allLeft k 4 a rs) (allRight k 4 b rs) + perturb 4 0 1 p rs := by
  have h := correction 4 (matrix 4 k a b) 0 1 p rs
  rw [Semiring.add_zero,terminal] at h
  exact h

#print axioms update
#print axioms bilinear
#print axioms terminal
#print axioms unchanged
#print axioms reveal
#print axioms propagate
#print axioms correction
#print axioms rank16
end RankFold
