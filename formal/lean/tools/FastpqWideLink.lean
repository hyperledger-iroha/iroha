import FastpqScalarLink

/-! Graviola 0.4.5, arm64 release VerifyingKey::verify. The 13 words
after SHA-512 prepare the eight-word argument and the 76 words from
src/low/aarch64/bignum_mod_n25519.rs end just before hoist_finish.
No relocation overlaps this interval. Install it in the unassigned
file bytes of ScalarLink so that a single process map supplies both
code ranges and the ORDER constant. The intervening code remains an
input to the file map. -/

namespace Fastpq.Security.WideLink
open IteratorMapping (Completion Process readX fetch)
open ScalarLink (Valid base span)
set_option maxRecDepth 16384
set_option maxHeartbeats 2400000

def source := 0x5b20

def entry := 0x100e943dc

def object : List Nat := [
  0xad4987e0,0x4e200800,0x4e200821,0xad4a8fe2,0x4e200842,0x4e200863,
  0x6f00e404,0xad0993e4,0xad1007e0,0xad110fe2,0x9104c3e0,0x910803e2,
  0x52800101,0xf100103f,0x540007c3,0xd1001021,0xd37df027,0x8b0200e7,
  0xa94118e5,0xa94010e3,0xd29a7dab,0xf2ab9eab,0xf2cc634b,0xf2eb024b,
  0xd2939acc,0xf2b45eec,0xf2df3bcc,0xf2e29bcc,0xd37cfccd,0x9240ecc6,
  0x9b0d7d67,0x9b0d7d88,0x9bcd7d69,0xab090108,0x9bcd7d89,0x9a1f0129,
  0xeb070063,0xfa080084,0xfa0900a5,0xfa1f00c6,0x9a9f3167,0x9a9f3188,
  0xab070063,0xba080084,0x924400e7,0xba1f00a5,0x9a0700c6,0xb4000341,
  0x93c5f0cd,0x9240eca5,0xcb46f1ad,0x92440cc6,0x8b0600a5,0x9b0d7d67,
  0x9b0d7d88,0x9bcd7d69,0xab090108,0x9bcd7d89,0x9a1f0129,0xd1000421,
  0xf861784d,0xeb0701a7,0xfa080068,0xfa090089,0xfa1f00aa,0x9a9f3163,
  0x9a9f3184,0xab0300e3,0x92440086,0xba040104,0xba1f0125,0x9a060146,
  0xb5fffd01,0xa9001003,0xa9011805,0x1400000e,0xaa1f03e3,0xaa1f03e4,
  0xaa1f03e5,0xaa1f03e6,0xb4ffff21,0xf9400043,0xf1000421,0x54fffec0,
  0xf9400444,0xf1000421,0x54fffe60,0xf9400845,0x17fffff1]

def text : List Nat := [
  0xad4987e0,0x4e200800,0x4e200821,0xad4a8fe2,0x4e200842,0x4e200863,
  0x6f00e404,0xad0993e4,0xad1007e0,0xad110fe2,0x9104c3e0,0x910803e2,
  0x52800101,0xf100103f,0x540007c3,0xd1001021,0xd37df027,0x8b0200e7,
  0xa94118e5,0xa94010e3,0xd29a7dab,0xf2ab9eab,0xf2cc634b,0xf2eb024b,
  0xd2939acc,0xf2b45eec,0xf2df3bcc,0xf2e29bcc,0xd37cfccd,0x9240ecc6,
  0x9b0d7d67,0x9b0d7d88,0x9bcd7d69,0xab090108,0x9bcd7d89,0x9a1f0129,
  0xeb070063,0xfa080084,0xfa0900a5,0xfa1f00c6,0x9a9f3167,0x9a9f3188,
  0xab070063,0xba080084,0x924400e7,0xba1f00a5,0x9a0700c6,0xb4000341,
  0x93c5f0cd,0x9240eca5,0xcb46f1ad,0x92440cc6,0x8b0600a5,0x9b0d7d67,
  0x9b0d7d88,0x9bcd7d69,0xab090108,0x9bcd7d89,0x9a1f0129,0xd1000421,
  0xf861784d,0xeb0701a7,0xfa080068,0xfa090089,0xfa1f00aa,0x9a9f3163,
  0x9a9f3184,0xab0300e3,0x92440086,0xba040104,0xba1f0125,0x9a060146,
  0xb5fffd01,0xa9001003,0xa9011805,0x1400000e,0xaa1f03e3,0xaa1f03e4,
  0xaa1f03e5,0xaa1f03e6,0xb4ffff21,0xf9400043,0xf1000421,0x54fffec0,
  0xf9400444,0xf1000421,0x54fffe60,0xf9400845,0x17fffff1]

theorem placement : entry = ScalarLink.entry + (source - ScalarLink.source) ∧
    source + 4*13 = 0x5b54 ∧ source + 4*89 = 0x5c84 := by decide

theorem unchanged : object = text ∧ text.length = 89 ∧
    (∀ w ∈ text, w < 2^32) := by decide +kernel

