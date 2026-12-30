import FastpqDeployUpdateBuffers

/-! Resume from the update return address with the current process's
chaining state, buffer and two counters. The local instruction model
receives those four fields at the original SP-relative offsets. -/
namespace Fastpq.Security.DeployUpdate
open IteratorMapping (Process)
open PlatformProcess (allow bytes)
open ScalarMachine (Caller)
open WideStack (Stack get put sp outside)
open DeployService (Resident)
open DeployCaller (Call State)
open ContextFrame (initial update)
open NoritoProof (Bytes)
open DecoderRefinement (writeLE)
set_option maxRecDepth 26000
set_option maxHeartbeats 1250000

private def restore (t : Stack) (c : ContextUpdate.Memory) : Stack :=
  put (update (put t 96 c.iv) c.buf c.used) 296 (writeLE 8 c.count.toNat)

def bridge (a : Caller) (m : Process) (base pc : Nat) (t : State) : Option Call := do
  guard (allow m false (base+96) 208)
  let context := read (bytes m) (base+96)
  let localFrame := restore t.mem context
  let code ← ContextLink.words m pc 30
  let ops ← code.mapM DeployCaller.decode
  guard (ops.all (DeployCaller.access a m))
  (DeployCaller.run base pc {t with mem := localFrame} ops).map DeployCaller.readCall

private theorem overwritten (s t : Stack) (p i : Nat) (bs : Bytes)
    (same : i < p ∨ p+bs.length ≤ i → s i = t i) : put s p bs i = put t p bs i := by
  by_cases away : i < p ∨ p+bs.length ≤ i
  · rw [outside _ _ _ _ away,outside _ _ _ _ away,same away]
  · simp only [put,show p ≤ i by omega,↓reduceIte,
      List.getElem?_eq_getElem (show i-p < bs.length by omega),Option.getD_some]

/-- Loading all four fields overwrites every byte initialized earlier.
The rest of the local stack can have arbitrary contents. -/
private theorem complete (t : Stack) (c : ContextUpdate.Memory)
    (iv : c.iv.length = 64) (width : c.buf.length = 128) :
    restore t c = restore (initial t) c := by
  funext i
  unfold restore update
  apply overwritten
  intro count
  apply overwritten
  intro used
  apply overwritten
  intro data
  apply overwritten
  intro seed
  rw [CompactFields.width] at count used
  have away : i < 96 ∨ 304 ≤ i := by omega
  have size : (ChallengeLink.ivBytes.map Nat.toUInt8).length = 64 := rfl
  unfold initial ContextFrame.init
  repeat rw [outside _ _ _ _ (by
    simp only [List.length_replicate,List.length_drop,List.length_take,size]
    omega)]

private theorem keep (s : Stack) (p n : Nat) (bs : Bytes) (h : get s p n = bs) :
    put s p bs = s := by
  rw [← h,ContextFrame.vector_store]
  funext i
  rw [ContextFrame.move_at]
  split
  · congr 1; omega
  · rfl

private theorem restored (t : Stack) (raw : Bytes) (len : raw.length = 96) :
    restore t ⟨ChallengeLink.ivBytes.map Nat.toUInt8,buf raw,96,0⟩ =
      update (initial t) (raw ++ List.replicate 32 0) 96 := by
  have width : (raw ++ List.replicate 32 (0 : UInt8)).length = 128 := by simp [len]
  rw [complete t _ rfl (by simp [buf,len])]
  simp only [restore,buf,len,Nat.reduceSub,UInt64.toNat_zero]
  rw [keep _ _ _ _ (ContextFrame.empty t).1]
  apply keep _ _ 8
  rw [update,AffineFrame.apart _ _ _ _ _ (.inr (by rw [CompactFields.width];decide)),
    AffineFrame.apart _ _ _ _ _ (.inr (by omega))]
  rfl

private theorem overlay (t : Stack) (raw : Bytes) (n : raw.length = 96) :
    let u := update (initial t) (raw ++ List.replicate 32 0) 96
    put u 160 raw = u := by
  intro u
  apply keep u 160 96
  have full : get u 160 128 = raw ++ List.replicate 32 0 := by
    unfold u update
    rw [AffineFrame.apart _ _ _ _ _ (.inl (by decide)),
      AffineFrame.read _ _ _ _ (by simp [n])]
  have head : get u 160 96 = (get u 160 128).take 96 := by
    rw [WideStack.get,WideStack.get,← List.map_take,List.take_range]
    rfl
  rw [head,full,← n,List.take_left]

/-- Compare the current process with the five-copy projection. Only the
reference process overlays the 96 bytes on an independently updated frame. -/
theorem bridged {s cache height : Nat} {a : Caller} {disk b data data0 : Stack}
    {m ref : Process} {r k msg : Bytes} (img : DeployConsumer.Image disk b height s)
    (ok : DeployBind.check DeployMach.fileSize disk = true) (h : Resident a s cache b m data)
    (room : PlatformBorrow.Regions a) (t : State) (hr : r.length = 32) (hk : k.length = 32)
    (hm : msg.length = 32) (ready : allow m false (sp a+96) 208 = true)
    (frame : read (bytes m) (sp a+96) =
      ⟨ChallengeLink.ivBytes.map Nat.toUInt8,buf (r++k++msg),96,0⟩)
    (old : Resident a s cache b ref data0) (actual : get (bytes ref) (sp a+160) 96 = r++k++msg) :
    bridge a m (sp a) (s+DeployReloc.entry+4*82) t =
      DeployCaller.enter s a ref {t with mem := initial t.mem} r k msg := by
  have width : (r++k++msg).length = 96 := by simp [hr,hk,hm]
  have next := DeployCaller.prefix_eq t.mem r k msg hr hk hm
  unfold DeployCaller.«prefix» at next
  have fetch := DeployCaller.fetched img ok h
  unfold DeployCaller.fetch at fetch
  simp only [bridge,ready,frame,restored t.mem _ width,fetch,DeployCaller.enter,next,actual,
    overlay t.mem _ width,DeployCaller.fetched img ok old,DeployCaller.decoded,
    DeployCaller.permitted room h,DeployCaller.permitted room old,guard,Option.bind_eq_bind,
    Option.bind_some,Option.pure_def,↓reduceIte]

#print axioms bridged
end Fastpq.Security.DeployUpdate
