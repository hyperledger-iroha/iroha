import FastpqDeployOpeningTrace

/-! The values live across the product at strict word 301. X19 has not
yet been masked. Its remaining carry belongs to the next limb. The fifth
limb of the first root is now on the stack, where word 233 saved X26. -/
namespace Fastpq.Security.DeployLiftInputs
open StrictField (B Fp)
open GuardSave (CPU Bank)
open ChallengeStack (word)
open WideStack (get)
open GuardPowerSteps (Kept)
set_option maxRecDepth 16384
set_option maxHeartbeats 180000

structure Pending (r : Bank) (x : Fp) : Prop where
  a : (r 22).toNat = x.raw.a
  b : (r 19).toNat % B = x.raw.b
  c : GuardCarry.next (r 26).toNat (r 19).toNat = x.raw.c
  d : (r 28).toNat = x.raw.d
  e : (r 25).toNat = x.raw.e

structure Twice (s : CPU) (x : Fp) : Prop where
  a : (word s.mem (s.sp+40)).toNat = x.raw.a
  b : (word s.mem (s.sp+32)).toNat = x.raw.b
  c : (word s.mem (s.sp+48)).toNat = x.raw.c
  d : (word s.mem (s.sp+16)).toNat = x.raw.d
  e : (s.reg 27).toNat = x.raw.e

def recover (s : CPU) : Option Fp :=
  GuardPre.parse (DeployRootSpill.limbs (ReturnSave.load s.mem (s.sp+56)).swap
    (ReturnSave.load s.mem (s.sp+72)) (word s.mem (s.sp+24)))

variable {s t : CPU} {x : Fp}

theorem Pending.shift {r u : Bank} (h : Pending r x) (k : Kept r u) : Pending u x := by
  obtain ⟨a,b,c,d,e⟩ := h
  unfold Kept at k
  constructor <;> simp (disch := decide) only [k,a,b,c,d,e]

theorem Twice.shift (h : Twice s x) (stk : t.sp = s.sp) (reg : t.reg 27 = s.reg 27)
    (mem : ∀ i, s.sp+16 ≤ i → i < s.sp+56 → t.mem i = s.mem i) : Twice t x := by
  have eq (p : Nat) (lo : s.sp+16 ≤ p) (hi : p+8 ≤ s.sp+56) :
      word t.mem p = word s.mem p := by
    have same : get t.mem p 8 = get s.mem p 8 := by
      apply List.map_congr_left
      intro i hit
      have := List.mem_range.mp hit
      exact mem _ (by omega) (by omega)
    rw [word,same];rfl
  obtain ⟨a,b,c,d,e⟩ := h
  constructor <;> simp (disch := omega) only [stk,eq,reg,a,b,c,d,e]

theorem recovered (s t : CPU) (stk : t.sp = s.sp)
    (mem : ∀ i, s.sp+24 ≤ i → i < s.sp+88 → t.mem i = s.mem i) : recover t = recover s := by
  have eq (p : Nat) (lo : s.sp+24 ≤ p) (hi : p+8 ≤ s.sp+88) :
      get t.mem p 8 = get s.mem p 8 := by
    apply List.map_congr_left
    intro i hit
    have := List.mem_range.mp hit
    exact mem _ (by omega) (by omega)
  simp (disch := omega) only [recover,stk,ReturnSave.load,word,eq]

theorem saved (s t : CPU) (stk : t.sp = s.sp)
    (mem : ∀ i, s.sp+56 ≤ i → i < s.sp+88 → t.mem i = s.mem i)
    (last : DecoderRefinement.little (get t.mem (s.sp+24) 8) = (s.reg 26).toNat) :
    recover t = DeployRootSpill.recover s := by
  have eq (p : Nat) (lo : s.sp+56 ≤ p) (hi : p+8 ≤ s.sp+88) :
      get t.mem p 8 = get s.mem p 8 := by
    apply List.map_congr_left
    intro i hit
    have := List.mem_range.mp hit
    exact mem _ (by omega) (by omega)
  have k : word t.mem (s.sp+24) = s.reg 26 := by simp [word,last]
  rw [recover,stk,k]
  simp (disch := omega) only [DeployRootSpill.recover,DeployRootSpill.payload,ReturnSave.load,word,eq]

#print axioms Pending.shift
#print axioms Twice.shift
#print axioms recovered
#print axioms saved
end Fastpq.Security.DeployLiftInputs
