import Fastpq.Security.ReportDrop

/-! Reconstruct the local destruction routines from the object and the
sparse relocation and symbol records in the q77 capture. The file reader
matches complete NUL-terminated labels, including Rust disambiguators.
The kernel checks both nlist records, the imported stub indices, every
raw branch word and the address written into each call instruction. -/

namespace Fastpq.Security.DropLink
open Link Link.TextLink
open Link.RelocationBytes (obj exe Records field nlist)
set_option maxRecDepth 16384
set_option maxHeartbeats 3800000

structure Region where
  start : Nat
  base : Nat
  raw : List Nat
  relocs : Records

structure Symbol where
  original : List Nat
  linkedIndex : Nat
  linked : List Nat
  indirect : Option (Nat × List Nat)

-- Captured by scripts/formal/fastpq_counter_image.py.
inductive Body where
  | at7ac6c | at7a8c0 | at73408 | at7a67c | at72e74 | at7b5b4 | at39a21c | at74cb8 | at320b8c | at7a83c | at7a7f0 | at39a130 | at74b3c | at7a9d0 | at320464 | at7a668 | at3201b8 | at7446c | at3640f8
  deriving DecidableEq, Repr

def region : Body → Region
  | .at7ac6c => ⟨531724,502892,[0xa9bf7bfd,0x910003fd,0x94000000,0xa8c17bfd,0xd65f03c0],[(6680520,[20, 29, 8, 0, 140, 55, 0, 45])]⟩
  | .at7a8c0 => ⟨530784,501952,[0xa9bf7bfd,0x910003fd,0x94000000,0xa8c17bfd,0xd65f03c0],[(6680896,[104, 25, 8, 0, 145, 59, 0, 45])]⟩
  | .at73408 => ⟨500904,472072,[0xd100c3ff,0xa9027bfd,0x910083fd,0xf90007e0,0x94000000,0x14000008,0xf94007e0,0x94000000,0x1400000b,0xf9000be0,0xaa0103e8,0xb9001be8,0x17fffffa,0xf94007e0,0x94000000,0xa9427bfd,0x9100c3ff,0xd65f03c0,0x94000000,0xf9400be0,0x94000000],[(6692280,[184, 164, 7, 0, 166, 106, 0, 45]),(6692272,[196, 164, 7, 0, 15, 56, 0, 45]),(6692264,[224, 164, 7, 0, 15, 56, 0, 45]),(6692256,[240, 164, 7, 0, 234, 113, 0, 45]),(6692248,[248, 164, 7, 0, 162, 117, 0, 45])]⟩
  | .at7a67c => ⟨530204,501372,[0xd100c3ff,0xa9027bfd,0x910083fd,0xf90007e0,0x94000000,0x14000009,0xf94007e8,0x9100a100,0x94000000,0x14000009,0xf9000be0,0xaa0103e8,0xb9001be8,0x17fffff9,0xf94007e8,0x9100a100,0x94000000,0x14000008,0xf94007e0,0x94000000,0x1400000b,0xf9000be0,0xaa0103e8,0xb9001be8,0x17fffffa,0xf94007e0,0x94000000,0xa9427bfd,0x9100c3ff,0xd65f03c0,0x94000000,0xf9400be0,0x94000000],[(6681064,[44, 23, 8, 0, 55, 95, 0, 45]),(6681056,[60, 23, 8, 0, 99, 59, 0, 45]),(6681048,[92, 23, 8, 0, 99, 59, 0, 45]),(6681040,[104, 23, 8, 0, 98, 59, 0, 45]),(6681032,[132, 23, 8, 0, 98, 59, 0, 45]),(6681024,[148, 23, 8, 0, 234, 113, 0, 45]),(6681016,[156, 23, 8, 0, 162, 117, 0, 45])]⟩
  | .at72e74 => ⟨499476,470644,[0xd100c3ff,0xa9027bfd,0x910083fd,0xf90007e0,0x94000000,0x14000008,0xf94007e0,0x94000000,0x1400000b,0xf9000be0,0xaa0103e8,0xb9001be8,0x17fffffa,0xf94007e0,0x94000000,0xa9427bfd,0x9100c3ff,0xd65f03c0,0x94000000,0xf9400be0,0x94000000],[(6692960,[36, 159, 7, 0, 149, 106, 0, 45]),(6692952,[48, 159, 7, 0, 252, 55, 0, 45]),(6692944,[76, 159, 7, 0, 252, 55, 0, 45]),(6692936,[92, 159, 7, 0, 234, 113, 0, 45]),(6692928,[100, 159, 7, 0, 162, 117, 0, 45])]⟩
  | .at7b5b4 => ⟨534100,505268,[0xa9bf7bfd,0x910003fd,0x94000000,0xa8c17bfd,0xd65f03c0],[(6679568,[92, 38, 8, 0, 106, 59, 0, 45])]⟩
  | .at39a21c => ⟨3805888,3777052,[0xd65f03c0],[]⟩
  | .at74cb8 => ⟨507224,478392,[0xa9bf7bfd,0x910003fd,0x94000000,0xa8c17bfd,0xd65f03c0],[(6689640,[96, 189, 7, 0, 3, 95, 0, 45])]⟩
  | .at320b8c => ⟨3308592,3279756,[0xa9bf7bfd,0x910003fd,0x9100c000,0x94000000,0xa8c17bfd,0xd65f03c0],[(5896640,[60, 124, 50, 0, 108, 114, 0, 45])]⟩
  | .at7a83c => ⟨530652,501820,[0xa9bf7bfd,0x910003fd,0x94000000,0xa8c17bfd,0xd65f03c0],[(6680928,[228, 24, 8, 0, 94, 59, 0, 45])]⟩
  | .at7a7f0 => ⟨530576,501744,[0xd10083ff,0xa9017bfd,0x910043fd,0xf90007e0,0xf9400009,0xd2f00008,0x8b080128,0xd2f0000a,0xeb0a0129,0x9a9f2508,0xf1000508,0x54000040,0x14000004,0xf94007e0,0x94000000,0x14000001,0xa9417bfd,0x910083ff,0xd65f03c0],[(6680936,[200, 24, 8, 0, 82, 59, 0, 45])]⟩
  | .at39a130 => ⟨3805652,3776816,[0xd65f03c0],[]⟩
  | .at74b3c => ⟨506844,478012,[0xa9bf7bfd,0x910003fd,0x94000000,0xa8c17bfd,0xd65f03c0],[(6689792,[228, 187, 7, 0, 240, 94, 0, 45])]⟩
  | .at7a9d0 => ⟨531056,502224,[0xa9bf7bfd,0x910003fd,0x94000000,0xa8c17bfd,0xd65f03c0],[(6680784,[120, 26, 8, 0, 39, 111, 0, 45])]⟩
  | .at320464 => ⟨3306760,3277924,[0xa9bf7bfd,0x910003fd,0x52800108,0xaa0803e1,0x52800408,0xaa0803e2,0x94000000,0xa8c17bfd,0xd65f03c0],[(5897048,[32, 117, 50, 0, 12, 113, 0, 45])]⟩
  | .at7a668 => ⟨530184,501352,[0xa9bf7bfd,0x910003fd,0x94000000,0xa8c17bfd,0xd65f03c0],[(6681072,[16, 23, 8, 0, 210, 55, 0, 45])]⟩
  | .at3201b8 => ⟨3306076,3277240,[0xa9bf7bfd,0x910003fd,0x52800108,0xaa0803e1,0x52800808,0xaa0803e2,0x94000000,0xa8c17bfd,0xd65f03c0],[(5897200,[116, 114, 50, 0, 12, 113, 0, 45])]⟩
  | .at7446c => ⟨505100,476268,[0xa9bf7bfd,0x910003fd,0x94000000,0xa8c17bfd,0xd65f03c0],[(6690288,[20, 181, 7, 0, 192, 100, 0, 45])]⟩
  | .at3640f8 => ⟨3584412,3555576,[0xd10083ff,0xa9017bfd,0x910043fd,0xf90007e0,0xf9400009,0x52800028,0xcb0803e8,0xf8680128,0xf1000508,0x54000040,0x14000006,0x52800040,0x94000000,0xf94007e0,0x94000000,0x14000002,0x14000001,0xa9417bfd,0x910083ff,0xd65f03c0],[(5811616,[204, 177, 54, 0, 137, 37, 0, 45]),(5811608,[212, 177, 54, 0, 127, 89, 0, 45])]⟩

