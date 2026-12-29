import FastpqChallengeLink
import FastpqContextUpdate
import FastpqContextPad
import FastpqCompressCode

/-! Resolve the 15 arm64 Mach-O relocations in the three Graviola SHA-512
callees. Their object offsets are local to three different archive members.
Each linked body, the round table and the verifier caller are fetched
from the same process image. Imported functions end at their stubs. -/

namespace Fastpq.Security.ContextLink
open IteratorMapping (Completion Process readX readR fetch)
open ScalarLink (Valid base span)
set_option maxRecDepth 32768
set_option maxHeartbeats 6000000

def updateSource := 0x978

def updateObject : List Nat := [
  0xd10303ff,0xa9085ff8,0xa90957f6,0xa90a4ff4,0xa90b7bfd,0x9102c3fd,
  0xaa0203f4,0xaa0003f3,0xf9406000,0x92401848,0xaa080008,0xb4000748,
  0x91010277,0xb40008c0,0x52801008,0xcb000108,0xeb14011f,0x9a943116,
  0x8b0002c8,0xeb00011f,0x54000883,0xf102051f,0x54000842,0xcb160294,
  0x8b160035,0x8b0002e0,0xaa1603e2,0x94000000,0xf9406268,0x8b160108,
  0xf9006268,0xf102011f,0x54000241,0xf900627f,0xad4206e0,0xad0207e0,
  0xad4306e0,0xad0307e0,0xad4006e0,0xad0007e0,0xad4106e0,0xad0107e0,
  0x910003e1,0xaa1303e0,0x52801002,0x94000000,0xf9406668,0xb1000508,
  0xda9f3108,0xf9006668,0x92401a96,0xf279de97,0x54000120,0xaa1303e0,
  0xaa1503e1,0xaa1703e2,0x94000000,0xf9406668,0xab541d08,0xda9f3108,
  0xf9006668,0x91010260,0x8b1702a1,0xaa1603e2,0x94000000,0xf9406268,
  0x8b160108,0xf9006268,0x14000009,0xb4000114,0xaa1303e0,0xaa1403e2,
  0x94000000,0xf9406668,0xab541d08,0xda9f3108,0xf9006668,0xa94b7bfd,
  0xa94a4ff4,0xa94957f6,0xa9485ff8,0x910303ff,0xd65f03c0,0xaa0103f5,
  0x92401a96,0xf279de97,0x54fffbe1,0x17ffffe6,0x90000003,0x91000063,
  0xaa0803e1,0x52801002,0x94000000]

def updateRecords : List (Nat × Nat) := [
  (0xae8,0x2d000043),(0xadc,0x4c000048),(0xad8,0x3d000048),
  (0xa98,0x2d000045),(0xa78,0x2d00004a),(0xa58,0x2d000045),
  (0xa2c,0x2d000045),(0x9e4,0x2d00004a)]

def padSource := 0x3c38

def padObject : List Nat := [
  0xd10743ff,0xa9186ffc,0xa9195ff8,0xa91a57f6,0xa91b4ff4,0xa91c7bfd,
  0x910703fd,0xaa0203f5,0xaa0103f6,0xaa0003f4,0xaa0803f3,0xf9404000,
  0x52801008,0xcb000108,0xeb020117,0x54000389,0xf102041f,0x54001022,
  0x8b000298,0x52801008,0xaa1803e0,0x38001408,0xd10006e1,0x94000000,
  0x8b170300,0xaa1603e1,0xaa1503e2,0x94000000,0xad420680,0x3c841260,
  0x3c851261,0xad430680,0x3c861260,0x3c871261,0xad400680,0x3c801260,
  0x3c811261,0xad410680,0x3c821260,0xf900429f,0x3c831261,0x3900027f,
  0x1400005a,0xb4000c80,0xf102001f,0x1a9f07f7,0x9a800401,0xeb00003f,
  0x54000b63,0xf102043f,0x54000b22,0x8b000280,0x52801001,0xaa1703e2,
  0x94000000,0xf9404288,0xab170100,0xf9004280,0x54000aa0,0x52801008,
  0xcb000109,0xf102013f,0x9a883137,0x8b0002e1,0xeb00003f,0x54000943,
  0xf102043f,0x54000902,0x8b000280,0xaa1703e1,0x94000000,0xf9404288,
  0x8b170108,0xf9004288,0xf102011f,0x54000881,0xf900429f,0x6f00e400,
  0xad0303e0,0xad0203e0,0xad0103e0,0xad0003e0,0xf10206bf,0x540008a2,
  0x910003e8,0xcb150108,0x91020100,0xaa1603e1,0xaa1503e2,0x94000000,
  0xad4207e0,0xad0a07e0,0xad4307e0,0xad0b07e0,0xad4007e0,0xad0807e0,
  0xad4107e0,0xad0907e0,0xad400680,0xad410e82,0xad050fe2,0xad0407e0,
  0xad420680,0xad430e82,0xad070fe2,0xad0607e0,0xad4407e0,0xad450fe2,
  0x3c831263,0x3c821262,0x3c811261,0x3c801260,0xad4607e0,0xad470fe2,
  0x3c871263,0x3c861262,0x3c851261,0x3c841260,0xad4807e0,0xad490fe2,
  0x3c8b1263,0x3c8a1262,0x3c891261,0x3c881260,0xad4a07e0,0xad4b0fe2,
  0x3c8f1263,0x3c8e1262,0x3c8d1261,0x3c8c1260,0x52800028,0x39000268,
  0xa95c7bfd,0xa95b4ff4,0xa95a57f6,0xa9595ff8,0xa9586ffc,0x910743ff,
  0xd65f03c0]

