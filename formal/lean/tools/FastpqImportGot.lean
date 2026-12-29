import FastpqImportLink

/-! The pinned executable's __DATA_CONST segment ends at the first
byte of __DATA. Publish the supplied dyld_stub_binder pointer in __got
before applying the segment's SG_READ_ONLY protection. -/
namespace Fastpq.Security.ImportGot
open IteratorMapping (Completion Process readR readable writable executable segment)
open IteratorProcess (CanStore store)
open Link.RelocationBytes (field)
open ContextLink (read64)
open DecoderRefinement (little writeLE)
open ImportLink (Targets overlay)
set_option maxRecDepth 16384
set_option maxHeartbeats 600000

/-- LC_SEGMENT_64 header at file offset 816. Two section records follow. -/
def command : List Nat := [
  25,0,0,0,232,0,0,0,95,95,68,65,84,65,95,67,
  79,78,83,84,0,0,0,0,0,192,120,1,1,0,0,0,
  0,128,17,0,0,0,0,0,0,192,120,1,0,0,0,0,
  0,128,17,0,0,0,0,0,3,0,0,0,3,0,0,0,
  2,0,0,0,16,0,0,0]

def binderBytes : List UInt8 := [0,0,0,0,0,0,0,0]

theorem header :
    command.length = 72 ∧ field command 0 = 25 ∧ field command 64 = 2 ∧
    field command 4 = 72 + 80 * field command 64 ∧ 816 + field command 4 = 1048 ∧
    (command.drop 8).take 16 = ("__DATA_CONST".toList.map Char.toNat ++ [0,0,0,0]) := by
  exact ⟨rfl,rfl,rfl,rfl,rfl,rfl⟩

theorem layout :
    segment command = ⟨0x10178c000,0x118000,0x178c000,0x118000,3,3,16⟩ ∧
    ScalarLink.base + ScalarLink.span = (segment command).vm ∧
    (segment command).vm + (segment command).span = ContextStubs.dataBase ∧
    (segment command).vm + 0x1174d8 = 0x1018a34d8 ∧
    (segment command).off + 0x1174d8 = 0x18a34d8 ∧
    0x1174d8 + 8 ≤ (segment command).size := by
  exact ⟨rfl,rfl,rfl,rfl,rfl,by decide⟩

noncomputable section

def file (rest : Completion) (i : Nat) : UInt8 :=
  if 0x1174d8 ≤ i ∧ i < 0x1174e0 then binderBytes[i-0x1174d8]?.getD 0
  else rest ((segment command).off+i)

/-- All bytes in this segment have file backing. -/
def initial (m : Process) (slide : Nat) (rest : Completion) : Process := fun p =>
  let seg := segment command
  let start := slide+seg.vm
  if start ≤ p ∧ p < start+seg.span then
    let i := p-start
    some ⟨file rest i,seg.initProt,some (seg.off+i)⟩
  else m p

def protect (m : Process) (slide : Nat) : Process := fun p =>
  let seg := segment command
  let start := slide+seg.vm
  if seg.flags / 16 % 2 = 1 ∧ start ≤ p ∧ p < start+seg.span then
    (m p).map fun c => {c with perm := c.perm &&& 5}
  else m p

def install (m : Process) (slide : Nat) (rest : Completion) (binder : UInt64) : Process :=
  protect (store (initial m slide rest) (slide+0x1018a34d8) binder.toNat) slide

theorem placed (m : Process) (slide : Nat) (rest : Completion) {i : Nat} (hi : i < 0x118000) :
    initial m slide rest (slide+0x10178c000+i) =
      some ⟨file rest i,3,some (0x178c000+i)⟩ := by
  simp [initial,layout.1,hi]

theorem diskByte (m : Process) (slide : Nat) (rest : Completion) {i : Nat} (hi : i < 8) :
    initial m slide rest (slide+0x1018a34d8+i) =
      some ⟨binderBytes[i]?.getD 0,3,some (0x18a34d8+i)⟩ := by
  rw [show slide+0x1018a34d8+i = slide+0x10178c000+(0x1174d8+i) by omega,
    placed m slide rest (by omega)]
  simp [file,show 0x1174d8+i < 0x1174e0 by omega,← Nat.add_assoc]

theorem canStore (m : Process) (slide : Nat) (rest : Completion) :
    CanStore (initial m slide rest) (slide+0x1018a34d8) := by
  intro i hi
  exact ⟨_,diskByte m slide rest hi,by change writable 3 = true; decide,
    by change readable 3 = true; decide⟩

theorem outside (m : Process) (slide : Nat) (rest : Completion) (binder : UInt64)
    {p : Nat} (sep : p < slide+0x10178c000 ∨ slide+0x1018a4000 ≤ p) :
    install m slide rest binder p = m p := by
  have hit : ¬ (slide+0x10178c000 ≤ p ∧ p < slide+0x10178c000+0x118000) := by omega
  have slot : ¬ (slide+0x1018a34d8 ≤ p ∧ p < slide+0x1018a34d8+8) := by omega
  simp [install,protect,store,initial,layout.1,hit,slot]

