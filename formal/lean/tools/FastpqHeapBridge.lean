import FastpqHeapBuild
import FastpqHeapWrite
import FastpqDecodeMoves

/-! Assemble the retained vector headers at their producer slots. Read
them back after the linked copy sequence and retire their backing stores.
The allocator supplies addresses. The proof supplies the other two words
of each Vec and the program determines where each descriptor is read. -/
namespace Fastpq.Security.HeapBridge
open HeapPlan HeapBuild
open DecodedHeap (Request header released)
open BodyArguments (entrySP proofSlot)
open ReturnBytes (Memory)
open ProofArrays (DeepProof)
set_option maxRecDepth 8192
set_option maxHeartbeats 1400000

def dst (a : Address) (d : DeepProof) := requests (base proofSlot) (items a d)

def origin (p : Nat) :=
  if entrySP ≤ p then p
  else
    let x := DecodeMoves.piece (DecodeMoves.owner (p-proofSlot))
    x.src + (p-x.dst)

def relocate (q : Request) := {q with slot := origin q.slot}
def src (a : Address) (d : DeepProof) := (dst a d).map relocate

def build (m : Memory) (a : Address) (d : DeepProof) :=
  DecodeMoves.execute DecodeMoves.allMoves (HeapWrite.store m (src a d))

def Slot (p : Nat) :=
  entrySP ≤ p ∨ ∃ t ∈ DecodedRecipe.proof ++ DecodedRecipe.plans, p = proofSlot+t.field.offset

private def high : Item → Prop
  | .vector .. => True
  | .rounds p _ => entrySP ≤ p

theorem located (a : Address) (d : DeepProof) (heap : entrySP ≤ a 8)
    (q : Request) (mem : q ∈ dst a d) : Slot q.slot := by
  obtain ⟨x,hx,hq⟩ := List.mem_flatMap.mp mem
  have ht : task x ∈ DecodedRecipe.proof ++ DecodedRecipe.plans := by
    rw [← program a d]
    exact List.mem_map.mpr ⟨x,hx,rfl⟩
  have hh : high x := by
    have all : ∀ y ∈ items a d, high y := by
      simp [items,entries,plain,pathVec,indexVec,high,heap]
    exact all x hx
  cases x with
  | vector f h =>
    simp only [fields,List.mem_singleton] at hq
    subst q
    exact .inr ⟨_,ht,rfl⟩
  | rounds ptr parts =>
    simp only [fields,List.mem_append,List.mem_singleton] at hq
    rcases hq with mem | rfl
    · obtain ⟨_,row,found⟩ := List.mem_flatten.mp mem
      obtain ⟨i,rfl⟩ := List.mem_ofFn.mp row
      change entrySP ≤ ptr at hh
      left
      simp only [children,List.mem_cons,List.not_mem_nil,or_false] at found
      rcases found with rfl|rfl <;> simp only [atField,base] <;> omega
    · exact .inr ⟨_,ht,rfl⟩

theorem restored (m : Memory) (p : Nat) (whereAt : Slot p) :
    header (DecodeMoves.execute DecodeMoves.allMoves m) p = header m (origin p) := by
  rcases whereAt with above | ⟨t,mem,rfl⟩
  · simp only [origin,above,↓reduceIte]
    apply DecodeMoves.header_eq
    intro i _
    exact DecodeMoves.outside _ _ DecodeMoves.layout.1 _ (by omega)
  · have bounds : (DecodedRecipe.proof ++ DecodedRecipe.plans).all
        (fun t => decide (proofSlot+t.field.offset+24 ≤ proofSlot+1096)) = true := by
      decide +kernel
    have lim := of_decide_eq_true (List.all_eq_true.mp bounds t mem)
    have top : proofSlot+1096 ≤ entrySP := by decide
    have below : ¬entrySP ≤ proofSlot+t.field.offset := by omega
    simp only [origin,below,↓reduceIte,Nat.add_sub_cancel_left]
    exact DecodeMoves.restored m t mem

/-- Check addresses, alignment and separation at construction. No read
from the constructed memory and no verifier decision occurs here. -/
def Placed (a : Address) (d : DeepProof) :=
  entrySP ≤ a 8 ∧ (src a d).Pairwise HeapWrite.Separate ∧
    ∀ q ∈ dst a d, Valid q ∧ HeapWrite.Fits q

instance (a : Address) (d : DeepProof) : Decidable (Placed a d) := by
  unfold Placed
  infer_instance

theorem initialized (m : Memory) (a : Address) (d : DeepProof) (ok : Placed a d)
    (q : Request) (mem : q ∈ dst a d) : Initialized (build m a d) q := by
  have fits : ∀ r ∈ src a d, HeapWrite.Fits r := by
    intro r hr
    obtain ⟨s,hs,rfl⟩ := List.mem_map.mp hr
    exact (ok.2.2 s hs).2
  refine ⟨(ok.2.2 q mem).1,?_⟩
  rw [build,restored _ _ (located a d ok.1 q mem)]
  exact HeapWrite.header m _ ok.2.1 fits (relocate q) (List.mem_map.mpr ⟨q,mem,rfl⟩)

theorem schedule (m : Memory) (a : Address) (d : DeepProof) (ok : Placed a d) :
    DecodedHeap.schedule (build m a d) proofSlot = some (dst a d) :=
  recovered _ _ _ (program a d) (initialized m a d ok)

theorem grants (a : Address) (d : DeepProof) :
    HeapWrite.alloc (src a d) = HeapWrite.alloc (dst a d) := by
  apply HeapWrite.alloc_eq
  rw [src,List.map_map]
  rfl

/-- Under the ownership and lifetime checks, construction followed by
destruction leaves no retained grant and no byte of any capacity. -/
theorem reclaimed (m : Memory) (a : Address) (d : DeepProof) (ok : Placed a d)
    (order : (dst a d).Pairwise HeapWrite.Before) (nd : (released (dst a d)).Nodup) :
    ∃ s, DecodedHeap.run (HeapWrite.alloc (src a d)) proofSlot (build m a d) = some s ∧
      (∀ p, s.1.live p = none) ∧ ∀ q ∈ dst a d, ∀ i, q.header.pointer ≤ i →
        i < q.header.pointer+q.bytes → s.2 i = none := by
  rw [grants]
  obtain ⟨s,done⟩ := HeapWrite.retire_ok (HeapWrite.alloc (dst a d),build m a d)
    (dst a d) (fun q mem => (initialized m a d ok q mem).2)
    (HeapWrite.alloc_live _ nd) order nd
  refine ⟨s,?_,HeapWrite.alloc_empty _ _ _ done,?_⟩
  · rw [DecodedHeap.run,schedule m a d ok,Option.bind_some,done]
  · exact fun q mem i lo hi => DecodedHeap.gone _ _ _ done i q mem ⟨lo,hi⟩

end Fastpq.Security.HeapBridge
