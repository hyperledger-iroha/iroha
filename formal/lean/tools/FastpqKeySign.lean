import FastpqKeySignOps
import FastpqGroupArithmetic

/-! Graviola arm64 key constructor, words 261–316. The first test accepts
a check value of zero, one or p−1. Only the last needs the alternate root.
If the root is zero, a set sign bit rejects the key instead of writing p. -/
namespace Fastpq.Security.KeySign
open KeySignOps
open GroupScan (Field unpack)
open GroupRecode (limbs)
open SignatureInput (prime neg)
set_option maxRecDepth 32768
set_option maxHeartbeats 2300000

private theorem or_zero (a b : Nat) : a ||| b = 0 ↔ a = 0 ∧ b = 0 := by
  constructor
  · intro h
    exact ⟨Nat.eq_zero_of_le_zero (h ▸ (Nat.left_le_or : a ≤ a ||| b)),
      Nat.eq_zero_of_le_zero (h ▸ (Nat.right_le_or : b ≤ a ||| b))⟩
  · rintro ⟨rfl,rfl⟩; rfl

private theorem xor_zero (a b : Nat) : a ^^^ b = 0 ↔ a = b := by
  constructor
  · intro h
    have k := congrArg (fun n => n ^^^ b) h
    simp only [Nat.xor_assoc,Nat.xor_self,Nat.xor_zero,Nat.zero_xor] at k
    exact k
  · rintro rfl; exact Nat.xor_self _

private theorem cleared (a : Nat) (h : a < 2^64) :
    a &&& (2^64-2) = 0 ↔ a = 0 ∨ a = 1 := by
  constructor
  · intro e
    have q := Nat.and_or_distrib_left a (2^64-2) 1
    rw [show (2^64-2 : Nat) ||| 1 = 2^64-1 by decide,Nat.and_two_pow_sub_one_eq_mod,
      Nat.mod_eq_of_lt h,e,Nat.zero_or,Nat.and_one_is_mod] at q
    omega
  · rintro (rfl|rfl) <;> decide

theorem first (x : Nat) (hx : x < prime) :
    unit (limbs x) = decide (x = 0 ∨ x = 1) := by
  have h := GroupArithmetic.packed x hx
  have pack := h.2.1
  unfold unit
  rw [decide_eq_decide]
  simp only [or_zero,cleared _ h.1.1]
  unfold unpack at pack
  omega

theorem second (x : Nat) (hx : x < prime) :
    minus (limbs x) = decide (x = prime-1) := by
  have h := GroupArithmetic.packed x hx
  have pack := h.2.1
  have f := h.1
  unfold minus
  rw [decide_eq_decide]
  simp only [or_zero,xor_zero]
  unfold unpack at pack
  unfold GroupWords.Fits at f
  unfold prime
  omega

theorem isZero (x : Nat) (hx : x < prime) : zero (limbs x) = decide (x = 0) := by
  have pack := (GroupArithmetic.packed x hx).2.1
  unfold zero
  rw [decide_eq_decide]
  simp only [or_zero]
  unfold unpack at pack
  omega

theorem parity (x b : Nat) (hb : b < 2) :
    mismatch (limbs x) b = (decide (x%2 ≠ b)).toNat := by
  rw [mismatch,Nat.and_one_is_mod]
  change x % 2^64 % 2 ^^^ b = _
  rw [show (2:Nat)^64 = 2*2^63 by decide,Nat.mod_mul_right_mod]
  rcases (show x%2 = 0 ∨ x%2 = 1 by omega) with e|e <;>
    rcases (show b = 0 ∨ b = 1 by omega) with rfl|rfl <;> rw [e] <;> decide

theorem complement (x : Nat) (hx : x < prime) (nz : x ≠ 0) :
    unpack (GroupLinear.diff modulus (limbs x)).1 = neg x := by
  have h := GroupArithmetic.packed x hx
  have fit : GroupWords.Fits modulus := by unfold GroupWords.Fits modulus; decide
  have pm : unpack modulus = prime := by decide
  obtain ⟨ok,_,v⟩ := GroupLinear.diff_eq modulus (limbs x) fit h.1
  rw [pm,h.2.1] at v
  have b := GroupWords.bound ok
  rw [neg,Nat.mod_eq_of_lt (by omega)]
  omega

private theorem pick (z : Bool) (a b : Field) : select z a b = if z then a else b := by
  cases z <;> rfl

private theorem flags (a b : Bool) : a.toNat ||| b.toNat = (a || b).toNat := by
  cases a <;> cases b <;> rfl

theorem adjusted (bad : Bool) (x b : Nat) (hx : x < prime) (hb : b < 2) :
    let r := corrected bad.toNat b (limbs x)
    (r.1,unpack r.2) =
      ((bad || decide (x = 0 ∧ b ≠ 0)).toNat,if x%2 = b then x else neg x) := by
  have e := (GroupArithmetic.packed x hx).2.1
  by_cases nz : x = 0
  · subst x
    rcases (show b = 0 ∨ b = 1 by omega) with rfl|rfl <;> cases bad <;> decide
  · by_cases eq : x%2 = b
    · simp [corrected,isZero _ hx,nz,parity _ _ hb,eq,pick,e]
    · simp [corrected,isZero _ hx,nz,parity _ _ hb,eq,pick,complement _ hx nz]

