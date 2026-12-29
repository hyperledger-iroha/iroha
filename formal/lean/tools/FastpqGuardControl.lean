import FastpqGuardLink

/-! Resolve direct transfers and PC-relative literals in the validation
image. The tables give byte addresses for calls, word indices for local
branches, and the multiply by sixteen on vector literal loads. -/
namespace Fastpq.Security.GuardControl
open GuardText
open ScalarLink (Valid)
set_option maxRecDepth 24576
set_option maxHeartbeats 1800000

def decompress := 0x100f2e1d8
def smallOrder := 0x100f2e768

def target (pc w : Nat) :=
  let k := w%2^26
  if k < 2^25 then pc+4*k else pc+4*k-2^28

def calls (ws : List Nat) : List Nat :=
  ws.zipIdx.filterMap fun (w,i) => if w/2^26 == 37 then some i else none

def invokes (pc : Nat) (ws : List Nat) :=
  (calls ws).map fun i => (i,target (pc+4*i) ws[i]!)

def table : List (Nat × List Nat × List (Nat × Nat)) := [
  (validateEntry,validate,[
    (5,strictEntry),(31,decompress),(51,canonicalEntry),(54,smallOrder)]),
  (preimageEntry,preimage,[
    (39,squareNEntry),(72,productEntry),(77,productEntry),(81,productEntry),
    (122,productEntry),(126,squareNEntry),(130,productEntry),(138,pow58Entry),
    (142,squareNEntry),(146,productEntry),(149,toBytesEntry),(153,toBytesEntry)]),
  (strictEntry,strict,[
    (9,canonicalEntry),(18,fromBytesEntry),(27,squareNEntry),(64,productEntry),
    (89,toBytesEntry),(93,toBytesEntry),(105,toBytesEntry),(109,toBytesEntry),
    (155,productEntry),(158,rootEntry),(179,productEntry),(182,rootEntry),
    (239,squareNEntry),(244,productEntry),(293,productEntry),(359,preimageEntry)]),
  (canonicalEntry,canonical,[]),
  (rootEntry,root,[
    (12,pow58Entry),(16,productEntry),(24,squareNEntry),(27,toBytesEntry),
    (30,toBytesEntry),(76,toBytesEntry),(79,toBytesEntry),(101,productEntry)]),
  (fromBytesEntry,fromBytes,[]),
  (pow58Entry,pow58,[
    (15,squareNEntry),(23,squareNEntry),(27,productEntry),(31,productEntry),
    (35,squareNEntry),(39,productEntry),(48,squareNEntry),(52,productEntry),
    (60,squareNEntry),(64,productEntry),(72,squareNEntry),(76,productEntry),
    (80,squareNEntry),(84,productEntry),(92,squareNEntry),(96,productEntry),
    (104,squareNEntry),(108,productEntry),(112,squareNEntry),(116,productEntry),
    (120,squareNEntry),(124,productEntry)]),
  (squareNEntry,squareN,[]),
  (toBytesEntry,toBytes,[]),
  (productEntry,product,[])]

theorem direct :
    table.all (fun row => row.1 ≥ 2^28 && invokes row.1 row.2.1 == row.2.2) = true := by
  decide +kernel

theorem shifted (slide pc w : Nat) (safe : pc ≥ 2^28) :
    target (slide+pc) w = slide + target pc w := by
  simp only [target]
  split <;> omega

theorem destinations (slide pc : Nat) (ws : List Nat) (sites : List (Nat × Nat))
    (found : (pc,ws,sites) ∈ table) :
    invokes (slide+pc) ws = sites.map (fun t => (t.1,slide+t.2)) := by
  have ok := List.all_eq_true.mp direct _ found
  simp only [Bool.and_eq_true,decide_eq_true_eq,beq_iff_eq] at ok
  rw [← ok.2,invokes,invokes,List.map_map]
  apply List.map_congr_left
  intro i _
  simp only [Function.comp_apply,Nat.add_assoc]
  rw [shifted _ _ _ (by have := ok.1; omega)]

