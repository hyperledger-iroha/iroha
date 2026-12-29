import FastpqContextLink
import FastpqContextStubs
import FastpqIteratorProcess

/-! Load both SHA-512 import stubs, their literal pools and the common
binder entry alongside the verifier. The writable data segment supplies
the initial helper addresses. Each import can still select its rebased
helper or already have an externally resolved address.
TODO: derive the choice and external addresses from dyld and its libraries. -/

namespace Fastpq.Security.ImportLink
open IteratorMapping (Completion Process readX readR fetch segment)
open ScalarLink (Valid base span)
open ContextStubs (zeroPC copyPC dataBase helper)
open ContextLink (words read64)
open DecoderRefinement (little writeLE)
open IteratorProcess (store CanStore)
set_option maxRecDepth 16384
set_option maxHeartbeats 3000000

def zeroEntry := 0x101147214
def copyEntry := 0x101147430

def Captured (p : Nat) :=
  (zeroPC ≤ p ∧ p < zeroPC+12) ∨ (copyPC ≤ p ∧ p < copyPC+12) ∨
  (helper ≤ p ∧ p < helper+24) ∨ (zeroEntry ≤ p ∧ p < zeroEntry+12) ∨
  (copyEntry ≤ p ∧ p < copyEntry+12)
  deriving Decidable

theorem disjoint {p : Nat} (ok : Captured p) :
    ¬ ScalarLink.Captured p ∧ ¬ WideLink.Captured p ∧ ¬ AffineLink.Captured p ∧
    ¬ ChallengeLink.Captured p ∧ ¬ ContextLink.Captured p := by
  unfold Captured zeroPC copyPC helper zeroEntry copyEntry at ok
  unfold ScalarLink.Captured WideLink.Captured AffineLink.Captured AffineLink.saveEntry
    ChallengeLink.Captured ContextLink.Captured ScalarLink.entry ScalarLink.target
    WideLink.entry AffineLink.entry ChallengeLink.entry ChallengeLink.iv
    ContextUpdate.entry ContextPad.entry CompressCode.entry CompressCode.table
  omega

def fixed (p : Nat) : UInt8 :=
  if p < copyPC then AffineLink.extract ContextStubs.bzero (p-zeroPC)
  else if p < helper then AffineLink.extract ContextStubs.memcpy (p-copyPC)
  else if p < zeroEntry then AffineLink.extract ContextStubs.common (p-helper)
  else if p < copyEntry then AffineLink.extract ContextStubs.zeroHelper (p-zeroEntry)
  else AffineLink.extract ContextStubs.copyHelper (p-copyEntry)

def install (rest : Completion) : Completion := fun i =>
  if Captured (base+i) then fixed (base+i) else rest i

def load (rest : Completion) (prior : Process) (slide : Nat) : Process :=
  ContextLink.load (install rest) prior slide

def Mapped (m : Process) (slide : Nat) : Prop :=
  ContextLink.Mapped m slide ∧
    ∀ p, Captured p → m (slide+p) = some ⟨fixed p,5,some (p-base)⟩

variable {slide : Nat} {m : Process}

theorem context (h : Mapped m slide) : ContextLink.Mapped m slide := h.1

theorem mapped (rest : Completion) (prior : Process) (v : Valid slide) :
    Mapped (load rest prior slide) slide := by
  refine ⟨ContextLink.mapped _ _ v,fun p cap => ?_⟩
  have aligned := v.1
  have bounds : base ≤ p ∧ p < base+span := by
    unfold Captured zeroPC copyPC helper zeroEntry copyEntry at cap
    unfold base span
    omega
  have idx : ((slide+p)/16384-(slide+base)/16384)*16384+(slide+p)%16384 = p-base := by
    unfold base at *; omega
  have pages : (slide+base)/16384 ≤ (slide+p)/16384 ∧
      (slide+p)/16384 < (slide+base)/16384 + span/16384 := by
    unfold base span at *; omega
  have size : p-base < span := by omega
  obtain ⟨hs,hw,ha,hc,hk⟩ := disjoint cap
  simp only [load,ContextLink.load,ChallengeLink.load,AffineLink.load,WideLink.load,
    ScalarLink.load,ScalarLink.layout,idx,pages,and_self,size,↓reduceIte,Nat.zero_add,
    ScalarLink.disk,WideLink.install,AffineLink.install,ChallengeLink.install,ContextLink.install,
    install,Nat.add_sub_of_le bounds.1,hs,hw,ha,hc,hk,cap]

