import FastpqGuardDalekText

/-! Install diagnostic code and literals in the same executable
image and file offset space as the validator. -/
namespace Fastpq.Security.GuardDalekLink
open GuardDalekText
open NoritoProof (Bytes)
open IteratorMapping (Completion Process readX readR fetch)
open ScalarLink (Valid base span)
open ContextLink (words)
set_option maxRecDepth 16384
set_option maxHeartbeats 2800000

def Captured (p : Nat) :=
  (0x100f2e1d8 ≤ p ∧ p < 0x100f2e324) ∨
  (0x100f2e768 ≤ p ∧ p < 0x100f2e9e4) ∨
  (0x100f309c0 ≤ p ∧ p < 0x100f309d4) ∨
  (0x100f329dc ≤ p ∧ p < 0x100f32c70) ∨
  (0x1015a22d0 ≤ p ∧ p < 0x1015a22e0) ∨
  (0x1015a23a0 ≤ p ∧ p < 0x1015a23c0) ∨
  (0x1015a2460 ≤ p ∧ p < 0x1015a2480) ∨
  (0x1015a2488 ≤ p ∧ p < 0x1015a24b0)
  deriving Decidable

def fixed (p : Nat) : UInt8 :=
  if p < smallOrderEntry then AffineLink.extract decompress (p-decompressEntry) else
  if p < blackBoxEntry then AffineLink.extract smallOrder (p-smallOrderEntry) else
  if p < step1Entry then AffineLink.extract blackBox (p-blackBoxEntry) else
  if p < biasEntry then AffineLink.extract step1 (p-step1Entry) else
  if p < unitEntry then bias[p-biasEntry]?.getD 0 else
  if p < identityEntry then unit[p-unitEntry]?.getD 0 else
  if p < curveEntry then identity[p-identityEntry]?.getD 0 else
  curve[p-curveEntry]?.getD 0

theorem inside {p : Nat} (ok : Captured p) : base ≤ p ∧ p < base+span := by
  unfold Captured at ok
  unfold base span
  omega

theorem disjoint {p : Nat} (ok : Captured p) :
    ¬ ScalarLink.Captured p ∧ ¬ WideLink.Captured p ∧ ¬ AffineLink.Captured p ∧
    ¬ ChallengeLink.Captured p ∧ ¬ ContextLink.Captured p ∧ ¬ ImportLink.Captured p ∧ ¬ GroupLink.Captured p ∧ ¬ BorrowedLink.Captured p ∧ ¬ GuardLink.Captured p := by
  unfold Captured at ok
  unfold ScalarLink.Captured WideLink.Captured AffineLink.Captured AffineLink.saveEntry
    ChallengeLink.Captured ContextLink.Captured ImportLink.Captured ScalarLink.entry ScalarLink.target
    WideLink.entry AffineLink.entry ChallengeLink.entry ChallengeLink.iv
    ContextUpdate.entry ContextPad.entry CompressCode.entry CompressCode.table
    ContextStubs.zeroPC ContextStubs.copyPC ContextStubs.helper ImportLink.zeroEntry ImportLink.copyEntry
    GroupLink.Captured GroupLink.finish GroupText.entry GroupText.table
    BorrowedLink.Captured BorrowedLink.entry BorrowedLink.wrapper KeyText.entry GuardLink.Captured
  refine ⟨?_,?_,?_,?_,?_,?_,?_,?_,?_⟩ <;> omega

def install (rest : Completion) : Completion := fun i =>
  if Captured (base+i) then fixed (base+i) else rest i

def load (rest : Completion) (prior : Process) (slide : Nat) : Process :=
  GuardLink.load (install rest) prior slide

def Mapped (m : Process) (slide : Nat) : Prop :=
  GuardLink.Mapped m slide ∧
    ∀ p, Captured p → m (slide+p) = some ⟨fixed p,5,some (p-base)⟩

variable {slide : Nat} {m : Process}

