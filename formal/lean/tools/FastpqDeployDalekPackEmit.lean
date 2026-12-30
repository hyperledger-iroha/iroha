import FastpqDeployDalekPackMath

/-! Three ORR forms join disjoint bit slices. BFI preserves the low
three bits of the first crossing byte. The final UBFX discards bit 255. -/
namespace Fastpq.Security.DeployDalekPack
open StrictField (B Limbs Loose Bound eval value)
open DeployDalekMachine (bits half size)
open DecoderRefinement (writeLE)
open NoritoProof (Bytes)
open GuardPackOps (emit arm)
set_option maxRecDepth 32768
set_option maxHeartbeats 1500000

def cross (x y off k : Nat) := ((bits x off 50 % size ||| (y <<< k))%half)%size
def insert (x y : Nat) := ((shr x 48%8 + 8*y)%half)%size
def last (x : Nat) := bits x 44 50 % size

def values (x : Limbs) : List Nat :=
  [x.a,shr x.a 8,shr x.a 16,shr x.a 24,shr x.a 32,shr x.a 40,
   insert x.a x.b,shr x.b 5,shr x.b 13,shr x.b 21,shr x.b 29,shr x.b 37,
   cross x.b x.c 45 6,shr x.c 2,shr x.c 10,shr x.c 18,shr x.c 26,shr x.c 34,shr x.c 42,
   cross x.c x.d 50 1,shr x.d 7,shr x.d 15,shr x.d 23,shr x.d 31,shr x.d 39,
   cross x.d x.e 47 4,shr x.e 4,shr x.e 12,shr x.e 20,shr x.e 28,shr x.e 36,last x.e]

theorem joinBits (x y off k : Nat) (ok : off+k = 51) (pos : 0 < k) :
    cross x y off k = arm.bfi (x/2^off) y k := by
  have sm : x/2^off%2^k < 2^k := Nat.mod_lt _ (Nat.pow_pos (by decide))
  have lo : x/2^off%2^k < size :=
    Nat.lt_of_lt_of_le sm (Nat.pow_le_pow_right (by decide) (by omega))
  simp only [cross,bits,show off ≤ 50 by omega,↓reduceIte,show 50+1-off = k by omega,
    Nat.shiftRight_eq_div_pow,Nat.mod_eq_of_lt lo]
  rw [Nat.or_comm,← Nat.shiftLeft_add_eq_or_of_lt sm,Nat.shiftLeft_eq,Nat.add_comm (y*2^k)]
  exact Nat.mod_eq_of_lt (Nat.lt_trans (Nat.mod_lt _ (by decide : 0 < half)) (by decide : half < size))

theorem inserted (x y : Nat) (lt : x < size) : insert x y = arm.bfi (x/2^48) y 3 := by
  rw [insert,shrink lt 48 (by decide)]
  simp only [arm,size,half]
  omega

theorem packed (x : Limbs) (h : Bound (size-1) x) :
    (values x).map Nat.toUInt8 = StrictField.pack (clip x) := by
  have same : emit arm x = StrictField.pack (clip x) := GuardPack.packed x
  have high : last x.e = arm.last x.e := by
    simp only [last,bits,show 44 ≤ 50 by decide,↓reduceIte,Nat.shiftRight_eq_div_pow,arm,size]
    omega
  have small (v) (n : v ≤ size-1) : v < size := by unfold size at *;omega
  obtain ⟨a,b,c,d,e⟩ := h
  have shr' (v k) (n : v ≤ size-1) (l : k ≤ 63) : shr v k = arm.lsr v k := shrink (small v n) _ l
  rw [← same,values,emit,inserted _ _ (small x.a a),joinBits _ _ 45 6 (by decide) (by decide),
    joinBits _ _ 50 1 (by decide) (by decide),joinBits _ _ 47 4 (by decide) (by decide),high]
  simp (disch := first | assumption | decide) only [shr']
  rfl

theorem normalized_bound {x : Limbs} (h : Loose x) : Bound (size-1) (normalized x) := by
  have safe := reduced h
  have q := quotient_ok safe
  rw [normalized,q]
  simp only [Bound,carry,StrictField.chain,B,size] at *
  split <;> omega

theorem bytes {x : Limbs} (h : Loose x) :
    (values (compute x)).map Nat.toUInt8 = writeLE 32 (value x) := by
  rw [calc_eq h,packed _ (normalized_bound h)]
  have a := StrictField.pack_eq (digits (normalized x))
  have eq := (CompactFields.write_little (StrictField.pack (clip (normalized x)))).1
  rw [a.1,a.2,canonical h] at eq
  exact eq.symm

#print axioms packed
#print axioms bytes
end Fastpq.Security.DeployDalekPack