def pair : Nat → Option Symbol
  | 9609 => some ⟨[218, 54, 8, 0, 14, 1, 0, 0, 144, 64, 47, 0, 0, 0, 0, 0],1967,[200, 100, 75, 0, 14, 1, 0, 0, 236, 207, 46, 0, 0, 0, 0, 0],none⟩
  | 14220 => some ⟨[138, 4, 36, 0, 15, 1, 0, 0, 20, 159, 7, 0, 0, 0, 0, 0],7199,[48, 137, 9, 0, 15, 1, 0, 0, 116, 46, 7, 0, 0, 0, 0, 0],none⟩
  | 14290 => some ⟨[78, 49, 34, 0, 15, 1, 0, 0, 12, 181, 7, 0, 0, 0, 0, 0],7269,[159, 182, 9, 0, 15, 1, 0, 0, 108, 68, 7, 0, 0, 0, 0, 0],none⟩
  | 14332 => some ⟨[250, 166, 30, 0, 15, 1, 0, 0, 220, 187, 7, 0, 0, 0, 0, 0],7311,[119, 213, 9, 0, 15, 1, 0, 0, 60, 75, 7, 0, 0, 0, 0, 0],none⟩
  | 14351 => some ⟨[4, 138, 31, 0, 15, 1, 0, 0, 88, 189, 7, 0, 0, 0, 0, 0],7330,[241, 225, 9, 0, 15, 1, 0, 0, 184, 76, 7, 0, 0, 0, 0, 0],none⟩
  | 15186 => some ⟨[106, 253, 11, 0, 15, 1, 0, 0, 92, 17, 8, 0, 0, 0, 0, 0],8165,[223, 197, 13, 0, 15, 1, 0, 0, 188, 160, 7, 0, 0, 0, 0, 0],none⟩
  | 15198 => some ⟨[247, 79, 58, 0, 15, 1, 0, 0, 8, 23, 8, 0, 0, 0, 0, 0],8177,[103, 203, 13, 0, 15, 1, 0, 0, 104, 166, 7, 0, 0, 0, 0, 0],none⟩
  | 15202 => some ⟨[230, 113, 58, 0, 15, 1, 0, 0, 144, 24, 8, 0, 0, 0, 0, 0],8181,[55, 205, 13, 0, 15, 1, 0, 0, 240, 167, 7, 0, 0, 0, 0, 0],none⟩
  | 15203 => some ⟨[136, 79, 58, 0, 15, 1, 0, 0, 220, 24, 8, 0, 0, 0, 0, 0],8182,[164, 205, 13, 0, 15, 1, 0, 0, 60, 168, 7, 0, 0, 0, 0, 0],none⟩
  | 15210 => some ⟨[79, 90, 58, 0, 15, 1, 0, 0, 112, 26, 8, 0, 0, 0, 0, 0],8189,[216, 208, 13, 0, 15, 1, 0, 0, 208, 169, 7, 0, 0, 0, 0, 0],none⟩
  | 15249 => some ⟨[240, 101, 58, 0, 15, 1, 0, 0, 84, 38, 8, 0, 0, 0, 0, 0],8228,[52, 228, 13, 0, 15, 1, 0, 0, 180, 181, 7, 0, 0, 0, 0, 0],none⟩
  | 22911 => some ⟨[126, 196, 53, 0, 15, 1, 0, 0, 124, 245, 33, 0, 0, 0, 0, 0],15890,[10, 21, 50, 0, 15, 1, 0, 0, 220, 132, 33, 0, 0, 0, 0, 0],none⟩
  | 24304 => some ⟨[117, 4, 47, 0, 15, 1, 0, 0, 92, 114, 50, 0, 0, 0, 0, 0],17283,[119, 180, 54, 0, 15, 1, 0, 0, 184, 1, 50, 0, 0, 0, 0, 0],none⟩
  | 24323 => some ⟨[245, 74, 48, 0, 15, 1, 0, 0, 8, 117, 50, 0, 0, 0, 0, 0],17302,[241, 193, 54, 0, 15, 1, 0, 0, 100, 4, 50, 0, 0, 0, 0, 0],none⟩
  | 24375 => some ⟨[59, 74, 14, 0, 15, 1, 0, 0, 48, 124, 50, 0, 0, 0, 0, 0],17354,[55, 231, 54, 0, 15, 1, 0, 0, 140, 11, 50, 0, 0, 0, 0, 0],none⟩
  | 25792 => some ⟨[68, 221, 53, 0, 15, 1, 0, 0, 156, 177, 54, 0, 0, 0, 0, 0],18771,[147, 225, 59, 0, 15, 1, 0, 0, 248, 64, 54, 0, 0, 0, 0, 0],none⟩
  | 27285 => some ⟨[182, 246, 55, 0, 15, 1, 0, 0, 212, 17, 58, 0, 0, 0, 0, 0],20264,[236, 137, 65, 0, 15, 1, 0, 0, 48, 161, 57, 0, 0, 0, 0, 0],none⟩
  | 27302 => some ⟨[82, 156, 56, 0, 15, 1, 0, 0, 192, 18, 58, 0, 0, 0, 0, 0],20281,[43, 149, 65, 0, 15, 1, 0, 0, 28, 162, 57, 0, 0, 0, 0, 0],none⟩
  | 28455 => some ⟨[236, 73, 0, 0, 1, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0],21434,[30, 225, 68, 0, 1, 0, 0, 254, 0, 0, 0, 0, 0, 0, 0, 0],some (8315464,[186, 83, 0, 0])⟩
  | 28940 => some ⟨[240, 109, 77, 0, 1, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0],21919,[19, 176, 69, 0, 1, 0, 0, 254, 0, 0, 0, 0, 0, 0, 0, 0],some (8317392,[159, 85, 0, 0])⟩
  | 29162 => some ⟨[68, 73, 14, 0, 1, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0],22141,[2, 3, 70, 0, 1, 0, 0, 254, 0, 0, 0, 0, 0, 0, 0, 0],some (8318276,[125, 86, 0, 0])⟩
  | 29292 => some ⟨[137, 196, 15, 0, 1, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0],22271,[25, 40, 70, 0, 1, 0, 0, 254, 0, 0, 0, 0, 0, 0, 0, 0],some (8318776,[255, 86, 0, 0])⟩
  | 30114 => some ⟨[146, 46, 16, 0, 1, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0],23093,[2, 251, 71, 0, 1, 0, 0, 1, 0, 0, 0, 0, 0, 0, 0, 0],some (8321592,[53, 90, 0, 0])⟩
  | _ => none

