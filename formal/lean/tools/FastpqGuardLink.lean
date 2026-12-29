import FastpqGuardText
import FastpqBorrowedLink

/-! Map all ten validation routines and their referenced bytes in the
same file-backed image as the signing-key constructor. The caller can
choose every other file byte and the prior contents of memory. -/
namespace Fastpq.Security.GuardLink
open GuardText
open NoritoProof (Bytes)
open IteratorMapping (Completion Process readX readR fetch)
open ScalarLink (Valid base span)
open ContextLink (words)
set_option maxRecDepth 16384
set_option maxHeartbeats 2800000

def Captured (p : Nat) :=
  (0x1007016dc ≤ p ∧ p < 0x100701cf8) ∨
  (0x1007a6d18 ≤ p ∧ p < 0x1007a6f20) ∨
  (0x100a99134 ≤ p ∧ p < 0x100a99d94) ∨
  (0x101227a00 ≤ p ∧ p < 0x101227a10) ∨
  (0x101228160 ≤ p ∧ p < 0x101228170) ∨
  (0x1014dce90 ≤ p ∧ p < 0x1014dceb0) ∨
  (0x1014dfb48 ≤ p ∧ p < 0x1014dfc38) ∨
  (0x1014dfc58 ≤ p ∧ p < 0x1014dfc80)
  deriving Decidable

def fixed (p : Nat) : UInt8 :=
  if p < pow58Entry then AffineLink.extract fromBytes (p-fromBytesEntry) else
  if p < squareNEntry then AffineLink.extract pow58 (p-pow58Entry) else
  if p < toBytesEntry then AffineLink.extract squareN (p-squareNEntry) else
  if p < productEntry then AffineLink.extract toBytes (p-toBytesEntry) else
  if p < validateEntry then AffineLink.extract product (p-productEntry) else
  if p < preimageEntry then AffineLink.extract validate (p-validateEntry) else
  if p < strictEntry then AffineLink.extract preimage (p-preimageEntry) else
  if p < canonicalEntry then AffineLink.extract strict (p-strictEntry) else
  if p < rootEntry then AffineLink.extract canonical (p-canonicalEntry) else
  if p < oneEntry then AffineLink.extract root (p-rootEntry) else
  if p < weightsEntry then one[p-oneEntry]?.getD 0 else
  if p < negativeEntry then weights[p-weightsEntry]?.getD 0 else
  if p < slopeEntry then negative[p-negativeEntry]?.getD 0 else
  if p < unitEntry then slope[p-slopeEntry]?.getD 0 else
  if p < curveEntry then unit[p-unitEntry]?.getD 0 else
  if p < zeroEntry then curve[p-curveEntry]?.getD 0 else
  if p < differenceEntry then zero[p-zeroEntry]?.getD 0 else
  if p < coefficientEntry then difference[p-differenceEntry]?.getD 0 else
  if p < correctionEntry then coefficient[p-coefficientEntry]?.getD 0 else
  correction[p-correctionEntry]?.getD 0

theorem inside {p : Nat} (ok : Captured p) : base ≤ p ∧ p < base+span := by
  unfold Captured at ok
  unfold base span
  omega

theorem disjoint {p : Nat} (ok : Captured p) :
    ¬ ScalarLink.Captured p ∧ ¬ WideLink.Captured p ∧ ¬ AffineLink.Captured p ∧
    ¬ ChallengeLink.Captured p ∧ ¬ ContextLink.Captured p ∧ ¬ ImportLink.Captured p ∧ ¬ GroupLink.Captured p ∧ ¬ BorrowedLink.Captured p := by
  unfold Captured at ok
  unfold ScalarLink.Captured WideLink.Captured AffineLink.Captured AffineLink.saveEntry
    ChallengeLink.Captured ContextLink.Captured ImportLink.Captured ScalarLink.entry ScalarLink.target
    WideLink.entry AffineLink.entry ChallengeLink.entry ChallengeLink.iv
    ContextUpdate.entry ContextPad.entry CompressCode.entry CompressCode.table
    ContextStubs.zeroPC ContextStubs.copyPC ContextStubs.helper ImportLink.zeroEntry ImportLink.copyEntry
    GroupLink.Captured GroupLink.finish GroupText.entry GroupText.table
    BorrowedLink.Captured BorrowedLink.entry BorrowedLink.wrapper KeyText.entry
  refine ⟨?_,?_,?_,?_,?_,?_,?_,?_⟩ <;> omega

def install (rest : Completion) : Completion := fun i =>
  if Captured (base+i) then fixed (base+i) else rest i

def load (rest : Completion) (prior : Process) (slide : Nat) : Process :=
  BorrowedLink.load (install rest) prior slide

def Mapped (m : Process) (slide : Nat) : Prop :=
  BorrowedLink.Mapped m slide ∧
    ∀ p, Captured p → m (slide+p) = some ⟨fixed p,5,some (p-base)⟩

variable {slide : Nat} {m : Process}

theorem mapped (rest : Completion) (prior : Process) (v : Valid slide) :
    Mapped (load rest prior slide) slide := by
  refine ⟨BorrowedLink.mapped _ _ v,fun p cap => ?_⟩
  have aligned := v.1
  have bounds := inside cap
  have idx : ((slide+p)/16384-(slide+base)/16384)*16384+(slide+p)%16384 = p-base := by
    unfold base at *; omega
  have pages : (slide+base)/16384 ≤ (slide+p)/16384 ∧
      (slide+p)/16384 < (slide+base)/16384 + span/16384 := by
    unfold base span at *; omega
  have size : p-base < span := by omega
  obtain ⟨hs,hw,ha,hc,hk,hi,hg,hb⟩ := disjoint cap
  simp only [load,BorrowedLink.load,GroupLink.load,ImportLink.load,ContextLink.load,ChallengeLink.load,AffineLink.load,WideLink.load,
    ScalarLink.load,ScalarLink.layout,idx,pages,and_self,size,↓reduceIte,Nat.zero_add,
    ScalarLink.disk,WideLink.install,AffineLink.install,ChallengeLink.install,ContextLink.install,
    ImportLink.install,GroupLink.install,BorrowedLink.install,install,Nat.add_sub_of_le bounds.1,hs,hw,ha,hc,hk,hi,hg,hb,cap]

