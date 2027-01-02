import Std

/-!
Concrete parameters of the length 2²¹ Goldilocks transform.
The modular identities check the root and scale used by the field model.
The layout and proof sizes are inputs to the accounting, not properties
of a Rust execution. No assumption about the hardness of a problem is used.
-/
namespace Gap.DiagonalProfile

def p : Nat := 18446744069414584321
def generator : Nat := 7277203076849721926
def root : Nat := 6553637399136210105
def scale : Nat := 18446735273321564161

private def squarings (a : Nat) : Nat → Nat
  | 0 => a % p
  | i+1 => let x := squarings a i; x*x % p

private theorem power (a i : Nat) : squarings a i = a^(2^i) % p := by
  induction i with
  | zero => simp [squarings]
  | succ i ih =>
    rw [squarings, ih, Nat.mod_mul_mod, Nat.mul_mod_mod,
        Nat.pow_succ 2, Nat.pow_mul, Nat.pow_two]

private theorem certify (a i v : Nat) (h : squarings a i = v) :
    a^(2^i) % p = v := (power a i).symm.trans h

set_option exponentiation.threshold 2097152 in
theorem transform :
    generator^(2^(32-21)) % p = root ∧
    root^(2^20) % p = p-1 ∧ root^(2^21) % p = 1 ∧
    (2^21 * scale) % p = 1 ∧ 0 < 2^21 % p := by
  exact ⟨certify generator (32-21) root (by decide +kernel),
    certify root 20 (p-1) (by decide +kernel), certify root 21 1 (by decide +kernel),
    by decide⟩

/-- SHA-384 uses one padding byte, a 16-byte length and 128-byte blocks. -/
private def blocks (len : Nat) := (len + 17 + 127) / 128

theorem direct :
    let n := 2^20
    let early := blocks (16 + 32 + 8 + 8*n)
    let late := blocks (20 + 32 + 8 + 32*n)
    let halves := blocks (19 + 32 + 8 + 64*n)
    let sealBlocks := blocks 178 + blocks 282
    let gates := (64 + 2*80)*(2*3+2) + 8*2
    early = 65537 ∧ late = 262145 ∧ halves = 524289 ∧
    sealBlocks = 5 ∧ gates = 1808 ∧
    2*gates*(early + late + halves + 3*sealBlocks) = 3080781376 := by decide

theorem capacity :
    32768 - (25600 + 4828) = 2340 ∧
    5120 - (4622 + 192) = 306 ∧ 5120 - (4622 + 192 + 48) = 258 ∧
    3552 + 192 + 48 + 1240 + 52 = 5084 ∧
    2*(2^20)*3*32 + 2^20*8 = 200*2^20 := by decide

end Gap.DiagonalProfile
#print axioms Gap.DiagonalProfile.transform
#print axioms Gap.DiagonalProfile.direct
#print axioms Gap.DiagonalProfile.capacity
