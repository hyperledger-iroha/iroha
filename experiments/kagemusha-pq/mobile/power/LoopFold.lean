import RankWeights
import AffinePull

/-!
Row-major in-place contraction and the sent packets in matrix.rs.
The table is a total function. Only the top-left active square is read.
An implementation uses a fixed 16 by 16 backing store.
-/
namespace LoopFold
open Setup Lean.Grind RankFold RankWeights
variable {K : Type} [Field K]

abbrev Buffer (K : Type) := Nat → Nat → K

def value (r : K) (z : Buffer K) (i j : Nat) :=
  z (2*i) (2*j+1) + r*(z (2*i) (2*j) + z (2*i+1) (2*j+1) + r*z (2*i+1) (2*j))

def write (r : K) (z : Buffer K) (i j : Nat) : Buffer K :=
  fun a b => if a=i ∧ b=j then value r z i j else z a b

def columns (r : K) (z : Buffer K) (i : Nat) : Nat → Buffer K
  | 0 => z
  | j+1 => write r (columns r z i j) i j

def rows (r : K) (z : Buffer K) (m : Nat) : Nat → Buffer K
  | 0 => z
  | i+1 => columns r (rows r z m i) i m

/-- The first i full rows and first j cells of row i have been replaced. -/
def cut (r : K) (z : Buffer K) (m i j : Nat) : Buffer K :=
  fun a b => if (a < i ∧ b < m) ∨ (a = i ∧ b < j) then value r z a b else z a b

theorem sources (r : K) (z : Buffer K) (m i j : Nat) :
    value r (cut r z m i j) i j = value r z i j := by
  unfold value cut
  repeat rw [if_neg (by omega)]

theorem assign (r : K) (z : Buffer K) (m i j : Nat) :
    write r (cut r z m i j) i j = cut r z m i (j+1) := by
  funext a b
  rw [write,sources]
  unfold cut
  split
  · rename_i h
    obtain ⟨rfl,rfl⟩ := h
    rw [if_pos (by omega)]
  · split <;> split <;> first | rfl | omega

theorem columnsCut (r : K) (z : Buffer K) (m i j : Nat) :
    columns r (cut r z m i 0) i j = cut r z m i j := by
  induction j with
  | zero => rfl
  | succ j ih => rw [columns,ih,assign]

theorem rowsCut (r : K) (z : Buffer K) (m i : Nat) :
    rows r z m i = cut r z m i 0 := by
  induction i with
  | zero =>
    funext a b
    rw [rows,cut,if_neg (by omega)]
  | succ i ih =>
    rw [rows,ih,columnsCut]
    funext a b
    unfold cut
    split <;> split <;> first | rfl | omega

theorem bounds (i j m : Nat) (hi : i < m) (hj : j < m) (hm : m ≤ 8) :
    2*i+1 < 16 ∧ 2*j+1 < 16 ∧ i < 16 ∧ j < 16 := by omega

def view (n : Nat) (z : Buffer K) : Mat K n :=
  fun i j => z (address n i) (address n j)

theorem contraction (n : Nat) (r : K) (z : Buffer K) :
    view n (rows r z (2^n) (2^n)) = step n (view (n+1) z) r := by
  funext i j
  have hi := RankWeights.reverse n i
  have hj := RankWeights.reverse n j
  rw [rowsCut,view,cut,if_pos (by omega)]
  simp only [step, view, address, value, Bool.false_eq_true, if_false, if_true,
    Nat.zero_add,Nat.add_comm 1]
  grind

open AffinePull in
theorem pairSum (m : Nat) (f : Nat → K) :
    sum f (List.range (2*m)) = sum (fun i => f (2*i)) (List.range m) +
      sum (fun i => f (2*i+1)) (List.range m) := by
  induction m with
  | zero => simp only [Nat.mul_zero,List.range_zero,sum,Semiring.add_zero]
  | succ m ih =>
    rw [show 2*(m+1)=2*m+1+1 by omega,List.range_succ,List.range_succ,
        List.range_succ]
    simp only [sum_append,sum,ih,Semiring.add_zero]
    grind

def count (m : Nat) (f : Nat → K) := AffinePull.sum f (List.range m)

theorem enumerate (n : Nat) (f : Nat → K) :
    count (2^n) f = total n (fun i => f (address n i)) := by
  unfold count
  induction n generalizing f with
  | zero =>
    change f 0 + 0 = f 0
    rw [Semiring.add_zero]
  | succ n ih =>
    rw [Nat.pow_succ,Nat.mul_comm,pairSum,ih,ih]
    simp only [total,address,Bool.false_eq_true,if_false,if_true,Nat.zero_add,Nat.add_comm 1]

def pair (m : Nat) (z : Buffer K) :=
  (count m (fun i => z (2*i) (2*i+1)),count m (fun i => z (2*i+1) (2*i)))

theorem crossPair (n : Nat) (z : Buffer K) :
    pair (2^n) z = cross n (view (n+1) z) := by
  simp only [pair,enumerate,cross,view,address,Bool.false_eq_true,if_true,if_false,
    Nat.zero_add,Nat.add_comm 1]

/-- For any realized challenges, including transcript-dependent draws. -/
def packets : (n : Nat) → Buffer K → Vec K n → Tape K n
  | 0, _, _ => ()
  | n+1, z, (r,rs) => (pair (2^n) z,packets n (rows r z (2^n) (2^n)) rs)

theorem ordered (n : Nat) (z : Buffer K) (rs : Vec K n) :
    packets n z rs = record n (view n z) rs := by
  induction n generalizing z with
  | zero => rfl
  | succ n ih =>
    obtain ⟨r,rs⟩ := rs
    rw [packets,crossPair,ih,contraction,record]

/-- The reader's two multiply-adds implement the scalar recurrence. -/
def consume : (n : Nat) → K → Tape K n → Vec K n → K
  | 0, y, _, _ => y
  | n+1, y, ((c,d),t), (r,rs) => consume n (r*(r*d+y)+c) t rs

theorem reader (n : Nat) (y : K) (t : Tape K n) (rs : Vec K n) :
    consume n y t rs = RankFold.read n y t rs := by
  induction n generalizing y with
  | zero => rfl
  | succ n ih =>
    obtain ⟨r,rs⟩ := rs
    obtain ⟨⟨c,d⟩,t⟩ := t
    rw [consume,ih,RankFold.read,updateY]
    congr 1
    grind

theorem agreed (n : Nat) (z : Buffer K) (rs : Vec K n) :
    consume n (count (2^n) (fun i => z i i)) (packets n z rs) rs =
      evaluate n (view n z) rs := by
  rw [reader,ordered,enumerate]
  exact RankWeights.agreement n (view n z) rs

#print axioms contraction
#print axioms ordered
#print axioms reader
#print axioms agreed
end LoopFold
