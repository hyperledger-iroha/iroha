import FastpqDeployReturnInput
import FastpqDeployReturnCompare
import FastpqDeployGroupEntry

/-! The output STPs and nested LDPs have already executed in the group.
The comparison reads the two coordinates from that process, and uses
the restored X19 to locate R. No result tuple is written here. -/
namespace Fastpq.Security.DeployReturn
open ScalarMachine (Caller)
open IteratorMapping (Process)
open SignatureInput (mul invert prime)
open DeployGroup (Products)
open PlatformProcess (allow bytes)
open WideStack (Stack get sp)
open NoritoProof (Bytes)
open DeployService (Resident)
set_option maxRecDepth 26000
set_option maxHeartbeats 900000

def judge (a : Caller) (m : Process) (restored : ReturnSave.Inner) (code : List Nat) :
    Option Nat :=
  (compareXY code a m restored.x19_20.1.toNat).map Prod.snd

theorem affine_result (code : List Nat) (sig : Bytes) {p : Products} (valid : p.Valid) :
    ReturnPoint.execute code sig p.point =
      ReturnPoint.executeXY code sig (GroupScan.unpack p.x) (GroupScan.unpack p.y) := by
  have inv : invert 1 = 1 := by
    rw [SignatureInput.invert_eq,Nat.one_pow,Nat.mod_eq_of_lt (by decide : 1 < prime)]
  have same (x : Nat) (h : x < prime) : mul x (invert 1) = x := by
    rw [mul,inv,Nat.mul_one,Nat.mod_eq_of_lt h]
  simp only [ReturnPoint.execute,Products.point,SignatureInput.affine,same _ valid.xLt,same _ valid.yLt]

theorem judge_eq {m : Process} {a : Caller} {s cache : Nat} {d b : Stack}
    {sig k msg : Bytes} (h : Resident a s cache b m d)
    (borrow : ChallengeInputs.Borrow a b sig k msg) (acc : DeployPadReturn.Access a m)
    (head : get (bytes m) (a.reg 1).toNat 32 = sig.take 32)
    (apart : (a.reg 1).toNat+32 ≤ sp a-64 ∨ sp a+576 ≤ (a.reg 1).toNat)
    {lr : UInt64} {restored : ReturnSave.Inner} {p : Products}
    (back : restored = ReturnSave.inner a lr)
    (read : loadXY a m = some (GroupScan.unpack p.x,GroupScan.unpack p.y)) (valid : p.Valid) :
    judge a m restored ReturnPoint.text =
      ReturnPoint.execute ReturnPoint.text sig p.point := by
  have width : sig.length = 64 := by rw [← borrow.signature]; simp [WideStack.get]
  have live (i : Nat) (hi : i < 32) : PlatformSlices.Live a ((a.reg 1).toNat+i) :=
    .inr (.inl (by unfold PlatformBorrow.sigPtr; omega))
  have rd := PlatformAccess.grant h.stored false (Nat.le_of_lt (PlatformBorrow.regions borrow).first) live
  obtain ⟨_,_,done,eq,_⟩ := comparedXY (ptr:=(a.reg 1).toNat) acc width rd head (by omega) read
  rw [affine_result _ _ valid,back]
  change (compareXY ReturnPoint.text a m (a.reg 1).toNat).map Prod.snd = _
  rw [done,eq]
  rfl

#print axioms affine_result
#print axioms judge_eq
end Fastpq.Security.DeployReturn
