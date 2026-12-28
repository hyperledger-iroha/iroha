import RankFold

/-!
The final two 16-entry weight vectors are complementary monomials.
Their bilinear pairing with the original matrix equals the verifier
recurrence. Adjacent pairs remove the least significant bit first.
-/
namespace RankWeights
open Setup Lean.Grind RankFold
variable {K : Type} [Field K]

def address : (n : Nat) → Bits n → Nat
  | 0, _ => 0
  | n+1, (b,i) => (if b then 1 else 0) + 2*address n i

def complement : (n : Nat) → Bits n → Bits n
  | 0, _ => ()
  | n+1, (b,i) => (!b,complement n i)

/-- The native reader reverses its array after building the left factors. -/
theorem reverse (n : Nat) (i : Bits n) :
    address n i + address n (complement n i) + 1 = 2^n := by
  induction n with
  | zero => rfl
  | succ n ih =>
    obtain ⟨b,i⟩ := i
    specialize ih i
    rw [complement,address,address,Nat.pow_succ]
    cases b <;> simp <;> omega

def weight : (n : Nat) → Vec K n → Table K n
  | 0, _, _ => 1
  | n+1, (r,rs), (b,i) => (if b then r else 1) * weight n rs i

def evaluate (n : Nat) (m : Mat K n) (r : Vec K n) :=
  total n (fun i => weight n r i *
    total n (fun j => weight n r (complement n j) * m i j))

theorem one (n : Nat) (m : Mat K (n+1)) (x : K) (r : Vec K n) :
    evaluate (n+1) m (x,r) = evaluate n (step n m x) r := by
  simp only [evaluate,total,weight,complement,Bool.not_false,Bool.not_true,
    Bool.false_eq_true,if_false,if_true,← total_add]
  congr 1
  funext i
  simp only [← total_scale, ← total_add]
  congr 1
  funext j
  unfold step
  grind

theorem agreement (n : Nat) (m : Mat K n) (r : Vec K n) :
    read n (diag n m) (record n m r) r = evaluate n m r := by
  induction n with
  | zero =>
    simp only [RankFold.read,diag,total,evaluate,weight,Semiring.one_mul]
  | succ n ih =>
    obtain ⟨r,rs⟩ := r
    rw [record,RankFold.read,RankFold.update,ih,one]

theorem terminal16 (m : Mat K 4) (r : Vec K 4) (p : Tape K 4) :
    read 4 (diag 4 m) (record 4 (masked 4 m 0 1 p) r) r =
      evaluate 4 (masked 4 m 0 1 p) r := by
  have h := agreement 4 (masked 4 m 0 1 p) r
  rw [unchanged,Semiring.add_zero] at h
  exact h

#print axioms reverse
#print axioms one
#print axioms agreement
#print axioms terminal16
end RankWeights
