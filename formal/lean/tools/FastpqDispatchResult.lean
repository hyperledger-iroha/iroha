import FastpqDispatchTransit

/-! Normal return through AssertUnwindSafe, do_call, __rust_try and
catch_unwind. A Rust error returned by the body is still a normal
return here. The proof transports arbitrary storage, without interpreting
padding as an initialized Rust value.
TODO: prove initialization and the inner Result layout from the policy
body, and verify the journal setter used before the final two result copies. -/

-- Rust: crates/iroha_core/src/state/trigger_lifecycle.rs::pub(crate) fn with_trigger_lifecycle_origin<
namespace Fastpq.Security.DispatchResult
open DispatchUnwind
open DispatchTransit (Path)
open DispatchCopy (Bytes byte_copy word_copy word)
open DispatchNative (Data put restore)
set_option maxRecDepth 12288
set_option maxHeartbeats 650000

def bodyMoves (t : Nat) : List Move :=
  [⟨d t+344,out t,120⟩,⟨d t+104,d t+344,120⟩,⟨c t+72,d t+104,120⟩]

def resultMoves (t : Nat) : List Move :=
  [⟨c t+376,c t+72,120⟩,⟨c t+256,c t+376,120⟩,⟨l t+168,c t+256,120⟩]

def transfer (t : Nat) (v : Bytes) := applyMoves (resultMoves t) (applyMoves (bodyMoves t) v)

theorem bytes (t : Nat) (v : Bytes) (i : Nat) (bound : i < 120) :
    transfer t v (l t+168+i) = v (out t+i) := by
  simp only [transfer,resultMoves,bodyMoves,applyMoves]
  rw [byte_copy _ (l t+168) (c t+256) 120 i (by unfold l c; omega) bound,
      byte_copy _ (c t+256) (c t+376) 120 i (by omega) bound,
      byte_copy _ (c t+376) (c t+72) 120 i (by omega) bound,
      byte_copy _ (c t+72) (d t+104) 120 i (by unfold c d; omega) bound,
      byte_copy _ (d t+104) (d t+344) 120 i (by omega) bound,
      byte_copy _ (d t+344) (out t) 120 i (by unfold out; omega) bound]

theorem first (t : Nat) (v : Bytes) :
    word (transfer t v) (l t+168) = word v (out t) := by
  simp only [transfer,resultMoves,bodyMoves,applyMoves]
  rw [word_copy _ (l t+168) (c t+256) 120 0 (by unfold l c; omega) (by decide),
      word_copy _ (c t+256) (c t+376) 120 0 (by omega) (by decide),
      word_copy _ (c t+376) (c t+72) 120 0 (by omega) (by decide),
      word_copy _ (c t+72) (d t+104) 120 0 (by unfold c d; omega) (by decide),
      word_copy _ (d t+104) (d t+344) 120 0 (by omega) (by decide),
      word_copy _ (d t+344) (out t) 120 0 (by unfold out; omega) (by decide)]
  rfl

/-- LDP with the checked frame offsets, followed by the matching stack
adjustment and RET. X27 and X28 are also restored for the two large frames. -/
def pop (sp : Nat) (ws : List Nat) (x : Data) : Option (Nat × Data) :=
  match ws with
  | [0xa9447bfd,0x910143ff,0xd65f03c0] => some (sp+80,restore x 64)
  | [0xa9457bfd,0x910183ff,0xd65f03c0] => some (sp+96,restore x 80)
  | [0xa95e7bfd,0xa95d6ffc,0x9107c3ff,0xd65f03c0] =>
    some (sp+496,put (put (restore x 480) 28 (x.slot 464)) 27 (x.slot 472))
  | [0xa9417bfd,0x910083ff,0xd65f03c0] => some (sp+32,restore x 16)
  | [0x910883ff,0xa9417bfd,0xa8c26ffc,0xd65f03c0] =>
    some (sp+576,put (put (restore x 560) 28 (x.slot 544)) 27 (x.slot 552))
  | _ => none

def completeBody (t : Nat) (scratch : Nat → Words) (m : Data) : Option Frame :=
  run (d t) (doCallPC+60) scratch ((doCall.drop 15).take 16) ⟨m,[]⟩

def completeTry (t : Nat) (scratch : Nat → Words) (m : Data) : Option Frame :=
  run (r t) (rustTryPC+32) scratch ((rustTry.drop 8).take 3) ⟨m,[]⟩

/-- TBNZ W0,#0 skips the normal result on panic. The following B and
the final branch into the epilogue stay in this symbol. -/
def completeCatch (t : Nat) (scratch : Nat → Words) (m : Data) : Option Frame := do
  guard (catching[28]? = some 0x37000260 ∧ catching[29]? = some 0x14000001 ∧
    catching[46]? = some 0x1400000d ∧ m.reg 0 % 2 = 0)
  run (c t) (catchingPC+120) scratch ((catching.drop 30).take 16) ⟨m,[]⟩

theorem body (t : Nat) (scratch : Nat → Words) (m : Data) (fp : m.reg 29 = d t+480)
    (result : m.slot 16 = out t) (dst : m.slot 32 = c t+72) :
    ∃ x, completeBody t scratch m = some x ∧ x.moves = bodyMoves t ∧
      x.slot 480 = m.slot 480 ∧ x.slot 488 = m.slot 488 := by
  let x := (completeBody t scratch m).getD ⟨m,[]⟩
  refine ⟨x,rfl,?_,rfl,rfl⟩
  change [Move.mk (m.reg 29-136) (m.slot 16) 120,⟨d t+104,m.reg 29-136,120⟩,
    ⟨m.slot 32,d t+104,120⟩] = _
  rw [fp,result,dst,show d t+480-136=d t+344 by omega]
  rfl