def padRecords : List (Nat × Nat) := [
  (0x3d9c,0x2d000065),(0x3d50,0x2d000064),(0x3d10,0x2d000066),
  (0x3ca4,0x2d000065),(0x3c94,0x2d000064)]

def compressSource := 0x978

def compressObject : List Nat := [
  0xf279dc48,0x54000e60,0xd10383ff,0xa9086ffc,0xa90967fa,0xa90a5ff8,
  0xa90b57f6,0xa90c4ff4,0xa90d7bfd,0x8b08002a,0xa9402408,0xa941300b,
  0xa942380d,0x6f00e400,0x910003f1,0x90000002,0x91000042,0xa9433c10,
  0x1400000c,0x91020021,0x8b080348,0x8b090289,0x8b0b006b,0x8b0c02ac,
  0x8b0d032d,0x8b0e00ce,0x8b100090,0x8b0f00ef,0xeb0a003f,0x54000980,
  0xd2800005,0xad0303e0,0xad0203e0,0xaa0903f8,0xaa0b03e3,0xaa0c03f3,
  0xad0103e0,0xaa0e03fb,0xaa1003e4,0xaa0f03f7,0xaa0803fa,0xaa0d03f9,
  0xad0003e0,0x14000031,0x110038b8,0x92400f18,0xf8787a38,0x93d84f19,
  0x92400eda,0x110024bb,0x92400f7b,0xf87b7a3b,0xf87a7a3a,0x93da075c,
  0x92400cbe,0xcad8f739,0xca581b38,0xcada2399,0xf87e7a3c,0xca5a1f39,
  0x8b1c037a,0x8b1a0318,0x8b190318,0xf83e7a38,0x93c638d9,0xcac64b39,
  0xcac6a739,0x8a0400da,0x8a2600fb,0xaa1b035a,0xf8657845,0x8b170357,
  0x8b1902f7,0x8b0502e5,0x8b1800a5,0x93d47297,0xcad48af7,0xcad49ef7,
  0xca0302b8,0x8a180298,0x8a0302b9,0xca190318,0x8b1300b9,0x8b1802f3,
  0x8b05027a,0xaa1403f8,0xaa1503f3,0xaa0603fb,0xaa0703f7,0xaa1603e5,
  0xf10142df,0x54fff700,0xaa1903e6,0xaa1a03f4,0xaa0403e7,0xaa1b03e4,
  0xaa0303f5,0xaa1803e3,0x910004b6,0xf1003cbf,0x54fff908,0xf8657838,
  0xdac00f18,0xf8257a38,0x17ffffd8,0xa901300b,0xa902380d,0xa9033c10,
  0xa9002408,0xa94d7bfd,0xa94c4ff4,0xa94b57f6,0xa94a5ff8,0xa94967fa,
  0xa9486ffc,0x910383ff,0xd65f03c0]

def compressRecords : List (Nat × Nat) := [
  (0x9b8,0x4c000017),(0x9b4,0x3d000017)]

/-- Nlist indices are local to each archive member. The two data symbols
in these maps are a Rust bounds-check location and the round constants. -/
def updateSymbol : Nat → Option Nat
  | 67 => some 0x101146738
  | 69 => some CompressCode.entry
  | 72 => some 0x1018997d8
  | 74 => some ContextUpdate.copyEntry
  | _ => none

