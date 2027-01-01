import FastpqDeployWideAffine

/-! Mapped execution from the wide reduction branch target (V209)
to the double-scalar frame (V245). The process supplies the challenge,
both coordinates and the scalar saved before hashing. -/
namespace Fastpq.Security.DeploySig
open IteratorMapping (Process)
open PlatformProcess (allow bytes)
open ScalarMachine (Caller)
open WideStack (Stack get put sp)
open NoritoProof (Bytes)
open SignatureInput.Sha (State)
open DecoderRefinement (writeLE little)
open DeployPadReturn (Access Space patch patch_allow patch_live)
open DeployService (Resident)
open DeployWide (Result bindAt)
open AffineFrame (zero)
set_option maxRecDepth 26000
set_option maxHeartbeats 1100000

private def load32 (m : Process) (p : Nat) : Option Bytes := do
  guard (allow m false p 32)
  return get (bytes m) p 32

private def storeBytes (m : Process) (p : Nat) (v : Bytes) : Option Process := do
  guard (allow m true p v.length)
  return patch m p v

/-- V209–213 preserve the challenge and clear the negation destination.
V214 and V220 load the input words before either result store. -/
private def beginAffine (m : Process) (base dst key : Nat) : Option (Process × Bytes) := do
  let k ← load32 m dst
  let u ← storeBytes m (base+32) k
  let v ← storeBytes u (base+96) (zero 32)
  let x ← load32 v key
  return (v,x)

/-- V238–240. The Q2 half of V238 is overwritten by V239. -/
private def clearOut (m : Process) (p : Nat) (q2 : Bytes) : Option Process := do
  let u ← storeBytes m (p+32) q2
  let v ← storeBytes u (p+48) (zero 16)
  let w ← storeBytes v (p+16) (zero 32)
  storeBytes w p (zero 16)

/-- Commit V231–232 together. V233 reloads the negated coordinate,
V234 copies it to the scratch slot and only then V235 reads Y. -/
private def endAffine (m : Process) (base key x : Nat) : Option Process := do
  let u ← storeBytes m (base+96) (writeLE 32 x)
  let lo ← load32 u (base+96)
  let v ← storeBytes u (base+512) lo
  let hi ← load32 v (key+32)
  let w ← storeBytes v (base+304) lo
  let z ← storeBytes w (base+304+32) hi
  clearOut z (base+512) (hi.take 16)

/-- Execute V209–244 with X20 holding the key pointer from entry X0.
The opcodes for the paired copies, clears and pointer setup are checked
together. The arithmetic interpreter receives the fetched middle words. -/
def affineSetup (a : Caller) (r : Result) : Option Process := do
  let code ← ContextLink.words r.proc r.pc 36
  guard (AffineMachine.stores AffineLink.saved code)
  guard (r.dst = sp a+304)
  let first ← beginAffine r.proc (sp a) r.dst (a.reg 0).toNat
  let x ← AffineNeg.execute ((code.drop 5).take 19) first.2
  endAffine first.1 (sp a) (a.reg 0).toNat x

/-- Inspect the pointed-to inputs using V241–244's X1, X2 and X3.
The X0 output buffer is established separately by the setup proof. -/
private def readArgs (a : Caller) (m : Process) : Option AffineMachine.Args := do
  let p := AffineFrame.ptr a
  guard (allow m false p.challenge 32)
  guard (allow m false p.point 32)
  guard (allow m false (p.point+32) 32)
  guard (allow m false p.scalar 32)
  return AffineFrame.args a (bytes m)

def affine (a : Caller) (r : Result) : Option AffineMachine.Args :=
  (affineSetup a r).bind (readArgs a)

variable {a : Caller} {s cache height k : Nat} {disk b d : Stack} {m out : Process}
  {sig : Bytes}

private structure Updated (a : Caller) (m u : Process) (f : Stack → Stack) : Prop where
  perm : allow u = allow m
  mem : bytes u = f (bytes m)
  live : ∀ {s cache b d}, Space a s cache → Resident a s cache b m d →
    Resident a s cache b u (f d)