theorem success (t : Nat) (scratch : Nat → Words) (m : Data) :
    ∃ x, completeTry t scratch m = some x ∧ x.reg 0 = 0 ∧ x.slot = m.slot :=
  ⟨(completeTry t scratch m).getD ⟨m,[]⟩,rfl,rfl,rfl⟩

theorem finish (t : Nat) (scratch : Nat → Words) (m : Data) (fp : m.reg 29 = c t+560)
    (result : m.slot 32 = l t+168) (normal : m.reg 0 = 0) :
    ∃ x, completeCatch t scratch m = some x ∧ x.moves = resultMoves t ∧
      x.slot 560 = m.slot 560 ∧ x.slot 568 = m.slot 568 := by
  let x := (run (c t) (catchingPC+120) scratch ((catching.drop 30).take 16) ⟨m,[]⟩).getD ⟨m,[]⟩
  refine ⟨x,?_,?_,rfl,rfl⟩
  · unfold completeCatch
    rw [normal]
    rfl
  · change [Move.mk (m.reg 29-184) (c t+72) 120,⟨c t+256,m.reg 29-184,120⟩,
      ⟨m.slot 32,c t+256,120⟩] = _
    rw [fp,result,show c t+560-184=c t+376 by omega]
    rfl

variable {t : Nat} {m : Data} {scratch : Nat → Words}

/-- X8 is the callback buffer. When control resumes at the thunk's
epilogue, thread each restored link and frame through the next return.
Private spills are retained across calls. -/
def Verified (p : Path t m scratch) : Prop :=
  ∀ (slots regs : Words), slots 64 = p.entry.reg 29 → slots 72 = p.entry.reg 30 →
  ∃ k b z y j g x done,
    pop t (DispatchCapture.thunk.drop 16) ⟨regs,slots⟩ = some (a t,k) ∧
    k.reg 29 = a t+80 ∧ k.reg 30 = shimPC+52 ∧
    pop (a t) (shim.drop 13) ⟨k.reg,p.w.slot⟩ = some (d t,b) ∧ b.reg 30 = doCallPC+60 ∧
    completeBody t scratch ⟨b.reg,p.z.slot⟩ = some z ∧ z.moves = bodyMoves t ∧
    pop (d t) (doCall.drop 31) z.toData = some (r t,y) ∧ y.reg 30 = rustTryPC+32 ∧
    completeTry t scratch ⟨y.reg,p.y.slot⟩ = some j ∧ j.reg 0 = 0 ∧
    pop (r t) ((rustTry.drop 11).take 3) j.toData = some (c t,g) ∧ g.reg 30 = catchingPC+112 ∧
    completeCatch t scratch ⟨g.reg,p.x.slot⟩ = some x ∧ x.moves = resultMoves t ∧
    pop (c t) (catching.drop 59) x.toData = some (l t,done) ∧
    done.reg 29 = m.reg 29 ∧ done.reg 30 = m.reg 30 ∧
    ∀ v, let mem := applyMoves x.moves (applyMoves z.moves v)
         (∀ i, i < 120 → mem (l t+168+i) = v (p.entry.reg 8+i)) ∧
         word mem (l t+168) = word v (p.entry.reg 8)

theorem verified (p : Path t m scratch) (result : m.reg 8 = l t+168) : Verified p := by
  intro slots regs hfp hlr
  obtain ⟨_,output,frame,link⟩ := DispatchTransit.entry p
  let k := restore ⟨regs,slots⟩ 64
  let b := restore ⟨k.reg,p.w.slot⟩ 80
  have fp : b.reg 29 = d t+480 := p.wrapped.saved.trans p.called.fp
  have dst : p.z.slot 32 = c t+72 :=
    p.called.data.trans (p.tried.argument.trans p.data)
  obtain ⟨z,doZ,mz,_,lz⟩ := body t scratch ⟨b.reg,p.z.slot⟩ fp p.called.output dst
  let y := put (put (restore z.toData 480) 28 (z.slot 464)) 27 (z.slot 472)
  obtain ⟨j,doJ,zero,slotsJ⟩ := success t scratch ⟨y.reg,p.y.slot⟩
  let g := restore j.toData 16
  have parent : g.reg 29 = c t+560 := by
    change j.slot 16 = _
    rw [slotsJ]
    exact p.tried.saved.trans p.parent
  have resume : g.reg 30 = catchingPC+112 := by
    change j.slot 24 = _
    rw [slotsJ]
    exact p.tried.link.trans p.ret
  obtain ⟨x,doX,mx,fx,lx⟩ := finish t scratch ⟨g.reg,p.x.slot⟩ parent
    (p.caught.result.trans result) zero
  let done := put (put (restore x.toData 560) 28 (x.slot 544)) 27 (x.slot 552)
  refine ⟨k,b,z,y,j,g,x,done,rfl,hfp.trans frame,hlr.trans link,rfl,p.wrapped.link,doZ,mz,rfl,
    lz.trans p.called.link,doJ,zero,rfl,resume,doX,mx,rfl,fx.trans p.caught.saved,
    lx.trans p.caught.link,?_⟩
  intro v
  rw [mz,mx,output]
  exact ⟨bytes t v,first t v⟩

#print axioms bytes
#print axioms first
#print axioms body
#print axioms success
#print axioms finish
#print axioms verified

end Fastpq.Security.DispatchResult
