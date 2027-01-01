import FastpqDeployUpdateBuffers
import FastpqDeploySigKeep

/-! Relate the mapped update frame to the bytes already consumed. The
three argument slices remain available across the writes to the frame. -/
namespace Fastpq.Security.DeployUpdate
open IteratorMapping (Process)
open ScalarMachine (Caller)
open WideStack (Stack get sp)
open NoritoProof (Bytes)
open DeployService (Resident Clear)
open DeployPadReturn (Access Space patch patch_live patch_allow)
open PlatformCoherence (changeData)
open DeployCaller (store localStore readBytes)
open DecoderRefinement (writeLE)
set_option maxRecDepth 24000
set_option maxHeartbeats 700000

structure Frame (a : Caller) (s cache : Nat) (b : Stack) (m : Process) (d : Stack)
    (raw : Bytes) : Prop where
  live : Resident a s cache b m d
  acc : Access a m
  key : DeploySig.Key a b m
  scalar : get d (sp a) 32 = get b ((a.reg 1).toNat+32) 32
  sources : ∀ p, PlatformBorrow.Apart a p → get d p 32 = get b p 32
  context : read d (sp a+96) = ⟨ChallengeLink.ivBytes.map Nat.toUInt8,buf raw,raw.length,0⟩

variable {a : Caller} {s cache : Nat} {b d : Stack} {m t : Process} {raw chunk : Bytes} {ptr : Nat}

theorem Frame.view (h : Frame a s cache b m d raw) :
    read (PlatformProcess.bytes m) (sp a+96) =
      ⟨ChallengeLink.ivBytes.map Nat.toUInt8,buf raw,raw.length,0⟩ := by
  refine Eq.trans ?_ h.context
  simp only [read,Nat.add_assoc,Nat.reduceAdd,
    readBytes h.live 96 64 (by decide),readBytes h.live 160 128 (by decide),
    readBytes h.live 288 8 (by decide),readBytes h.live 296 8 (by decide)]

theorem Frame.start (clear : Clear a s cache) (h : Resident a s cache b m d)
    (acc : Access a m) (key : DeploySig.Key a b m)
    (sources : ∀ p, PlatformBorrow.Apart a p → get d p 32 = get b p 32)
    (scalar : get d (sp a) 32 = get b ((a.reg 1).toNat+32) 32) (localStack : Stack) :
    let bs := get (ContextFrame.initial localStack) 96 208
    Frame a s cache b (changeData m (store a 96 bs)) (store a 96 bs d) [] := by
  intro bs
  have width : bs.length = 208 := by simp [bs,WideStack.get]
  refine ⟨DeployService.updated clear h (localStore a 96 bs (by omega)),
    acc.same (PlatformProcess.allow_replace _ _),key.changed (localStore a 96 bs (by omega)),
    (AffineFrame.apart d (sp a) 32 (sp a+96) bs (.inl (by omega))).trans scalar,?_,
    initialized d localStack (sp a+96)⟩
  intro p away
  refine Eq.trans ?_ (sources p away)
  unfold PlatformBorrow.Apart at away
  exact AffineFrame.apart d p 32 (sp a+96) bs (by omega)

theorem Frame.advance (h : Frame a s cache b m d raw) (space : Space a s cache)
    (out : Resident a s cache b t (ImportMemory.copy d (sp a+160+raw.length) ptr 32))
    (perm : Access a t) (key : DeploySig.Key a b t) (away : PlatformBorrow.Apart a ptr) (bytes : get b ptr 32 = chunk)
    (pos : raw.length ≤ 64) :
    ∃ d', Frame a s cache b (patch t (sp a+288) (writeLE 8 (raw.length+32))) d' (raw++chunk) := by
  have width := CompactFields.width 8 (raw.length+32)
  have src := (h.sources ptr away).trans bytes
  unfold PlatformBorrow.Apart at away
  have data := copied h.context src pos (by omega)
  have live := patch_live space out (sp a+288) (writeLE 8 (raw.length+32)) (by omega) (by omega)
  have kept : ImportMemory.Outside d (ImportMemory.copy d (sp a+160+raw.length) ptr 32)
      (sp a+160+raw.length) 32 := ImportMemory.outside _ _ _ _
  have preserve (p : Nat) (sep : p+32 ≤ sp a+160 ∨ sp a+296 ≤ p) :
      get (WideStack.put (ImportMemory.copy d (sp a+160+raw.length) ptr 32)
        (sp a+288) (writeLE 8 (raw.length+32))) p 32 = get d p 32 := by
    rw [AffineFrame.apart _ p 32 _ _ (by omega)]
    apply List.map_congr_left
    intro i mem
    have := List.mem_range.mp mem
    exact kept _ (by omega)
  refine ⟨_,live,perm.same (patch_allow _ _ _),key.patch _ _ (by omega) (by omega),
    (preserve _ (by omega)).trans h.scalar,?_,data⟩
  intro p sep
  exact (preserve p (by unfold PlatformBorrow.Apart at sep; omega)).trans (h.sources p sep)

#print axioms Frame.view
#print axioms Frame.start
#print axioms Frame.advance
end Fastpq.Security.DeployUpdate
