import FastpqDeployCallerEffect
import FastpqDeployCallerCursor
import FastpqDeployCallerAccess
import FastpqDeployCallerInit

/-! Use the initialized frame, three short updates and the instructions
that enter padding. The context and trailer live in the same SP-relative
frame. Every operand byte needed to read the counters and write the copy
is covered by the process permissions. -/
namespace Fastpq.Security.DeployCaller
open WideStack (Stack get put sp)
open ScalarMachine (Caller)
open NoritoProof (Bytes)
open IteratorMapping (Process)
open DeployMach (fileSize)
open DeployService (Resident)
open ContextFrame (update initial copy counters suffix)
open DecoderRefinement (little writeLE)
set_option maxRecDepth 26000
set_option maxHeartbeats 1400000

variable {s cache height : Nat} {a : Caller} {disk b data : Stack}
  {m : Process} {r k msg : Bytes}

def enter (s : Nat) (a : Caller) (m : Process) (t : State) (r k msg : Bytes) : Option Call := do
  let next ← updates t.mem r k msg
  let raw := get (PlatformProcess.bytes m) (sp a+160) 96
  let localFrame := put next 160 raw
  let words ← fetch s m
  let ops ← words.mapM decode
  guard (ops.all (access a m))
  (run (sp a) (s+DeployReloc.entry+4*82) {t with mem := localFrame} ops).map readCall

def finalFrame (localStack : Stack) (r k msg : Bytes) :=
  copy (update (initial localStack) ((r ++ k ++ msg) ++ List.replicate 32 0) 96)

def entry (base s : Nat) (localStack : Stack) (r k msg : Bytes) : Call :=
  ⟨s+DeployHash.padEntry,s+DeployReloc.entry+4*112,base+368,base+32,16,base+512,base+512,
    put (finalFrame localStack r k msg) 32 (writeLE 16 768).reverse⟩

private theorem overlay (t : Stack) (raw : Bytes) (n : raw.length = 96) :
    let u := update (initial t) (raw ++ List.replicate 32 0) 96
    put u 160 raw = u := by
  intro u
  have haveRaw : get u 160 96 = raw := by
    have full : get u 160 128 = raw ++ List.replicate 32 0 := by
      unfold u update
      rw [AffineFrame.apart _ _ _ _ _ (.inl (by decide)),
        AffineFrame.read _ _ _ _ (by simp [n])]
    have left : get u 160 96 = (get u 160 128).take 96 := by
      rw [WideStack.get,WideStack.get,← List.map_take,List.take_range]
      rfl
    rw [left,full,← n,List.take_left]
  conv => lhs; arg 3; rw [← haveRaw]
  rw [ContextFrame.vector_store]
  funext i
  rw [ContextFrame.move_at]
  split
  · congr 1;omega
  · rfl

theorem entered (img : DeployConsumer.Image disk b height s)
    (ok : DeployBind.check fileSize disk = true) (h : Resident a s cache b m data)
    (room : PlatformBorrow.Regions a) (t : State) (hr : r.length = 32) (hk : k.length = 32)
    (hm : msg.length = 32)
    (actual : get (PlatformProcess.bytes m) (sp a+160) 96 = r ++ k ++ msg) :
    enter s a m {t with mem := initial t.mem} r k msg = some (entry (sp a) s t.mem r k msg) := by
  have fields := ContextFrame.fields t.mem ((r ++ k ++ msg) ++ List.replicate 32 0)
    (by simp [hr,hk,hm])
  have next := prefix_eq t.mem r k msg hr hk hm
  unfold «prefix» at next
  simp only [enter,next,actual,overlay t.mem _ (show (r ++ k ++ msg).length = 96 by simp [hr,hk,hm]),fetched img ok h,decoded,permitted room h,
    guard,Option.bind_eq_bind,Option.bind_some,Option.pure_def,↓reduceIte]
  rw [effect _ _ _ room.frame]
  simp only [result,fields.2.2,ContextFrame.length_field]
  rfl

theorem stored (base s : Nat) (t : Stack) (hr : r.length = 32) (hk : k.length = 32)
    (hm : msg.length = 32) :
    let f := (entry base s t r k msg).mem
    get f 368 128 = (r ++ k ++ msg) ++ List.replicate 32 0 ∧
    little (get f 496 8) = 96 ∧ get f 32 16 = (writeLE 16 768).reverse := by
  have fields := ContextFrame.fields t ((r ++ k ++ msg) ++ List.replicate 32 0)
    (by simp [hr,hk,hm])
  dsimp only [entry,finalFrame]
  rw [AffineFrame.apart _ 368 128 32 _ (.inr (by rw [List.length_reverse,CompactFields.width];decide)),
    AffineFrame.apart _ 496 8 32 _ (.inr (by rw [List.length_reverse,CompactFields.width];decide)),
    AffineFrame.read _ _ _ _ (by rw [List.length_reverse,CompactFields.width])]
  exact ⟨fields.2.1,congrArg Prod.fst fields.2.2,rfl⟩

#print axioms entered
#print axioms stored
end Fastpq.Security.DeployCaller
