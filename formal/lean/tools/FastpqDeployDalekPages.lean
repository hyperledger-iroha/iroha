import FastpqDeployDalekGraph

/-! Recover the six deployed ADRP pairs from the instruction and data
addresses, the destination registers and the consumer forms. All six
ADRP displacements are forward. The page is that of the instruction.
The two Q loads scale the displacement by sixteen. -/
namespace Fastpq.Security.DeployDalekPages
open DeployDalekGraph (Fn entry code literalSites)
open GuardControl (address)
set_option maxRecDepth 24000
set_option maxHeartbeats 450000

inductive Mode where
  | add | loadQ
  deriving DecidableEq, Repr

def Mode.scale : Mode → Nat | .add => 1 | .loadQ => 16
def Mode.opcode : Mode → Nat | .add => 0x91000000 | .loadQ => 0x3dc00000

structure Site where
  f : Fn
  i : Nat
  dst : Nat
  mode : Mode
  base : Nat
  out : Nat
  deriving DecidableEq, Repr

def pairs : List Site :=
  [⟨.decompress,22,DeployWords.dalekBiasEntry,.loadQ,11,2⟩,
   ⟨.smallOrder,116,DeployWords.dalekUnitEntry,.add,8,8⟩,
   ⟨.step1,127,DeployWords.dalekCurveEntry,.add,1,1⟩,
   ⟨.step1,133,DeployWords.oneEntry,.loadQ,9,0⟩,
   ⟨.step1,146,DeployWords.dalekIdentityEntry,.add,8,8⟩,
   ⟨.sqrtRatio,341,DeployDalekWords.sqrtM1Entry,.add,22,22⟩]

def Site.row (s : Site) := (s.f,s.i,s.mode.scale,s.dst)
def Site.pc (s : Site) := entry s.f + 4*s.i
def Site.words (s : Site) := ((code s.f)[s.i]!, (code s.f)[s.i+1]!)

theorem coverage : pairs.map Site.row = literalSites := rfl

def disp (pc dst : Nat) := dst/4096-pc/4096

/-- Only the two register and addressing forms in this image. The
scaled load must address the start of a whole 16-byte lane. -/
def encode (pc dst : Nat) (mode : Mode) (base out : Nat) : Option (Nat × Nat) :=
  let delta := disp pc dst
  let off := dst%4096
  if pc%4 = 0 ∧ pc/4096 ≤ dst/4096 ∧ delta < 2^20 ∧ base < 31 ∧ out < 32 ∧
      (mode = .add → out = base) ∧ off%mode.scale = 0 then
    some (0x90000000 + (delta%4)*2^29 + (delta/4)*32 + base,
      mode.opcode + off/mode.scale*1024 + base*32 + out)
  else none

def Fields (pc dst : Nat) (s : Site) : Prop :=
  let w := s.words.1
  let v := s.words.2
  w < 2^32 ∧ w/2^31 = 1 ∧ w/2^23%64 = 32 ∧ w%32 = s.base ∧
    w/2^29%4 = disp pc dst%4 ∧ w/32%2^19 = disp pc dst/4 ∧
    v/2^22 = s.mode.opcode/2^22 ∧ v%32 = s.out ∧ v/32%32 = s.base ∧
    v/1024%4096*s.mode.scale = dst%4096

instance (pc dst : Nat) (s : Site) : Decidable (Fields pc dst s) := by
  unfold Fields; infer_instance

def Linked (slide : Nat) (s : Site) : Prop :=
  let pc := slide+s.pc
  let dst := slide+s.dst
  s.i+1 < (code s.f).length ∧
    encode pc dst s.mode s.base s.out = some s.words ∧
    Fields pc dst s ∧ address slide (entry s.f) (code s.f) s.i s.mode.scale = dst

instance (slide : Nat) (s : Site) : Decidable (Linked slide s) := by
  unfold Linked; infer_instance

theorem pinned : pairs.all (fun s => decide (Linked 0 s)) = true := by decide +kernel

theorem shifted (slide pc dst : Nat) (aligned : slide%4096 = 0) :
    (slide+pc)%4 = pc%4 ∧ ((slide+pc)/4096 ≤ (slide+dst)/4096 ↔ pc/4096 ≤ dst/4096) ∧
    disp (slide+pc) (slide+dst) = disp pc dst ∧ (slide+dst)%4096 = dst%4096 := by
  unfold disp
  omega

theorem stable (slide pc dst : Nat) (aligned : slide%4096 = 0)
    (mode : Mode) (base out : Nat) :
    encode (slide+pc) (slide+dst) mode base out = encode pc dst mode base out := by
  obtain ⟨a,b,c,d⟩ := shifted slide pc dst aligned
  simp only [encode,a,b,c,d]

theorem reconstructed (slide : Nat) (aligned : slide%4096 = 0) (s : Site) (h : s ∈ pairs) :
    Linked slide s := by
  have bare : Linked 0 s := of_decide_eq_true (List.all_eq_true.mp pinned s h)
  simp only [Linked,Nat.zero_add] at bare
  obtain ⟨pos,raw,fields,_⟩ := bare
  have site : s.row ∈ literalSites := coverage ▸ List.mem_map_of_mem h
  refine ⟨pos,?_,?_,DeployDalekGraph.relocated aligned _ _ _ _ site⟩
  · rw [stable slide _ _ aligned,raw]
  · obtain ⟨_,_,c,d⟩ := shifted slide s.pc s.dst aligned
    simp only [Fields,c,d]
    exact fields

theorem complete (slide : Nat) (aligned : slide%4096 = 0) {f : Fn} {i k dst : Nat}
    (site : (f,i,k,dst) ∈ literalSites) :
    ∃ s ∈ pairs, s.row = (f,i,k,dst) ∧ Linked slide s := by
  rw [← coverage,List.mem_map] at site
  obtain ⟨s,h,eq⟩ := site
  exact ⟨s,h,eq,reconstructed slide aligned s h⟩

#print axioms coverage
#print axioms pinned
#print axioms stable
#print axioms reconstructed
#print axioms complete

end Fastpq.Security.DeployDalekPages
