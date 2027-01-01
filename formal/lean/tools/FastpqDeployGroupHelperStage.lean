import FastpqDeployGroupHelperCode
import FastpqDeployGroupHelperPoint
import FastpqDeployGroupHelperIdentity
import FastpqDeployGroupHelperKeep
import FastpqDeployGroupReadback

/-! The final addition supplies the X and Y already in memory and the
Z for inversion. Relate the process after the reciprocal stores to the
reference computation without making a write on the actual X or Y path. -/
namespace Fastpq.Security.DeployGroup.Helper
open IteratorMapping (Process)
open ScalarMachine (Caller)
open GroupLookup (Stack)
open GroupVariable (field)
open ReturnFrame (groupSP)
open DeployPadReturn (Access Space productPermissions)
open GroupText (text)
open SignatureInput (Point)
set_option maxRecDepth 24000
set_option maxHeartbeats 1400000

def output (first later : List Nat) (table : Stack) : Stack :=
  InvMachine.run (InvSetup.run (reference first later table))

variable {a : Caller} {s cache : Nat} {m : Process} {first later : List Nat}
  {table src out : Stack} {regs : GroupOps.State} {p : Point} {k t : Nat}

theorem operands_eq (prep : prepare text src regs p k t = some table)
    (first later : List Nat) :
    operandStack text first later src regs p k t = some (output first later table) := by
  simp only [operandStack,prep,program_text,Option.bind_eq_bind,Option.bind_some]
  exact inv_text (reference first later table)

theorem coordinates (first later : List Nat) (table : Stack) :
    GroupWindows.loaded (output first later table) = sum first later table :=
  lastXY first later table

private theorem staged_eq {r : GroupPointBase.Extended}
    (room : Space a s cache) (acc : Access a m)
    (read : ReadPoint (groupSP a-192) m r)
    (xy : GroupWindows.loaded out = r)
    (inv : field out 288 = GroupRecode.limbs (SignatureInput.invert (GroupScan.unpack r.z))) :
    putField m (groupSP a+288) (GroupRecode.limbs (SignatureInput.invert (GroupScan.unpack r.z))) =
      stage a m out := by
  have start := (DeployPadReturn.helperLayout room).1
  obtain ⟨x,y,_⟩ := read
  rw [show groupSP a-192+352 = groupSP a+160 by omega] at x
  rw [show groupSP a-192+384 = groupSP a+192 by omega] at y
  have hx : field out 160 = r.x := congrArg GroupPointBase.Extended.x xy
  have hy : field out 192 = r.y := congrArg GroupPointBase.Extended.y xy
  have wx := putField_same (productPermissions room acc 160 (by decide)).2.1 x
  have wy := putField_same (productPermissions room acc 192 (by decide)).2.1 y
  simp only [stage,hx,hy,wx,wy,inv,Option.bind_eq_bind,Option.bind_some]

theorem handoff_eq (room : Space a s cache) (acc : Access a m)
    (prep : prepare text src regs p k t = some table)
    (read : ReadPoint (groupSP a-192) m (sum first later table)) :
    ∃ t, Writes (groupSP a-192) m t ∧
      reciprocal text (groupSP a) m = stageAt text a t (output first later table) := by
  have r := Inversion.rights room acc
  have start := r.1
  have z := read.2.2.1
  rw [show groupSP a-192+416 = groupSP a+224 by omega] at z
  have fit : PointFits (sum first later table) := epaddFits _ _
  obtain ⟨u,e,ran⟩ := reciprocal_eq r z fit.2.2.1
  have same := staged_eq room (acc.same e.writes.perm) (e.point r read)
    (coordinates first later table) (inverse_eq first later table)
  exact ⟨u,e.writes,ran.trans (same.trans (stageAt_eq (operands_eq prep first later) a u).symm)⟩

#print axioms operands_eq
#print axioms coordinates
#print axioms handoff_eq
end Fastpq.Security.DeployGroup.Helper
