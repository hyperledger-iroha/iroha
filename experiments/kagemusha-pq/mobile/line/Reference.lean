import LineCounts

/-!
A reference input for the suffix distribution depends only on the shared
weights, points and joint answer. At most one column has to be populated.
This is a statement about the sumcheck and line messages in isolation.
Nothing in this module creates an opening, simulates an earlier prefix,
or authorizes replacing data in any commitment.
-/
namespace RankTwo.Reference
open Setup Lean.Grind RankTwo.Rows RankTwo.Coupled RankTwo.AdaptiveLine
variable {K : Type u} [Field K]

def slot : (n : Nat) → Bits n → K → Table K n
  | 0, _, a, _ => a
  | n+1, (false,x), a, (false,y) => slot n x a y
  | n+1, (true,x), a, (true,y) => slot n x a y
  | _+1, _, _, _ => 0

theorem empty (n : Nat) (w : Table K n) :
    dot n w (fun _ => 0) = 0 := by
  induction n with
  | zero => simp only [dot,total]; grind
  | succ n ih =>
    change dot n (fun x => w (false,x)) (fun _ => 0) +
        dot n (fun x => w (true,x)) (fun _ => 0) = 0
    rw [ih,ih]; grind

theorem evaluate (n : Nat) (i : Bits n) (a : K) (w : Table K n) :
    dot n w (slot n i a) = w i * a := by
  induction n with
  | zero => cases i; rfl
  | succ n ih =>
    obtain ⟨b,x⟩ := i
    change dot n (fun y => w (false,y)) (fun y => slot (n+1) (b,x) a (false,y)) +
        dot n (fun y => w (true,y)) (fun y => slot (n+1) (b,x) a (true,y)) = _
    cases b <;> simp only [slot,empty,ih] <;> grind

theorem at_zero (n : Nat) (x : K) : atX n x (fun _ => 0) = 0 := by
  have h : (fun _ : Bits n => (0:K)) =
      (fun i : Bits n => (0:K)*powers n x i) := by funext i; grind
  have k : (fun _ : Bits n => (0:K)) =
      (fun i : Bits n => powers n x i*(0:K)) := by funext i; grind
  unfold atX dot
  rw [← h,k]
  exact empty n (powers n x)

/-- Put all mass in the publicly designated shifted slot. -/
theorem representative (s : Conj K) (w v : Table K 7) (i : Bits 7)
    (z b answer : K) (nz : v i ≠ 0)
    (az : factor z b (s.app z) ≠ 0) (ab : factor z b (s.app b) ≠ 0)
    (ne : fourth (s.app b) - fourth (s.app z) ≠ 0) :
    ∃ R : Matrix K, base s R ∧ (∀ j, j ≠ i → ∀ x, R j x = 0) ∧
      joint 7 w v (cols 7 15 R z) (cols 7 15 R b) = answer := by
  classical
  obtain ⟨p, hp, hz, hb⟩ := interpolate s 13 z b 0 (answer / v i) az ab ne
  let R : Matrix K := fun j => if j = i then p else fun _ => 0
  have singleton (n : Nat) (a : K) (k j : Bits n) :
      slot n k a j = (if j = k then a else 0) := by
    induction n with
    | zero => cases k; cases j; simp [slot]
    | succ n ih =>
      obtain ⟨x,k⟩ := k
      obtain ⟨y,j⟩ := j
      cases x <;> cases y <;> simp only [slot,ih] <;> grind
  have eval (x : K) : cols 7 15 R x = slot 7 i (atX 15 x p) := by
    funext j
    rw [singleton]
    change atX 15 x (R j) = _
    by_cases h : j = i
    · simp [R,h]
    · simp [R,h,at_zero]
  refine ⟨R,?_,?_,?_⟩
  · intro j x
    by_cases h : j = i
    · simp [R,h,hp]
    · simp [R,h,s.zero]
  · intro j h x; simp [R,h]
  · rw [eval,eval,joint,evaluate,evaluate]
    change atX 15 z p = 0 at hz
    change atX 15 b p = answer / v i at hb
    rw [hz,hb]; grind

#print axioms representative

/-- For each scalar answer there is one reference table that works for
    every actual input with that answer, every schedule and every observer.
    All failures of the keep rule are represented by the same value. -/
theorem suffix (s : Conj K) (w v : Table K 7) (i : Bits 7)
    (z b answer : K) (nz : v i ≠ 0)
    (az : factor z b (s.app z) ≠ 0) (ab : factor z b (s.app b) ≠ 0)
    (ne : fourth (s.app b) - fourth (s.app z) ≠ 0) :
    ∃ R : Matrix K, base s R ∧ (∀ j, j ≠ i → ∀ x, R j x = 0) ∧
      joint 7 w v (cols 7 15 R z) (cols 7 15 R b) = answer ∧
      ∀ (A : Matrix K), joint 7 w v (cols 7 15 A z) (cols 7 15 A b) = answer →
      ∀ (masks : List (Matrix K)), masks.Nodup → (∀ m, m ∈ masks ↔ base s m) →
      ∀ (tau : K → K) (hash : K → Oracle K) (keep : Packet K → Bool),
        (∀ p, keep p → admissible tau hash s p) →
      ∀ (observe : Option (Packet K) → Bool),
        let test := fun p => if keep p then observe (some p) else observe none
        (masks.map (output tau hash w v z b A)).countP test =
        (masks.map (output tau hash w v z b R)).countP test := by
  obtain ⟨R,h,fixed,eq⟩ := representative s w v i z b answer nz az ab ne
  refine ⟨R,h,fixed,eq,?_⟩
  intro A hA masks nd mem tau hash keep ok observe
  have cfg : Common w v z b s A R masks :=
    ⟨nd,mem,az,ab,ne,hA.trans eq.symm⟩
  exact post_count cfg keep ok id observe

#print axioms suffix
end RankTwo.Reference
