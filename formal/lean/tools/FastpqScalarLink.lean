import FastpqIteratorMapping
import FastpqScalarWords

/-! AArch64 scalar gate in Graviola 0.4.5 VerifyingKey::verify in
the release-mode iroha_crypto tests. The linker chooses the function
and constant locations. Recompute both relocations and fetch the resulting
text and ORDER bytes at any admissible slide.
TODO: derive placement, symbol selection and OS mappings for the node. -/
namespace Fastpq.Security.ScalarLink
open IteratorMapping (Completion Process segment readR readX fetch combine)
set_option maxRecDepth 16384
set_option maxHeartbeats 2300000

def source := 0x5940

def entry := 0x100e941fc

def target := 0x1015905d0

def object : List Nat := [
  0xa9bb67fa,0xa9015ff8,0xa90257f6,0xa9034ff4,0xa9047bfd,0x910103fd,
  0xd10c43ff,0xaa0303f5,0xaa0203f6,0xaa0103f3,0xaa0003f4,0xad410420,
  0xad0307e0,0x90000003,0x91000063,0x910183e1,0x52800080,0x52800082,
  0xaa1f03e4,0xeb020000,0x54000203,0xb40000e2,0xf8647825,0xf8647866,
  0xfa0600bf,0x91000484,0xd1000442,0xb5ffff62,0xb40000c0,0xf8647825,
  0xfa1f00bf,0x91000484,0xd1000400,0xb5ffff80,0x9a9f27e0,0x14000010,
  0xab020000,0xb4000100,0xcb000042,0xf8647825,0xf8647866,0xfa0600bf,
  0x91000484,0xd1000400,0xb5ffff60,0xf8647865,0xfa0503ff,0x91000484,
  0xd1000442,0xb5ffff82,0x9a9f27e0,0xb402d060]

def linked : List Nat := [
  0xa9bb67fa,0xa9015ff8,0xa90257f6,0xa9034ff4,0xa9047bfd,0x910103fd,
  0xd10c43ff,0xaa0303f5,0xaa0203f6,0xaa0103f3,0xaa0003f4,0xad410420,
  0xad0307e0,0x900037e3,0x91174063,0x910183e1,0x52800080,0x52800082,
  0xaa1f03e4,0xeb020000,0x54000203,0xb40000e2,0xf8647825,0xf8647866,
  0xfa0600bf,0x91000484,0xd1000442,0xb5ffff62,0xb40000c0,0xf8647825,
  0xfa1f00bf,0x91000484,0xd1000400,0xb5ffff80,0x9a9f27e0,0x14000010,
  0xab020000,0xb4000100,0xcb000042,0xf8647825,0xf8647866,0xfa0600bf,
  0x91000484,0xd1000400,0xb5ffff60,0xf8647865,0xfa0503ff,0x91000484,
  0xd1000442,0xb5ffff82,0x9a9f27e0,0xb402d060]

def records : List (Nat × Nat) := [(0x5978,0x4c000014),(0x5974,0x3d000014)]

def command : List Nat := [
  25,0,0,0,200,2,0,0,95,95,84,69,88,84,0,0,
  0,0,0,0,0,0,0,0,0,0,0,0,1,0,0,0,
  0,192,120,1,0,0,0,0,0,0,0,0,0,0,0,0,
  0,192,120,1,0,0,0,0,5,0,0,0,5,0,0,0,
  8,0,0,0,0,0,0,0]

def constantBytes : List Nat := [
  237,211,245,92,26,99,18,88,214,156,247,162,222,249,222,20,
  0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,16]


/-- Object nlist index 20 names the 32-byte little-endian ORDER. -/
def relocate (ws : List Nat) (row : Nat × Nat) : Option (List Nat) := do
  let off := row.1 - source
  guard (source ≤ row.1 ∧ off%4 = 0 ∧ row.2%2^24 = 20)
  let old ← ws[off/4]?
  if row.2/2^24 = 0x3d then
    let page := (entry+off)/4096
    let n := target/4096 - page
    guard (old = 0x90000003 ∧ page ≤ target/4096 ∧ n < 2^20)
    return ws.set (off/4) (old + n%4*2^29 + n/4*32)
  guard (row.2/2^24 = 0x4c ∧ old = 0x91000063)
  return ws.set (off/4) (old + target%4096*1024)

theorem relocated : records.foldlM relocate object = some linked := by rfl

def address (pc adrp add : Nat) :=
  let pages := adrp/2^29%4 + 4*(adrp/32%2^19)
  pc/4096*4096 + pages*4096 + add/1024%4096

def base := 0x100000000
def span := 0x178c000

def Valid (slide : Nat) := slide%16384 = 0 ∧ slide+base+span ≤ 2^64

theorem resolved {slide : Nat} (v : Valid slide) :
    address (slide+entry+52) 0x900037e3 0x91174063 = slide+target := by
  have h := v.1
  change (slide+entry+52)/4096*4096 + 1788*4096 + 1488 = slide+target
  unfold entry target
  omega

