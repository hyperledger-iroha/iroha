import FastpqCaptureLoading

/-! The execution-effect loop requests one slot per segment before
verification. In rustc 1.99.1, Vec::push delegates to push_mut, which
calls grow_one at capacity. With space left it writes the element at
ptr.add(len) and then increments the length. Here each element is the
transparent [u8; 32] commitment. The existing linked layout puts the
capacity, pointer and length at offsets 0, 8 and 16.

The model starts with storage for a successful allocation and a separate
header. No byte of the unused capacity needs to be initialized. -/

-- Rust: crates/fastpq_prover/src/backend/compact_bundle/execution_effect.rs::fn verify(
-- Rust: crates/iroha_data_model/src/fastpq/commitment.rs::pub struct FastpqCommitmentV1(
namespace Fastpq.Security.BundleRootStore
open ReturnBytes (Memory Has)
open ReportMemory (overlay placed)
open DecoderRefinement (writeLE)
open DecodedHeap (header)
set_option maxHeartbeats 1400000
set_option maxRecDepth 16384

structure Layout (slot ptr cap : Nat) : Prop where
  aligned : slot % 8 = 0
  slotPos : 0 < slot
  slotEnd : slot+24 ≤ 2^64
  nonnull : 0 < ptr
  word : ptr < 2^64
  size : 32*cap < 2^63
  bound : ptr+32*cap ≤ 2^64
  separate : ReturnBytes.Apart slot 24 ptr (32*cap)

structure Stored (m : Memory) (slot ptr cap : Nat) (roots : List Nat) : Prop where
  layout : Layout slot ptr cap
  header : DecodedHeap.header m slot = some ⟨ptr,roots.length,cap⟩
  «prefix» : Has m ptr (roots.flatMap (writeLE 32))
  size : roots.length ≤ cap
  fits : ∀ x ∈ roots, x < 2^256

variable {m z : Memory} {slot ptr cap root : Nat} {roots : List Nat}

theorem width (xs : List Nat) : (xs.flatMap (writeLE 32)).length = 32*xs.length := by
  induction xs with
  | nil => rfl
  | cons x xs ih =>
    rw [List.flatMap_cons,List.length_append,ih,List.length_cons,
      show (writeLE 32 x).length = 32 from rfl]
    omega

/-- RawVec has supplied the pointer. Write the descriptor with length zero. -/
def «initialize» (m : Memory) (slot ptr cap : Nat) : Memory :=
  HeapWrite.write m ⟨slot,1,32,⟨ptr,0,cap⟩⟩

theorem initialized (m : Memory) (layout : Layout slot ptr cap) :
    Stored («initialize» m slot ptr cap) slot ptr cap [] := by
  refine ⟨layout,?_,by simp [Has],Nat.zero_le _,by simp⟩
  apply (HeapWrite.header_iff _ ⟨slot,1,32,⟨ptr,0,cap⟩⟩).mpr
  have bound := layout.size
  exact ⟨⟨show cap < 2^64 by omega,layout.word,show 0 < 2^64 by decide⟩,placed m slot _⟩

theorem untouched (m : Memory) (slot ptr cap p : Nat) (away : p < slot ∨ slot+24 ≤ p) :
    «initialize» m slot ptr cap p = m p := by
  simp only [«initialize»,HeapWrite.write,overlay,HeapWrite.width]
  split <;> first | rfl | omega

/-- Other parts of the process may change between two pushes. -/
theorem transport (ok : Stored m slot ptr cap roots)
    (same : ∀ p, ((slot ≤ p ∧ p < slot+24) ∨ (ptr ≤ p ∧ p < ptr+32*cap)) → z p = m p) :
    Stored z slot ptr cap roots := by
  refine ⟨ok.layout,?_,?_,ok.size,ok.fits⟩
  · let q : DecodedHeap.Request := ⟨slot,1,32,⟨ptr,roots.length,cap⟩⟩
    obtain ⟨fits,bytes⟩ := (HeapWrite.header_iff m q).mp ok.header
    refine (HeapWrite.header_iff z q).mpr ⟨fits,?_⟩
    intro i b hi
    have len := (List.getElem?_eq_some_iff.mp hi).choose
    rw [HeapWrite.width] at len
    exact (same (slot+i) (.inl (by omega))).trans (bytes i b hi)
  · intro i b hi
    have len := (List.getElem?_eq_some_iff.mp hi).choose
    rw [width] at len
    have room := ok.size
    exact (same (ptr+i) (.inr (by omega))).trans (ok.prefix i b hi)

/-- The stores occur in Rust order. The allocation remains fixed.
A full buffer falls outside this branch and would require grow_one. -/
def write (m : Memory) (slot ptr len root : Nat) : Memory :=
  let next := overlay m (ptr+32*len) (writeLE 32 root)
  overlay next (slot+16) (writeLE 8 (len+1))

def push (m : Memory) (slot root : Nat) : Option Memory := do
  let h ← header m slot
  guard (h.length < h.capacity)
  return write m slot h.pointer h.length root

theorem branch (ok : Stored m slot ptr cap roots) (root : Nat) :
    push m slot root = if roots.length < cap then
      some (write m slot ptr roots.length root) else none := by
  simp only [push,ok.header,bind,Option.bind_some]
  split <;> simp_all [guard]

theorem outside (m : Memory) (slot ptr len root p : Nat)
    (slotOff : p < slot+16 ∨ slot+24 ≤ p)
    (dataOff : p < ptr+32*len ∨ ptr+32*(len+1) ≤ p) :
    write m slot ptr len root p = m p := by
  simp only [write,overlay,show (writeLE 32 root).length = 32 from rfl,
    show (writeLE 8 (len+1)).length = 8 from rfl]
  split <;> first | omega | split <;> first | omega | rfl

private theorem preserveWord {base n : Nat}
    (h : ReportDrop.word m base = some n)
    (same : ∀ i, i < 8 → z (base+i) = m (base+i)) :
    ReportDrop.word z base = some n := by
  obtain ⟨fit,bytes⟩ := (HeapWrite.word_iff ..).mp h
  refine (HeapWrite.word_iff ..).mpr ⟨fit,?_⟩
  intro i b hi
  exact (same i (List.getElem?_eq_some_iff.mp hi).choose).trans (bytes i b hi)

theorem pushed (ok : Stored m slot ptr cap roots) (room : roots.length < cap)
    (fit : root < 2^256) :
    ∃ z, push m slot root = some z ∧ Stored z slot ptr cap (roots ++ [root]) ∧
      (∀ p, (p < slot+16 ∨ slot+24 ≤ p) →
        (p < ptr+32*roots.length ∨ ptr+32*(roots.length+1) ≤ p) → z p = m p) := by
  let len := roots.length
  let tail := ptr+32*len
  let after := overlay m tail (writeLE 32 root)
  have apart := ok.layout.separate
  unfold ReturnBytes.Apart at apart
  have bytes := ok.layout.size
  have rootWidth : (writeLE 32 root).length = 32 := rfl
  have wordWidth : (writeLE 8 (len+1)).length = 8 := rfl
  have changed := outside m slot ptr len root
  refine ⟨write m slot ptr len root,by simp [branch ok,room,len],?_,changed⟩
  refine ⟨ok.layout,?_,?_,by rw [List.length_append,List.length_singleton]; omega,?_⟩
  · obtain ⟨capacity,address,_⟩ := (DecodedHeap.header_iff ..).mp ok.header
    apply (DecodedHeap.header_iff ..).mpr
    refine ⟨preserveWord capacity ?_,preserveWord address ?_,?_⟩
    · intro i hi
      apply changed
      · omega
      · unfold len; omega
    · intro i hi
      apply changed
      · omega
      · unfold len; omega
    · rw [List.length_append,List.length_singleton]
      exact (HeapWrite.word_iff ..).mpr ⟨show roots.length+1 < 2^64 by omega,placed after _ _⟩
  · rw [List.flatMap_append,List.flatMap_cons,List.flatMap_nil,List.append_nil]
    apply ReportMemory.retained
    · apply ReturnBytes.has_append
      · apply ReportMemory.retained _ _ _ _ _ ok.prefix
        rw [width]
        exact Or.inl (Nat.le_refl _)
      · rw [width]
        exact placed m _ _
    · rw [List.length_append,width,rootWidth,wordWidth]
      unfold ReturnBytes.Apart; omega
  · simp only [List.forall_mem_append,List.forall_mem_singleton]
    exact ⟨ok.fits,fit⟩

end Fastpq.Security.BundleRootStore
