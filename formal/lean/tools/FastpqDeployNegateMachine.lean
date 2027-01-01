import FastpqDeployNegateCall

/-! The same 19 instructions supply the inline MIR operation and
the two stores to the group frame. Follow the mapped caller from the
padding return through compression and reduction to V245. -/
namespace Fastpq.Security.DeployNegate
open IteratorMapping (Process)
open WideStack (Stack get sp)
open PlatformProcess (bytes)
open ScalarMachine (Caller)
open NoritoProof (Bytes)
open DecoderRefinement (little writeLE)
open SignatureInput (Point decodePoint neg Sha.State)
open DeployPadReturn (Access Space link)
open DeployService (Resident)
open DeployCaller (Pending Outcome)
open DeployWide (request)
set_option maxRecDepth 30000
set_option maxHeartbeats 1500000

def inlineNeg (bs : Bytes) : Option Nat := do
  AffineNeg.execute (← assemble template) bs

theorem assembled : assemble template = some AffineNeg.text := by decide +kernel

theorem archived {size : Nat} {lib : Stack} (good : DeployObject.certify size lib = true) :
    ∃ ws rows, DeployObject.extract size lib = some (ws,rows) ∧
      assemble template = some ((ws.drop 214).take 19) := by
  refine ⟨_,_,(DeployObject.source good).body,?_⟩
  rw [assembled]
  decide +kernel

theorem result {key : Bytes} {p : Point} (ok : decodePoint key = some p) :
    inlineNeg (writeLE 32 p.x) = some (neg p.x) := by
  have hx := (AffineArgs.decoded ok).1
  have read := AffineArgs.read _ hx
  have h := AffineNeg.words_eq (writeLE 32 p.x) (CompactFields.width ..) (by rw [read];exact hx)
  rw [read] at h
  rw [inlineNeg,assembled]
  exact h

variable {a : Caller} {s cache height k : Nat} {b d disk : Stack} {m out : Process}
  {sig key msg : Bytes} {p : Point}

structure Stored (s : Nat) (a : Caller) (m out : Process) (p : Point) : Prop where
  fetched : (ContextLink.words m (s+DeployReloc.entry+4*209) 36).map
    (fun ws => (ws.drop 5).take 19) = assemble template
  run : DeploySig.affineSetup a ⟨m,s+DeployReloc.entry+4*209,sp a+304⟩ = some out
  low : get (bytes out) (AffineFrame.ptr a).point 32 = writeLE 32 (neg p.x)
  high : get (bytes out) ((AffineFrame.ptr a).point+32) 32 = writeLE 32 p.y
  copied : Wrapper.walk program inlineNeg 5 0 (Wrapper.initial p) =
    some (get (bytes out) (AffineFrame.ptr a).point 32 ++
      get (bytes out) ((AffineFrame.ptr a).point+32) 32)

theorem stored {x : Nat} (img : DeployConsumer.Image disk b height s)
    (ok : DeployBind.check DeployMach.fileSize disk = true)
    (live : Resident a s cache b m d)
    (ready : DeploySig.AffineReady a s cache b m out sig k x)
    (point : decodePoint key = some p) (coords : SignatureExit.coordinates a b = p) :
    Stored s a m out p := by
  have r := ready.negated
  rw [coords,AffineMachine.placement.2.1] at r
  have w := result point
  rw [inlineNeg,assembled,Option.bind_eq_bind,Option.bind_some] at w
  have eq := Option.some.inj (r.symm.trans w)
  subst x
  refine ⟨?_,ready.run,ready.lo,by rw [ready.hi,coords],?_⟩
  · rw [DeployWide.affine img ok live,Option.map_some,AffineMachine.placement.2.1,assembled]
  · rw [Wrapper.executed,result point,Option.bind_some,ready.lo,ready.hi,coords]

def state (block : Bytes) := CompressMachine.sum SignatureInput.Sha.iv
  (ShaGraviola.process SignatureInput.Sha.iv (ShaGraviola.read block) SignatureInput.Sha.constants)

