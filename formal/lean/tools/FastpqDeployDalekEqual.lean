import FastpqDeployDalekMemory
import FastpqDeployDalekSlots

/-! Relational byte memory for two runs of the deployed interpreter.
A marked byte has equal observations in both runs, including the
possibility that neither run has initialized the byte. Readiness is
tracked separately. External literal reads use the same image. -/
namespace Fastpq.Security.DeployDalekFlow
open DeployDalekMachine (Mem write store load bytes)
open DeployDalekMemory (Ready)
open DeployDalekAbstract (mask field covered marked)
open NoritoProof (Bytes)
local notation "readByte" => DeployDalekMachine.read
set_option maxRecDepth 16000
set_option maxHeartbeats 400000

def Equal (bits : Nat) (m n : Mem) : Prop :=
  m.size = 2560 ∧ n.size = 2560 ∧
    ∀ i, bits.testBit i = true → readByte m i = readByte n i

/-- Initialize the marks of a common store. An untracked source
clears all affected marks and leaves every other mark unchanged. -/
def mark (bits p width : Nat) (clean : Bool) :=
  if clean then bits ||| mask p width else bits ^^^ (bits &&& mask p width)

theorem markBit (bits p width : Nat) (clean : Bool) (i : Nat) :
    (mark bits p width clean).testBit i =
      if p ≤ i ∧ i < p+width then clean else bits.testBit i := by
  cases clean <;> simp only [mark,Bool.false_eq_true,↓reduceIte,Nat.testBit_or,
    Nat.testBit_xor,Nat.testBit_and,marked]
  all_goals
    split <;> rename_i h <;> simp only [h,decide_false] <;>
      cases bits.testBit i <;> rfl

variable {bits : Nat} {m n : Mem}

private theorem beyond (m n : Mem) (hm : m.size = n.size) (i : Nat) (hi : m.size ≤ i) :
    readByte m i = readByte n i := by
  simp only [DeployDalekMachine.read,← hm,Nat.not_lt.mpr hi,↓reduceIte]

theorem Equal.outside (e : Equal bits m n) (i : Nat) (hi : 2560 ≤ i) :
    readByte m i = readByte n i :=
  beyond m n (e.1.trans e.2.1.symm) i (by rw [e.1];exact hi)

theorem Equal.range (e : Equal bits m n) (p width : Nat)
    (ok : 2560 ≤ p ∨ field bits p width = 2^width-1) (i : Nat) (hi : i < width) :
    readByte m (p+i) = readByte n (p+i) := by
  rcases ok with hi'|h
  · exact e.outside _ (by omega)
  · exact e.2.2 _ (covered bits p width h i hi)

theorem Equal.load (e : Equal bits m n) (p width : Nat)
    (ok : 2560 ≤ p ∨ field bits p width = 2^width-1) :
    load m p width = load n p width :=
  DeployDalekMemory.loadEq _ _ _ _ (e.range p width ok)

theorem Equal.bytes (e : Equal bits m n) (p width : Nat)
    (ok : 2560 ≤ p ∨ field bits p width = 2^width-1) :
    bytes m p width = bytes n p width := by
  unfold DeployDalekMachine.bytes
  apply List.map_congr_left
  intro i hi
  rw [e.range p width ok i (List.mem_range.mp hi)]

/-- The same write gives equal bytes throughout the written interval
even when the write is clipped at the end of the private frame. -/
private theorem inside (m n : Mem) (same : m.size = n.size) (p i : Nat)
    (left : p ≤ i) (data : Bytes) (right : i < p+data.length) :
    readByte (write m p data) i = readByte (write n p data) i := by
  have rev (xs : Bytes) (h : i < p+xs.reverse.length) :
      readByte (write m p xs.reverse) i = readByte (write n p xs.reverse) i := by
    induction xs with
    | nil => simp only [List.reverse_nil,List.length_nil,Nat.add_zero] at h;omega
    | cons x xs ih =>
      simp only [List.reverse_cons,List.length_append,List.length_singleton] at h
      rw [List.reverse_cons,DeployDalekMemory.writeSnoc,DeployDalekMemory.writeSnoc]
      by_cases pos : p+xs.reverse.length = i
      · subst i
        by_cases fit : p+xs.reverse.length < m.size
        · rw [DeployDalekMemory.setRead _ _ _ (by rw [DeployDalekMemory.writeSize];exact fit),
            DeployDalekMemory.setRead _ _ _ (by rw [DeployDalekMemory.writeSize,← same];exact fit)]
        · apply beyond
          · simp only [Array.size_setIfInBounds,DeployDalekMemory.writeSize,same]
          · rw [Array.size_setIfInBounds,DeployDalekMemory.writeSize];omega
      · rw [DeployDalekMemory.setOther _ _ _ _ pos,DeployDalekMemory.setOther _ _ _ _ pos]
        exact ih (by omega)
  simpa only [List.reverse_reverse] using rev data.reverse (by rw [List.reverse_reverse];exact right)

theorem Equal.store (e : Equal bits m n) (p width x y : Nat) (clean : Bool)
    (h : clean = true → x = y) :
    Equal (mark bits p width clean) (store m p width x) (store n p width y) := by
  refine ⟨(DeployDalekMemory.storeSize ..).trans e.1,
    (DeployDalekMemory.storeSize ..).trans e.2.1,?_⟩
  intro i hi
  rw [markBit] at hi
  split at hi
  · rename_i hit
    rw [h hi,DeployDalekMemory.storeEq,DeployDalekMemory.storeEq]
    exact inside m n (e.1.trans e.2.1.symm) p i hit.1 _
      (by rw [CompactFields.width];exact hit.2)
  · have miss : i < p ∨ p+width ≤ i := by omega
    rw [DeployDalekMemory.kept _ _ _ _ _ miss,DeployDalekMemory.kept _ _ _ _ _ miss]
    exact e.2.2 i hi

theorem written (m n : Mem) (p : Nat) (data : Bytes) (hm : m.size = 2560)
    (hn : n.size = 2560) (fit : p+data.length ≤ 2560) :
    Equal (mask p data.length) (write m p data) (write n p data) ∧
    Ready (write m p data) p data.length ∧ Ready (write n p data) p data.length := by
  refine ⟨⟨(DeployDalekMemory.writeSize ..).trans hm,
    (DeployDalekMemory.writeSize ..).trans hn,?_⟩,
    DeployDalekMemory.written _ _ _ (by rw [hm];exact fit),
    DeployDalekMemory.written _ _ _ (by rw [hn];exact fit)⟩
  intro i hi
  rw [marked,decide_eq_true_eq] at hi
  exact inside m n (hm.trans hn.symm) p i hi.1 _ hi.2

#print axioms markBit
#print axioms beyond
#print axioms Equal.outside
#print axioms Equal.range
#print axioms Equal.load
#print axioms Equal.bytes
#print axioms inside
#print axioms Equal.store
#print axioms written
end Fastpq.Security.DeployDalekFlow
