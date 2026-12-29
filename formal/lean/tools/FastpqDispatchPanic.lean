import FastpqDispatchTransit

/-! Panic delivery from the landing pad of __rust_try to the caller of
catch_unwind. The host unwinder supplies the exception in X0 and restores
the try frame. The cleanup import either returns two words or transfers
to the panic_cannot_unwind site. Exception delivery, the cleanup library,
ownership of the returned payload and the diverging call are external.
The theorem uses the private stack and natural-address model of Transit. -/

-- Rust: crates/iroha_core/src/state/trigger_lifecycle.rs::pub(crate) fn with_trigger_lifecycle_origin<
namespace Fastpq.Security.DispatchPanic
open DispatchUnwind
open DispatchTransit (Path seed)
open DispatchNative (Data Cpu put store restore)
open DispatchCopy (Bytes word word_store word_store_other)
set_option maxRecDepth 16384
set_option maxHeartbeats 900000

variable {t : Nat} {m : Data} {scratch : Nat → Words}

/-- The landing pad runs on the try frame. The callback then reserves 48 bytes. -/
def pad (t : Nat) := t+624

def landing (p : Path t m scratch) (regs : Words) (exc : Nat) : Option Frame :=
  let input := put (put ⟨regs,p.y.slot⟩ 29 (p.y.reg 29)) 0 exc
  run (r t) (rustTryPC+56) scratch ((rustTry.drop 14).take 3) ⟨input,[]⟩

def handler (t : Nat) (scratch : Nat → Words) (invoke : Frame) (slots : Words) :
    Option Frame := do
  guard (rustTry[17]? = some 0xd63f0100 ∧ invoke.reg 8 = doCatchPC)
  guard (doCatch.take 3 = [0xd100c3ff,0xa9027bfd,0x910083fd])
  let input := seed invoke.toData slots (invoke.reg 29) (rustTryPC+72)
  run (pad t) (doCatchPC+12) scratch ((doCatch.drop 3).take 2) (small input (pad t) 32)

structure AtCleanup (t exc : Nat) (f : Frame) : Prop where
  exception : f.reg 0 = exc
  fp : f.reg 29 = pad t+32
  data : f.slot 8 = c t+72
  saved : f.slot 32 = r t+16
  ret : f.slot 40 = rustTryPC+72

/-- The call is at slot 5. A second unwind lands at the non-returning
call in slot 9. Normal control skips that slot. -/
theorem cleanup_sites :
    doCatch[5]? = some 0x94000000 ∧ doCatch[9]? = some 0x94000000 ∧
    doCatch[8]? = some 0x14000002 := ⟨rfl,rfl,rfl⟩

theorem invoked (p : Path t m scratch) (regs slots : Words) (exc : Nat) :
    ∃ k f, landing p regs exc = some k ∧ k.reg 8 = doCatchPC ∧
      k.reg 0 = c t+72 ∧ k.reg 1 = exc ∧ handler t scratch k slots = some f ∧
      AtCleanup t exc f := by
  let k := (landing p regs exc).getD p.y
  have ptr : k.reg 0 = c t+72 := p.tried.data.trans p.data
  have dst : k.reg 8 = doCatchPC := p.handler
  let f := (handler t scratch k slots).getD k
  refine ⟨k,f,rfl,dst,ptr,rfl,?_⟩
  unfold f handler
  rw [dst]
  exact ⟨rfl,rfl,rfl,ptr,p.tried.fp,rfl⟩

/-- Decode the full-width unsigned-offset stores through X9. -/
private def write (w : Nat) (g : Data) (v : Bytes) : Option Bytes := do
  guard (w / 2^22 = 0xf9000000 / 2^22 ∧ w / 32 % 32 = 9 ∧ w % 32 < 31)
  return DispatchCopy.store v (g.reg 9 + 8*(w/1024%4096)) (g.reg (w%32))

