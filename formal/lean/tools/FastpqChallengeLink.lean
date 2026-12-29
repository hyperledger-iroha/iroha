import FastpqAffineLink

/-! Graviola 0.4.5 VerifyingKey::verify on arm64. The 66 words between
the S copy and the scalar reduction form the SHA-512 call sequence.
Four pairs of page and vector-load relocations name the initial state.
Five branch relocations name the three routines. Their entry addresses
and the linker's placement come from the release-profile test executable. -/

namespace Fastpq.Security.ChallengeLink
open IteratorMapping (Completion Process readX readR fetch)
open ScalarLink (Valid base span)
set_option maxRecDepth 16384
set_option maxHeartbeats 3000000

def source := 0x5a18

def entry := 0x100e942d4

def iv := 0x101590590

def update := 0x100e8e26c

def pad := 0x100e99cf4

def compressor := 0x100e99f6c

def object : List Nat := [
  0x6f00e400,0xad0803e0,0xad0703e0,0xad0603e0,0xad0503e0,0x90000008,
  0x3dc00100,0x90000008,0x3dc00101,0xad0307e0,0x90000008,0x3dc00100,
  0x90000008,0x3dc00101,0xad0407e0,0xa9127fff,0x910183e0,0xaa1303e1,
  0x52800402,0x94000000,0x910183e0,0x91010281,0x52800402,0x94000000,
  0x910183e0,0xaa1603e1,0xaa1503e2,0x94000000,0x3dc04be2,0xad4707e0,
  0xad0d87e0,0xad4807e0,0x3d8077e0,0xad0f0be1,0xad4507e0,0xad0b87e0,
  0xad4607e0,0xad0c87e0,0xad4307e0,0xad0987e0,0xad4407e0,0x9104c3e9,
  0xa95f23ea,0xd376fd0b,0xd37dfd4c,0xd37df14a,0xad0a87e0,0xab082948,
  0x9a0b018a,0xdac00d4a,0xdac00d08,0xa90223ea,0x910803f5,0x910803e8,
  0x91010120,0x910083e1,0x52800202,0x94000000,0x394803e8,0x7100011f,
  0x52801008,0x52802009,0x9a881122,0x9104c3e0,0x910006a1,0x94000000]

def text : List Nat := [
  0x6f00e400,0xad0803e0,0xad0703e0,0xad0603e0,0xad0503e0,0x900037e8,
  0x3dc16500,0x900037e8,0x3dc16901,0xad0307e0,0x900037e8,0x3dc16d00,
  0x900037e8,0x3dc17101,0xad0407e0,0xa9127fff,0x910183e0,0xaa1303e1,
  0x52800402,0x97ffe7d3,0x910183e0,0x91010281,0x52800402,0x97ffe7cf,
  0x910183e0,0xaa1603e1,0xaa1503e2,0x97ffe7cb,0x3dc04be2,0xad4707e0,
  0xad0d87e0,0xad4807e0,0x3d8077e0,0xad0f0be1,0xad4507e0,0xad0b87e0,
  0xad4607e0,0xad0c87e0,0xad4307e0,0xad0987e0,0xad4407e0,0x9104c3e9,
  0xa95f23ea,0xd376fd0b,0xd37dfd4c,0xd37df14a,0xad0a87e0,0xab082948,
  0x9a0b018a,0xdac00d4a,0xdac00d08,0xa90223ea,0x910803f5,0x910803e8,
  0x91010120,0x910083e1,0x52800202,0x9400164f,0x394803e8,0x7100011f,
  0x52801008,0x52802009,0x9a881122,0x9104c3e0,0x910006a1,0x940016e5]

def records : List (Nat × Nat) := [
  (0x5b1c,0x2d000050),(0x5afc,0x2d000048),(0x5a84,0x2d000049),
  (0x5a74,0x2d000049),(0x5a64,0x2d000049),(0x5a4c,0x4c000013),
  (0x5a48,0x3d000013),(0x5a44,0x4c000012),(0x5a40,0x3d000012),
  (0x5a38,0x4c000011),(0x5a34,0x3d000011),(0x5a30,0x4c000010),
  (0x5a2c,0x3d000010)]

