import FastpqDeployDalekStepMath
import FastpqGuardPack
import FastpqDeployDalekReturn

/-! The deployed Dalek serializer first reduces all limbs in parallel.
The carry of the resulting value plus nineteen determines whether the
second pass must subtract the prime. Only low 51-bit digits are stored. -/
namespace Fastpq.Security.DeployDalekPack
open StrictField (B Limbs Loose Bound eval value)
open SignatureInput (prime)
open DeployDalekStep (parallel parallel_eval)
open DeployDalekMachine (bits half size)
open DecoderRefinement (writeLE)
open NoritoProof (Bytes)
set_option maxRecDepth 32768
set_option maxHeartbeats 1600000

def carry (x : Limbs) (k : Nat) : Limbs := StrictField.chain {x with a := x.a+k}
def clip (x : Limbs) : Limbs := ⟨x.a%B,x.b%B,x.c%B,x.d%B,x.e%B⟩
def quotient (x : Limbs) := (carry x 19).e/B
def normalized (x : Limbs) := carry (parallel x) (19*quotient (parallel x))

theorem carry_value (x : Limbs) (k : Nat) :
    eval (clip (carry x k)) + (carry x k).e/B*2^255 = eval x + k := by
  simp only [eval,carry,StrictField.chain,clip,B]
  omega

theorem reduced {x : Limbs} (h : Loose x) : Bound (B+56) (parallel x) := by
  simp only [parallel,B,Loose,Bound] at *
  omega

theorem low {x : Limbs} (h : Bound (B+56) x) : eval x < 2*prime := by
  simp only [Bound,B,eval,prime] at *
  omega

theorem digits (x : Limbs) : StrictField.Digits (clip x) := by
  simp only [StrictField.Digits,clip,B]
  omega

theorem quotient_ok {x : Limbs} (h : Bound (B+56) x) :
    quotient x = if eval x < prime then 0 else 1 := by
  have a := low h
  have b := carry_value x 19
  have c := StrictField.digits_lt (digits (carry x 19))
  unfold quotient
  unfold prime at *
  split <;> omega

theorem canonical {x : Limbs} (h : Loose x) : eval (clip (normalized x)) = value x := by
  have small := low (reduced h)
  have eq : value x = value (parallel x) := by
    unfold value
    rw [← parallel_eval x,Nat.add_mul_mod_self_right]
  rw [eq,normalized,quotient_ok (reduced h)]
  generalize parallel x = u at *
  unfold value
  split
  · have lo := carry_value u 0
    unfold prime at *
    change eval (clip (carry u 0)) = _
    omega
  · have hi := carry_value u 19
    have lt := StrictField.digits_lt (digits (carry u 19))
    unfold prime at *
    change eval (clip (carry u 19)) = _
    omega

def shr (x k : Nat) := bits x k 63 % size
def shifted (x y : Nat) := (x + (y >>> 51))%size
def umadd (x y : Nat) := (x%half*(19%half)+y)%size
def fold (x : Limbs) : Limbs :=
  ⟨umadd (shr x.e 51) (x.a%B),shifted (x.b%B) x.a,shifted (x.c%B) x.b,
   shifted (x.d%B) x.c,shifted (x.e%B) x.d⟩
def chain (x : Limbs) (k : Nat) : Limbs :=
  let b := shifted x.b k
  let c := shifted x.c b
  let d := shifted x.d c
  ⟨k,b,c,d,shifted x.e d⟩
def compute (x : Limbs) : Limbs :=
  let p := fold x
  let b := shr (chain p ((p.a+19)%size)).e 51
  chain p (umadd b p.a)

theorem shrink {x : Nat} (lt : x < size) (k : Nat) (h : k ≤ 63) :
    shr x k = x/2^k := by
  have bound : x/2^k < 2^(63+1-k) := by
    apply (Nat.div_lt_iff_lt_mul (by exact Nat.pow_pos (by decide))).mpr
    rw [← Nat.pow_add,Nat.sub_add_cancel (by omega)]
    exact lt
  have small : x/2^k < size := Nat.lt_of_le_of_lt (Nat.div_le_self ..) lt
  simp only [shr,bits,h,↓reduceIte,Nat.shiftRight_eq_div_pow,
    Nat.mod_eq_of_lt bound,Nat.mod_eq_of_lt small]

theorem fold_eq {x : Limbs} (h : Loose x) : fold x = parallel x := by
  have hi : x.e < size := by simp only [Loose,Bound,B] at h;unfold size;omega
  rw [fold,shrink hi 51 (by decide)]
  simp only [Loose,Bound,B,shifted,umadd,half,size,Nat.shiftRight_eq_div_pow,
    parallel,Limbs.mk.injEq] at *
  rw [Nat.mod_eq_of_lt (show x.e/2^51 < 2^32 by omega)]
  omega

theorem chain_eq {x : Limbs} (h : Bound (B+56) x) (k : Nat) (small : k ≤ 19) :
    chain x (x.a+k) = carry x k := by
  simp only [chain,carry,shifted,StrictField.chain,Limbs.mk.injEq,size,
    Nat.shiftRight_eq_div_pow,Bound,B] at *
  simp only [true_and]
  omega

theorem calc_eq {x : Limbs} (h : Loose x) : compute x = normalized x := by
  rw [compute,fold_eq h]
  have safe := reduced h
  unfold normalized
  generalize parallel x = u at *
  have l : u.a+19 < size := by simp only [Bound,B] at safe; unfold size;omega
  have b : (carry u 19).e < size := by
    simp only [carry,StrictField.chain,B,Bound,size] at *
    omega
  have r : umadd (quotient u) u.a = u.a+19*quotient u := by
    rw [quotient_ok safe]
    simp only [Bound,B] at safe
    unfold umadd size half
    split <;> omega
  have k : 19*quotient u ≤ 19 := by rw [quotient_ok safe];split <;> decide
  simp only [Nat.mod_eq_of_lt l,chain_eq safe 19 (by decide),shrink b 51 (by decide)]
  change chain u (umadd (quotient u) u.a) = _
  rw [r,chain_eq safe _ k]

#print axioms canonical
#print axioms calc_eq
end Fastpq.Security.DeployDalekPack