theorem mapped (rest : Completion) (prior : Process) (v : Valid slide) :
    Mapped (load rest prior slide) slide := by
  refine ⟨GuardLink.mapped _ _ v,fun p cap => ?_⟩
  have aligned := v.1
  have bounds := inside cap
  have idx : ((slide+p)/16384-(slide+base)/16384)*16384+(slide+p)%16384 = p-base := by
    unfold base at *; omega
  have pages : (slide+base)/16384 ≤ (slide+p)/16384 ∧
      (slide+p)/16384 < (slide+base)/16384 + span/16384 := by
    unfold base span at *; omega
  have size : p-base < span := by omega
  obtain ⟨hs,hw,ha,hc,hk,hi,hg,hb,hv⟩ := disjoint cap
  simp only [load,GuardLink.load,BorrowedLink.load,GroupLink.load,ImportLink.load,ContextLink.load,ChallengeLink.load,AffineLink.load,WideLink.load,
    ScalarLink.load,ScalarLink.layout,idx,pages,and_self,size,↓reduceIte,Nat.zero_add,
    ScalarLink.disk,WideLink.install,AffineLink.install,ChallengeLink.install,ContextLink.install,
    ImportLink.install,GroupLink.install,BorrowedLink.install,GuardLink.install,install,Nat.add_sub_of_le bounds.1,hs,hw,ha,hc,hk,hi,hg,hb,hv,cap]

theorem preserved (h : Mapped m slide) {m' : Process}
    (writes : ∀ p c, m p = some c → IteratorMapping.writable c.perm = false → m' p = m p) :
    Mapped m' slide := by
  refine ⟨GuardLink.preserved h.1 writes,fun p hp => ?_⟩
  rw [writes _ _ (h.2 p hp) (by simp [IteratorMapping.writable]),h.2 p hp]

theorem boundImports (rest : Completion) (h : Mapped m slide) (t : ImportLink.Targets) :
    Mapped (ImportLink.overlay rest m slide t) slide :=
  ⟨GuardLink.boundImports rest h.1 t,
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

def literal (proc : Process) (addr n : Nat) :=
  (List.range n).mapM fun i => readR proc (addr+i)

private theorem readLiteral (h : Mapped m slide) (addr n : Nat)
    (inside : ∀ p, addr ≤ p → p < addr+n → Captured p) :
    literal m (slide+addr) n = some ((List.range n).map fun i => (fixed (addr+i)).toNat) := by
  apply scan
  intro i hi
  have idx := List.mem_range.mp hi
  rw [Nat.add_assoc]
  exact (byte h _ (inside _ (by omega) (by omega))).2

structure Code (m : Process) (slide : Nat) : Prop where
  decompressRead : words m (slide+decompressEntry) 83 = some decompress
  smallOrderRead : words m (slide+smallOrderEntry) 159 = some smallOrder
  blackBoxRead : words m (slide+blackBoxEntry) 5 = some blackBox
  step1Read : words m (slide+step1Entry) 165 = some step1

theorem code (h : Mapped m slide) (v : Valid slide) : Code m slide := by
  constructor
  · exact slice h v decompressEntry 83 (by decide) (by decide)
      (by unfold decompressEntry Captured; intros; omega)
  · exact slice h v smallOrderEntry 159 (by decide) (by decide)
      (by unfold smallOrderEntry Captured; intros; omega)
  · exact slice h v blackBoxEntry 5 (by decide) (by decide)
      (by unfold blackBoxEntry Captured; intros; omega)
  · exact slice h v step1Entry 165 (by decide) (by decide)
      (by unfold step1Entry Captured; intros; omega)

structure Literals (m : Process) (slide : Nat) : Prop where
  biasRead : literal m (slide+biasEntry) 16 = some (bias.map UInt8.toNat)
  unitRead : literal m (slide+unitEntry) 32 = some (unit.map UInt8.toNat)
  identityRead : literal m (slide+identityEntry) 32 = some (identity.map UInt8.toNat)
  curveRead : literal m (slide+curveEntry) 40 = some (curve.map UInt8.toNat)

theorem literals (h : Mapped m slide) : Literals m slide := by
  constructor
  · exact readLiteral h biasEntry 16
      (by unfold biasEntry Captured; intros; omega)
  · exact readLiteral h unitEntry 32
      (by unfold unitEntry Captured; intros; omega)
  · exact readLiteral h identityEntry 32
      (by unfold identityEntry Captured; intros; omega)
  · exact readLiteral h curveEntry 40
      (by unfold curveEntry Captured; intros; omega)

end Fastpq.Security.GuardDalekLink