def ivBytes : List Nat := [
  8,201,188,243,103,230,9,106,59,167,202,132,133,174,103,187,
  43,248,148,254,114,243,110,60,241,54,29,95,58,245,79,165,
  209,130,230,173,127,82,14,81,31,108,62,43,140,104,5,155,
  107,189,65,251,171,217,131,31,121,33,126,19,25,205,224,91]

theorem adjacent :
    source = AffineLink.saveSource + 4*AffineLink.saved.length ∧
    entry = AffineLink.saveEntry + 4*AffineLink.saved.length ∧
    source + 4*object.length = WideLink.source ∧ entry + 4*text.length = WideLink.entry ∧
    iv + ivBytes.length = ScalarLink.target := by decide

theorem iv_eq : ScalarWords.load 8 (ivBytes.map Nat.toUInt8) =
    let s := SignatureInput.Sha.iv
    [s.a,s.b,s.c,s.d,s.e,s.f,s.g,s.h] := by rfl

/-- The object labels lCPI9_0 through lCPI9_3 identify 16-byte literals.
The other symbols are external functions in the Graviola archive. -/
def resolve : Nat → Option Nat
  | 16 => some iv
  | 17 => some (iv+16)
  | 18 => some (iv+32)
  | 19 => some (iv+48)
  | 72 => some pad
  | 73 => some update
  | 80 => some compressor
  | _ => none

/-- Branch offsets are signed words. The literal loads encode offsets
in 16-byte units and their ADRP bases use 4 KiB pages. -/
def relocate (ws : List Nat) (row : Nat × Nat) : Option (List Nat) := do
  let pos := row.1 - source
  let kind := row.2/2^24
  guard (source ≤ row.1 ∧ pos%4 = 0)
  let old ← ws[pos/4]?
  let dst ← resolve (row.2%2^24)
  let pc := entry + pos
  if kind = 0x2d then
    guard (old = 0x94000000 ∧ dst%4 = 0 ∧ pc ≤ dst+2^27 ∧ dst < pc+2^27)
    return ws.set (pos/4) (old + ((dst+2^28-pc)/4)%2^26)
  if kind = 0x3d then
    let n := dst/4096-pc/4096
    guard (old = 0x90000008 ∧ pc/4096 ≤ dst/4096 ∧ n < 2^20)
    return ws.set (pos/4) (old + n%4*2^29 + n/4*32)
  guard (kind = 0x4c ∧ (old = 0x3dc00100 ∨ old = 0x3dc00101) ∧ dst%16 = 0)
  return ws.set (pos/4) (old + (dst%4096)/16*1024)

theorem relocated : records.foldlM relocate object = some text := by rfl

def destination (slide i : Nat) :=
  let word := text[i]?.getD 0
  slide + entry + 4*i + (word%2^26)*4 - word/2^25%2*2^28

theorem calls : (List.range 66).filter (fun i => text[i]?.getD 0 / 2^26 == 0x25) =
    [19,23,27,57,65] := by rfl

theorem destinations (slide : Nat) :
    [19,23,27,57,65].map (destination slide) =
      [slide+update,slide+update,slide+update,slide+pad,slide+compressor] := by
  change [slide+entry+76+268410700-268435456,slide+entry+92+268410684-268435456,
    slide+entry+108+268410668-268435456,slide+entry+228+22844,
    slide+entry+260+23444] = _
  unfold entry update pad compressor
  simp only [List.cons.injEq]
  exact ⟨by omega,by omega,by omega,trivial⟩

def literal (slide i : Nat) :=
  let adrp := text[i]?.getD 0
  let ldr := text[i+1]?.getD 0
  let pages := adrp/2^29%4 + 4*(adrp/32%2^19)
  (slide+entry+4*i)/4096*4096 + pages*4096 + (ldr/1024%4096)*16