theorem preserved (h : Mapped m slide) {m' : Process}
    (writes : ∀ p c, m p = some c → IteratorMapping.writable c.perm = false → m' p = m p) :
    Mapped m' slide := by
  refine ⟨ContextLink.preserved h.1 writes,fun p hp => ?_⟩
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

structure Loaded (m : Process) (slide : Nat) : Prop where
  bzero : words m (slide+zeroPC) 3 = some ContextStubs.bzero
  memcpy : words m (slide+copyPC) 3 = some ContextStubs.memcpy
  zeroHelper : words m (slide+zeroEntry) 3 = some ContextStubs.zeroHelper
  copyHelper : words m (slide+copyEntry) 3 = some ContextStubs.copyHelper
  common : words m (slide+helper) 6 = some ContextStubs.common

theorem loaded (h : Mapped m slide) (v : Valid slide) : Loaded m slide := by
  constructor
  · exact slice h v zeroPC 3 (by decide) (by decide) (fun _ l u => .inl ⟨l,u⟩)
  · exact slice h v copyPC 3 (by decide) (by decide) (fun _ l u => .inr (.inl ⟨l,u⟩))
  · exact slice h v zeroEntry 3 (by decide) (by decide)
      (fun _ l u => .inr (.inr (.inr (.inl ⟨l,u⟩))))
  · exact slice h v copyEntry 3 (by decide) (by decide)
      (fun _ l u => .inr (.inr (.inr (.inr ⟨l,u⟩))))
  · exact slice h v helper 6 (by decide) (by decide) (fun _ l u => .inr (.inr (.inl ⟨l,u⟩)))

/-- The 72-byte LC_SEGMENT_64 header at file offset 0x418. -/
def command : List Nat := [
  25,0,0,0,120,2,0,0,95,95,68,65,84,65,0,0,
  0,0,0,0,0,0,0,0,0,64,138,1,1,0,0,0,
  0,0,8,0,0,0,0,0,0,64,138,1,0,0,0,0,
  0,64,1,0,0,0,0,0,3,0,0,0,3,0,0,0,
  7,0,0,0,0,0,0,0]

theorem layout :
    segment command = ⟨dataBase,0x80000,0x18a4000,0x14000,3,3,0⟩ ∧
    base+span ≤ dataBase ∧ dataBase%16384 = 0 ∧ 576+8 ≤ (segment command).size := by
  exact ⟨rfl,by decide,by decide,by decide⟩

def zeroBytes : List UInt8 := [20,114,20,1,1,0,0,0]
def copyBytes : List UInt8 := [48,116,20,1,1,0,0,0]

def dataFile (rest : Completion) (i : Nat) : UInt8 :=
  if 216 ≤ i ∧ i < 224 then zeroBytes[i-216]?.getD 0
  else if 576 ≤ i ∧ i < 584 then copyBytes[i-576]?.getD 0
  else rest ((segment command).off+i)

def initial (rest : Completion) (m : Process) (slide : Nat) : Process := fun p =>
  let seg := segment command
  let start := slide+seg.vm
  if start ≤ p ∧ p < start+seg.span then
    let i := p-start
    if i < seg.size then some ⟨dataFile rest i,seg.initProt,some (seg.off+i)⟩
    else some ⟨0,seg.initProt,none⟩
  else m p

/-- Each binding is independent. A missing address selects the lazy helper. -/
structure Targets where
  zero : Option UInt64
  copy : Option UInt64

def zeroTarget (slide : Nat) (t : Targets) :=
  (t.zero.map UInt64.toNat).getD (slide+little zeroBytes)

def copyTarget (slide : Nat) (t : Targets) :=
  (t.copy.map UInt64.toNat).getD (slide+little copyBytes)

noncomputable section

def first (rest : Completion) (m : Process) (slide : Nat) (t : Targets) :=
  store (initial rest m slide) (slide+dataBase+216) (zeroTarget slide t)

def overlay (rest : Completion) (m : Process) (slide : Nat) (t : Targets) :=
  store (first rest m slide t) (slide+dataBase+576) (copyTarget slide t)

def branch (m : Process) (pc : Nat) : Option Nat := do
  let code ← words m pc 3
  let slot ← ContextStubs.stub pc code
  read64 m slot

structure Slots (m : Process) (slide : Nat) (t : Targets) : Prop where
  mapped : Mapped m slide
  loaded : Loaded m slide
  imports : ContextStubs.Imports slide
  zeroRead : read64 m (slide+dataBase+216) = some (zeroTarget slide t)
  copyRead : read64 m (slide+dataBase+576) = some (copyTarget slide t)
  zero : branch m (slide+zeroPC) = some (zeroTarget slide t)
  copy : branch m (slide+copyPC) = some (copyTarget slide t)

theorem before (rest : Completion) (m : Process) (slide : Nat) (t : Targets)
    {p : Nat} (early : p < slide+dataBase) : overlay rest m slide t p = m p := by
  have low : ¬ (slide+dataBase+216 ≤ p ∧ p < slide+dataBase+216+8) := by omega
  have high : ¬ (slide+dataBase+576 ≤ p ∧ p < slide+dataBase+576+8) := by omega
  simp [overlay,first,store,low,high,initial,layout.1,Nat.not_le_of_lt early]

theorem text (rest : Completion) (m : Process) (slide : Nat) (t : Targets)
    {p : Nat} (inside : base ≤ p ∧ p < base+span) :
    overlay rest m slide t (slide+p) = m (slide+p) := by
  have sep := layout.2.1
  exact before rest m slide t (by omega)

private theorem within {p : Nat} (hit : ScalarLink.Captured p ∨ WideLink.Captured p ∨
    AffineLink.Captured p ∨ ChallengeLink.Captured p ∨ ContextLink.Captured p ∨ Captured p) :
    base ≤ p ∧ p < base+span := by
  unfold ScalarLink.Captured WideLink.Captured AffineLink.Captured AffineLink.saveEntry
    ChallengeLink.Captured ContextLink.Captured Captured ScalarLink.entry ScalarLink.target
    WideLink.entry AffineLink.entry ChallengeLink.entry ChallengeLink.iv ContextUpdate.entry
    ContextPad.entry CompressCode.entry CompressCode.table zeroPC copyPC helper zeroEntry copyEntry at hit
  unfold base span
  omega

theorem uninterrupted (rest : Completion) (h : Mapped m slide) (t : Targets) :
    Mapped (overlay rest m slide t) slide := by
  obtain ⟨⟨⟨⟨⟨hs,hw⟩,ha⟩,hc⟩,hk⟩,hi⟩ := h
  refine ⟨⟨⟨⟨⟨?_,?_⟩,?_⟩,?_⟩,?_⟩,?_⟩
  · exact fun p hp => (text rest m slide t (within (.inl hp))).trans (hs p hp)
  · exact fun p hp => (text rest m slide t (within (.inr (.inl hp)))).trans (hw p hp)
  · exact fun p hp => (text rest m slide t (within (.inr (.inr (.inl hp))))).trans (ha p hp)
  · exact fun p hp => (text rest m slide t (within (.inr (.inr (.inr (.inl hp)))))).trans (hc p hp)
  · exact fun p hp =>
      (text rest m slide t (within (.inr (.inr (.inr (.inr (.inl hp))))))).trans (hk p hp)
  · exact fun p hp =>
      (text rest m slide t (within (.inr (.inr (.inr (.inr (.inr hp))))))).trans (hi p hp)

theorem placed (rest : Completion) (m : Process) (slide : Nat) {i : Nat}
    (file : i < 0x14000) :
    initial rest m slide (slide+dataBase+i) = some ⟨dataFile rest i,3,some (0x18a4000+i)⟩ := by
  have small : i < 0x80000 := by omega
  simp [initial,layout.1,small,file]

theorem zeroFill (rest : Completion) (m : Process) (slide : Nat) {i : Nat}
    (tail : 0x14000 ≤ i ∧ i < 0x80000) :
    initial rest m slide (slide+dataBase+i) = some ⟨0,3,none⟩ := by
  simp [initial,layout.1,tail.2,Nat.not_lt_of_ge tail.1]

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

theorem disk (rest : Completion) (m : Process) (slide : Nat) :
    read64 (initial rest m slide) (slide+dataBase+216) = some zeroEntry ∧
    read64 (initial rest m slide) (slide+dataBase+576) = some copyEntry := by
  constructor
  · refine gather (initial rest m slide) (slide+dataBase+216) zeroBytes rfl ?_
    intro i hi
    rw [readR,Nat.add_assoc _ 216,placed rest m slide (i := 216+i) (by omega)]
    simp [dataFile,show 216+i < 224 by omega,IteratorMapping.readable]
  · refine gather (initial rest m slide) (slide+dataBase+576) copyBytes rfl ?_
    intro i hi
    rw [readR,Nat.add_assoc _ 576,placed rest m slide (i := 576+i) (by omega)]
    simp [dataFile,show ¬ 576+i < 224 by omega,show 576+i < 584 by omega,IteratorMapping.readable]

theorem targets (slide : Nat) (t : Targets) :
    zeroTarget slide t = (t.zero.map UInt64.toNat).getD (slide+zeroEntry) ∧
    copyTarget slide t = (t.copy.map UInt64.toNat).getD (slide+copyEntry) := ⟨rfl,rfl⟩

def Allowed (rest : Completion) (m : Process) (slide : Nat) (t : Targets) :=
  (slide+dataBase+216)%8 = 0 ∧ (slide+dataBase+576)%8 = 0 ∧
  slide+dataBase+576+8 ≤ 2^64 ∧ zeroTarget slide t < 2^64 ∧ copyTarget slide t < 2^64 ∧
  CanStore (initial rest m slide) (slide+dataBase+216) ∧
  CanStore (first rest m slide t) (slide+dataBase+576)

theorem allowed (rest : Completion) (m : Process) (v : Valid slide)
    (data : slide+dataBase+0x80000 ≤ 2^64) (t : Targets) : Allowed rest m slide t := by
  have al := v.1
  refine ⟨?_,?_,by omega,?_,?_,?_,?_⟩
  · unfold dataBase; omega
  · unfold dataBase; omega
  · rw [(targets slide t).1]
    cases t.zero with
    | none => change slide+zeroEntry < 2^64; unfold zeroEntry; unfold dataBase at data; omega
    | some a => exact a.toNat_lt
  · rw [(targets slide t).2]
    cases t.copy with
    | none => change slide+copyEntry < 2^64; unfold copyEntry; unfold dataBase at data; omega
    | some a => exact a.toNat_lt
  · intro i hi
    rw [Nat.add_assoc _ 216,placed rest m slide (i := 216+i) (by omega)]
    exact ⟨_,rfl,by change IteratorMapping.writable 3 = true; decide,
      by change IteratorMapping.readable 3 = true; decide⟩
  · intro i hi
    have apart : ¬ (slide+dataBase+216 ≤ slide+dataBase+576+i ∧
        slide+dataBase+576+i < slide+dataBase+216+8) := by omega
    simp only [first,store,apart,↓reduceIte]
    rw [Nat.add_assoc _ 576,placed rest m slide (i := 576+i) (by omega)]
    exact ⟨_,rfl,by change IteratorMapping.writable 3 = true; decide,
      by change IteratorMapping.readable 3 = true; decide⟩

private theorem stored {a n : Nat} (can : CanStore m a) (fit : n < 2^64) :
    read64 (store m a n) a = some n := by
  refine (gather (store m a n) a (writeLE 8 n) (CompactFields.width _ _) ?_).trans
    (congrArg some (CompactFields.little_write 8 n fit))
  intro i hi
  obtain ⟨c,hit,_,r⟩ := can i hi
  simp [readR,store,hi,hit,r]

private theorem unchanged {m' : Process} {a : Nat} (same : ∀ i, i < 8 → m' (a+i) = m (a+i)) :
    read64 m' a = read64 m a := by
  have eq : (List.range 8).mapM (fun i => readR m' (a+i)) =
      (List.range 8).mapM (fun i => readR m (a+i)) := by
    suffices ∀ ids : List Nat, (∀ i ∈ ids, i < 8) →
        ids.mapM (fun i => readR m' (a+i)) = ids.mapM (fun i => readR m (a+i)) from
      this _ fun _ hi => List.mem_range.mp hi
    intro ids
    induction ids with
    | nil => exact fun _ => rfl
    | cons i ids ih =>
      intro bound
      rw [List.mapM_cons,List.mapM_cons,ih (fun j hj => bound j (.tail _ hj)),readR,same _ (bound i (.head _))]
      rfl
  unfold read64
  rw [eq]

private theorem chain {α β : Type} {x : Option α} {y : α} {f : α → Option β} {out : Option β}
    (ok : x = some y) (rest : f y = out) : x.bind f = out := by rw [ok]; exact rest

private theorem jump {pc slot dst : Nat} {body : List Nat}
    (code : words m pc 3 = some body) (address : ContextStubs.stub pc body = some slot)
    (read : read64 m slot = some dst) : branch m pc = some dst := by
  unfold branch
  refine chain code ?_
  exact chain address read

theorem slots (rest : Completion) (h : Mapped m slide) (v : Valid slide)
    (data : slide+dataBase+0x80000 ≤ 2^64) (t : Targets) :
    Slots (overlay rest m slide t) slide t := by
  have keep := uninterrupted rest h t
  have code := loaded keep v
  obtain ⟨_,_,_,fz,fc,wz,wc⟩ := allowed rest m v data t
  have zero : read64 (overlay rest m slide t) (slide+dataBase+216) = some (zeroTarget slide t) := by
    refine (unchanged (m := first rest m slide t) (m' := overlay rest m slide t)
      (a := slide+dataBase+216) ?_).trans (stored wz fz)
    intro i hi
    unfold overlay store
    split
    · omega
    rfl
  have copy : read64 (overlay rest m slide t) (slide+dataBase+576) = some (copyTarget slide t) :=
    stored wc fc
  exact ⟨keep,code,ContextStubs.imports v data,zero,copy,
    jump code.bzero (ContextStubs.slots v).1 zero,
    jump code.memcpy (ContextStubs.slots v).2 copy⟩

end
end Fastpq.Security.ImportLink
