import FastpqDeployGroupBlock
import FastpqDeployGroupDelivery
import FastpqDeployGroupSave

/-! V2371 through the four nested reloads. The second product observes
the process after both X stores. Its reciprocal is read again. The proof
uses separation of the actual addresses to recover the reference fields. -/
namespace Fastpq.Security.DeployGroup
open IteratorMapping (Process)
open ScalarMachine (Caller)
open WideStack (Stack sp)
open DeployReturn (x22 x22_eq saveInner loadInner)
open DeployPadReturn (Access Space patch patch_away patch_allow frameLayout)
open ReturnFrame (groupSP)
open GroupVariable (field)
open GroupScan (unpack)
open DecoderRefinement (writeLE)
set_option maxRecDepth 26000
set_option maxHeartbeats 1300000

/-- The two output addresses follow V2371 and V2474. X23 changes from
SP+160 to SP+192. X24 is formed again at SP+288. -/
def readback (a : Caller) (m : Process) (regs : GroupOps.State) : Option Output := do
  let base := groupSP a
  let dst := x22 (AffineFrame.ptr a).out.toUInt64
  let (t,x,next) ← execBlock m (base+160) (base+288) dst.1 regs
  let (u,y,_) ← execBlock t (base+192) (base+288) dst.2 next
  let restored ← loadInner a u
  return ⟨u,⟨x,y⟩,restored⟩

private def storeBoth (a : Caller) (m : Process) (v : Products) : Option Output := do
  let dst := x22 (AffineFrame.ptr a).out.toUInt64
  let t ← putField m dst.1 v.x
  let u ← putField t dst.2 v.y
  let restored ← loadInner a u
  return ⟨u,v,restored⟩

variable {a : Caller} {s cache : Nat} {m : Process} {out : GroupLookup.Stack}

/-- A pair of stores at X22 leaves both later LDPs of each disjoint
32-byte input intact, even if the destination previously held other data. -/
theorem putField_below {x y : GroupScan.Field} {p dst : Nat} {u : Process}
    (write : putField m dst x = some u) (hi : p+32 ≤ dst)
    (read : getField m p = some y) : getField u p = some y := by
  unfold putField at write
  rw [DeployReturn.storeRegs_eq] at write
  split at write
  · rw [← Option.some.inj write]
    simp (disch := omega) only [getField,patch_allow,ChallengeStack.word,patch_away]
    exact read
  · contradiction

abbrev Reads (a : Caller) (m : Process) (out : GroupLookup.Stack) :=
  ∀ off, off = 160 ∨ off = 192 ∨ off = 288 →
    getField m (groupSP a+off) = some (field out off)

def coordinateProducts (regs : GroupOps.State) (out : GroupLookup.Stack) :=
  multiplyFields regs (field out 160) (field out 288) (field out 192) (field out 288)

theorem readback_eq (room : Space a s cache) (reads : Reads a m out) (regs : GroupOps.State) :
    readback a m regs = storeBoth a m (coordinateProducts regs out) := by
  let x := Products.block regs (field out 160) (field out 288)
  let y := Products.block x.2 (field out 192) (field out 288)
  have r := reads 288 (by decide)
  have h := execBlock_eq (reads 160 (by decide)) r (sp a+512) regs
  change execBlock m _ _ _ regs = (putField m (sp a+512) x.1).map (fun u => (u,x.1,x.2)) at h
  change readback a m regs = storeBoth a m ⟨x.1,y.1⟩
  simp only [readback,storeBoth,x22_eq a,h]
  cases written : putField m (sp a+512) x.1 with
  | none => rfl
  | some t =>
    have := frameLayout room
    have second := putField_below written (p:=groupSP a+192) (by omega) (reads 192 (by decide))
    have again := putField_below written (p:=groupSP a+288) (by omega) r
    have hy := execBlock_eq second again (sp a+544) x.2
    change execBlock t _ _ _ x.2 = (putField t (sp a+544) y.1).map (fun u => (u,y.1,y.2)) at hy
    simp only [Option.map_some,Option.bind_eq_bind,Option.bind_some,hy]
    cases putField t (sp a+544) y.1 <;> rfl

private theorem deliver_eq (a : Caller) (m : Process) (lr : UInt64) (p : Products) :
    deliver a m lr p =
      (saveInner a m (ReturnSave.inner a lr)).bind (fun u => storeBoth a u p) := by
  unfold deliver DeployReturn.handoffRegs storeBoth putField DeployReturn.regs
  simp only [Option.bind_eq_bind]
  cases saveInner a m (ReturnSave.inner a lr) with
  | none => rfl
  | some t =>
    simp only [Option.bind_some]
    generalize DeployReturn.storeRegs t _ _ = w
    cases w with
    | none => rfl
    | some v =>
      simp only [Option.bind_some]
      generalize DeployReturn.storeRegs v _ _ = z
      cases z with
      | none => rfl
      | some u =>
        simp only [Option.bind_some]
        cases loadInner a u <;> rfl

theorem afterSave_eq (room : Space a s cache) (acc : Access a m)
    (deep : 2560 ≤ a.sp) (reads : Reads a m out) (lr : UInt64) (regs : GroupOps.State) :
    (saveInner a m (ReturnSave.inner a lr)).bind (fun u => readback a u regs) =
      deliver a m lr (coordinateProducts regs out) := by
  rw [deliver_eq]
  cases saved : saveInner a m (ReturnSave.inner a lr) with
  | none => rfl
  | some u =>
    refine readback_eq room ?_ regs
    intro off slot
    exact saveGet acc deep saved (DeployPadReturn.productPermissions room acc off slot).2.2 (reads off slot)

#print axioms putField_below
#print axioms readback_eq
#print axioms afterSave_eq
end Fastpq.Security.DeployGroup