theorem literals {slide : Nat} (v : Valid slide) :
    [5,7,10,12].map (literal slide) =
      [slide+iv,slide+iv+16,slide+iv+32,slide+iv+48] := by
  change [(slide+entry+20)/4096*4096+1788*4096+1424,
    (slide+entry+28)/4096*4096+1788*4096+1440,
    (slide+entry+40)/4096*4096+1788*4096+1456,
    (slide+entry+48)/4096*4096+1788*4096+1472] = _
  have aligned := v.1
  unfold entry iv
  simp only [List.cons.injEq]
  exact ⟨by omega,by omega,by omega,by omega,trivial⟩

def Captured (p : Nat) :=
  (entry ≤ p ∧ p < entry+264) ∨ (iv ≤ p ∧ p < iv+64)
  deriving Decidable

theorem disjoint {p : Nat} (ok : Captured p) :
    ¬ ScalarLink.Captured p ∧ ¬ WideLink.Captured p ∧ ¬ AffineLink.Captured p := by
  unfold Captured iv entry at ok
  unfold ScalarLink.Captured WideLink.Captured AffineLink.Captured AffineLink.saveEntry
    ScalarLink.entry ScalarLink.target WideLink.entry AffineLink.entry
  omega

def fixed (p : Nat) : UInt8 :=
  if p < iv then AffineLink.extract text (p-entry) else (ivBytes[p-iv]?.getD 0).toUInt8

def install (rest : Completion) : Completion := fun i =>
  if Captured (base+i) then fixed (base+i) else rest i

def load (rest : Completion) (prior : Process) (slide : Nat) : Process :=
  AffineLink.load (install rest) prior slide

def Mapped (m : Process) (slide : Nat) : Prop :=
  AffineLink.Mapped m slide ∧
    ∀ p, Captured p → m (slide+p) = some ⟨fixed p,5,some (p-base)⟩

variable {slide : Nat} {m : Process}

theorem affine (h : Mapped m slide) : AffineLink.Mapped m slide := h.1

theorem mapped (rest : Completion) (prior : Process) (v : Valid slide) :
    Mapped (load rest prior slide) slide := by
  refine ⟨AffineLink.mapped _ _ v,fun p cap => ?_⟩
  have aligned := v.1
  have bounds : base ≤ p ∧ p < base+span := by
    unfold Captured entry iv at cap
    unfold base span
    omega
  have idx : ((slide+p)/16384-(slide+base)/16384)*16384+(slide+p)%16384 = p-base := by
    unfold base at *; omega
  have pages : (slide+base)/16384 ≤ (slide+p)/16384 ∧
      (slide+p)/16384 < (slide+base)/16384 + span/16384 := by
    unfold base span at *; omega
  have size : p-base < span := by omega
  obtain ⟨hs,hw,ha⟩ := disjoint cap
  simp only [load,AffineLink.load,WideLink.load,ScalarLink.load,ScalarLink.layout,idx,pages,
    and_self,size,↓reduceIte,Nat.zero_add,ScalarLink.disk,WideLink.install,AffineLink.install,
    install,Nat.add_sub_of_le bounds.1,hs,hw,ha,cap]