/-- The pending caller state fixes the input of the group operation.
The two processes between padding and group entry are the return from
padding and the return from the wide reduction, respectively. -/
def Reached (s : Nat) (a : Caller) (pending : Pending) (p : Point) (block : Bytes) : Prop :=
  ∃ pad reduced frame,
    DeployPadReturn.drive s a pending.mem pending.cpu (fun m _ _ _ => some m) = some pad ∧
    DeployPadReturn.compress pad s (request a s) = some (block,state block) ∧
    DeployWide.reduce pad (sp a) (sp a+304) (s+DeployReloc.entry+4*120) (state block) =
      some ⟨reduced,s+DeployReloc.entry+4*209,sp a+304⟩ ∧
    Stored s a reduced frame p ∧
    (∃ cache height disk b d,
      DeployConsumer.Image disk b height s ∧ DeployBind.check DeployMach.fileSize disk = true ∧
      Space a s cache ∧ Access a pad ∧ Resident a s cache b pad d) ∧
    DeployWide.readScalar reduced (sp a+304) = some (DeployWide.digest (state block)) ∧
    get (bytes frame) (AffineFrame.ptr a).challenge 32 =
      writeLE 32 (DeployWide.digest (state block)) ∧
    get (bytes frame) (AffineFrame.ptr a).scalar 32 = get (bytes pending.mem) (sp a) 32 ∧
    ∀ lr, DeployGroup.calculate s a lr pending.mem pending.cpu = DeployGroup.consumeAt s a lr frame

theorem reached {reg : Nat → ImportBinder.Bank} {pending : Pending} {t : DeployCaller.State}
    (img : DeployConsumer.Image disk b height s)
    (ok : DeployBind.check DeployMach.fileSize disk = true)
    (room : Space a s cache)
    (h : Outcome a s cache b d sig key msg reg m pending t)
    (point : decodePoint key = some p) (coords : SignatureExit.coordinates a b = p) :
    Reached s a pending p (SignatureInput.Sha.pad (sig.take 32 ++ key ++ msg)) := by
  obtain ⟨pad,_,live,acc,tag,block,seed,keep,go⟩ := DeployPadReturn.delivered img ok h.live room
    h.acc pending.cpu h.cpu h.seed h.block
  let bs := SignatureInput.Sha.pad (sig.take 32 ++ key ++ msg)
  have len : bs.length = 128 := by rw [show bs = _ from block.symm];simp [WideStack.get]
  have run : DeployPadReturn.compress pad s (request a s) = some (bs,state bs) := by
    have src := acc false (sp a+513) 128 (by omega) (by omega)
    have dst := acc false (sp a+304) 64 (by omega) (by omega)
    rw [DeployPadReturn.compress_eq img ok live (request a s) rfl rfl src dst block seed,
      CompressMachine.compress _ _ _ len (by rfl)]
    rfl
  obtain ⟨keyLive,tail,_⟩ := keep h.key
  obtain ⟨red,r⟩ := DeployWide.reduced img ok room acc live (state bs)
  have key' := DeploySig.reduced r keyLive
  obtain ⟨out,_,ready⟩ := DeploySig.affine_ready img ok r.acc r.live key'.rd key'.eq
    (by have := key'.apart;omega) (r.keep.trans (tail.trans h.scalar)) r.scalar
  refine ⟨pad,red,out,go _,run,r.run,stored img ok r.live ready point coords,
    ⟨_,_,_,_,_,img,ok,room,acc,live⟩,r.scalar,ready.challenge,ready.scalar.trans h.scalar.symm,?_⟩
  intro lr
  have req := DeployPadReturn.selected img.layout.fits room.room (acc false (sp a+512) 1
    (by omega) (by omega))
  simp only [tag,↓reduceIte] at req
  rw [DeployGroup.calculate,go,DeployGroup.start]
  refine DeployWide.bindAt (DeployPadReturn.callerWords_eq img ok live) ?_
  refine DeployWide.bindAt req ?_
  refine DeployWide.bindAt run ?_
  unfold DeployGroup.after
  refine DeployWide.bindAt r.run ?_
  exact DeployWide.bindAt ready.run rfl

#print axioms assembled
#print axioms archived
#print axioms result
#print axioms stored
#print axioms reached
end Fastpq.Security.DeployNegate