/-- Keep the condition and source register in the branch label. -/
def localJump (i w : Nat) : Option (Nat × Nat × Nat) :=
  let jump := fun bits shift =>
    let k := w/2^shift%2^bits
    let dst := if k < 2^(bits-1) then i+k else i+k-2^bits
    some (i,w-k*2^shift,dst)
  if w/2^26 = 5 then jump 26 0
  else if w/2^24 = 0x54 ∨ w/2^25%64 = 26 then jump 19 5
  else if w/2^25%64 = 27 then jump 14 5
  else none

def branches : List (List Nat × List (Nat × Nat × Nat)) := [
  (validate,[(6,0x36000000,9),(8,0x14000000,64),(26,0x54000000,59),
    (33,0xb4000008,61),(52,0x36000000,63),(58,0x14000000,64),
    (60,0x14000000,64),(62,0x14000000,64)]),
  (preimage,[]),
  (strict,[(10,0x34000000,362),(102,0x54000000,361),(118,0x54000000,361),
    (160,0xb4000008,361),(184,0x36000008,361),(360,0x14000000,362)]),
  (canonical,[(35,0x54000001,41),(38,0x36f80008,75),(39,0x54000001,63),
    (40,0x14000000,75),(41,0x37f80008,44),(43,0x14000000,75),
    (62,0x54000000,74),(73,0x14000000,75)]),
  (root,[(39,0x54000000,91),(88,0x54000000,97),(90,0x14000000,103),
    (96,0x14000000,102)]),
  (fromBytes,[]),
  (pow58,[]),
  (squareN,[(88,0x54000001,6)]),
  (toBytes,[]),
  (product,[])]

theorem localBranches :
    branches.all (fun row =>
      row.1.zipIdx.filterMap (fun (w,i) => localJump i w) == row.2) = true := by
  decide +kernel

def address (slide pc : Nat) (ws : List Nat) (i scale : Nat) :=
  let w := ws[i]!
  let page := (slide+pc+4*i)/4096
  let delta := w/2^29%4 + 4*(w/32%2^19)
  (page+delta)*4096 + (ws[i+1]!/1024%4096)*scale

def literals : List (Nat × List Nat × Nat × Nat × Nat) := [
  (validateEntry,validate,10,16,weightsEntry),
  (canonicalEntry,canonical,44,16,oneEntry),
  (strictEntry,strict,60,1,curveEntry),
  (strictEntry,strict,90,1,zeroEntry),
  (strictEntry,strict,106,1,zeroEntry),
  (strictEntry,strict,151,1,differenceEntry),
  (strictEntry,strict,166,16,negativeEntry),
  (strictEntry,strict,168,16,negativeEntry+16),
  (strictEntry,strict,240,1,coefficientEntry),
  (rootEntry,root,97,1,correctionEntry),
  (preimageEntry,preimage,73,1,slopeEntry),
  (preimageEntry,preimage,150,1,unitEntry)]

def validLiteral (pc : Nat) (ws : List Nat) (i k expected : Nat) : Bool :=
  let w := ws[i]!
  let v := ws[i+1]!
  w/2^31 == 1 && w/2^24%32 == 16 && w/2^23%2 == 0 && w%32 == v/32%32 &&
    ((k == 1 && v/2^22 == 0x244 && v%32 == w%32) ||
     (k == 16 && v/2^22 == 0xf7)) && address 0 pc ws i k == expected

theorem references : literals.all (fun (pc,ws,i,k,a) => validLiteral pc ws i k a) = true := by
  decide +kernel

theorem relocated {slide : Nat} (v : Valid slide) (pc : Nat) (ws : List Nat) (i k a : Nat)
    (site : (pc,ws,i,k,a) ∈ literals) : address slide pc ws i k = slide+a := by
  have h : validLiteral pc ws i k a = true := List.all_eq_true.mp references (pc,ws,i,k,a) site
  have exactAddr := beq_iff_eq.mp (Bool.and_eq_true _ _ |>.mp h).2
  rw [← exactAddr]
  have aligned := v.1
  simp only [address]
  omega

end Fastpq.Security.GuardControl
