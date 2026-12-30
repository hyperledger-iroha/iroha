import FastpqDeployDalekSignOps

/-! The sign bit selects the original limbs or a negation. The scalar
MOVN/MOVK pair uses a smaller bias than the first vector lane. Their
difference disappears under the low 51-bit mask. The high carry into
limb one still comes from the vector subtraction. -/
namespace Fastpq.Security.DeployDalekSign
open StrictField (B Limbs Bound value)
open WideStack (Stack)
open NoritoProof (Bytes)
open DeployWords (decompress dalekBias)
set_option maxHeartbeats 390000
set_option maxRecDepth 16384

def words (x : Limbs) : Limbs :=
  ⟨x.a%2^64,x.b%2^64,x.c%2^64,x.d%2^64,x.e%2^64⟩

/-- The first subtraction uses 16 times (B−19). The remaining four
use 16 times (B−1). All five subtractions wrap at 64 bits. -/
def differences (x : Limbs) : Limbs :=
  let lo : UInt64 := 0x7ffffffffffed0
  let hi : UInt64 := 0x7ffffffffffff0
  ⟨(lo-x.a.toUInt64).toNat,(hi-x.b.toUInt64).toNat,(hi-x.c.toUInt64).toNat,
    (hi-x.d.toUInt64).toNat,(hi-x.e.toUInt64).toNat⟩

def reduce (y : Limbs) : Limbs :=
  ⟨y.a%B+y.e/B*19,y.b%B+y.a/B,y.c%B+y.b/B,y.d%B+y.c/B,y.e%B+y.d/B⟩

def negate (x : Limbs) := reduce (differences x)
def select (last : UInt8) (x : Limbs) :=
  if last.toNat < 128 then words x else negate x

def runOn (slide : Nat) (bs : Bytes) (last : UInt8) (x : Limbs) (m : Stack) (sp : Nat) :=
  if (decompress.drop 16).take 38 = code.map encode ∧ bs.length = 16 then
    (invoke slide last m sp).map (execute slide bs x)
  else none

/-- Only the scratch byte is addressed by the helper. The scratch
independence proof below allows every incoming byte image and frame base. -/
def run (slide : Nat) (bs : Bytes) (last : UInt8) (x : Limbs) :=
  runOn slide bs last x (fun _ => 0) 16

theorem independent (slide : Nat) (bs : Bytes) (last : UInt8) (x : Limbs)
    (m : Stack) (sp : Nat) (deep : 16 ≤ sp) :
    runOn slide bs last x m sp = run slide bs last x := by
  unfold run runOn
  rw [invoked _ _ _ _ deep,invoked _ _ _ _ (by decide)]

private theorem mask (x : UInt64) :
    (x &&& 0x7ffffffffffff).toNat = x.toNat%B := by
  rw [UInt64.toNat_and]
  exact Nat.and_two_pow_sub_one_eq_mod x.toNat 51

private theorem high (x : UInt64) :
    (x >>> 51).toNat = x.toNat/B := by
  rw [UInt64.toNat_shiftRight]
  exact Nat.shiftRight_eq_div_pow x.toNat 51

theorem lane (x y : UInt64) :
    (usra (x &&& 0x7ffffffffffff) y).toNat = x.toNat%B+y.toNat/B := by
  rw [usra,UInt64.toNat_add,mask,high,Nat.mod_eq_of_lt]
  have := y.toNat_lt
  unfold B
  omega

theorem scalar (x y : UInt64) :
    (madd (y >>> 51) 19 ((0x7fffffffffed0-x) &&& 0x7ffffffffffff)).toNat =
      (0x7ffffffffffed0-x).toNat%B+y.toNat/B*19 := by
  rw [madd,UInt64.toNat_add,mask,UInt64.toNat_mul,UInt32.toNat_toUInt64,
    UInt32.toNat_toUInt64,UInt64.toNat_toUInt32,high,UInt64.toNat_sub,UInt64.toNat_sub]
  have := y.toNat_lt
  have := x.toNat_lt
  rw [show (19:UInt64).toUInt32.toNat = 19 from rfl,
    show (0x7fffffffffed0:UInt64).toNat = 2^51-304 from rfl,
    show (0x7ffffffffffed0:UInt64).toNat = 2^55-304 from rfl]
  have d : B ∣ 2^64 := ⟨8192,by decide⟩
  have lo (u : Nat) : (u + (2^51-304))%B = (u + (2^55-304))%B := by
    rw [show 2^55-304 = (2^51-304)+15*B from rfl,← Nat.add_assoc,Nat.add_mul_mod_self_right]
  have n : y.toNat/B < 8192 := by unfold B;omega
  rw [Nat.mod_mod_of_dvd _ d,Nat.mod_mod_of_dvd _ d,lo,
    Nat.mod_eq_of_lt (show y.toNat/B < 2^32 by omega),
    Nat.mod_eq_of_lt (show y.toNat/B*19 < 2^64 by omega),Nat.mod_eq_of_lt,Nat.add_comm]
  unfold B
  omega

private theorem zero (x : Limbs) (k : Q) : arithmetic k x 0 = words x := by
  simp only [arithmetic,blend,UInt64.neg_zero,show (0:UInt64)-1 = -1 from rfl,
    UInt64.and_zero,UInt64.not_zero,UInt64.and_neg_one,UInt64.zero_or]
  rfl

private theorem one (x : Limbs) : arithmetic (bias dalekBias) x 1 = negate x := by
  simp only [arithmetic,biasBytes.2,blend,UInt64.not_neg_one,UInt64.and_neg_one,
    UInt64.and_zero,show (1:UInt64)-1 = 0 from rfl,UInt64.or_zero,lane,scalar]
  rfl

theorem selected (last : UInt8) (x : Limbs) :
    arithmetic (bias dalekBias) x (sign last) = select last x := by
  unfold sign select
  split
  · exact zero x _
  · exact one x

theorem executed (slide : Nat) (pages : slide%4096 = 0) (last : UInt8) (x : Limbs) :
    run slide dalekBias last x = some (select last x) := by
  rw [run,runOn,taken ⟨linked.1,biasBytes.1⟩,invoked _ _ _ _ (by decide),
    Option.map_some,arithmetic_eq _ pages,selected]

theorem executedOn (slide : Nat) (pages : slide%4096 = 0) (last : UInt8) (x : Limbs)
    (m : Stack) (sp : Nat) (deep : 16 ≤ sp) :
    runOn slide dalekBias last x m sp = some (select last x) :=
  (independent _ _ _ _ _ _ deep).trans (executed slide pages last x)

#print axioms independent
#print axioms lane
#print axioms scalar
#print axioms selected
#print axioms executed
#print axioms executedOn
end Fastpq.Security.DeployDalekSign