theorem sealedByte (m : Process) (slide : Nat) (rest : Completion) (binder : UInt64)
    {i : Nat} (hi : i < 8) :
    install m slide rest binder (slide+0x1018a34d8+i) =
      some ⟨(writeLE 8 binder.toNat)[i]?.getD 0,1,some (0x18a34d8+i)⟩ := by
  have lower : slide+0x10178c000 ≤ slide+0x1018a34d8+i := by omega
  have upper : slide+0x1018a34d8+i < slide+0x10178c000+0x118000 := by omega
  simp [install,protect,store,layout.1,lower,upper,hi,diskByte m slide rest hi]

theorem text (m : Process) (slide : Nat) (rest : Completion) (binder : UInt64)
    {p : Nat} (inside : ScalarLink.base ≤ p ∧ p < ScalarLink.base+ScalarLink.span) :
    install m slide rest binder (slide+p) = m (slide+p) :=
  outside m slide rest binder (.inl (Nat.add_lt_add_left inside.2 slide))

theorem readOnly (m : Process) (slide : Nat) (rest : Completion) (binder : UInt64)
    {i : Nat} (hi : i < 0x118000) :
    ∃ c, install m slide rest binder (slide+0x10178c000+i) = some c ∧
      c.source = some (0x178c000+i) ∧ readable c.perm = true ∧
      writable c.perm = false ∧ executable c.perm = false := by
  by_cases atSlot : 0x1174d8 ≤ i ∧ i < 0x1174e0
  · rw [show slide+0x10178c000+i = slide+0x1018a34d8+(i-0x1174d8) by omega,
      sealedByte m slide rest binder (by omega)]
    refine ⟨_,rfl,?_,by simp [readable],by simp [writable],by simp [executable]⟩
    exact congrArg some (show 0x18a34d8+(i-0x1174d8) = 0x178c000+i by omega)
  · have off : ¬ (slide+0x1018a34d8 ≤ slide+0x10178c000+i ∧
        slide+0x10178c000+i < slide+0x1018a34d8+8) := by omega
    simp [install,protect,layout.1,store,off,hi,placed m slide rest hi,readable,writable,executable]

private theorem scan {f : Nat → Option Nat} {g : Nat → Nat} (ids : List Nat)
    (same : ∀ i ∈ ids, f i = some (g i)) : ids.mapM f = some (ids.map g) := by
  induction ids with
  | nil => rfl
  | cons i ids ih =>
    rw [List.mapM_cons,same i (.head _),ih (fun j hj => same j (.tail _ hj))]
    rfl

private theorem gather (m : Process) (a : Nat) (bs : List UInt8) (len : bs.length = 8)
    (hit : ∀ i, i < 8 → readR m (a+i) = some (bs[i]?.getD 0).toNat) :
    read64 m a = some (little bs) := by
  have eq : (List.range 8).mapM (fun i => readR m (a+i)) =
      some ((List.range 8).map (fun i => (bs[i]?.getD 0).toNat)) :=
    scan _ fun i hi => hit i (List.mem_range.mp hi)
  have all : (List.range 8).map (fun i => bs[i]?.getD 0) = bs := by
    apply List.ext_getElem
    · simp [len]
    · intro i _ hi
      simp [List.getElem?_eq_getElem hi]
  rw [read64,eq]
  simp [List.map_map,Function.comp_def,all]

theorem disk (m : Process) (slide : Nat) (rest : Completion) :
    read64 (initial m slide rest) (slide+0x1018a34d8) = some 0 := by
  refine gather _ _ binderBytes rfl ?_
  intro i hi
  rw [readR,diskByte m slide rest hi]
  simp [readable]

private theorem contents (m : Process) (slide : Nat) (binder : UInt64)
    (hit : ∀ i, i < 8 → m (slide+0x1018a34d8+i) =
      some ⟨(writeLE 8 binder.toNat)[i]?.getD 0,1,some (0x18a34d8+i)⟩) :
    read64 m (slide+0x1018a34d8) = some binder.toNat := by
  refine (gather _ _ (writeLE 8 binder.toNat) (CompactFields.width _ _) ?_).trans
    (congrArg some (CompactFields.little_write 8 _ binder.toNat_lt))
  intro i hi
  rw [readR,hit i hi]
  simp [readable]

theorem slot (m : Process) (slide : Nat) (rest : Completion) (binder : UInt64) :
    read64 (install m slide rest binder) (slide+0x1018a34d8) = some binder.toNat :=
  contents _ slide binder fun _ hi => sealedByte m slide rest binder hi

theorem survives (m : Process) (slide : Nat) (rest : Completion) (binder : UInt64)
    (data : Completion) (t : Targets) :
    read64 (overlay data (install m slide rest binder) slide t) (slide+0x1018a34d8) =
      some binder.toNat := by
  apply contents
  intro i hi
  rw [ImportLink.before data _ slide t (by unfold ContextStubs.dataBase; omega)]
  exact sealedByte m slide rest binder hi

