import FastpqDeployGroupInvRun
import FastpqDeployGroupLastWindow

/-! The last four address and call instructions, the loop exit, and
the complete epadd body at G3766. The inversion consumes and updates
the process returned by the in-place addition. -/
namespace Fastpq.Security.DeployGroup.Helper
open IteratorMapping (Process)
open GroupLookup (Stack)
open GroupScan (Field unpack)
open GroupVariable (field)
open GroupText (text)
set_option maxRecDepth 32000
set_option maxHeartbeats 2600000

/-- ADD X22,SP,#160, ADD X23,SP,#160, ADD X24,SP,#288,
BL epadd and CBNZ X19. The last digit exits the window loop. -/
def call : List Nat :=
  let add := fun (d off : Nat) => 0x910003e0 + 1024*off + d
  [add 22 160,add 23 160,add 24 288,0x94000000 + (3766-1096),0xb5ffc393]

def code (ws : List Nat) : Prop :=
  (ws.drop 1093).take 5 = call ∧
  (ws.drop 3766).take 1009 = GroupSites.helper 192 GroupSites.epadd
  deriving Decidable

theorem linked : code text := by
  constructor
  · decide +kernel
  · change ((text.drop (2338+1428)).take 1009) = _
    rw [← List.drop_drop,GroupSites.exact_words.localCode]
    decide +kernel

/-- The mapped calculation keeps the scratch writes, including the
three low spills in the terminal row. -/
def reciprocal := Inversion.run

theorem inv_text (s : Stack) :
    inverseStack text s = some (InvMachine.run (InvSetup.run s)) := by
  simp only [inverseStack,guard,InvSetup.sites.1,InvCode.checked,↓reduceIte,
    Option.pure_def,Option.bind_eq_bind,Option.bind_some]

theorem reciprocal_eq {m : Process} {base : Nat} {z : Field} (r : Inversion.Rights base m)
    (read : getField m (base+224) = some z) (fit : GroupWords.Fits z) :
    ∃ t, Inversion.Effect base m t ∧ reciprocal text base m =
      putField t (base+288) (GroupRecode.limbs (SignatureInput.invert (unpack z))) :=
  Inversion.run_eq r read fit

def reference (first later : List Nat) (table : Stack) :=
  (windows first later GroupWindows.beginCalls GroupWindows.before GroupWindows.after table 63).cells

def sum (first later : List Nat) (table : Stack) :=
  let t := (lastFrame first later table).cells
  GroupPoint.epadd (GroupWindows.loaded t) (GroupVariable.loaded t)

private theorem loaded_add (f : GroupBuild.Frame) :
    GroupWindows.loaded (GroupWindows.applyCall f .accumulate).cells =
      GroupPoint.epadd (GroupWindows.loaded f.cells) (GroupVariable.loaded f.cells) :=
  (GroupWindows.stored f.cells (GroupPoint.epadd (GroupWindows.loaded f.cells)
    (GroupVariable.loaded f.cells))).1

/-- All four fields are identified before the reciprocal is calculated. -/
theorem reference_eq (first later : List Nat) (table : Stack) :
    GroupWindows.loaded (reference first later table) = sum first later table := by
  rw [reference,last_accumulate]
  exact loaded_add (lastFrame first later table)

theorem inverse_eq (first later : List Nat) (table : Stack) :
    field (InvMachine.run (InvSetup.run (reference first later table))) 288 =
      GroupRecode.limbs (SignatureInput.invert (unpack (sum first later table).z)) := by
  have fit : PointFits (sum first later table) := epaddFits _ _
  have width : GroupWords.Fits (GroupWindows.loaded (reference first later table)).z := by
    rw [reference_eq]; exact fit.2.2.1
  rw [(InvMachine.slots _ width).1,reference_eq]

#print axioms linked
#print axioms inv_text
#print axioms reciprocal_eq
#print axioms reference_eq
#print axioms inverse_eq
end Fastpq.Security.DeployGroup.Helper