def target (i : Nat) : Option Nat := do
  let p ← pair i
  let j := p.linkedIndex
  let (_,old) ← nlist obj [(obj.sym+16*i,p.original)] i
  let (_,dest) ← nlist exe [(exe.sym+16*j,p.linked)] j
  match old,dest,p.indirect with
  | some _,some b,none => return b
  | none,none,some (off,bytes) =>
    let slot := (off-8314312)/4
    guard (slot < 1830 ∧ off = 8314312+4*slot ∧ bytes.length = 4 ∧
      bytes.all (· < 256) ∧ field bytes 0 = j)
    return 3902940+12*slot
  | _,_,_ => none

def resolve (b : Body) : Option Sites :=
  let d := region b
  d.relocs.mapM fun (off,bytes) => do
    let k := (off-obj.rel)/8
    guard (k < obj.nrel ∧ off = obj.rel+8*k ∧ bytes.length = 8 ∧ bytes.all (· < 256))
    let pc := field bytes 0
    let flags := field bytes 4
    guard (d.start ≤ pc ∧ pc % 4 = 0 ∧ pc+4 ≤ obj.textSize ∧
      pc+4 ≤ d.start+4*d.raw.length ∧ flags / 2^24 = 0x2d)
    let dest ← target (flags%2^24)
    return (pc-d.start,dest)