private theorem mask_decision (t : Nat) :
    (!(if decide (t = 0 ∨ t = 1) then true else decide (t = prime-1))) =
      decide (¬(t = 0 ∨ t = 1 ∨ t = prime-1)) := by
  by_cases a : t = 0 ∨ t = 1
  · rw [show decide (t = 0 ∨ t = 1) = true from decide_eq_true a]
    have k : t = 0 ∨ t = 1 ∨ t = prime-1 := by omega
    simp [k]
  · rcases Decidable.em (t = prime-1) with h|h <;> simp [a,h,not_or] at *

def root (t x alt : Nat) := if t = 0 ∨ t = 1 then x else alt

theorem tested (bad : Bool) (b t x alt : Nat) (hb : b < 2)
    (ht : t < prime) (hx : x < prime) (ha : alt < prime) :
    let r := root t x alt
    let out := applySign bad b (limbs t) (limbs x) (limbs alt)
    (out.1,unpack out.2) =
      ((bad || decide (¬(t = 0 ∨ t = 1 ∨ t = prime-1)) ||
        decide (r = 0 ∧ b ≠ 0)).toNat, if r%2 = b then r else neg r) := by
  have sel : select (unit (limbs t)) (limbs x) (limbs alt) = limbs (root t x alt) := by
    simp only [pick,first _ ht,root,decide_eq_true_eq]
    split <;> rfl
  have h : root t x alt < prime := by unfold root; split <;> assumption
  dsimp only [applySign]
  rw [sel,first _ ht,second _ ht,mask_decision,flags]
  exact adjusted _ _ _ h hb

def empty : CPU := ⟨fun _ => 0,fun _ => 0,fun _ => 0,0,false⟩

/-- The caller receives the status in X0 and the two affine fields at
X19+0 and X19+32. All coordinates occupy four little-endian limbs. -/
def execute (bad : Bool) (b t x alt y : Nat) : Nat × Nat × Nat :=
  let s := start empty bad b (limbs t) (limbs x) (limbs alt) (limbs y)
  let out := observe (run s)
  (out.1,unpack out.2.1,unpack out.2.2)

theorem result (bad : Bool) (b t x alt y : Nat) (hb : b < 2) (ht : t < prime)
    (hx : x < prime) (ha : alt < prime) (hy : y < 2^256) :
    let r := if t = 0 ∨ t = 1 then x else alt
    execute bad b t x alt y =
      ((bad || decide (¬(t = 0 ∨ t = 1 ∨ t = prime-1)) ||
        decide (r = 0 ∧ b ≠ 0)).toNat,(if r%2 = b then r else neg r),y) := by
  have e := tested bad b t x alt hb ht hx ha
  have pack : unpack (limbs y) = y := by simp only [unpack,limbs]; omega
  unfold execute
  dsimp only
  rw [executed]
  have fst := congrArg Prod.fst e
  have snd := congrArg Prod.snd e
  exact Prod.ext fst (Prod.ext snd pack)

def finish (bad : Bool) (b t x alt : Nat) : Bool × Nat :=
  let out := execute bad b t x alt 0
  (out.1 != 0,out.2.1)

theorem correct (bad : Bool) (b t x alt : Nat) (hb : b < 2) (ht : t < prime)
    (hx : x < prime) (ha : alt < prime) :
    let r := if t = 0 ∨ t = 1 then x else alt
    finish bad b t x alt =
      (bad || decide (¬(t = 0 ∨ t = 1 ∨ t = prime-1)) ||
        decide (r = 0 ∧ b ≠ 0), if r%2 = b then r else neg r) := by
  have flag (v : Bool) : (v.toNat != 0) = v := by cases v <;> rfl
  dsimp only [finish]
  rw [result _ _ _ _ _ _ hb ht hx ha (by decide)]
  exact Prod.ext (flag _) rfl

def Checked : Prop :=
  Linked ∧
  (∀ s bad b t x alt y, let r := applySign bad b t x alt
    observe (run (start s bad b t x alt y)) = (r.1,r.2,y)) ∧
  ∀ bad b t x alt y, b < 2 → t < prime → x < prime → alt < prime → y < 2^256 →
    let r := if t = 0 ∨ t = 1 then x else alt
    execute bad b t x alt y =
      ((bad || decide (¬(t = 0 ∨ t = 1 ∨ t = prime-1)) ||
        decide (r = 0 ∧ b ≠ 0)).toNat,(if r%2 = b then r else neg r),y)

theorem checked : Checked := ⟨sites,executed,result⟩

end Fastpq.Security.KeySign
