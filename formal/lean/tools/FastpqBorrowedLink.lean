import FastpqGroupLink
import FastpqKeyText

/-! The borrowed-key adapter in iroha_crypto and the public Graviola
slice wrapper. Resolve the external BL in compilation unit 08. The
adapter itself is captured from linked text. Its three branch targets
must agree with the validator, key constructor and wrapper. -/
namespace Fastpq.Security.BorrowedLink
open IteratorMapping (Completion Process readX readR fetch)
open ScalarLink (Valid base span)
open ContextLink (words)
set_option maxRecDepth 16384
set_option maxHeartbeats 2800000

def entry := 0x100c5d188

def wrapper := 0x100e8ec7c

def borrowed : List Nat := [
  0xf100803f,0x540005a1,0xd10443ff,0xa90d5ff8,0xa90e57f6,0xa90f4ff4,
  0xa9107bfd,0x910403fd,0xaa0303f7,0xaa0203f5,0xaa0403f4,0xaa0503f3,
  0xaa0003f6,0x97f8efde,0xb100041f,0x54000321,0xf10102ff,0x540002c1,
  0x52800028,0x390023e8,0xf80093ff,0xf80113ff,0xf80193ff,0xf90013ff,
  0xa9402aa9,0xa940b3eb,0xa94122ad,0xf9400fee,0xeb0b013f,0xfa4c0140,
  0xfa4e01a0,0xfa5f0100,0x540000e0,0x910023e8,0xaa1603e0,0x52800401,
  0x9408c472,0x394023e8,0x34000148,0x92800000,0xa9507bfd,0xa94f4ff4,
  0xa94e57f6,0xa94d5ff8,0x910443ff,0xd65f03c0,0xd2800000,0xd65f03c0,
  0x9101c3e8,0xad4287e0,0xad020500,0xad4087e0,0xad0387e0,0xad4187e0,
  0xad010500,0x9101c3e0,0xaa1503e1,0x52800802,0xaa1403e3,0xaa1303e4,
  0x9408c681,0x52801fe8,0x6a20011f,0x92800028,0x9a880500,0x17ffffe7]

def high : List Nat := [
  0xf101005f,0x54000101,0xa9bf7bfd,0x910003fd,0xaa0303e2,0xaa0403e3,
  0x9400155a,0xa8c17bfd,0xd65f03c0,0x528000a0,0xd65f03c0]

def source := 0x28e0

def object : List Nat := [
  0xf101005f,0x54000101,0xa9bf7bfd,0x910003fd,0xaa0303e2,0xaa0403e3,
  0x94000000,0xa8c17bfd,0xd65f03c0,0x528000a0,0xd65f03c0]

def records : List (Nat × Nat) := [(0x28f8,0x2d00008d)]

def relocate (xs : List Nat) (row : Nat × Nat) : Option (List Nat) := do
  let off := row.1-source
  guard (row.1 ≥ source ∧ off%4 = 0 ∧ row.2 = 0x2d00008d)
  let old ← xs[off/4]?
  let pc := wrapper+off
  let distance := ScalarLink.entry-pc
  guard (old = 0x94000000 ∧ pc ≤ ScalarLink.entry ∧ distance%4 = 0 ∧ distance < 2^27)
  return xs.set (off/4) (old+distance/4)

theorem relocated : records.foldlM relocate object = some high := by rfl

def call (pc w : Nat) : Nat :=
  let delta := w%2^26
  if delta < 2^25 then pc + 4*delta else pc - 4*(2^26-delta)

private theorem atSlide (slide pc w : Nat) (small : 2^28 ≤ pc) :
    call (slide+pc) w = slide + call pc w := by
  simp only [call]
  split <;> omega

theorem targets (slide : Nat) :
    call (slide+entry+52) borrowed[13]! = slide+0x100a99134 ∧
    call (slide+entry+144) borrowed[36]! = slide+0x100e8e3e0 ∧
    call (slide+entry+240) borrowed[60]! = slide+wrapper ∧
    call (slide+wrapper+24) high[6]! = slide+ScalarLink.entry ∧
    call (slide+entry+260) borrowed[65]! = slide+entry+160 := by
  have plain : call (entry+52) borrowed[13]! = 0x100a99134 ∧
      call (entry+144) borrowed[36]! = 0x100e8e3e0 ∧
      call (entry+240) borrowed[60]! = wrapper ∧
      call (wrapper+24) high[6]! = ScalarLink.entry ∧
      call (entry+260) borrowed[65]! = entry+160 := by decide +kernel
  obtain ⟨a,b,c,d,e⟩ := plain
  simp (disch := decide) only [Nat.add_assoc,atSlide,a,b,c,d,e,and_self]

def Captured (p : Nat) :=
  (entry ≤ p ∧ p < entry+264) ∨ (KeyText.entry ≤ p ∧ p < wrapper+44)
  deriving Decidable

def fixed (p : Nat) :=
  if p < KeyText.entry then AffineLink.extract borrowed (p-entry)
  else if p < wrapper then AffineLink.extract KeyText.text (p-KeyText.entry)
  else AffineLink.extract high (p-wrapper)