def padSymbol : Nat → Option Nat
  | 100 => some 0x101146b00
  | 101 => some ContextUpdate.copyEntry
  | 102 => some 0x101146d34
  | _ => none

def compressSymbol : Nat → Option Nat
  | 23 => some CompressCode.table
  | _ => none

def relocate (src pc : Nat) (symbol : Nat → Option Nat) (ws : List Nat)
    (row : Nat × Nat) : Option (List Nat) := do
  let pos := row.1-src
  guard (src ≤ row.1 ∧ pos%4 = 0)
  let old ← ws[pos/4]?
  let dst ← symbol (row.2%2^24)
  let kind := row.2/2^24
  if kind = 0x2d then
    guard (old = 0x94000000 ∧ dst%4 = 0 ∧ pc+pos ≤ dst ∧ dst < pc+pos+2^27)
    return ws.set (pos/4) (old + (dst-(pc+pos))/4)
  if kind = 0x3d then
    let n := dst/4096-(pc+pos)/4096
    guard ((old = 0x90000002 ∨ old = 0x90000003) ∧ (pc+pos)/4096 ≤ dst/4096 ∧ n < 2^20)
    return ws.set (pos/4) (old+n%4*2^29+n/4*32)
  guard (kind = 0x4c ∧ (old = 0x91000042 ∨ old = 0x91000063))
  return ws.set (pos/4) (old+dst%4096*1024)

def Relocated : Prop :=
  updateRecords.foldlM (relocate updateSource ChallengeLink.update updateSymbol)
    updateObject = some ContextUpdate.text ∧
  padRecords.foldlM (relocate padSource ChallengeLink.pad padSymbol)
    padObject = some ContextPad.text ∧
  compressRecords.foldlM (relocate compressSource ChallengeLink.compressor compressSymbol)
    compressObject = some CompressCode.text

theorem relocated : Relocated := ⟨rfl,rfl,rfl⟩

theorem entries : ContextUpdate.entry = ChallengeLink.update ∧
    ContextPad.entry = ChallengeLink.pad ∧ CompressCode.entry = ChallengeLink.compressor ∧
    updateRecords.length + padRecords.length + compressRecords.length = 15 := by decide

/-- BL uses a signed word offset from the instruction, independent of slide.
Keep the index to distinguish calls to the same imported routine. -/
def calls (slide pc : Nat) (text : List Nat) :=
  (List.range text.length).filterMap fun i =>
    let w := text[i]?.getD 0
    if w/2^26 = 0x25 then
      some (i,slide+(pc+4*i+w%2^26*4-w/2^25%2*2^28))
    else none

theorem destinations (slide : Nat) :
    calls slide ContextUpdate.entry ContextUpdate.text =
      [(27,slide+ContextUpdate.copyEntry),(45,slide+CompressCode.entry),
       (56,slide+CompressCode.entry),(64,slide+ContextUpdate.copyEntry),
       (72,slide+CompressCode.entry),(92,slide+0x101146738)] ∧
    calls slide ContextPad.entry ContextPad.text =
      [(23,slide+0x101146b00),(27,slide+ContextUpdate.copyEntry),(54,slide+0x101146d34),
       (70,slide+0x101146b00),(89,slide+ContextUpdate.copyEntry)] ∧
    calls slide CompressCode.entry CompressCode.text = [] := ⟨rfl,rfl,rfl⟩

/-- Decode the two forward ADRP and unshifted ADD pairs patched above. -/
def pageAdd (slide pc i : Nat) (text : List Nat) :=
  let adrp := text[i]?.getD 0
  let add := text[i+1]?.getD 0
  let pages := adrp/2^29%4 + 4*(adrp/32%2^19)
  (slide+pc+4*i)/4096*4096 + pages*4096 + add/1024%4096

theorem literals {slide : Nat} (v : Valid slide) :
    pageAdd slide ContextUpdate.entry 88 ContextUpdate.text = slide+0x1018997d8 ∧
    pageAdd slide CompressCode.entry 15 CompressCode.text = slide+CompressCode.table := by
  change (slide+ContextUpdate.entry+352)/4096*4096+2571*4096+2008 = _ ∧
    (slide+CompressCode.entry+60)/4096*4096+1783*4096+1792 = _
  have aligned := v.1
  unfold ContextUpdate.entry CompressCode.entry CompressCode.table
  omega