def cleanupReply (f : Frame) (regs : Words) (lo hi : Nat) : Frame :=
  let back := put ⟨regs,f.slot⟩ 29 (f.reg 29)
  ⟨put (put back 0 lo) 1 hi,[]⟩

def savePayload (t : Nat) (scratch : Nat → Words) (f : Frame) : Option Frame :=
  run (pad t) (doCatchPC+24) scratch ((doCatch.drop 6).take 2) f

def reloadPayload (t : Nat) (scratch : Nat → Words) (g : Frame) : Option Frame := do
  guard (doCatch[8]? = some 0x14000002)
  run (pad t) (doCatchPC+40) scratch ((doCatch.drop 10).take 3) g

def publish (t : Nat) (h : Frame) (v : Bytes) : Option (Cpu × Bytes) := do
  let v ← write (← doCatch[13]?) h.toData v
  let v ← write (← doCatch[14]?) h.toData v
  guard (doCatch.drop 15 = [0xa9427bfd,0x9100c3ff,0xd65f03c0])
  let exit := restore h.toData 32
  return (⟨exit,exit.reg 30,pad t+48⟩,v)

private theorem offset (t : Nat) : pad t + 32 - pad t - 8 = 24 := by omega

theorem published {exc : Nat} {f : Frame} (ready : AtCleanup t exc f)
    (scratch : Nat → Words) (regs : Words) (v : Bytes) (lo hi : Nat)
    (left : lo < 2^64) (right : hi < 2^64) :
    ∃ g h z w, savePayload t scratch (cleanupReply f regs lo hi) = some g ∧
      reloadPayload t scratch g = some h ∧ publish t h v = some (z,w) ∧
      z.pc = rustTryPC+72 ∧ z.sp = r t ∧ z.reg 29 = r t+16 ∧
      word w (c t+72) = lo ∧ word w (c t+80) = hi := by
  let ret := cleanupReply f regs lo hi
  let g : Frame := ⟨store (store ret.toData 16 lo) 24 hi,[]⟩
  have save : savePayload t scratch ret = some g := by
    change some (Frame.mk (store (store ret.toData 16 lo) (f.reg 29-pad t-8) hi) []) = _
    rw [ready.fp,offset]
  let h : Frame := ⟨put (put (put g.toData 9 (f.slot 8)) 8 hi) 10 lo,[]⟩
  have load : reloadPayload t scratch g = some h := by
    change some (Frame.mk (put (put (put g.toData 9 (f.slot 8)) 8
      (g.slot (f.reg 29-pad t-8))) 10 lo) []) = _
    rw [ready.fp,offset]
    rfl
  let z := restore h.toData 32
  let w := DispatchCopy.store (DispatchCopy.store v (f.slot 8) lo) (f.slot 8+8) hi
  refine ⟨g,h,⟨z,z.reg 30,pad t+48⟩,w,save,load,rfl,ready.ret,rfl,ready.saved,?_⟩
  unfold w
  rw [ready.data,word_store_other _ _ _ _ (by omega),word_store,word_store,
    Nat.mod_eq_of_lt left,Nat.mod_eq_of_lt right]
  exact ⟨rfl,rfl⟩

/-- After the cleanup callback returns, __rust_try reports status one. -/
def status (p : Path t m scratch) (z : Cpu) : Option Frame := do
  guard (z.pc = rustTryPC+72 ∧ z.sp = r t)
  run (r t) z.pc scratch ((rustTry.drop 18).take 2) ⟨⟨z.reg,p.y.slot⟩,[]⟩

def leaveTry (t : Nat) (f : Frame) : Option Cpu := do
  guard (rustTry.drop 20 = [0xa9417bfd,0x910083ff,0xd65f03c0])
  let exit := restore f.toData 16
  return ⟨exit,exit.reg 30,r t+32⟩