theorem inside {p : Nat} (ok : Captured p) : base ≤ p ∧ p < base+span := by
  unfold Captured entry wrapper KeyText.entry at ok
  unfold base span
  omega

theorem disjoint {p : Nat} (ok : Captured p) :
    ¬ ScalarLink.Captured p ∧ ¬ WideLink.Captured p ∧ ¬ AffineLink.Captured p ∧
    ¬ ChallengeLink.Captured p ∧ ¬ ContextLink.Captured p ∧ ¬ ImportLink.Captured p ∧ ¬ GroupLink.Captured p := by
  unfold Captured entry wrapper KeyText.entry at ok
  unfold ScalarLink.Captured WideLink.Captured AffineLink.Captured AffineLink.saveEntry
    ChallengeLink.Captured ContextLink.Captured ImportLink.Captured ScalarLink.entry ScalarLink.target
    WideLink.entry AffineLink.entry ChallengeLink.entry ChallengeLink.iv
    ContextUpdate.entry ContextPad.entry CompressCode.entry CompressCode.table
    ContextStubs.zeroPC ContextStubs.copyPC ContextStubs.helper ImportLink.zeroEntry ImportLink.copyEntry
    GroupLink.Captured GroupLink.finish GroupText.entry GroupText.table
  refine ⟨?_,?_,?_,?_,?_,?_,?_⟩ <;> omega

def install (rest : Completion) : Completion := fun i =>
  if Captured (base+i) then fixed (base+i) else rest i

def load (rest : Completion) (prior : Process) (slide : Nat) : Process :=
  GroupLink.load (install rest) prior slide

def Mapped (m : Process) (slide : Nat) : Prop :=
  GroupLink.Mapped m slide ∧
    ∀ p, Captured p → m (slide+p) = some ⟨fixed p,5,some (p-base)⟩

variable {slide : Nat} {m : Process}

theorem mapped (rest : Completion) (prior : Process) (v : Valid slide) :
    Mapped (load rest prior slide) slide := by
  refine ⟨GroupLink.mapped _ _ v,fun p cap => ?_⟩
  have aligned := v.1
  have bounds := inside cap
  have idx : ((slide+p)/16384-(slide+base)/16384)*16384+(slide+p)%16384 = p-base := by
    unfold base at *; omega
  have pages : (slide+base)/16384 ≤ (slide+p)/16384 ∧
      (slide+p)/16384 < (slide+base)/16384 + span/16384 := by
    unfold base span at *; omega
  have size : p-base < span := by omega
  obtain ⟨hs,hw,ha,hc,hk,hi,hg⟩ := disjoint cap
  simp only [load,GroupLink.load,ImportLink.load,ContextLink.load,ChallengeLink.load,AffineLink.load,WideLink.load,
    ScalarLink.load,ScalarLink.layout,idx,pages,and_self,size,↓reduceIte,Nat.zero_add,
    ScalarLink.disk,WideLink.install,AffineLink.install,ChallengeLink.install,ContextLink.install,
    ImportLink.install,GroupLink.install,install,Nat.add_sub_of_le bounds.1,hs,hw,ha,hc,hk,hi,hg,cap]

theorem preserved (h : Mapped m slide) {m' : Process}
    (writes : ∀ p c, m p = some c → IteratorMapping.writable c.perm = false → m' p = m p) :
    Mapped m' slide := by
  refine ⟨GroupLink.preserved h.1 writes,fun p hp => ?_⟩
  rw [writes _ _ (h.2 p hp) (by simp [IteratorMapping.writable]),h.2 p hp]

theorem boundImports (rest : Completion) (h : Mapped m slide) (t : ImportLink.Targets) :
    Mapped (ImportLink.overlay rest m slide t) slide :=
  ⟨GroupLink.boundImports rest h.1 t,
    fun p hp => (ImportLink.text rest m slide t (inside hp)).trans (h.2 p hp)⟩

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

def instruction (pc i : Nat) :=
  let p := pc + 4*i
  (fixed p).toNat + 256*((fixed (p+1)).toNat +
    256*((fixed (p+2)).toNat + 256*(fixed (p+3)).toNat))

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

theorem code (h : Mapped m slide) (v : Valid slide) :
    words m (slide+entry) 66 = some borrowed ∧ words m (slide+wrapper) 11 = some high := by
  constructor
  · exact slice h v entry 66 (by decide) (by decide) (fun _ l u => .inl ⟨l,u⟩)
  · exact slice h v wrapper 11 (by decide) (by decide) (fun _ l u => .inr ⟨Nat.le_trans (by decide : KeyText.entry ≤ wrapper) l,u⟩)

theorem constructorCode (h : Mapped m slide) (v : Valid slide) :
    words m (slide+KeyText.entry) 551 = some KeyText.text := by
  exact slice h v KeyText.entry 551 (by decide) (by decide)
    (fun _ l u => .inr ⟨l,Nat.lt_of_lt_of_le u (by decide)⟩)

end Fastpq.Security.BorrowedLink
