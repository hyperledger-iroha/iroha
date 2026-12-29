import FastpqDispatchMemoWords
import FastpqDispatchDigest

/-! The initialized arm of EntrypointHashMemo::get_or_try_compute.
The input is the memory observed at the LDAPR, including the word at
transaction + 504. The projection models the data-bearing stack slots,
the decision and the successful Result stores. Other private spills are
local variables. A miss stops at the cold branch, before serialization.

TODO: derive the publication invariant from the writer and the ARM memory
model, and derive the live, nonwrapping frame and call contracts from the
loaded node. The atomic observation is not a proof of synchronization. -/

-- Rust: crates/iroha_data_model/src/transaction/signed.rs::fn memoized_entrypoint_hash(
-- Rust: crates/iroha_data_model/src/transaction/signed.rs::fn get_or_try_compute(
namespace Fastpq.Security.DispatchMemo
open DispatchMemoWords
open DispatchNative (destination)
open DispatchCopy (Bytes word)
open DispatchCompare (read)
open DispatchDigest (pair copied)
open SourceAdmission (Hash)
set_option maxRecDepth 8192
set_option maxHeartbeats 700000

private def imm (w : Nat) := w / 1024 % 4096
private def mov (w : Nat) := w / 32 % 65536

/-- The branch immediates in this slice are positive except for the final
back edge. PCs refer to the member containing each local branch. -/
private def cond (pc w : Nat) := pc + 4 * (w / 32 % 2^19)
private def bit (pc w : Nat) := pc + 4 * (w / 32 % 2^14)

def Edges : Prop :=
  atomicStart[7]! = 0xb40001e8 ∧ atomicStart[11]! = 0x540001e0 ∧
  atomicStart[15]! / 2^24 = 0x54 ∧ atomicStart[15]! % 32 = 0 ∧
  cond (atomicStartPC+60) atomicStart[15]! = atomicReadPC ∧
  atomicRead[1]! = 0xf8bfc108 ∧
  destination (atomicReadPC+12) atomicRead[3]! = atomicReturnPC ∧
  onceGet[7]! / 2^24 = 0xb4 ∧ onceGet[7]! % 32 = 0 ∧
  cond (onceGetPC+28) onceGet[7]! = onceGetPC+44 ∧
  destination (onceGetPC+40) onceGet[10]! = onceGetPC+56 ∧
  destination (onceGetPC+52) onceGet[13]! = onceGetPC+56 ∧
  bit (memoStartPC+72) memoStart[18]! = memoStartPC+80 ∧
  destination (memoStartPC+76) memoStart[19]! = memoStartPC+132 ∧
  destination (memoStartPC+128) memoStart[32]! = memoJoinPC ∧
  bit (memoJoinPC+4) memoJoin[1]! = memoBackPC ∧
  destination (memoJoinPC+8) memoJoin[2]! = memoReturnPC ∧
  destination memoBackPC memoBack[0]! = memoReturnPC ∧
  memoForward[5]! = 0x94000000 ∧ memoStart[12]! = 0x94000000 ∧ onceGet[6]! = 0x94000000 ∧
  [memoForward[7]!,memoReturn[3]!,onceGet[17]!,atomicReturn[3]!] = List.replicate 4 0xd65f03c0

theorem edges : Edges := by unfold Edges; decide +kernel

/-- The low byte of W1 selects an ordering. CBZ and the first B.EQ
fall through. The second B.EQ reaches the LDAPR. Its X8 is reloaded
from the saved X0. The return slot is FP - 8. -/
def acquire (m : Bytes) (x0 w1 : Nat) : Option Nat := do
  let order := w1 % 256
  guard (order != 0 && order != imm atomicStart[10]! && order == imm atomicStart[14]!)
  guard (atomicRead.take 3 == [0xf94007e8,0xf8bfc108,0xf81f83a8] && atomicReturn[0]! == 0xf85f83a0)
  return word m x0

/-- OnceLock::get returns the stored pointer exactly on CBZ's taken
edge. A nonzero synchronization word produces the null niche. -/
def get (m : Bytes) (tx : Nat) : Option Nat := do
  let ptr := tx + imm memoForward[4]!
  let flag ← acquire m (ptr + imm onceGet[4]!) (mov onceGet[5]!)
  return if flag = 0 then ptr else 0

theorem get_eq (m : Bytes) (tx : Nat) :
    get m tx = some (if word m (tx+504) = 0 then tx+472 else 0) := by
  rfl

/-- The two 16-byte loads from X8 first spill to SP + 80 and SP + 96.
The caller receives unaligned stores to X9 + 1 and X9 + 17, followed
by a one-byte Result discriminant. The tag is not an Option tag. -/
def save (m : Bytes) (sp dst ptr : Nat) : Bytes :=
  let tmp := sp + 16 * imm memoStart[23]!
  let src := sp + 16 * imm memoStart[26]!
  let off := memoStart[27]! / 4096 % 512
  let out := pair (pair m tmp ptr) (dst+off) src
  fun a => if a = dst then UInt8.ofNat (mov memoStart[30]!) else out a

structure Frame (tx sp dst : Nat) : Prop where
  aligned : tx % 8 = 0
  fits : tx+512 ≤ 2^64 ∧ sp+640 ≤ 2^64 ∧ dst+96 ≤ 2^64
  input : sp+640 ≤ tx ∨ tx+512 ≤ sp
  result : sp+640 ≤ dst ∨ dst+96 ≤ sp
  separate : tx+512 ≤ dst ∨ dst+96 ≤ tx

theorem stores (m : Bytes) {tx sp dst} (frame : Frame tx sp dst) :
    let out := save m sp dst (tx+472)
    out dst = 255 ∧ read out (dst+1) = read m (tx+472) := by
  obtain ⟨_,_,_,_,_⟩ := frame
  let tmp := pair m (sp+80) (tx+472)
  let out := pair tmp (dst+1) (sp+80)
  change (if dst = dst then (255 : UInt8) else out dst) = 255 ∧
    read (fun a => if a = dst then 255 else out a) (dst+1) = _
  refine ⟨by simp,Eq.trans (b := read out (dst+1)) ?_
    ((copied tmp _ _ (by omega)).trans (copied m _ _ (by omega)))⟩
  apply Vector.ext
  intro i hi
  simp only [DispatchCompare.read, Vector.getElem_ofFn,show dst+1+i ≠ dst by omega,↓reduceIte]

/-- No payload loads occur before the test of the returned pointer.
The branch to slot 33 leaves this projection. On the hot arm the saved
closure flag is still 1, so the join takes the back edge at slot 103. -/
def run (m : Bytes) (tx sp dst : Nat) : Option Bytes := do
  let ptr ← get m tx
  guard (ptr != imm memoStart[16]!)
  guard (mov memoStart[10]! % 2 == 1)
  return save m sp dst ptr

theorem cold (m : Bytes) (tx sp dst : Nat) (miss : word m (tx+504) ≠ 0) :
    run m tx sp dst = none := by
  simp only [run,get_eq,miss,↓reduceIte]
  rfl

/-- Representation at the acquire observation. A cold reader has no
obligation on uninitialized bytes. The state and worker refer to one
linearization point of this transaction. -/
def view (m : Bytes) (tx : Nat) : Option Hash :=
  if word m (tx+504) = 0 then some (read m (tx+472)) else none

def Observed (b : NoritoProof.Bytes) (m : Bytes) (tx : Nat) : Prop :=
  ∃ s i, ExecutorMemo.Reached b s ∧ s.slots i = .idle ∧ s.memo = view m tx

/-- Expose the exact memory obligation. A miss is compatible with the
initial state for every possible payload. A hit requires precisely the
correct bytes. The converse uses an actual publication in the model. -/
theorem observed_iff (b : NoritoProof.Bytes) (m : Bytes) (tx : Nat) :
    Observed b m tx ↔
      (word m (tx+504) = 0 → read m (tx+472) = ExecutorEntry.entry b) := by
  constructor
  · rintro ⟨s,_,history,_,repr⟩ ready
    apply (ExecutorMemo.reached history).cached
    simpa only [view,ready,↓reduceIte] using repr
  · intro correct
    by_cases ready : word m (tx+504) = 0
    · obtain ⟨s,history,cached,_⟩ :=
        ExecutorMemo.warmed b 0 ⟨false,0,.ok ()⟩ (Or.inr rfl)
      refine ⟨ExecutorMemo.clone s,0,.copy history,rfl,?_⟩
      change s.memo = _
      simp only [cached,view,ready,↓reduceIte,correct ready]
    · refine ⟨ExecutorMemo.cold,0,.start,rfl,?_⟩
      simp only [ExecutorMemo.cold,view,ready,↓reduceIte]

theorem hot {b m tx sp dst} (obs : Observed b m tx) (frame : Frame tx sp dst)
    (ready : word m (tx+504) = 0) :
    ∃ out, run m tx sp dst = some out ∧ out dst = 255 ∧
      DispatchIdentity.Hit b (read out (dst+1)) ∧ read out (dst+1) = ExecutorEntry.entry b := by
  obtain ⟨s,i,history,idle,repr⟩ := obs
  simp only [view,ready,↓reduceIte] at repr
  obtain ⟨tag,data⟩ := stores m frame
  refine ⟨save m sp dst (tx+472),?_,tag,?_⟩
  · simp only [run,get_eq,ready,↓reduceIte]
    change ((do guard (tx+472 != 0); pure (save m sp dst (tx+472))) : Option Bytes) = _
    simp [guard]
  · rw [data]
    have hit : DispatchIdentity.Hit b (read m (tx+472)) := by
      refine ⟨s,i,.begin .get,ExecutorMemo.update s i ⟨s.memo,.idle,.hash (read m (tx+472))⟩,history,?_⟩
      rw [ExecutorMemo.step,idle,repr]
      rfl
    exact ⟨hit,DispatchIdentity.value hit⟩

#print axioms edges
#print axioms get_eq
#print axioms stores
#print axioms cold
#print axioms observed_iff
#print axioms hot
end Fastpq.Security.DispatchMemo