private theorem Updated.next {u : Process} {f g : Stack → Stack}
    (left : Updated a m u f) (right : Updated a u out g) :
    Updated a m out (fun t => g (f t)) := by
  refine ⟨right.perm.trans left.perm,?_,fun room h => right.live room (left.live room h)⟩
  rw [right.mem,left.mem]

private theorem wrote (acc : Access a m) (p : Nat) (v : Bytes)
    (low : sp a-1696 ≤ p) (high : p+v.length ≤ sp a+641) :
    ∃ u, storeBytes m p v = some u ∧ Updated a m u (fun t => put t p v) := by
  have wr := acc true p v.length low high
  refine ⟨_,?_,patch_allow m p v,DeployWide.patch_bytes wr,
    fun room h => patch_live room h p v low high⟩
  simp only [storeBytes,wr,guard,↓reduceIte,Option.pure_def,Option.bind_eq_bind,Option.bind_some]

private theorem loaded {p : Nat} (rd : allow m false p 32 = true) :
    load32 m p = some (get (bytes m) p 32) := by
  simp only [load32,rd,guard,↓reduceIte,Option.pure_def,Option.bind_eq_bind,Option.bind_some]

private theorem packed (b : Stack) (p : Nat) :
    writeLE 32 (little (get b p 32)) = get b p 32 := by
  have h := (CompactFields.write_little (get b p 32)).1
  rw [show (get b p 32).length = 32 by simp [WideStack.get]] at h
  exact h

private theorem parts {p : Nat} (rd : allow m false p 64 = true)
    (same : get (bytes m) p 64 = get b p 64) :
    allow m false p 32 = true ∧ allow m false (p+32) 32 = true ∧
    get (bytes m) p 32 = get b p 32 ∧ get (bytes m) (p+32) 32 = get b (p+32) 32 := by
  obtain ⟨fit,hit⟩ := PlatformProcess.allow_iff.mp rd
  have split (v : Stack) : get v p (32+32) = get v p 32 ++ get v (p+32) 32 := by
    simp only [WideStack.get,List.range_add,List.map_append,List.map_map,Function.comp_def,Nat.add_assoc]
  rw [split,split] at same
  refine ⟨PlatformProcess.allowed (by omega) (fun i hi => hit i (by omega)),
    PlatformProcess.allowed (by omega) ?_,List.append_inj same (by simp [WideStack.get])⟩
  intro i hi
  rw [Nat.add_assoc]
  exact hit _ (by omega)

private def headWrites (base k : Nat) (t : Stack) :=
  put (put t (base+32) (writeLE 32 k)) (base+96) (zero 32)

private theorem began {key : Nat} (acc : Access a m) (rd : allow m false key 32 = true)
    (same : get (bytes m) key 32 = get b key 32)
    (sep : key+64 ≤ sp a ∨ sp a+641 ≤ key)
    (scalar : DeployWide.readScalar m (sp a+304) = some k) :
    ∃ u, beginAffine m (sp a) (sp a+304) key = some (u,get b key 32) ∧
      Updated a m u (headWrites (sp a) k) := by
  have rk := acc false (sp a+304) 32 (by omega) (by omega)
  simp only [DeployWide.readScalar,rk,guard,↓reduceIte,Option.pure_def,Option.bind_eq_bind,
    Option.bind_some,Option.some.injEq] at scalar
  have read : load32 m (sp a+304) = some (writeLE 32 k) := by
    rw [loaded rk,← scalar,packed]
  obtain ⟨u,wr,h1⟩ := wrote acc (sp a+32) (writeLE 32 k) (by omega)
    (by rw [CompactFields.width]; omega)
  obtain ⟨v,clear,h2⟩ := wrote (acc.same h1.perm) (sp a+96) (zero 32) (by omega)
    (by rw [zero,List.length_replicate]; omega)
  have combined : Updated a m v (headWrites (sp a) k) := h1.next h2
  have rx := loaded (m:=v) (p:=key) (by rw [combined.perm,rd])
  rw [combined.mem,headWrites,AffineFrame.apart _ _ _ _ _ (by rw [zero,List.length_replicate];omega),
    AffineFrame.apart _ _ _ _ _ (by rw [CompactFields.width]; omega),same] at rx
  refine ⟨v,?_,combined⟩
  simp only [beginAffine,read,wr,clear,rx,Option.bind_eq_bind,Option.bind_some,Option.pure_def]