theorem failed (p : Path t m scratch) (z : Cpu) (pc : z.pc = rustTryPC+72) (sp : z.sp = r t) :
    ∃ f x, status p z = some f ∧ leaveTry t f = some x ∧ x.reg 0 = 1 ∧
      x.pc = catchingPC+112 ∧ x.sp = c t ∧ x.reg 29 = c t+560 := by
  let f := Frame.mk (put (put ⟨z.reg,p.y.slot⟩ 8 1) 0 1) []
  let x := restore f.toData 16
  refine ⟨f,⟨x,x.reg 30,r t+32⟩,?_,rfl,rfl,p.tried.link.trans p.ret,rfl,
    p.tried.saved.trans p.parent⟩
  unfold status
  simp only [pc,sp,guard,eq_self,and_self,↓reduceIte]
  rfl

/-- Only the union payload at offsets 72 and 80 has changed in the
catch frame. Read those slots from the two stores of the cleanup pair. -/
def slotsAfter (p : Path t m scratch) (v : Bytes) : Words :=
  fun k => if k = 72 ∨ k = 80 then word v (c t+k) else p.x.slot k

def panicArm (p : Path t m scratch) (x : Cpu) (v : Bytes) : Option Frame := do
  guard (x.pc = catchingPC+112 ∧ x.sp = c t)
  guard (catching[28]? = some 0x37000260 ∧ x.reg 0 % 2 = 1)
  run (c t) (x.pc+76) scratch ((catching.drop 47).take 7) ⟨⟨x.reg,slotsAfter p v⟩,[]⟩

/-- MOVN X8,#1 is the panic discriminant for this Result layout. -/
def niche := 2^64 - 2

def leaveCatch (t : Nat) (f : Frame) (v : Bytes) : Option (Cpu × Bytes) := do
  let v ← write (← catching[54]?) f.toData v
  let v ← write (← catching[55]?) f.toData v
  guard (catching[56]? = some 0x92800028)
  let tag := put f.toData 8 niche
  let v ← write (← catching[57]?) tag v
  guard (catching.drop 58 = [0x14000001,0x910883ff,0xa9417bfd,0xa8c26ffc,0xd65f03c0])
  let ret := put (put (restore tag 560) 28 (f.slot 544)) 27 (f.slot 552)
  return (⟨ret,ret.reg 30,c t+576⟩,v)

private theorem savedPair (p : Path t m scratch) :
    p.x.slot 544 = m.reg 28 ∧ p.x.slot 552 = m.reg 27 := by
  have h : p.x = (catchEntry t m scratch).getD p.x := by rw [p.enter]; rfl
  rw [h]
  exact ⟨rfl,rfl⟩

structure Returned (t : Nat) (m : Data) (lo hi : Nat) (endState : Cpu) (mem : Bytes) : Prop where
  pc : endState.pc = m.reg 30
  sp : endState.sp = l t
  fp : endState.reg 29 = m.reg 29
  link : endState.reg 30 = m.reg 30
  r28 : endState.reg 28 = m.reg 28
  r27 : endState.reg 27 = m.reg 27
  tag : word mem (l t+168) = 2^64-2
  first : word mem (l t+176) = lo
  second : word mem (l t+184) = hi

