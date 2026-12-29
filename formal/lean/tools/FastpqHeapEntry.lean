import FastpqDecodeObject
import FastpqPaymentHeap

/-! Relocated successful copy windows and the nine reads that distinguish
the successful records from Rust's empty or error representations. -/
namespace Fastpq.Security.HeapEntry
open HeapBridge HeapPlan
open BodyArguments (proofSlot)
open ProofArrays (DeepProof)
open ReturnBytes (Memory)
open DecodeObject (site Niche testPC expectedPC)
set_option maxRecDepth 16384
set_option maxHeartbeats 1800000

def inputs (m : Memory) (a : Address) (d : DeepProof) :=
  HeapWrite.store m (src a d)

theorem image (r : Native.Abi.Relation) (m : Memory) (a : Address) (d : DeepProof) :
    DecodeObject.replayMoves r (inputs m a d) = some (build m a d) := by
  rw [DecodeObject.replayMoves,DecodeObject.chronological]
  rfl

theorem at_start (a : Address) (d : DeepProof) (r : Native.Abi.Relation) (x : Niche) :
    ∃ q ∈ dst a d, origin q.slot = (DecodeMoves.piece (site r x).record).src := by
  have either : (site r x).record = .deep ∨ (site r x).record = .initial := by
    cases x <;> simp [site]
  rcases either with e|e
  · rw [e]
    let q := atField (base proofSlot) ⟨0,1,32⟩ (HeapBuild.typed a 0 1 32 d.friRoots.length)
    have h : (dst a d)[0]? = some q := by rfl
    have eq : origin (proofSlot+0) = (DecodeMoves.piece .deep).src := by decide +kernel
    exact ⟨q,List.mem_of_getElem? h,eq⟩
  · rw [e]
    let q := atField (base proofSlot) ⟨304,8,8⟩
      (HeapBuild.buffer a 20 (ProofArrays.positions d).length (ProofArrays.positions d).length 8)
    have h : (dst a d)[20]? = some q := by rfl
    have eq : origin (proofSlot+304) = (DecodeMoves.piece .initial).src := by decide +kernel
    exact ⟨q,List.mem_of_getElem? h,eq⟩

theorem branch (r : Native.Abi.Relation) (x : Niche) (m : Memory)
    (a : Address) (d : DeepProof) (ok : Placed a d) :
    testPC r x (inputs m a d) = expectedPC (site r x).code := by
  obtain ⟨q,mem,ptr⟩ := at_start a d r x
  have v := (ok.2.2 q mem).1
  have present := (initialized m a d ok q mem).2
  rw [build,restored _ _ (located a d ok.1 q mem),ptr] at present
  obtain ⟨_,_,_,_,stride,_,_,size,_⟩ := v
  exact DecodeObject.success_pc _ _ _ q present stride size

theorem recovered (r : Native.Abi.Relation) (m : Memory) (a : Address) (d : DeepProof)
    (ok : Placed a d) :
    (DecodeObject.replayMoves r (inputs m a d)).bind
      (fun b => DecodedHeap.schedule b proofSlot) = some (dst a d) := by
  rw [image,Option.bind_some,HeapBridge.schedule m a d ok]

end Fastpq.Security.HeapEntry