private theorem cleared (acc : Access a m) (q2 : Bytes) (len : q2.length = 16) :
    ∃ u, clearOut m (sp a+512) q2 = some u ∧
      Updated a m u (fun t => AffineFrame.wipe t (sp a+512) q2) := by
  obtain ⟨u,w1,h1⟩ := wrote acc (sp a+512+32) q2 (by omega) (by omega)
  obtain ⟨v,w2,h2⟩ := wrote (acc.same h1.perm) (sp a+512+48) (zero 16) (by omega)
    (by rw [zero,List.length_replicate]; omega)
  have mid := h1.next h2
  obtain ⟨w,w3,h3⟩ := wrote (acc.same mid.perm) (sp a+512+16) (zero 32) (by omega)
    (by rw [zero,List.length_replicate]; omega)
  obtain ⟨z,w4,h4⟩ := wrote (acc.same (mid.next h3).perm) (sp a+512) (zero 16) (by omega)
    (by rw [zero,List.length_replicate]; omega)
  refine ⟨z,?_,mid.next (h3.next h4)⟩
  simp only [clearOut,w1,w2,w3,w4,Option.bind_eq_bind,Option.bind_some]

private def tailWrites (base x y : Nat) (t : Stack) :=
  let lo := writeLE 32 x
  let hi := writeLE 32 y
  let tmp := put (put t (base+96) lo) (base+512) lo
  AffineFrame.wipe (put (put tmp (base+304) lo) (base+304+32) hi) (base+512) (hi.take 16)

private theorem ended {key : Nat} (acc : Access a m) (rd : allow m false (key+32) 32 = true)
    (same : get (bytes m) (key+32) 32 = get b (key+32) 32)
    (sep : key+64 ≤ sp a ∨ sp a+641 ≤ key) (x : Nat) :
    ∃ u, endAffine m (sp a) key x = some u ∧
      Updated a m u (tailWrites (sp a) x (little (get b (key+32) 32))) := by
  let lo := writeLE 32 x
  let hi := writeLE 32 (little (get b (key+32) 32))
  have ll : lo.length = 32 := CompactFields.width ..
  have lh : hi.length = 32 := CompactFields.width ..
  obtain ⟨u,w1,h1⟩ := wrote acc (sp a+96) lo (by omega) (by omega)
  have a1 := acc.same h1.perm
  have readX : load32 u (sp a+96) = some lo := by
    rw [loaded (a1 false _ 32 (by omega) (by omega)),h1.mem,AffineFrame.read _ _ _ _ ll]
  obtain ⟨v,w2,h2⟩ := wrote a1 (sp a+512) lo (by omega) (by omega)
  have mid := h1.next h2
  have readY : load32 v (key+32) = some hi := by
    rw [loaded (m:=v) (p:=key+32) (by rw [mid.perm,rd]),mid.mem,
      AffineFrame.apart _ _ _ _ _ (by omega),AffineFrame.apart _ _ _ _ _ (by omega),
      same,show hi = _ from packed b (key+32)]
  obtain ⟨w,w3,h3⟩ := wrote (acc.same mid.perm) (sp a+304) lo (by omega) (by omega)
  have a3 := acc.same (mid.next h3).perm
  obtain ⟨z,w4,h4⟩ := wrote a3 (sp a+304+32) hi (by omega) (by omega)
  obtain ⟨r,last,h5⟩ := cleared (a3.same h4.perm) (hi.take 16)
    (by rw [List.length_take,lh]; rfl)
  refine ⟨r,?_,mid.next (h3.next (h4.next h5))⟩
  simp only [endAffine,← show lo = writeLE 32 x from rfl,w1,readX,w2,readY,w3,w4,last,
    Option.bind_eq_bind,Option.bind_some]