def Captured (p : Nat) :=
  (ContextUpdate.entry ≤ p ∧ p < ContextUpdate.entry+372) ∨
  (ContextPad.entry ≤ p ∧ p < ContextPad.entry+556) ∨
  (CompressCode.entry ≤ p ∧ p < CompressCode.entry+468) ∨
  (CompressCode.table ≤ p ∧ p < CompressCode.table+640)
  deriving Decidable

theorem disjoint {p : Nat} (ok : Captured p) :
    ¬ ScalarLink.Captured p ∧ ¬ WideLink.Captured p ∧
    ¬ AffineLink.Captured p ∧ ¬ ChallengeLink.Captured p := by
  unfold Captured ContextUpdate.entry ContextPad.entry CompressCode.entry CompressCode.table at ok
  unfold ScalarLink.Captured WideLink.Captured AffineLink.Captured AffineLink.saveEntry
    ChallengeLink.Captured ScalarLink.entry ScalarLink.target WideLink.entry AffineLink.entry
    ChallengeLink.entry ChallengeLink.iv
  omega

def tableByte (off : Nat) : UInt8 :=
  ((CompressCode.constants[off/8]?).getD 0 / 256^(off%8)).toUInt8

def fixed (p : Nat) : UInt8 :=
  if p < ContextPad.entry then AffineLink.extract ContextUpdate.text (p-ContextUpdate.entry)
  else if p < CompressCode.entry then AffineLink.extract ContextPad.text (p-ContextPad.entry)
  else if p < CompressCode.table then AffineLink.extract CompressCode.text (p-CompressCode.entry)
  else tableByte (p-CompressCode.table)

def install (rest : Completion) : Completion := fun i =>
  if Captured (base+i) then fixed (base+i) else rest i

def load (rest : Completion) (prior : Process) (slide : Nat) : Process :=
  ChallengeLink.load (install rest) prior slide

def Mapped (m : Process) (slide : Nat) : Prop :=
  ChallengeLink.Mapped m slide ∧
    ∀ p, Captured p → m (slide+p) = some ⟨fixed p,5,some (p-base)⟩

variable {slide : Nat} {m : Process}

theorem challenge (h : Mapped m slide) : ChallengeLink.Mapped m slide := h.1

theorem mapped (rest : Completion) (prior : Process) (v : Valid slide) :
    Mapped (load rest prior slide) slide := by
  refine ⟨ChallengeLink.mapped _ _ v,fun p cap => ?_⟩
  have aligned := v.1
  have bounds : base ≤ p ∧ p < base+span := by
    unfold Captured ContextUpdate.entry ContextPad.entry CompressCode.entry CompressCode.table at cap
    unfold base span
    omega
  have idx : ((slide+p)/16384-(slide+base)/16384)*16384+(slide+p)%16384 = p-base := by
    unfold base at *; omega
  have pages : (slide+base)/16384 ≤ (slide+p)/16384 ∧
      (slide+p)/16384 < (slide+base)/16384 + span/16384 := by
    unfold base span at *; omega
  have size : p-base < span := by omega
  obtain ⟨hs,hw,ha,hc⟩ := disjoint cap
  simp only [load,ChallengeLink.load,AffineLink.load,WideLink.load,ScalarLink.load,ScalarLink.layout,
    idx,pages,and_self,size,↓reduceIte,Nat.zero_add,ScalarLink.disk,WideLink.install,AffineLink.install,
    ChallengeLink.install,install,Nat.add_sub_of_le bounds.1,hs,hw,ha,hc,cap]