theorem returned (p : Path t m scratch) (result : m.reg 8 = l t+168) (x : Cpu)
    (stat : x.reg 0 = 1) (pc : x.pc = catchingPC+112) (sp : x.sp = c t)
    (v : Bytes) (lo hi : Nat) (left : lo < 2^64) (right : hi < 2^64)
    (atLo : word v (c t+72) = lo) (atHi : word v (c t+80) = hi) :
    ∃ f z w, panicArm p x v = some f ∧ leaveCatch t f v = some (z,w) ∧
      Returned t m lo hi z w := by
  let f := (run (c t) (catchingPC+188) scratch ((catching.drop 47).take 7)
    ⟨⟨x.reg,slotsAfter p v⟩,[]⟩).getD p.x
  have arm : panicArm p x v = some f := by
    unfold panicArm
    simp only [pc,sp,stat,guard,eq_self,and_self,↓reduceIte]
    rfl
  let ret := put (put (restore (put f.toData 8 niche) 560) 28 (f.slot 544)) 27 (f.slot 552)
  let w := DispatchCopy.store (DispatchCopy.store (DispatchCopy.store v
    (p.x.slot 32+8) (word v (c t+72))) (p.x.slot 32+16) (word v (c t+80))) (p.x.slot 32) niche
  obtain ⟨a,b⟩ := savedPair p
  refine ⟨f,⟨ret,ret.reg 30,c t+576⟩,w,arm,rfl,?_⟩
  refine ⟨p.caught.link,rfl,p.caught.saved,p.caught.link,a,b,?_,?_,?_⟩
  all_goals
    unfold w
    rw [p.caught.result,result,atLo,atHi]
    repeat rw [word_store_other _ _ _ _ (by omega)]
    rw [word_store]
  · exact Nat.mod_eq_of_lt (by unfold niche; omega)
  · exact Nat.mod_eq_of_lt left
  · exact Nat.mod_eq_of_lt right

/-- The unwinder enters slot 14 of __rust_try. If cleanup unwinds,
its second landing is the call at doCatch+36. Otherwise quantify over
both returned words and follow the normal callback and catch epilogues. -/
def Verified (p : Path t m scratch) : Prop :=
  ∀ (regs slots : Words) (exc : Nat), ∃ k f,
    landing p regs exc = some k ∧ k.reg 8 = doCatchPC ∧
    k.reg 0 = c t+72 ∧ k.reg 1 = exc ∧ handler t scratch k slots = some f ∧
    AtCleanup t exc f ∧ doCatch[5]? = some 0x94000000 ∧
    doCatch[9]? = some 0x94000000 ∧ doCatch[8]? = some 0x14000002 ∧
    ∀ (after : Words) (v : Bytes) (lo hi : Nat), lo < 2^64 → hi < 2^64 →
    ∃ g h z w j x b done mem,
      savePayload t scratch (cleanupReply f after lo hi) = some g ∧
      reloadPayload t scratch g = some h ∧ publish t h v = some (z,w) ∧
      z.pc = rustTryPC+72 ∧ z.sp = r t ∧ z.reg 29 = r t+16 ∧
      word w (c t+72) = lo ∧ word w (c t+80) = hi ∧
      status p z = some j ∧ leaveTry t j = some x ∧ x.reg 0 = 1 ∧
      x.pc = catchingPC+112 ∧ x.sp = c t ∧ x.reg 29 = c t+560 ∧
      panicArm p x w = some b ∧ leaveCatch t b w = some (done,mem) ∧
      Returned t m lo hi done mem

theorem verified (p : Path t m scratch) (result : m.reg 8 = l t+168) : Verified p := by
  intro regs slots exc
  obtain ⟨k,f,land,target,data,payload,call,ready⟩ := invoked p regs slots exc
  obtain ⟨ext,fail,skip⟩ := cleanup_sites
  refine ⟨k,f,land,target,data,payload,call,ready,ext,fail,skip,?_⟩
  intro after v lo hi left right
  obtain ⟨g,h,z,w,save,load,pub,pc,sp,fp,pair0,pair1⟩ :=
    published ready scratch after v lo hi left right
  obtain ⟨j,x,flag,leave,one,back,base,saved⟩ := failed p z pc sp
  obtain ⟨b,done,mem,arm,ret,output⟩ := returned p result x one back base w lo hi left right pair0 pair1
  exact ⟨g,h,z,w,j,x,b,done,mem,save,load,pub,pc,sp,fp,pair0,pair1,flag,leave,one,back,base,
    saved,arm,ret,output⟩

#print axioms cleanup_sites
#print axioms invoked
#print axioms published
#print axioms failed
#print axioms returned
#print axioms verified

end Fastpq.Security.DispatchPanic
