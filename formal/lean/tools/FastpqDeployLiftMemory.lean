import FastpqDeployLiftCode

/-! A single absolute stack for the five spill sequences. The first
store at word 365 precedes two further loads. They are disjoint. -/
namespace Fastpq.Security.DeployLiftMemory
open StrictField (Fp Limbs B)
open GuardSave (CPU)
open GuardInlineOps (Op)
open DeployRootNeg (State view bytes)
open DeployLiftCode (Site code front back dest step slots start entry finish prefixRun result)
open WideStack (Stack get put)
open DecoderRefinement (writeLE little)
set_option maxHeartbeats 300000
set_option maxRecDepth 22000

private theorem stores (m : Stack) (p : Nat) (x : Limbs) :
    put (put (put (put (put m p (writeLE 8 x.a)) (p+8) (writeLE 8 x.b))
      (p+16) (writeLE 8 x.c)) (p+24) (writeLE 8 x.d)) (p+32) (writeLE 8 x.e) =
    put m p (bytes x) := by
  have adj (n : Nat) (a b : NoritoProof.Bytes) (len : a.length = n) :
      put (put m p a) (p+n) b = put m p (a ++ b) := len ▸ (KeyStoreOps.adjacent m p a b).1
  rw [adj 8 _ _ (CompactFields.width ..),adj 16 _ _ (by simp only [List.length_append,CompactFields.width]),
    adj 24 _ _ (by simp only [List.length_append,CompactFields.width]),
    adj 32 _ _ (by simp only [List.length_append,CompactFields.width])]
  rfl

private theorem written (k : Site) (sp : Nat) (u : State) (fp : u.r 29 = 800) :
    ((back k).foldl (step sp) u).mem = put u.mem (sp+dest k) (bytes (slots k (view sp u))) := by
  cases k <;> simp only [back,dest,slots,List.foldl_cons,List.foldl_nil,step,DeployRootNeg.step,view,
    GuardInlineOps.step,GuardInlineOps.store,GuardInlineOps.put,GuardInlineOps.addr,GuardInlineOps.atPair,
    fp,Nat.reduceAdd,Nat.reduceMul,Nat.reduceSub,Nat.reduceLT,Nat.reduceEqDiff,Nat.add_zero,↓reduceIte]
  · exact stores u.mem (sp+384) ⟨u.r 19,u.r 22,u.r 25,u.r 26,u.r 24⟩
  · exact stores u.mem (sp+424) ⟨u.r 8,u.r 13,GuardCarry.next (u.r 10%B) (u.r 9),u.r 11%B,u.r 12%B⟩
  · simp (disch := omega) only [AffineFrame.apart]
    exact stores u.mem (sp+336) ⟨u.r 9,u.r 8,little (get u.mem (sp+48) 8),
      little (get u.mem (sp+16) 8),u.r 27⟩
  · exact stores u.mem (sp+624) ⟨u.r 8,u.r 13,u.r 9,u.r 10,u.r 12%B⟩
  · exact stores u.mem (sp+504) ⟨u.r 8,u.r 13,u.r 9,u.r 10,u.r 12%B⟩

private theorem retained (k : Site) (sp : Nat) (u : State) (i : Nat) (hi : 14 ≤ i) :
    ((back k).foldl (step sp) u).r i = u.r i := by
  cases k <;> simp only [back,List.foldl_cons,List.foldl_nil,step,DeployRootNeg.step,view,
    GuardInlineOps.step,GuardInlineOps.store,GuardInlineOps.put,show i ≠ 8 by omega,show i ≠ 9 by omega,↓reduceIte]

theorem frame (s : CPU) (fp : s.reg 29 = (s.sp+800).toUInt64) (room : s.sp+816 < 2^64) :
    (entry s).r 29 = 800 := by
  change (s.reg 29).toNat-s.sp = _
  rw [fp,GuardPowerBytes.repr (by omega)]
  omega

theorem image (k : Site) (s : CPU) (x : Fp)
    (fp : (prefixRun k (entry s)).r 29 = 800) (h : slots k (prefixRun k (entry s)) = x.raw) :
    (result k s).mem = GuardPre.write s.mem (s.sp+dest k) x := by
  let u := (front k).foldl (step s.sp) (start s)
  have v : view s.sp u = prefixRun k (entry s) ∧ u.mem = s.mem :=
    DeployLiftCode.advanceAll _ _ _ (DeployLiftCode.readOnly k)
  have reg : u.r 29 = 800 := (congrArg (fun q => q.r 29) v.1).trans fp
  have w := written k s.sp u reg
  rw [v.1,h,v.2] at w
  simp only [result,finish,code,List.foldl_append]
  exact w

theorem bank (k : Site) (s : CPU) (i : Nat) (hi : 14 ≤ i) :
    (result k s).reg i =
      (if i = 29 then s.sp+(prefixRun k (entry s)).r i else (prefixRun k (entry s)).r i).toUInt64 := by
  let u := (front k).foldl (step s.sp) (start s)
  have v : view s.sp u = prefixRun k (entry s) :=
    (DeployLiftCode.advanceAll _ _ _ (DeployLiftCode.readOnly k)).1
  have reg : u.r i = (prefixRun k (entry s)).r i := congrArg (fun q => q.r i) v
  simp only [result,finish,code,List.foldl_append,retained _ _ _ i hi]
  rw [← reg]

#print axioms written
#print axioms retained
#print axioms frame
#print axioms image
#print axioms bank
end Fastpq.Security.DeployLiftMemory