theorem preserved (h : Mapped m slide) {m' : Process}
    (writes : ∀ p c, m p = some c → IteratorMapping.writable c.perm = false → m' p = m p) :
    Mapped m' slide := by
  refine ⟨ChallengeLink.preserved h.1 writes,fun p hp => ?_⟩
  rw [writes _ _ (h.2 p hp) (by simp [IteratorMapping.writable]),h.2 p hp]

theorem byte (h : Mapped m slide) (p : Nat) (ok : Captured p) :
    readX m (slide+p) = some (fixed p).toNat ∧ readR m (slide+p) = some (fixed p).toNat := by
  rw [readX,readR,h.2 p ok]
  simp [IteratorMapping.readable,IteratorMapping.executable]

def words (m : Process) (pc n : Nat) :=
  (List.range n).mapM (fun i => fetch m (pc+4*i))

def instruction (pc i : Nat) :=
  let p := pc + 4*i
  (fixed p).toNat + 256*((fixed (p+1)).toNat +
    256*((fixed (p+2)).toNat + 256*(fixed (p+3)).toNat))

private theorem scan {f : Nat → Option Nat} {g : Nat → Nat} (ids : List Nat)
    (same : ∀ i ∈ ids, f i = some (g i)) : ids.mapM f = some (ids.map g) := by
  induction ids with
  | nil => rfl
  | cons i ids ih =>
    rw [List.mapM_cons,same i (.head _),ih (fun j hj => same j (.tail _ hj))]
    rfl

private theorem slice (h : Mapped m slide) (v : Valid slide) (pc n : Nat)
    (start : pc%4 = 0) (stop : pc+4*n ≤ base+span)
    (inside : ∀ p, pc ≤ p → p < pc+4*n → Captured p) :
    words m (slide+pc) n = some ((List.range n).map (instruction pc)) := by
  apply scan
  intro i hi
  have idx := List.mem_range.mp hi
  have aligned : (slide+pc+4*i)%4 = 0 ∧ slide+pc+4*i+4 ≤ 2^64 := by
    unfold ScalarLink.Valid at v; omega
  simp only [fetch,aligned,and_self,↓reduceIte]
  simp only [Nat.add_assoc]
  have rd (j : Nat) (k : j < 4) := (byte h (pc+(4*i+j)) (inside _ (by omega) (by omega))).1
  rw [rd 1 (by decide),rd 2 (by decide),rd 3 (by decide),
    (byte h (pc+4*i) (inside _ (by omega) (by omega))).1]
  rfl

theorem update_code (h : Mapped m slide) (v : Valid slide) :
    words m (slide+ChallengeLink.update) 93 = some ContextUpdate.text := by
  rw [slice h v ChallengeLink.update 93 (by decide) (by decide) (fun _ l u => .inl ⟨l,u⟩)]
  rfl

theorem pad_code (h : Mapped m slide) (v : Valid slide) :
    words m (slide+ChallengeLink.pad) 139 = some ContextPad.text := by
  rw [slice h v ChallengeLink.pad 139 (by decide) (by decide) (fun _ l u => .inr (.inl ⟨l,u⟩))]
  rfl

theorem compress_code (h : Mapped m slide) (v : Valid slide) :
    words m (slide+ChallengeLink.compressor) 117 = some CompressCode.text := by
  rw [slice h v ChallengeLink.compressor 117 (by decide) (by decide) (fun _ l u => .inr (.inr (.inl ⟨l,u⟩)))]
  rfl

def read64 (m : Process) (pc : Nat) : Option Nat := do
  let bs ← (List.range 8).mapM fun i => readR m (pc+i)
  return DecoderRefinement.little (bs.map Nat.toUInt8)

def readTable (m : Process) (pc : Nat) :=
  (List.range 80).mapM fun i => read64 m (pc+8*i)

def constant (i : Nat) :=
  DecoderRefinement.little ((List.range 8).map fun j => fixed (CompressCode.table+8*i+j))

theorem table (h : Mapped m slide) :
    readTable m (slide+CompressCode.table) = some CompressCode.constants := by
  have same : (List.range 80).map constant = CompressCode.constants := by rfl
  rw [readTable,← same]
  apply scan
  intro i hi
  have idx := List.mem_range.mp hi
  have bs : (List.range 8).mapM (fun j => readR m (slide+CompressCode.table+8*i+j)) =
      some ((List.range 8).map (fun j => (fixed (CompressCode.table+8*i+j)).toNat)) := by
    apply scan
    intro j hj
    have small := List.mem_range.mp hj
    rw [Nat.add_assoc slide, Nat.add_assoc slide]
    exact (byte h _ (.inr (.inr (.inr (by omega))))).2
  rw [read64,bs]
  simp [constant,List.map_map,Function.comp_def]

structure Loaded (m : Process) (slide : Nat) : Prop where
  caller : words m (slide+ScalarLink.entry) 245 =
    some (ScalarLink.linked ++ AffineLink.saved ++ ChallengeLink.text ++ WideLink.text ++ AffineLink.text)
  update : words m (slide+ChallengeLink.update) 93 = some ContextUpdate.text
  pad : words m (slide+ChallengeLink.pad) 139 = some ContextPad.text
  compressor : words m (slide+ChallengeLink.compressor) 117 = some CompressCode.text
  table : readTable m (slide+CompressCode.table) = some CompressCode.constants

theorem loaded (h : Mapped m slide) (v : Valid slide) : Loaded m slide :=
  ⟨ChallengeLink.together h.1 v,update_code h v,pad_code h v,compress_code h v,table h⟩

end Fastpq.Security.ContextLink
