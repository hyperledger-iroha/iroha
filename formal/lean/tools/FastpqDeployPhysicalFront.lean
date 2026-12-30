import FastpqDeployPhysicalSession

/-! The validator prologue and zero test. Both saved-register
stores preserve the fetched prologue. The 18 instructions of the zero test do
not write to memory, so all may be read from the same stack image. -/
namespace Fastpq.Security.DeployPhysical
open WideStack (Stack get put)
open GuardSave (Bank CPU set)
open GuardBuffer (Keeps)
open NoritoProof (Bytes)
open DeployMapped (Placement Argument)
open DeployFile (Ready fetch)
open DeployDalekMachine (State)
open DeployDalekCaller (Volatile overlay)
open DeployDalekCalls (top tag payload)
open DeployDiagnosticBody (pc Exit imm done)
open DeployWords (validate validateEntry)
set_option maxRecDepth 18000
set_option maxHeartbeats 450000

variable {disk m : Stack} {sp slide : Nat} {a b c : CPU} {s : State} {k : Bytes}

open DeployWords (strictEntry)
open DeployValidatorFrames (frame)
open DeployDiagnosticZero (initial output)
variable {r : Bank}

def prologue (m : Stack) (sp slide : Nat) (r : Bank) :=
  (DeployFile.instructions m slide (pc slide 0) 6).bind
    (GuardSave.run ⟨sp+816+400,slide+validateEntry,r,m⟩)

def entry (m : Stack) (sp slide : Nat) (r : Bank) :=
  (prologue m sp slide r).bind fun b =>
    if b.pc = slide+strictEntry ∧ b.sp = sp+816 then
      GuardPowerCaller.enter .strict b.mem sp slide b.reg else none

theorem savedImage (h : Image disk sp slide m) {p : Nat}
    (lo : sp+816 ≤ p) (hi : p+16 ≤ sp+1216) (x y : UInt64) :
    Image disk sp slide (ReturnSave.store m p (x,y)) := by
  have eq (i : Nat) (l : slide+0x100000000 ≤ i) (u : i < slide+0x118d08000) :
      ReturnSave.store m p (x,y) i = m i := by
    have := h.layout.apart
    simp (disch := simp only [CompactFields.width]; omega) only
      [ReturnSave.store,ChallengeStack.pair,WideStack.outside]
  exact ⟨h.file,h.layout,(h.loaded.imageBytes.afterReturn eq).ready h.file h.layout⟩

theorem Image.read (h : Image disk sp slide m) (first n : Nat) (hi : first+n ≤ 68) :
    DeployFile.instructions m slide (pc slide first) n = some ((validate.drop first).take n) :=
  (h.loaded.imageBytes.code h.file).program h.layout.page h.layout.fits
    (p:=validateEntry) (ws:=validate) (by decide) first n hi

theorem entered (h : Image disk sp slide m) (r : Bank) :
    entry m sp slide r = some (frame m sp slide r) ∧
    let t := ReturnSave.store m (sp+816+368) (r 20,r 19)
    fetch t slide (pc slide 2) = some validate[2]! ∧
    DeployFile.instructions (DeployValidatorFrames.outer m sp r) slide (pc slide 3) 3 =
      some ((validate.drop 3).take 3) := by
  have first := savedImage h (p:=sp+816+368) (by omega) (by omega) (r 20) (r 19)
  have second := savedImage first (p:=sp+816+384) (by omega) (by omega) (r 29) (r 30)
  have eq : prologue m sp slide r = DeployValidate.enter m (sp+816) slide r := by
    rw [prologue,h.read 0 6 (by decide),Option.bind_some,List.drop_zero]
    rfl
  refine ⟨?_,first.word 2 (by decide),?_⟩
  · rw [entry,eq]
    exact DeployValidatorFrames.entered m sp slide r
  · exact second.read 3 3 (by decide)

def zero (slide : Nat) (a : CPU) :=
  if a.pc = pc slide 9 then
    ((DeployFile.instructions a.mem slide a.pc 18).bind
      (List.mapM DeployDiagnosticZero.decode)).map fun xs =>
        output a (xs.foldl (DeployDiagnosticZero.step a) (initial a))
  else none

theorem zero_eq (h : Image disk sp slide a.mem) (pos : a.pc = pc slide 9) :
    zero slide a = DeployDiagnosticZero.run slide a := by
  have seq := h.read 9 18 (by decide)
  rw [zero,DeployStrictExit.selected pos,pos,seq,Option.bind_some,DeployDiagnosticZero.run]
  unfold pc at pos
  rw [DeployStrictExit.selected pos]
  rfl

#print axioms savedImage
#print axioms Image.read
#print axioms entered
#print axioms zero_eq
end Fastpq.Security.DeployPhysical
