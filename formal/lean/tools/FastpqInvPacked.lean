import Std

/-! Graviola 0.4.5, arm64 edwards25519_scalarmuldouble.rs, words 1416–2012.
The masked input occupies 20 bits. The two signed transition coefficients
start in bits 41 and 62, both negated. Each division by two halves their
stride. The last block has 19 steps, so both extraction shifts rise by one. -/
namespace Fastpq.Security.InvPacked
set_option maxHeartbeats 900000
set_option maxRecDepth 8192

def pack (stride low a b : Int) := low - stride*a - 2^21*stride*b

/-- SBFX takes a bit slice of the wrapped input and sign extends it. -/
def sbfx (x : Int) (shift width : Nat) : Int :=
  ((x % 2^64 / 2^shift) % 2^width).bmod (2^width)

/-- ASR first interprets its input as a signed machine word. -/
def asr (x : Int) (shift : Nat) := x.bmod (2^64) / 2^shift

def bias : Int := 2^20 + 2^20*2^21

def extract20 (v : Int) := (sbfx (v + 2^20) 21 21, asr (v + bias) 42)
def extract19 (v : Int) := (sbfx (v + 2^20) 22 21, asr (v + bias) 43)

theorem recover20 (low a b : Int)
    (hl : -2^20 ≤ low ∧ low < 2^20)
    (ha : -2^20 < a ∧ a ≤ 2^20)
    (hb : -2^20 < b ∧ b ≤ 2^20) :
    extract20 (pack (2^21) low a b) = (-a,-b) := by
  simp only [extract20,pack,sbfx,asr,bias,Int.bmod_def]
  apply Prod.ext <;> dsimp only <;> split <;> omega

theorem recover19 (low a b : Int)
    (hl : -2^20 ≤ low ∧ low < 2^20)
    (ha : -2^19 ≤ a ∧ a ≤ 2^19)
    (hb : -2^19 ≤ b ∧ b ≤ 2^19) :
    extract19 (pack (2^22) low a b) = (-a,-b) := by
  simp only [extract19,pack,sbfx,asr,bias,Int.bmod_def]
  apply Prod.ext <;> dsimp only <;> split <;> omega

private theorem budget (stride m a b : Int) (hs : 2^21 ≤ stride)
    (hm : 0 < m) (eq : stride*m = 2^41) (size : a.natAbs+b.natAbs ≤ m.toNat) :
    -2^41 ≤ stride*a + stride*b ∧ stride*a + stride*b ≤ 2^41 ∧
    -2^41 ≤ stride*b ∧ stride*b ≤ 2^41 := by
  have pos : 0 ≤ stride := by omega
  have lo := Int.mul_le_mul_of_nonneg_left (by omega : -m ≤ a+b) pos
  have hi := Int.mul_le_mul_of_nonneg_left (by omega : a+b ≤ m) pos
  have bot := Int.mul_le_mul_of_nonneg_left (by omega : -m ≤ b) pos
  have top := Int.mul_le_mul_of_nonneg_left (by omega : b ≤ m) pos
  rw [Int.mul_neg,Int.mul_add] at lo
  rw [Int.mul_neg] at bot
  rw [Int.mul_add] at hi
  omega

theorem range (stride m low a b : Int) (hs : 2^21 ≤ stride) (hm : 0 < m)
    (eq : stride*m = 2^41) (hl : -2^20 ≤ low ∧ low < 2^20)
    (size : a.natAbs+b.natAbs ≤ m.toNat) :
    -2^63 ≤ pack stride low a b ∧ pack stride low a b < 2^63 := by
  have h := budget stride m a b hs hm eq size
  rw [pack,Int.mul_assoc]
  omega

/-- X5 is held doubled until ASR. The second coefficient of this row
is strictly inside the row budget after every positive number of steps. -/
theorem doubled (stride m low a b : Int) (hs : 2^21 ≤ stride) (hm : 0 < m)
    (eq : stride*m = 2^41) (hl : -2^20 ≤ low ∧ low < 2^20)
    (size : a.natAbs+b.natAbs ≤ m.toNat) (strict : -m < b ∧ b < m) :
    -2^63 ≤ 2*pack stride low a b ∧ 2*pack stride low a b < 2^63 := by
  have h := budget stride m a b hs hm eq size
  have pos : 0 ≤ stride := by omega
  have bot := Int.mul_le_mul_of_nonneg_left (by omega : -m+1 ≤ b) pos
  have top := Int.mul_le_mul_of_nonneg_left (by omega : b ≤ m-1) pos
  rw [Int.mul_add,Int.mul_neg,Int.mul_one] at bot
  rw [Int.mul_sub,Int.mul_one] at top
  rw [pack,Int.mul_assoc]
  omega

