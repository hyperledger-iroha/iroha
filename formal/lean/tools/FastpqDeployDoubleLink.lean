import FastpqDeployDoubleCode

/-! Link the extracted inline group span at both verifier placements.
The correspondence starts from the generated words and MIR operands.
The external comparison with the pinned MIR and assembler is in group.py. -/
namespace Fastpq.Security.DeployDouble

open DeployMir (Arg Statement Code Term)
set_option maxRecDepth 30000
set_option maxHeartbeats 2400000

private def copy (i : Nat) : Arg := ⟨i,false⟩
private def moved (i : Nat) : Arg := ⟨i,true⟩

private def pointer (src dst raw : Nat) (write : Bool) : List Statement :=
  [.live dst, .live (dst+1), .assign (dst+1) (.unsizeLimbs write) [copy src],
   .live raw, .assign raw (.rawLimbs write) [copy (dst+1)],
   .assign dst (.castLimbs write) [copy raw], .dead raw, .dead (dst+1)]

/-- The output is the only writable operand. The other inputs in register
order are the reduced digest, negated point and signature scalar. -/
def inputs : List Statement :=
  [.dead 25, .live 40, .live 41, .assign 41 (.zeroArray 0 8) [],
   .assign 40 .point [moved 41], .dead 41,
   .live 42, .assign 42 (.limbs true 8) [copy 40],
   .live 43, .assign 43 (.limbs false 4) [copy 16],
   .live 44, .assign 44 (.limbs false 8) [copy 24],
   .live 45, .assign 45 (.limbs false 4) [copy 10]] ++
  pointer 42 46 54 true ++ pointer 43 48 55 false ++
  pointer 44 50 56 false ++ pointer 45 52 57 false

def continuation : Code :=
  ⟨[.dead 52, .dead 50, .dead 48, .dead 46, .dead 45, .dead 44, .dead 43, .dead 42,
    .assign 23 .transfer [moved 40], .dead 40, .assign 22 .borrow [copy 23]],
   .call 21 .compress [moved 22] none 8 true⟩

def agrees (program : List Code) (args : List (Nat × Nat)) (asmTerm : Term) : Bool :=
  decide (args = [(0,46),(1,48),(2,50),(3,52)] ∧
    asmTerm = .assembly [copy 46,copy 48,copy 50,copy 52]
      [10,11,12,13,14,15,16,17,20,21,22,23,24,25,30,4,5,6,7,8,9] 18 false ∧
    program[7]? = some ⟨inputs,asmTerm⟩ ∧ program[18]? = some continuation ∧
    labels = [(5,613),(8,1147),(7,1413),(2,2338),(6,3099),(3,3766),(4,4775),(9,5546)])

theorem operands : agrees DeployMir.blocks registers term = true := by decide +kernel

/-- Apply the archive generator relocations at the reference placement. -/
def linked : Option (List Nat) := do
  guard (agrees DeployMir.blocks registers term)
  let parts ← rows.foldlM GroupReloc.relocate object
  return parts.flatten

theorem source : object = GroupText.object ∧ rows = GroupText.records := ⟨rfl,rfl⟩

theorem assembled : linked = some GroupText.text := by
  rw [linked,operands]
  change (rows.foldlM GroupReloc.relocate object).bind
    (fun parts => some parts.flatten) = _
  rw [source.1,source.2,GroupReloc.relocated]
  rfl

theorem constants : generator = GroupText.constants := rfl

theorem deployed :
    linked.map (fun ws => DeployReloc.relocate ws DeployGroup.fixes) = some DeployGroup.text := by
  rw [assembled]
  rfl

private def before : List Nat :=
  ScalarLink.object ++ AffineLink.saved ++ ChallengeLink.object ++ WideLink.object ++
  AffineLink.object

theorem archived {size : Nat} {lib : WideStack.Stack} (good : DeployObject.certify size lib = true) :
    ∃ ws rs, DeployObject.extract size lib = some (ws,rs) ∧
      (ws.drop 245).take 5546 = object.flatten ∧ rs.take 4 = rows := by
  refine ⟨_,_,(DeployObject.source good).body,?_,?_⟩
  · rw [source.1]
    change (((before ++ GroupText.object.flatten) ++ GroupText.exitCode).drop 245).take 5546 = _
    rw [List.append_assoc, List.drop_left' (show before.length = 245 by rfl),
      List.take_left' (show GroupText.object.flatten.length = 5546 by rfl)]
  · rw [source.2]
    rfl

#print axioms operands
#print axioms source
#print axioms assembled
#print axioms constants
#print axioms deployed
#print axioms archived

end Fastpq.Security.DeployDouble
