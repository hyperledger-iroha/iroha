import FastpqDeployArgsTypes

/-! The verifier saves four arguments before checking the scalar. Three
straight-line instruction sequences then prepare X0, X1 and X2. The
projection retains X19–X22 over the update returns, and forgets all
volatile registers. Branches must name the deployed update routine. -/
namespace Fastpq.Security.DeployArgs
open ScalarMachine (Caller)
open DeployReloc (body entry updateEntry)
open WideStack (sp)
open PlatformBorrow (sigPtr keyPtr msgPtr)
set_option maxRecDepth 26000
set_option maxHeartbeats 900000

inductive Op where
  | move (d n : Nat)
  | add (d n imm : Nat)
  | small (d imm : Nat)
  | branch (disp : Nat)
  deriving DecidableEq, Repr

/-- MOV Xd,Xn, ADD Xd,Xn,#imm12 or SP base, MOVZ Wd,#imm16 and
backward BL. This slice has no shift, zero register or SP writeback. -/
def decode (w : Nat) : Option Op := do
  guard (w < 2^32)
  if w/2^26 = 37 ∧ w%2^26 ≥ 2^25 then
    return .branch (4*(2^26-w%2^26))
  let d := w%32
  guard (d < 31)
  if w &&& 0xffe0ffe0 = 0xaa0003e0 then
    let n := w/2^16%32
    guard (n < 31)
    return .move d n
  if w/2^22 = 0x91000000/2^22 then return .add d (w/32%32) (w/1024%4096)
  if w/2^21 = 0x52800000/2^21 then return .small d (w/32%65536)
  none

def saves : List Op := [.move 21 3,.move 22 2,.move 19 1,.move 20 0]

def blocks : List Op :=
  [.add 0 31 96,.move 1 19,.small 2 32,.branch 21816,
   .add 0 31 96,.add 1 20 64,.small 2 32,.branch 21832,
   .add 0 31 96,.move 1 22,.move 2 21,.branch 21848]

theorem decoded :
    ((body.drop 7).take 4).mapM decode = some saves ∧
    ((body.drop 70).take 12).mapM decode = some blocks := by decide +kernel

#print axioms decoded
end Fastpq.Security.DeployArgs