private theorem negRun (data : Bytes) (size : data.length = 32) :
    ∃ x, AffineNeg.execute ((AffineLink.text.drop 5).take 19) data = some x := by
  have length := ScalarWords.count 4 data
  simp only [AffineMachine.placement.2.1,AffineNeg.execute,size,↓reduceIte]
  generalize ScalarWords.load 4 data = xs at length ⊢
  obtain _|⟨_,_|⟨_,_|⟨_,_|⟨_,_|⟨_,_⟩⟩⟩⟩⟩ := xs <;>
    simp only [List.length_cons,List.length_nil] at length <;> try omega
  simp only [AffineNeg.execution,Option.map_some]
  exact ⟨_,rfl⟩

/-- Postcondition at the entry to V245, before any double-scalar stores.
The frame and its exact pointed-to bytes are in the same process map.
All permissions are unchanged, and the setup retains the loaded image
and live caller bytes whenever the stack is clear of the image. -/
structure AffineReady (a : Caller) (s cache : Nat) (b : Stack) (m out : Process)
    (sig : Bytes) (k x : Nat) : Prop where
  run : affineSetup a ⟨m,s+DeployReloc.entry+4*209,sp a+304⟩ = some out
  perm : allow out = allow m
  live : Space a s cache → ∃ final, Resident a s cache b out final
  negated : AffineNeg.execute ((AffineLink.text.drop 5).take 19)
    (writeLE 32 (SignatureExit.coordinates a b).x) = some x
  cleared : get (bytes out) (AffineFrame.ptr a).out 64 = zero 64
  challenge : get (bytes out) (AffineFrame.ptr a).challenge 32 = writeLE 32 k
  lo : get (bytes out) (AffineFrame.ptr a).point 32 = writeLE 32 x
  hi : get (bytes out) ((AffineFrame.ptr a).point+32) 32 =
    writeLE 32 (SignatureExit.coordinates a b).y
  scalar : get (bytes out) (AffineFrame.ptr a).scalar 32 = sig.drop 32

variable (img : DeployConsumer.Image disk b height s)
  (ok : DeployBind.check DeployMach.fileSize disk = true)
  (acc : Access a m) (h : Resident a s cache b m d)
  (size : sig.length = 64)
  (rd : allow m false (a.reg 0).toNat 64 = true)
  (same : get (bytes m) (a.reg 0).toNat 64 = get b (a.reg 0).toNat 64)
  (sep : (a.reg 0).toNat+64 ≤ sp a ∨ sp a+641 ≤ (a.reg 0).toNat)
  (saved : get (bytes m) (sp a) 32 = sig.drop 32)
  (scalar : DeployWide.readScalar m (sp a+304) = some k)