theorem preserved (h : Mapped m slide) {m' : Process}
    (writes : ∀ p c, m p = some c → IteratorMapping.writable c.perm = false → m' p = m p) :
    Mapped m' slide := by
  refine ⟨AffineLink.preserved h.1 writes,fun p hp => ?_⟩
  rw [writes _ _ (h.2 p hp) (by simp [IteratorMapping.writable]),h.2 p hp]

theorem byte (h : Mapped m slide) (p : Nat) (ok : Captured p) :
    readX m (slide+p) = some (fixed p).toNat ∧ readR m (slide+p) = some (fixed p).toNat := by
  rw [readX,readR,h.2 p ok]
  simp [IteratorMapping.readable,IteratorMapping.executable]

private theorem scan {f : Nat → Option Nat} {g : Nat → Nat} (ids : List Nat)
    (same : ∀ i ∈ ids, f i = some (g i)) : ids.mapM f = some (ids.map g) := by
  induction ids with
  | nil => rfl
  | cons i ids ih =>
    rw [List.mapM_cons,same i (.head _),ih (fun j hj => same j (.tail _ hj))]
    rfl

def readIV (m : Process) (p : Nat) := (List.range 64).mapM fun i => readR m (p+i)

theorem data (h : Mapped m slide) : readIV m (slide+iv) = some ivBytes := by
  have same : (List.range 64).map (fun i => (fixed (iv+i)).toNat) = ivBytes := rfl
  rw [readIV,← same]
  apply scan
  intro i hi
  have idx := List.mem_range.mp hi
  rw [Nat.add_assoc]
  exact (byte h _ (Or.inr (by omega))).2

def instruction (i : Nat) :=
  let p := entry + 4*i
  (fixed p).toNat + 256*((fixed (p+1)).toNat +
    256*((fixed (p+2)).toNat + 256*(fixed (p+3)).toNat))

theorem code (h : Mapped m slide) (v : Valid slide) :
    (List.range 66).mapM (fun i => fetch m (slide+entry+4*i)) = some text := by
  have same : (List.range 66).map instruction = text := by rfl
  rw [← same]
  apply scan
  intro i hi
  have idx := List.mem_range.mp hi
  have aligned : (slide+entry+4*i)%4 = 0 ∧ slide+entry+4*i+4 ≤ 2^64 := by
    unfold ScalarLink.Valid base span at v
    unfold entry; omega
  simp only [fetch,aligned,and_self,↓reduceIte]
  simp only [Nat.add_assoc]
  have rd (j : Nat) (k : j < 4) := (byte h (entry+(4*i+j)) (Or.inl (by omega))).1
  rw [rd 1 (by decide),rd 2 (by decide),rd 3 (by decide),
    (byte h (entry+4*i) (Or.inl (by omega))).1]
  rfl

private theorem join (pc n k : Nat) {xs ys : List Nat}
    (left : (List.range n).mapM (fun i => fetch m (pc+4*i)) = some xs)
    (right : (List.range k).mapM (fun i => fetch m (pc+4*n+4*i)) = some ys) :
    (List.range (n+k)).mapM (fun i => fetch m (pc+4*i)) = some (xs ++ ys) := by
  have next : ((fun i => fetch m (pc+4*i)) ∘ fun i => n+i) =
      fun i => fetch m (pc+4*n+4*i) := by
    funext i
    simp only [Function.comp_apply,Nat.mul_add,Nat.add_assoc]
  rw [List.range_add,List.mapM_append,List.mapM_map,next,left,right]
  rfl

/-- Every caller word through the double-scalar kernel entry, with no
unconstrained bytes between the initialization, calls and saved inputs. -/
theorem together (h : Mapped m slide) (v : Valid slide) :
    (List.range 245).mapM (fun i => fetch m (slide+ScalarLink.entry+4*i)) =
      some (ScalarLink.linked ++ AffineLink.saved ++ text ++ WideLink.text ++ AffineLink.text) := by
  obtain ⟨left,_,right⟩ := AffineLink.together h.1 v
  have first : (List.range 120).mapM (fun i => fetch m (slide+ScalarLink.entry+4*i)) =
      some (ScalarLink.linked ++ AffineLink.saved ++ text) := by
    refine join _ 54 66 left ?_
    rw [Nat.add_assoc slide ScalarLink.entry]
    exact code h v
  rw [List.append_assoc _ WideLink.text AffineLink.text]
  refine join _ 120 125 first ?_
  rw [Nat.add_assoc slide ScalarLink.entry]
  exact right

end Fastpq.Security.ChallengeLink
