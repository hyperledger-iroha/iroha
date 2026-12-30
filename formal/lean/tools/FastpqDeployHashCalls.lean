import FastpqDeployVerifyImage

/-! Direct calls in the pinned verifier, SHA update and padding prefixes,
and the compression loop. Count calls in code order, including the two
targets in the verifier whose displacements survive relocation. -/
namespace Fastpq.Security.DeployHash
open GuardControl (invokes)
open DeployReloc (entry updateEntry body update Fix relocate normalize)
open DeployMach (image)
set_option maxRecDepth 32000
set_option maxHeartbeats 2200000

def padEntry := 0x100259860
def compressEntry := 0x100259ad8
def table := 0x1136a1cf0
def zero := 0x107c1203c
def copy := 0x107c120ac

def padFixes : List Fix := [
  (23,0x940ab36c,0x95e6e1e0),(27,0x940ab3ef,0x95e6e1f8),
  (54,0x940ab3da,0x95e6e1df),(70,0x940ab33d,0x95e6e1b1),(89,0x940ab3b1,0x95e6e1ba)]
def compressFixes : List Fix := [(15,0xf00037a2,0x9009a242),(16,0x911c0042,0x9133c042)]
def pad := relocate ContextPad.text padFixes
def compress := relocate CompressCode.text compressFixes

def verifySites : List (Nat × Nat) := [
  (73,updateEntry),(77,updateEntry),(81,updateEntry),(111,padEntry),(119,compressEntry),
  (416,0x1002565c4),(420,0x100257c14),(423,0x1002565c4),(427,0x100257c14),
  (430,0x1002565c4),(434,0x100257c14),(437,0x1002565c4),(857,0x100258bd8),
  (861,0x1002571a8),(1327,0x1002571a8),(1331,0x100258bd8),(1334,0x1002571a8),
  (1337,0x1002565c4),(1341,0x100257c14)]
def updateSites : List (Nat × Nat) := [
  (27,copy),(45,compressEntry),(56,compressEntry),(64,copy),(72,compressEntry),(92,0x107c01068)]
def padSites : List (Nat × Nat) := [(23,zero),(27,copy),(54,0x107c120b4),(70,zero),(89,copy)]

def atSlide (slide : Nat) (sites : List (Nat × Nat)) :=
  sites.map fun t => (t.1,slide+t.2)

private theorem across (slide pc : Nat) (ws : List Nat) (sites : List (Nat × Nat))
    (safe : 2^28 ≤ pc) (direct : invokes pc ws = sites) :
    invokes (slide+pc) ws = atSlide slide sites := by
  rw [← direct,atSlide,invokes,invokes,List.map_map]
  apply List.map_congr_left
  intro i _
  simp only [Function.comp_apply,Nat.add_assoc]
  rw [GuardControl.shifted slide (pc+4*i) _ (by omega)]

theorem calls (slide : Nat) :
    invokes (slide+entry) body = atSlide slide verifySites ∧
    invokes (slide+updateEntry) update = atSlide slide updateSites ∧
    invokes (slide+padEntry) pad = atSlide slide padSites ∧
    invokes (slide+compressEntry) compress = [] := by
  refine ⟨across _ _ _ _ (by decide) (by decide +kernel),across _ _ _ _ (by decide) (by decide +kernel),
    across _ _ _ _ (by decide) (by decide +kernel),?_⟩
  exact across slide compressEntry compress [] (by decide) (by decide +kernel)

theorem restored : normalize pad padFixes = ContextPad.text ∧
    normalize compress compressFixes = CompressCode.text := ⟨rfl,rfl⟩

#print axioms calls
#print axioms restored
end Fastpq.Security.DeployHash
