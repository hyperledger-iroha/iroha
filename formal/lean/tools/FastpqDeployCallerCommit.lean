import FastpqDeployCallerFrame
import FastpqDeployCallerPad
import FastpqDeployCallerStore

/-! Publish the caller's updated counter pair, copied context, length
field and marker to the shared process. The copied buffer is bounded by
the two counter slots, with the original cursor at SP+288 and its copy
at SP+496. -/
namespace Fastpq.Security.DeployCaller
open WideStack (Stack get put sp)
open ScalarMachine (Caller)
open NoritoProof (Bytes)
open DeployService (Resident Clear)
open IteratorMapping (Process)
open PlatformCoherence (changeData)
open PlatformLocal (Local)
open PlatformSequence (tag finish)
open DecoderRefinement (writeLE)
set_option maxRecDepth 26000
set_option maxHeartbeats 900000

def publish (a : Caller) (t : Call) (d : Stack) :=
  let m := store a 288 (get t.mem 288 80) d
  let m := store a 368 (get t.mem 368 128) m
  let m := store a 496 (get t.mem 496 16) m
  store a 32 (get t.mem 32 16) m

private theorem compose {a : Caller} {f g : Stack → Stack} (hf : Local a f) (hg : Local a g) :
    Local a (fun m => g (f m)) := by
  exact ⟨fun m i h => (hg.outside _ _ h).trans (hf.outside m i h),
    fun m n h => hg.agree _ _ (hf.agree m n h)⟩

theorem localPublish (a : Caller) (t : Call) : Local a (publish a t) := by
  have out := compose (compose (compose
    (localStore a 288 (get t.mem 288 80) (by simp [WideStack.get]))
    (localStore a 368 (get t.mem 368 128) (by simp [WideStack.get])))
    (localStore a 496 (get t.mem 496 16) (by simp [WideStack.get])))
    (localStore a 32 (get t.mem 32 16) (by simp [WideStack.get]))
  exact out

variable {s cache : Nat} {a : Caller} {b d : Stack} {m : Process} {raw : Bytes}

theorem tagStore (a : Caller) (m : Stack) :
    store a 464 [128] m = tag m (sp a+464) := by
  funext i
  by_cases h : i = sp a+464
  · subst i
    simp [store,put,tag]
  · rw [store,WideStack.outside _ _ _ _ (by simp only [List.length_cons,List.length_nil];omega)]
    simp [tag,h]

def posted (a : Caller) (m : Process) (t : Call) (mark : UInt8) :=
  changeData (changeData m (publish a t)) (store a 464 [mark])

theorem postedAt (clear : Clear a s cache) (h : Resident a s cache b m d) (t : Call) :
    Resident a s cache b (posted a m t 128) (tag (publish a t d) (sp a+464)) := by
  rw [← tagStore]
  exact DeployService.updated clear (DeployService.updated clear h (localPublish a t))
    (localStore a 464 [128] (by decide))

private theorem first (t : Call) (d : Stack) (a : Caller) (n : raw.length = 96)
    (body : get t.mem 368 128 = raw ++ List.replicate 32 0) :
    get (publish a t d) (sp a+368) 96 = raw := by
  have all : get (publish a t d) (sp a+368) 128 = raw ++ List.replicate 32 0 := by
    unfold publish store
    rw [AffineFrame.apart _ _ _ _ _ (.inr (by simp only [WideStack.get,List.length_map,List.length_range];omega)),
      AffineFrame.apart _ _ _ _ _ (.inl (by omega)),
      AffineFrame.read _ _ _ _ (by simp [WideStack.get]),body]
  have take : get (publish a t d) (sp a+368) 96 =
      (get (publish a t d) (sp a+368) 128).take 96 := by
    rw [WideStack.get,WideStack.get,← List.map_take,List.take_range]
    rfl
  rw [take,all,← n,List.take_left]

def after (a : Caller) (t : Call) (d : Stack) :=
  PlatformSequence.finish (publish a t d) (sp a+368) (sp a+32)

theorem returnedBlock (t : Call) (frame : sp a+512 < 2^64)
    (h : Resident a s cache b m (after a t d))
    (n : raw.length = 96) (body : get t.mem 368 128 = raw ++ List.replicate 32 0)
    (trailer : get t.mem 32 16 = (writeLE 16 768).reverse) :
    PlatformMapped.readBlock a m = some (SignatureInput.Sha.pad raw) := by
  have last : get (publish a t d) (sp a+32) 16 = (writeLE 16 768).reverse := by
    unfold publish store
    rw [AffineFrame.read _ _ _ _ (by simp [WideStack.get]),trailer]
  have correct := PlatformSequence.finished (first t d a n body) (.inl (by omega)) last
  have grant := PlatformAccess.grant h.stored false (p:=sp a+368) (n:=128) (by omega)
    (fun _ _ => .inl (by omega))
  rw [PlatformMapped.readBlock,grant]
  exact congrArg some ((readBytes h 368 128 (by decide)).trans correct.1)

#print axioms localPublish
#print axioms tagStore
#print axioms postedAt
#print axioms returnedBlock
end Fastpq.Security.DeployCaller