theorem preserved (h : Mapped m slide) {m' : Process}
    (writes : ∀ p c, m p = some c → IteratorMapping.writable c.perm = false → m' p = m p) :
    Mapped m' slide := by
  refine ⟨BorrowedLink.preserved h.1 writes,fun p hp => ?_⟩
  rw [writes _ _ (h.2 p hp) (by simp [IteratorMapping.writable]),h.2 p hp]

theorem boundImports (rest : Completion) (h : Mapped m slide) (t : ImportLink.Targets) :
    Mapped (ImportLink.overlay rest m slide t) slide :=
  ⟨BorrowedLink.boundImports rest h.1 t,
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
  fromBytesRead : words m (slide+fromBytesEntry) 59 = some fromBytes
  pow58Read : words m (slide+pow58Entry) 130 = some pow58
  squareNRead : words m (slide+squareNEntry) 97 = some squareN
  toBytesRead : words m (slide+toBytesEntry) 105 = some toBytes
  productRead : words m (slide+productEntry) 130 = some product
  validateRead : words m (slide+validateEntry) 68 = some validate
  preimageRead : words m (slide+preimageEntry) 169 = some preimage
  strictRead : words m (slide+strictEntry) 370 = some strict
  canonicalRead : words m (slide+canonicalEntry) 77 = some canonical
  rootRead : words m (slide+rootEntry) 108 = some root

theorem code (h : Mapped m slide) (v : Valid slide) : Code m slide := by
  constructor
  · exact slice h v fromBytesEntry 59 (by decide) (by decide)
      (by unfold fromBytesEntry Captured; intros; omega)
  · exact slice h v pow58Entry 130 (by decide) (by decide)
      (by unfold pow58Entry Captured; intros; omega)
  · exact slice h v squareNEntry 97 (by decide) (by decide)
      (by unfold squareNEntry Captured; intros; omega)
  · exact slice h v toBytesEntry 105 (by decide) (by decide)
      (by unfold toBytesEntry Captured; intros; omega)
  · exact slice h v productEntry 130 (by decide) (by decide)
      (by unfold productEntry Captured; intros; omega)
  · exact slice h v validateEntry 68 (by decide) (by decide)
      (by unfold validateEntry Captured; intros; omega)
  · exact slice h v preimageEntry 169 (by decide) (by decide)
      (by unfold preimageEntry Captured; intros; omega)
  · exact slice h v strictEntry 370 (by decide) (by decide)
      (by unfold strictEntry Captured; intros; omega)
  · exact slice h v canonicalEntry 77 (by decide) (by decide)
      (by unfold canonicalEntry Captured; intros; omega)
  · exact slice h v rootEntry 108 (by decide) (by decide)
      (by unfold rootEntry Captured; intros; omega)

structure Literals (m : Process) (slide : Nat) : Prop where
  oneRead : literal m (slide+oneEntry) 16 = some (one.map UInt8.toNat)
  weightsRead : literal m (slide+weightsEntry) 16 = some (weights.map UInt8.toNat)
  negativeRead : literal m (slide+negativeEntry) 32 = some (negative.map UInt8.toNat)
  slopeRead : literal m (slide+slopeEntry) 40 = some (slope.map UInt8.toNat)
  unitRead : literal m (slide+unitEntry) 40 = some (unit.map UInt8.toNat)
  curveRead : literal m (slide+curveEntry) 40 = some (curve.map UInt8.toNat)
  zeroRead : literal m (slide+zeroEntry) 40 = some (zero.map UInt8.toNat)
  differenceRead : literal m (slide+differenceEntry) 40 = some (difference.map UInt8.toNat)
  coefficientRead : literal m (slide+coefficientEntry) 40 = some (coefficient.map UInt8.toNat)
  correctionRead : literal m (slide+correctionEntry) 40 = some (correction.map UInt8.toNat)

theorem literals (h : Mapped m slide) : Literals m slide := by
  constructor
  · exact readLiteral h oneEntry 16
      (by unfold oneEntry Captured; intros; omega)
  · exact readLiteral h weightsEntry 16
      (by unfold weightsEntry Captured; intros; omega)
  · exact readLiteral h negativeEntry 32
      (by unfold negativeEntry Captured; intros; omega)
  · exact readLiteral h slopeEntry 40
      (by unfold slopeEntry Captured; intros; omega)
  · exact readLiteral h unitEntry 40
      (by unfold unitEntry Captured; intros; omega)
  · exact readLiteral h curveEntry 40
      (by unfold curveEntry Captured; intros; omega)
  · exact readLiteral h zeroEntry 40
      (by unfold zeroEntry Captured; intros; omega)
  · exact readLiteral h differenceEntry 40
      (by unfold differenceEntry Captured; intros; omega)
  · exact readLiteral h coefficientEntry 40
      (by unfold coefficientEntry Captured; intros; omega)
  · exact readLiteral h correctionEntry 40
      (by unfold correctionEntry Captured; intros; omega)

end Fastpq.Security.GuardLink