def Captured (p : Nat) := entry ≤ p ∧ p < entry + 356
  deriving Decidable

theorem disjoint {p : Nat} (ok : Captured p) : ¬ ScalarLink.Captured p := by
  unfold Captured entry at ok
  unfold ScalarLink.Captured ScalarLink.entry ScalarLink.target
  omega

def fixed (p : Nat) : UInt8 :=
  ((text[(p-entry)/4]?).getD 0 / 256^((p-entry)%4)).toUInt8

def install (rest : Completion) : Completion := fun i =>
  if Captured (base+i) then fixed (base+i) else rest i

def load (rest : Completion) (prior : Process) (slide : Nat) : Process :=
  ScalarLink.load (install rest) prior slide

def Mapped (m : Process) (slide : Nat) : Prop :=
  ScalarLink.Mapped m slide ∧
    ∀ p, Captured p → m (slide+p) = some ⟨fixed p,5,some (p-base)⟩

variable {slide : Nat} {m : Process}

theorem scalar (h : Mapped m slide) : ScalarLink.Mapped m slide := h.1

theorem mapped (rest : Completion) (prior : Process) (v : Valid slide) :
    Mapped (load rest prior slide) slide := by
  refine ⟨ScalarLink.mapped _ _ v,fun p cap => ?_⟩
  have aligned := v.1
  have bounds : base ≤ p ∧ p < base+span := by
    unfold Captured entry at cap
    unfold base span
    omega
  have idx : ((slide+p)/16384-(slide+base)/16384)*16384+(slide+p)%16384 = p-base := by
    unfold base at *; omega
  have pages : (slide+base)/16384 ≤ (slide+p)/16384 ∧
      (slide+p)/16384 < (slide+base)/16384 + span/16384 := by
    unfold base span at *; omega
  have size : p-base < span := by omega
  simp only [load,ScalarLink.load,ScalarLink.layout,idx,pages,and_self,size,↓reduceIte,
    Nat.zero_add,ScalarLink.disk,install,Nat.add_sub_of_le bounds.1,disjoint cap,cap]

theorem preserved (h : Mapped m slide) {m' : Process}
    (writes : ∀ p c, m p = some c → IteratorMapping.writable c.perm = false → m' p = m p) :
    Mapped m' slide := by
  refine ⟨ScalarLink.preserved h.1 writes,fun p hp => ?_⟩
  rw [writes _ _ (h.2 p hp) (by simp [IteratorMapping.writable]),h.2 p hp]

private theorem scan {f : Nat → Option Nat} {g : Nat → Nat} (ids : List Nat)
    (same : ∀ i ∈ ids, f i = some (g i)) : ids.mapM f = some (ids.map g) := by
  induction ids with
  | nil => rfl
  | cons i ids ih =>
    rw [List.mapM_cons,same i (.head _),ih (fun j hj => same j (.tail _ hj))]
    rfl

theorem byte (h : Mapped m slide) (p : Nat) (ok : Captured p) :
    readX m (slide+p) = some (fixed p).toNat := by
  rw [readX,h.2 p ok]
  simp [IteratorMapping.executable]

def instruction (i : Nat) :=
  let p := entry + 4*i
  (fixed p).toNat + 256*((fixed (p+1)).toNat +
    256*((fixed (p+2)).toNat + 256*(fixed (p+3)).toNat))

theorem code (h : Mapped m slide) (v : Valid slide) :
    (List.range 89).mapM (fun i => fetch m (slide+entry+4*i)) = some text := by
  have same : (List.range 89).map instruction = text := by rfl
  rw [← same]
  apply scan
  intro i hi
  have idx := List.mem_range.mp hi
  have aligned : (slide+entry+4*i)%4 = 0 ∧ slide+entry+4*i+4 ≤ 2^64 := by
    unfold ScalarLink.Valid base span at v
    unfold entry; omega
  simp only [fetch,aligned,and_self,↓reduceIte]
  simp only [Nat.add_assoc]
  have rd (j : Nat) (k : j < 4) := byte h (entry+(4*i+j)) (by unfold Captured; omega)
  rw [rd 1 (by decide),rd 2 (by decide),rd 3 (by decide),
    byte h (entry+4*i) (by unfold Captured; omega)]
  rfl

/-- Both code slices and the scalar order are readable in the same
image for every surrounding file, prior mapping and valid slide. -/
theorem together (rest : Completion) (prior : Process) (v : Valid slide) :
    let mem := load rest prior slide
    (List.range 52).mapM (fun i => fetch mem (slide+ScalarLink.entry+4*i)) =
      some ScalarLink.linked ∧
    ScalarLink.readOrder mem (slide+ScalarLink.target) = some ScalarLink.constantBytes ∧
    (List.range 89).mapM (fun i => fetch mem (slide+entry+4*i)) = some object := by
  have h := mapped rest prior v
  exact ⟨ScalarLink.code h.1 v,ScalarLink.data h.1,unchanged.1.symm ▸ code h v⟩

end Fastpq.Security.WideLink