theorem layout : segment command = ⟨base,span,0,span,5,5,0⟩ := by rfl

def fixed (p : Nat) : UInt8 :=
  if entry ≤ p ∧ p < entry+208 then
    ((linked[(p-entry)/4]?).getD 0 / 256^((p-entry)%4)).toUInt8
  else (constantBytes[p-target]?.getD 0).toUInt8

def Captured (p : Nat) := (entry ≤ p ∧ p < entry+208) ∨ (target ≤ p ∧ p < target+32)
  deriving Decidable

def disk (rest : Completion) (i : Nat) :=
  if Captured (base+i) then fixed (base+i) else rest i

def load (rest : Completion) (prior : Process) (slide : Nat) : Process := fun p =>
  let seg := segment command
  let page := p/16384
  let start := (slide+seg.vm)/16384
  if start ≤ page ∧ page < start+seg.span/16384 then
    let i := (page-start)*16384+p%16384
    if i < seg.size then some ⟨disk rest (seg.off+i),seg.initProt,some (seg.off+i)⟩
    else some ⟨0,seg.initProt,none⟩
  else prior p

def Mapped (m : Process) (slide : Nat) :=
  ∀ p, Captured p → m (slide+p) = some ⟨fixed p,5,some (p-base)⟩

variable {slide : Nat} {m : Process}

theorem mapped (rest : Completion) (prior : Process) (v : Valid slide) :
    Mapped (load rest prior slide) slide := by
  intro p cap
  have aligned := v.1
  have bounds : base ≤ p ∧ p < base+span := by
    unfold Captured entry target at cap
    unfold base span
    omega
  have idx : ((slide+p)/16384-(slide+base)/16384)*16384+(slide+p)%16384 = p-base := by
    unfold base at *; omega
  have pages : (slide+base)/16384 ≤ (slide+p)/16384 ∧
      (slide+p)/16384 < (slide+base)/16384 + span/16384 := by
    unfold base span at *; omega
  have size : p-base < span := by omega
  simp only [load,layout,idx,pages,and_self,size,↓reduceIte,Nat.zero_add,disk,
    Nat.add_sub_of_le bounds.1,cap]

theorem preserved (h : Mapped m slide) {m' : Process}
    (writes : ∀ p c, m p = some c → IteratorMapping.writable c.perm = false → m' p = m p) :
    Mapped m' slide := by
  intro p hp
  rw [writes _ _ (h p hp) (by simp [IteratorMapping.writable]),h p hp]

private theorem scan {f : Nat → Option Nat} {g : Nat → Nat} (ids : List Nat)
    (same : ∀ i ∈ ids, f i = some (g i)) : ids.mapM f = some (ids.map g) := by
  induction ids with
  | nil => rfl
  | cons i ids ih =>
    rw [List.mapM_cons,same i (.head _),ih (fun j hj => same j (.tail _ hj))]
    rfl

private theorem byte (h : Mapped m slide) (p : Nat) (ok : Captured p) :
    readX m (slide+p) = some (fixed p).toNat ∧ readR m (slide+p) = some (fixed p).toNat := by
  rw [readX,readR,h p ok]
  simp [IteratorMapping.readable,IteratorMapping.executable]

def instruction (i : Nat) :=
  let p := entry + 4*i
  (fixed p).toNat + 256*((fixed (p+1)).toNat +
    256*((fixed (p+2)).toNat + 256*(fixed (p+3)).toNat))

theorem code (h : Mapped m slide) (v : Valid slide) :
    (List.range 52).mapM (fun i => fetch m (slide+entry+4*i)) = some linked := by
  have same : (List.range 52).map instruction = linked := by rfl
  rw [← same]
  apply scan
  intro i hi
  have idx := List.mem_range.mp hi
  have aligned : (slide+entry+4*i)%4 = 0 ∧ slide+entry+4*i+4 ≤ 2^64 := by
    unfold Valid base span at v
    unfold entry; omega
  simp only [fetch,aligned,and_self,↓reduceIte]
  simp only [Nat.add_assoc]
  have rd (j : Nat) (k : j < 4) := (byte h (entry+(4*i+j)) (Or.inl (by omega))).1
  rw [rd 1 (by decide),rd 2 (by decide),rd 3 (by decide),
    (byte h (entry+4*i) (Or.inl (by omega))).1]
  rfl

def readOrder (m : Process) (p : Nat) := (List.range 32).mapM fun i => readR m (p+i)

theorem data (h : Mapped m slide) :
    readOrder m (slide+target) = some constantBytes := by
  have same : (List.range 32).map (fun i => (fixed (target+i)).toNat) = constantBytes := rfl
  rw [readOrder,← same]
  apply scan
  intro i hi
  have idx := List.mem_range.mp hi
  rw [Nat.add_assoc]
  exact (byte h _ (Or.inr (by omega))).2

theorem modulus : ScalarWords.load 4 (constantBytes.map Nat.toUInt8) = ScalarWords.modulus := by rfl

end Fastpq.Security.ScalarLink