theorem mapped {m : Process} {slide : Nat} (h : ImportLink.Mapped m slide)
    (rest : Completion) (binder : UInt64) : ImportLink.Mapped (install m slide rest binder) slide := by
  obtain ⟨⟨⟨⟨⟨hs,hw⟩,ha⟩,hc⟩,hk⟩,hi⟩ := h
  refine ⟨⟨⟨⟨⟨?_,?_⟩,?_⟩,?_⟩,?_⟩,?_⟩
  all_goals
    intro p hp
    rw [text m slide rest binder]
    · solve | exact hs p hp | exact hw p hp | exact ha p hp | exact hc p hp | exact hk p hp | exact hi p hp
    · simp only [ScalarLink.Captured,WideLink.Captured,AffineLink.Captured,ChallengeLink.Captured,
        ContextLink.Captured,ImportLink.Captured,ScalarLink.entry,ScalarLink.target,WideLink.entry,
        AffineLink.entry,AffineLink.saveEntry,ChallengeLink.entry,ChallengeLink.iv,ContextUpdate.entry,
        ContextPad.entry,CompressCode.entry,CompressCode.table,ContextStubs.zeroPC,ContextStubs.copyPC,
        ContextStubs.helper,ImportLink.zeroEntry,ImportLink.copyEntry] at hp
      unfold ScalarLink.base ScalarLink.span
      omega

theorem framed (m : Process) (slide : Nat) (rest : Completion) (binder : UInt64)
    (data : Completion) (t : Targets) {p : Nat}
    (sep : p < slide+0x10178c000 ∨ slide+0x101924000 ≤ p) :
    overlay data (install m slide rest binder) slide t p = m p := by
  have same := outside m slide rest binder (p := p) (by omega)
  have region : ¬ (slide+ContextStubs.dataBase ≤ p ∧
      p < slide+ContextStubs.dataBase+0x80000) := by unfold ContextStubs.dataBase; omega
  have lo : ¬ (slide+ContextStubs.dataBase+216 ≤ p ∧
      p < slide+ContextStubs.dataBase+216+8) := by omega
  have hi : ¬ (slide+ContextStubs.dataBase+576 ≤ p ∧
      p < slide+ContextStubs.dataBase+576+8) := by omega
  simp [overlay,ImportLink.first,store,lo,hi,ImportLink.initial,ImportLink.layout.1,region,same]

theorem bounds {slide : Nat} (valid : ScalarLink.Valid slide)
    (room : slide+ContextStubs.dataBase ≤ 2^64) :
    (slide+0x10178c000)%16384 = 0 ∧ (slide+0x1018a34d8)%8 = 0 ∧
    slide+0x1018a34d8+8 ≤ 2^64 := by
  have := valid.1
  unfold ContextStubs.dataBase at room
  omega

structure Checked : Prop where
  commandAt : command.length = 72 ∧ field command 0 = 25 ∧ field command 64 = 2 ∧
    field command 4 = 72 + 80 * field command 64 ∧ 816 + field command 4 = 1048 ∧
    (command.drop 8).take 16 = ("__DATA_CONST".toList.map Char.toNat ++ [0,0,0,0])
  segmentAt : segment command = ⟨0x10178c000,0x118000,0x178c000,0x118000,3,3,16⟩
  aligned : ∀ {slide}, ScalarLink.Valid slide → slide+ContextStubs.dataBase ≤ 2^64 →
    (slide+0x10178c000)%16384 = 0 ∧ (slide+0x1018a34d8)%8 = 0 ∧ slide+0x1018a34d8+8 ≤ 2^64
  initialRead : ∀ m slide rest, read64 (initial m slide rest) (slide+0x1018a34d8) = some 0
  writableSlot : ∀ m slide rest, CanStore (initial m slide rest) (slide+0x1018a34d8)
  protectedSegment : ∀ m slide rest binder {i}, i < 0x118000 →
    ∃ c, install m slide rest binder (slide+0x10178c000+i) = some c ∧
      c.source = some (0x178c000+i) ∧ readable c.perm = true ∧
      writable c.perm = false ∧ executable c.perm = false
  code : ∀ {m slide}, ImportLink.Mapped m slide → ∀ rest binder,
    ImportLink.Mapped (install m slide rest binder) slide
  published : ∀ m slide rest binder,
    read64 (install m slide rest binder) (slide+0x1018a34d8) = some binder.toNat
  afterData : ∀ m slide rest binder data t,
    read64 (overlay data (install m slide rest binder) slide t) (slide+0x1018a34d8) = some binder.toNat
  frame : ∀ m slide rest binder {p}, p < slide+0x10178c000 ∨ slide+0x1018a4000 ≤ p →
    install m slide rest binder p = m p
  both : ∀ m slide rest binder data t {p}, p < slide+0x10178c000 ∨ slide+0x101924000 ≤ p →
    overlay data (install m slide rest binder) slide t p = m p

theorem checked : Checked :=
  ⟨header,layout.1,bounds,disk,canStore,readOnly,mapped,slot,survives,outside,framed⟩

end
end Fastpq.Security.ImportGot
