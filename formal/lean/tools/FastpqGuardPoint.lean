import FastpqKeyRoot
import FastpqStrictSource

/-! A successful strict key check supplies both square roots used by
the membership test. Their ratio witnesses the square required by
the affine decoder, so the later call to root cannot fail. -/
namespace Fastpq.Security.GuardPoint
open NoritoProof (Bytes)
open SignatureInput (prime mul square sub neg aMd d invert pow58 root member yPart decodePoint)
set_option maxRecDepth 16384
set_option maxHeartbeats 1200000

private theorem small (x : Nat) : x%prime < prime := Nat.mod_lt _ (by decide)

private theorem comm (x y : Nat) : mul x y = mul y x := by
  rw [mul,mul,Nat.mul_comm]

private theorem assoc (x y z : Nat) : mul (mul x y) z = mul x (mul y z) := by
  unfold mul
  rw [Nat.mod_mul_mod,Nat.mul_mod_mod,Nat.mul_assoc]

private theorem one (x : Nat) (h : x < prime) : mul x 1 = x := by
  rw [mul,Nat.mul_one,Nat.mod_eq_of_lt h]

/-- For a nonzero square, the candidate checked by root squares to
the input or its negative. Both cases return a value. -/
theorem square_root (w : Nat) : ∃ r, root (square w) = some r := by
  by_cases nz : square w = 0
  · rw [nz]
    exact ⟨0,by decide⟩
  let z := square w
  let t := mul (square (pow58 z)) z
  have bounds : z < prime := small _
  have sign : t = 1 ∨ t = prime-1 :=
    KeyRoot.roots (small _) (b := 1) (by decide) (KeyRoot.fourth w nz)
  have eq : square (mul (pow58 z) z) = mul z t := by
    rw [SignatureInput.square_mul,← assoc z,comm z (square (pow58 z)),assoc]
    rfl
  change ∃ r, root z = some r
  unfold root
  dsimp only
  rcases sign with pos|negative
  · rw [pos,one z bounds] at eq
    simp only [eq,↓reduceIte]
    exact ⟨_,rfl⟩
  · rw [negative,SignatureInput.mul_minus_one _ bounds] at eq
    simp only [eq,↓reduceIte]
    split <;> exact ⟨_,rfl⟩

private theorem inverse_square (w : Nat) : square (invert w) = invert (square w) := by
  have sq (x : Nat) : square x = x^2%prime := by rw [square,mul,Nat.pow_two]
  rw [sq,SignatureInput.invert_eq,← Nat.pow_mod,← Nat.pow_mul,sq,SignatureInput.invert_eq,
    ← Nat.pow_mod,← Nat.pow_mul,Nat.mul_comm 2]

/-- Cancel the common nonzero factor in the squares of the two roots. -/
theorem ratio (a u v x y : Nat) (ha : a%prime ≠ 0) (hu : u < prime) (hv : v%prime ≠ 0)
    (left : square x = mul a u) (right : square y = mul a v) :
    square (mul x (invert y)) = mul u (invert v) := by
  have nz : (mul a v)%prime ≠ 0 := by
    intro bad
    rw [mul,Nat.mod_mod] at bad
    have h := GroupInverse.unscale a v hv
    rw [mul,mul,bad,Nat.zero_mul,Nat.zero_mod] at h
    exact ha h.symm
  have e : mul (mul u (invert v)) (mul a v) = mul a u := by
    rw [comm,assoc,comm v,assoc u,comm (invert v),GroupInverse.inverse v hv,one u hu]
  have cleared := GroupInverse.unscale (mul u (invert v)) (mul a v) nz
  rw [e,Nat.mod_eq_of_lt (show mul u (invert v) < prime from small _)] at cleared
  rw [SignatureInput.square_mul,inverse_square,left,right,cleared]

private theorem factor (yy : Nat) (h : yy < prime) :
    mul aMd (sub 1 yy) = mul (neg aMd) (sub yy 1) := by
  have e : sub 1 yy = neg (sub yy 1) := by unfold sub neg prime at *; omega
  rw [e,comm,AffineArgs.fourth (sub yy 1) _ (small _),comm (sub yy 1),
    AffineArgs.fourth aMd _ (by decide)]

/-- The two radicands in member are −aMd times the numerator and
denominator of the Edwards X² coordinate. -/
theorem recover (y : Nat) (h : member y = true) :
    ∃ x, root (mul (sub (square y) 1) (invert ((mul d (square y)+1)%prime))) = some x := by
  have sq {r a b : Nat} (e : root (mul a b) = some r) : square r = mul a b :=
    SignatureInput.root_square (small _) e
  unfold member at h
  dsimp only at h
  split at h
  · contradiction
  · split at h
    · rename_i u v left right
      have p := sq left
      have q := sq right
      rw [factor (square y) (small _)] at p
      rw [Nat.add_comm 1] at q
      have nz : ((mul d (square y)+1)%prime)%prime ≠ 0 := by
        rw [Nat.mod_mod]
        exact GroupDecoded.denominator y
      rw [← ratio _ (sub (square y) 1) _ u v (by decide : (neg aMd)%prime ≠ 0) (small _) nz p q]
      exact square_root _
    · contradiction

theorem exists_point {key : Bytes} (pass : StrictSource.strict key = true) :
    ∃ p, SignatureInput.decodePoint key = some p := by
  rw [StrictSource.criterion] at pass
  have mem : member (yPart key) = true := by simp only [Bool.and_eq_true] at pass; exact pass.2
  obtain ⟨x,e⟩ := recover (yPart key) mem
  simp only [decodePoint,pass,guard,e,↓reduceIte,bind,pure,Option.bind_some]
  exact ⟨_,rfl⟩

end Fastpq.Security.GuardPoint