include img ok acc h rd same sep saved scalar in
theorem affine_ready : ∃ out x, AffineReady a s cache b m out sig k x := by
  let key := (a.reg 0).toNat
  let p := SignatureExit.coordinates a b
  obtain ⟨rx,ry,sx,sy⟩ := parts rd same
  obtain ⟨u,first,h1⟩ := began acc rx sx sep scalar
  have sy' : get (bytes u) (key+32) 32 = get b (key+32) 32 := by
    change key+64 ≤ sp a ∨ sp a+641 ≤ key at sep
    rw [h1.mem,headWrites,AffineFrame.apart _ _ _ _ _ (by rw [zero,List.length_replicate];omega),
      AffineFrame.apart _ _ _ _ _ (by rw [CompactFields.width];omega)]
    exact sy
  obtain ⟨x,neg⟩ := negRun (get b key 32) (by simp [WideStack.get])
  obtain ⟨out,last,h2⟩ := ended (acc.same h1.perm) (by rw [h1.perm,ry]) sy' sep x
  have full : Updated a m out (fun t => tailWrites (sp a) x p.y (headWrites (sp a) k t)) :=
    h1.next h2
  refine ⟨out,x,?_,full.perm,fun room => ⟨_,full.live room h⟩,?_,?_,?_,?_,?_,?_⟩
  · simp only [affineSetup,DeployWide.affine img ok h,AffineMachine.placement.1,guard,
      ↓reduceIte,Option.pure_def,Option.bind_eq_bind,Option.bind_some,first]
    exact bindAt neg last
  · change AffineNeg.execute _ (writeLE 32 (little (get b key 32))) = some x
    rw [packed]
    exact neg
  all_goals rw [full.mem]; dsimp only [AffineFrame.ptr,WideStack.dst,WideStack.src,tailWrites]
  · exact AffineFrame.zeroed ..
  · rw [AffineFrame.below _ _ _ _ (by omega)]
    unfold headWrites
    repeat rw [AffineFrame.apart _ _ _ _ _ (.inl (by omega))]
    exact AffineFrame.read _ _ _ _ (CompactFields.width ..)
  · rw [AffineFrame.below _ _ _ _ (by omega),AffineFrame.apart _ _ _ _ _ (.inl (by omega))]
    exact AffineFrame.read _ _ _ _ (CompactFields.width ..)
  · rw [AffineFrame.below _ _ _ _ (by omega)]
    exact AffineFrame.read _ _ _ _ (CompactFields.width ..)
  · rw [AffineFrame.below _ _ _ _ (by omega)]
    unfold headWrites
    repeat rw [AffineFrame.apart _ _ _ _ _ (.inl (by omega))]
    exact saved

private theorem args_read (access : Access a out) :
    readArgs a out = some (AffineFrame.args a (bytes out)) := by
  have challenge := access false (sp a+32) 32 (by omega) (by omega)
  have lo := access false (sp a+304) 32 (by omega) (by omega)
  have hi := access false (sp a+304+32) 32 (by omega) (by omega)
  have s := access false (sp a) 32 (by omega) (by omega)
  simp only [readArgs,AffineFrame.ptr,WideStack.dst,challenge,lo,hi,s,guard,↓reduceIte,
    Option.pure_def,Option.bind_eq_bind,Option.bind_some]

include img ok acc h size rd same sep saved scalar

/-- Neither the signature slice nor the old scratch memory is an
operand of the mapped execution. Arbitrary 64-byte signatures and
all coordinate encodings have the same projected arguments. -/
theorem affine_eq (t : State) (other : Stack) :
    affine a ⟨m,s+DeployReloc.entry+4*209,sp a+304⟩ =
      AffineMachine.prepare AffineLink.saved AffineLink.text a other sig t k
        (SignatureExit.coordinates a b) := by
  obtain ⟨out,x,done⟩ := affine_ready img ok acc h rd same sep saved scalar
  obtain ⟨_,challenge,lo,hi,scalar'⟩ :=
    AffineFrame.fields a other sig size t k x (SignatureExit.coordinates a b).y
  rw [affine,done.run,Option.bind_some,args_read (acc.same done.perm)]
  simp only [AffineMachine.prepare,AffineMachine.placement.1,guard,↓reduceIte,Option.pure_def,
    Option.bind_eq_bind,Option.bind_some,done.negated,AffineFrame.args,
    done.challenge,done.lo,done.hi,done.scalar,challenge,lo,hi,scalar']

/-- Recover the earlier handoff interface for use with the existing
reference proof. Its supplied operands occur only on the reference side. -/
theorem affine_handoff (t : State) :
    affine a ⟨m,s+DeployReloc.entry+4*209,sp a+304⟩ =
      DeployWide.handoff a AffineLink.saved sig (SignatureExit.coordinates a b) t
        ⟨m,s+DeployReloc.entry+4*209,sp a+304⟩ := by
  rw [affine_eq img ok acc h size rd same sep saved scalar t (bytes m)]
  simp only [DeployWide.handoff,DeployWide.affine img ok h,scalar,Option.bind_eq_bind,
    Option.bind_some]

#print axioms affine_ready
#print axioms affine_eq
#print axioms affine_handoff
end Fastpq.Security.DeploySig