theorem signed64 (x : Int) (h : -2^63 ≤ x ∧ x < 2^63) : x.bmod (2^64) = x := by
  rw [Int.bmod_def]
  split <;> omega

theorem halve (x : Int) (h : -2^63 ≤ 2*x ∧ 2*x < 2^63) : asr (2*x) 1 = x := by
  rw [asr,signed64 _ h]
  omega

theorem parity (stride low a b : Int) (even : stride%2 = 0) :
    pack stride low a b % 2 = low%2 := by
  have e : stride = 2*(stride/2) := by omega
  let k := stride / 2
  have val : pack stride low a b = low - 2*(k*a + 2^21*k*b) := by
    change stride = 2*k at e
    unfold pack
    rw [e]
    grind
  rw [val]
  omega

/-- AND and ORR seed the two rows of the identity matrix. -/
def initF (x : Int) : Int :=
  ((BitVec.ofInt 64 x &&& 0xfffff#64) ||| 0xfffffe0000000000#64).toInt

def initG (x : Int) : Int :=
  ((BitVec.ofInt 64 x &&& 0xfffff#64) ||| 0xc000000000000000#64).toInt

private theorem masked (x : Int) :
    (BitVec.ofInt 64 x &&& 0xfffff#64).toNat = (x%2^20).toNat := by
  rw [BitVec.toNat_and,BitVec.toNat_ofInt,
    show (0xfffff#64).toNat = 2^20-1 by decide,Nat.and_two_pow_sub_one_eq_mod]
  omega

private theorem high (b k : Nat) (hb : b < 2^20) :
    b ||| k <<< 20 = k*2^20+b := by
  rw [Nat.or_comm,← Nat.shiftLeft_add_eq_or_of_lt hb,Nat.shiftLeft_eq]

theorem initF_eq (x : Int) : initF x = pack (2^41) (x%2^20) 1 0 := by
  rw [initF,BitVec.toInt_eq_toNat_bmod,BitVec.toNat_or,masked,
    show (0xfffffe0000000000#64).toNat = 0xfffffe00000 <<< 20 by decide,
    high _ _ (by omega),Int.bmod_def,pack]
  split <;> omega

theorem initG_eq (x : Int) : initG x = pack (2^41) (x%2^20) 0 1 := by
  rw [initG,BitVec.toInt_eq_toNat_bmod,BitVec.toNat_or,masked,
    show (0xc000000000000000#64).toNat = 0xc0000000000 <<< 20 by decide,
    high _ _ (by omega),Int.bmod_def,pack]
  split <;> omega

theorem asr_eq (x : Int) (n : Nat) :
    ((BitVec.ofInt 64 x).sshiftRight n).toInt = asr x n := by
  rw [BitVec.toInt_sshiftRight,BitVec.toInt_ofInt,Int.shiftRight_eq_div_pow,
    Int.natCast_pow,asr]
  rfl

theorem sbfx_eq (x : Int) (n : Nat) :
    (((BitVec.ofInt 64 x).extractLsb (n+20) n).signExtend 64).toInt = sbfx x n 21 := by
  rw [BitVec.toInt_signExtend_of_le (by omega),BitVec.toInt_extractLsb,BitVec.toNat_ofInt,
    Nat.shiftRight_eq_div_pow,Int.natCast_ediv,Int.toNat_of_nonneg (Int.emod_nonneg _ (by decide)),
    show n+20-n+1=21 by omega,Int.natCast_pow 2 n,sbfx]
  rw [Int.bmod_def,Int.bmod_def]
  simp only [Int.natCast_pow,Int.cast_ofNat_Int,Int.emod_emod]

/-- Bit zero at block entry, bit one while X5 still contains the doubled numerator. -/
theorem test_first (x : Int) : (BitVec.ofInt 64 x).toNat.testBit 0 = decide (x%2 = 1) := by
  rw [BitVec.toNat_ofInt,Nat.testBit_zero]
  apply decide_eq_decide.mpr
  omega

theorem test_next (x : Int) : (BitVec.ofInt 64 (2*x)).toNat.testBit 1 = decide (x%2 = 1) := by
  rw [BitVec.toNat_ofInt,Nat.testBit_eq_decide_div_mod_eq]
  apply decide_eq_decide.mpr
  omega

/-- CSEL and CNEG form X6. ADD leaves the numerator in X5 until ASR.
The incoming comparison supplies swap and the preceding TST supplies odd. -/
def update (f g : BitVec 64) (odd swap : Bool) :=
  let t := if odd then f else 0
  let x6 := if swap then -t else t
  (if swap then g else f, g+x6)

def correction (f : Int) (odd swap : Bool) : Int :=
  let t := if odd then f else 0
  if swap then -t else t

theorem update_eq (f g : Int) (odd swap : Bool) :
    update (BitVec.ofInt 64 f) (BitVec.ofInt 64 g) odd swap =
      (BitVec.ofInt 64 (if swap then g else f),BitVec.ofInt 64 (g+correction f odd swap)) := by
  cases odd <;> cases swap <;>
    simp only [update,correction,Bool.false_eq_true,↓reduceIte,BitVec.ofInt_add,BitVec.ofInt_neg] <;>
    rfl

theorem numerator (f g x : Int) (odd swap : Bool)
    (eq : g + correction f odd swap = 2*x) (h : -2^63 ≤ 2*x ∧ 2*x < 2^63) :
    let out := update (BitVec.ofInt 64 f) (BitVec.ofInt 64 g) odd swap
    out.2.toInt = 2*x ∧ out.2.toNat.testBit 1 = decide (x%2 = 1) ∧
    (out.2.sshiftRight 1).toInt = x := by
  rw [update_eq,eq]
  exact ⟨(BitVec.toInt_ofInt _).trans (signed64 _ h),test_next x,(asr_eq _ _).trans (halve _ h)⟩

/-- One row of words 1600–1609, 1802–1811 or 2003–2012.
The two rows share X11 or X15 holding the larger bias. -/
def words (x : BitVec 64) (n : Nat) : Int × Int :=
  let small := x + (0x100#64 <<< 12)
  let base := 0x100000#64
  let large := x + (base + (base <<< 21))
  (((small.extractLsb (n+20) n).signExtend 64).toInt,
    (large.sshiftRight (n+21)).toInt)

theorem words_eq (x : Int) (n : Nat) :
    words (BitVec.ofInt 64 x) n = (sbfx (x+2^20) n 21, asr (x+bias) (n+21)) := by
  have lo : (0x100#64 <<< 12) = BitVec.ofInt 64 (2^20) := by decide
  have hi : 0x100000#64 + (0x100000#64 <<< 21) = BitVec.ofInt 64 bias := by decide
  simp only [words,lo,hi,← BitVec.ofInt_add,sbfx_eq,asr_eq]

theorem words20 (x : Int) : words (BitVec.ofInt 64 x) 21 = extract20 x := words_eq x 21

theorem words19 (x : Int) : words (BitVec.ofInt 64 x) 22 = extract19 x := words_eq x 22

/-- The bounds for 20 steps exclude −2²⁰ because its negation would
set the sign bit of a 21-bit field. Both endpoints fit after 19 steps. -/
def Checked : Prop :=
  (∀ x, initF x = pack (2^41) (x%2^20) 1 0 ∧ initG x = pack (2^41) (x%2^20) 0 1) ∧
  ∀ low a b : Int, -2^20 ≤ low ∧ low < 2^20 →
    ((-2^20 < a ∧ a ≤ 2^20) → (-2^20 < b ∧ b ≤ 2^20) →
      words (BitVec.ofInt 64 (pack (2^21) low a b)) 21 = (-a,-b)) ∧
    ((-2^19 ≤ a ∧ a ≤ 2^19) → (-2^19 ≤ b ∧ b ≤ 2^19) →
      words (BitVec.ofInt 64 (pack (2^22) low a b)) 22 = (-a,-b))

theorem checked : Checked := by
  refine ⟨fun x => ⟨initF_eq x,initG_eq x⟩,?_⟩
  intro low a b hl
  exact ⟨fun ha hb => (words20 _).trans (recover20 low a b hl ha hb),
    fun ha hb => (words19 _).trans (recover19 low a b hl ha hb)⟩

end Fastpq.Security.InvPacked