def sites (b : Body) := (resolve b).getD []
def source (b : Body) := (region b).raw.flatMap LoadedImage.little
def load (b : Body) := (resolve b).bind (link (region b).base (source b))

theorem records (b : Body) : resolve b = some (sites b) := by
  cases b <;> rfl

theorem valid_input (b : Body) : valid (region b).base (source b) (sites b) = true := by
  cases b <;> rfl

theorem emitted (b : Body) :
    emitWords (region b).base (sites b) 0 (region b).raw = ReportDrop.words (region b).base := by
  cases b <;> rfl

theorem relocated (b : Body) :
    load b = some ((ReportDrop.words (region b).base).flatMap LoadedImage.little) := by
  rw [load,records,Option.bind_some,(link_ok (valid_input b)).1,source,output_words,emitted]

theorem patch_target (b : Body) (shift : Int) (off dest : Nat) (mem : (off,dest) ∈ sites b) :
    let word := Link.encode ((region b).base + off) dest
    readWord (source b) off = some 0x94000000 ∧
      (load b).bind (fun bs => readWord bs off) = some word ∧
      landing ((((region b).base + off : Nat) : Int) + shift) word = dest + shift := by
  have h := patch_correct (valid_input b) mem shift
  rw [load,records,Option.bind_some,(link_ok (valid_input b)).1,Option.bind_some]
  exact ⟨h.1,h.2.1,h.2.2.2.2.2.2.2⟩

theorem unchanged (b : Body) (i : Nat)
    (unused : ∀ p ∈ sites b, i < p.1 ∨ p.1 + 4 ≤ i) :
    (load b).bind (·[i]?) = (source b)[i]? := by
  rw [load,records,Option.bind_some,(link_ok (valid_input b)).1,Option.bind_some]
  exact preserved _ _ _ _ unused

end Fastpq.Security.DropLink
