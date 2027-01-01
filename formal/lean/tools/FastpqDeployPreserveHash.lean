import FastpqDeployPreservePad
import FastpqDeployCompressContinue

/-! Take the padding callee's actual PC, stack, X21, X27, X28 and
process to the compressor. Read its registers back before continuing
into the existing wide reduction and group projection. -/
namespace Fastpq.Security.DeployPreserve
open IteratorMapping (Process)
open ScalarMachine (Caller)
open WideStack (Stack sp get)
open GuardSave (Bank)
open NoritoProof (Bytes)
open SignatureInput
open DeployBind (Schedule imports)
open DeployService (Source Resident)
open DeployPadReturn (Space Access)
open DeployCaller (entry)
set_option maxHeartbeats 1350000
set_option maxRecDepth 28000

/-- Carry the two observed components of the saved bank across the
call. The other entries of the compression bank are parameters. -/
def forwarded (u : Pad.Returned) (other : Bank) : Bank :=
  GuardSave.set (GuardSave.set other 27 u.saved.x27.toUInt64) 28 u.saved.x28.toUInt64

def resume (s : Nat) (u : Pad.Returned) (other : Bank) :=
  DeployCompress.run s u.mem u.base u.pc u.saved.x21 (forwarded u other)

variable {a : Caller} {s cache height : Nat} {disk b d stack : Stack}
    {sig k msg : Bytes} {m proc : Process}

structure Chained (a : Caller) (s cache : Nat) (b : Stack) (block : Bytes)
    (v other : Bank) (u : Pad.Returned) (z : DeployCompress.Result) : Prop where
  step : resume s u other = some z
  correct : DeployCompress.Correct a s cache b u.mem block (forwarded u other) z
  first : z.x27 = v 27
  second : z.x28 = v 28

theorem chained {u : Pad.Returned} {final : Stack} {v : Bank}
    (src : Source disk b a s cache) (img : DeployConsumer.Image disk b height s)
    (room : Space a s cache) (h : Pad.Outcome a s cache b m d sig k msg v u final)
    (other : Bank) :
    ∃ z, Chained a s cache b (Sha.pad (sig.take 32 ++ k ++ msg)) v other u z := by
  obtain ⟨z,run,correct⟩ := DeployCompress.run_eq img src.ok room h.acc h.live h.tag h.body
    h.seed (forwarded u other)
  have ptr : u.saved.x21 = sp a+512 := by rw [h.regs]; rfl
  refine ⟨z,?_,correct,?_,?_⟩
  · unfold resume
    rw [h.base,h.pc,ptr]
    exact run
  · rw [correct.x27,forwarded,h.regs]
    change (v 27).toNat.toUInt64 = v 27
    simp
  · rw [correct.x28,forwarded,h.regs]
    change (v 28).toNat.toUInt64 = v 28
    simp

theorem through (src : Source disk b a s cache) (img : DeployConsumer.Image disk b height s)
    (borrow : ChallengeInputs.Borrow a b sig k msg) (h : Resident a s cache b m d)
    (room : Space a s cache) (acc : Access a m) (sched : Schedule stack (sig.take 32) k msg s)
    (reg : Nat → ImportBinder.Bank) (localStack : Stack) (v other : Bank)
    (frame : DeployUpdate.Frame a s cache b m d (sig.take 32 ++ k ++ msg))
    (deep : 2560 ≤ a.sp) (lr : UInt64) (space : DeploySig.Space a s cache)
    (mapped : GroupLink.Mapped proc s) (valid : ScalarLink.Valid s)
    (sep : (a.reg 1).toNat+32 ≤ ReturnFrame.groupSP a-192 ∨ sp a+641 ≤ (a.reg 1).toNat) :
    let t := entry (sp a) s localStack (sig.take 32) k msg
    let block := Sha.pad (sig.take 32 ++ k ++ msg)
    ∃ u final z, Pad.run s a m t ((imports.zip (PlatformTrace.jobs a reg)).drop 5) v = some u ∧
      Pad.Outcome a s cache b m d sig k msg v u final ∧
      Chained a s cache b block v other u z ∧
      (DeployCompress.groupFrom s a lr z).map DeployGroup.Output.point =
        (DeployWide.projected proc s a b sig (SignatureExit.coordinates a b) (block,z.state)).bind
          (SignatureExit.group proc s) ∧
      DeployGroup.Preserved a s cache b sig lr (DeployCompress.groupFrom s a lr z) := by
  obtain ⟨u,final,exe,pad⟩ := Pad.ran src img borrow h room acc sched reg localStack v
  obtain ⟨z,link⟩ := chained src img room pad other
  obtain ⟨key,scalar,head⟩ := pad.keep frame
  have width : sig.length = 64 := by rw [← borrow.signature];simp [WideStack.get]
  exact ⟨u,final,z,exe,pad,link,DeployCompress.group_eq link.correct deep lr img
    src.ok room space mapped valid key width scalar head sep⟩

#print axioms chained
#print axioms through
end Fastpq.Security.DeployPreserve
