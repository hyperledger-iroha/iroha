import FastpqDeployHashWitness
import FastpqContextStubs

/-! The two symbol stubs reached while hashing R, A and the transaction
digest. Both paths have two branch islands. The word after each helper's
branch is data, selected by a PC-relative LDR, and is never executed. -/
namespace Fastpq.Security.DeployBind
open DeployFile (encode Regions)
open DeployMach (image)
open DecoderRefinement (writeLE)
open WideStack (Stack get)
set_option maxRecDepth 24000
set_option maxHeartbeats 900000

def zeroStub : List Nat := [0xf002ef70,0xf9414610,0xd61f0200]
def copyStub : List Nat := [0xf002ef70,0xf9427a10,0xd61f0200]
def common : List Nat := [0x9002f1b1,0x9139c231,0xa9bf47f0,0xd002ef50,0xf945c610,0xd61f0200]
def zeroHelper : List Nat := [0x18000050,0x17ffff06,0x83e]
def copyHelper : List Nat := [0x18000050,0x17fffe1f,0xddc]

def code (p : Nat) (ws : List Nat) :=
  (image.text.off+(p-image.text.vm),encode ws)
def pointer (p v : Nat) :=
  (image.data.off+(p-image.data.vm),writeLE 8 v)

def low : Regions := [
  code DeployHash.zero [0x15f03a5f],code DeployHash.copy [0x15f03a68],
  code 0x10f8209b8 [0x14a1f462],code 0x10f820a4c [0x14a1f524]]
def high : Regions := [
  code 0x11209db40 zeroStub,code 0x11209dedc copyStub,code 0x11209e47c common,
  code 0x11209e860 zeroHelper,code 0x11209ebfc copyHelper]
def pointers : Regions := [pointer 0x117e8c288 0x11209e860,pointer 0x117e8c4f0 0x11209ebfc]
def extra := low ++ high ++ pointers
def check (n : Nat) (disk : Stack) :=
  DeployHash.check n disk && extra.all fun (p,b) => get disk p b.length == b

/-- Decode ADRP X17, ADD X17, STP X16,X17,[SP,#-16]! followed by the
three-instruction indirect tail branch through the binder slot. -/
def binder (pc : Nat) (ws : List Nat) : Option (Nat × Nat) := do
  let [p,a,0xa9bf47f0,q,l,b] := ws | none
  guard (p%32 = 17 ∧ p/2^24%32 = 16 ∧ p/2^31 = 1 ∧ p/32%2^19 < 2^18)
  guard (a/2^22 = 580 ∧ a%1024 = 561)
  let slot ← ContextStubs.stub (pc+12) [q,l,b]
  return (ScalarLink.address pc p a,slot)

theorem addresses {s : Nat} (page : s%16384 = 0) :
    ContextStubs.stub (s+0x11209db40) zeroStub = some (s+0x117e8c288) ∧
    ContextStubs.stub (s+0x11209dedc) copyStub = some (s+0x117e8c4f0) ∧
    ContextStubs.literal (s+0x11209e860) zeroHelper = some (s+0x11209e47c,0x83e) ∧
    ContextStubs.literal (s+0x11209ebfc) copyHelper = some (s+0x11209e47c,0xddc) ∧
    binder (s+0x11209e47c) common = some (s+0x117ed2e70,s+0x117e88b88) := by
  refine ⟨?_,?_,?_,?_,?_⟩
  · change some (((s+0x11209db40)/4096+3+4*6011)*4096+648) = _
    exact congrArg some (by omega)
  · change some (((s+0x11209dedc)/4096+3+4*6011)*4096+1264) = _
    exact congrArg some (by omega)
  · rw [← show s+0x11209e860+4+4*(0x17ffff06%2^26)-2^28 = s+0x11209e47c by omega]
    rfl
  · rw [← show s+0x11209ebfc+4+4*(0x17fffe1f%2^26)-2^28 = s+0x11209e47c by omega]
    rfl
  · change some ((s+0x11209e47c)/4096*4096+24116*4096+3696,
      ((s+0x11209e47c+12)/4096+2+4*6010)*4096+2952) = _
    exact congrArg some (Prod.ext (by dsimp;omega) (by dsimp;omega))

#print axioms addresses
end Fastpq.Security.DeployBind
