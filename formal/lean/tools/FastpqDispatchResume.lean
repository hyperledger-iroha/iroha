import FastpqDispatchOutcome
import FastpqDispatchHandoff

/-! Normal returns from the policy to the meter. The result buffer is the
one observed at the policy call. Direct dispatch leaves it in place.
Wrapped dispatch traces all eight copies, including the two after the
origin setter. That setter must return and preserve the private spills
and result object. A returned validation error is a normal result.
TODO: derive the policy's result representation, frame preservation and
the setter call from the loaded runtime. -/

-- Rust: crates/iroha_core/src/state/trigger_lifecycle.rs::pub(crate) fn with_trigger_lifecycle_origin<
-- Rust: crates/iroha_core/src/executor.rs::fn execute_metered_instructions(
namespace Fastpq.Security.DispatchResume
open DispatchUnwind
open DispatchNative (Cpu Data)
open DispatchCapture (setupPC thunkPC lifeDirectPC)
open DispatchCopy (Bytes word)
open DispatchResult (pop completeBody completeTry completeCatch)
set_option maxHeartbeats 850000
set_option maxRecDepth 12000

abbrev Tail := Words → Bytes → Cpu → Bytes → Prop

/-- These absolute frame and link addresses come from the lifecycle
prologue and the BL at slot 22 of the meter setup. -/
def Returns (base buf : Nat) (tail : Tail) : Prop :=
  ∀ (regs : Words) (v : Bytes), word v buf ≠ DispatchPanic.niche →
    ∃ z mem, tail regs v z mem ∧
      z.pc = setupPC+92 ∧ z.sp = base+608 ∧
      z.reg 29 = base+608+10832 ∧ z.reg 30 = setupPC+92 ∧
      ∀ i, i < 120 → mem (base+608+6464+i) = v (buf+i)

def plain (base : Nat) (y : Data) : Tail := fun regs v z mem =>
  DispatchOutcome.directReturn base ⟨regs,y.slot⟩ = some z ∧ mem = v

theorem direct (base : Nat) (y : Data) (fp : y.slot 592 = base+608+10832)
    (lr : y.slot 600 = setupPC+92) :
    Returns base (base+608+6464) (plain base y) := by
  intro regs v _
  obtain ⟨z,run,pc,sp,parent,link,_⟩ :=
    DispatchOutcome.direct base y regs y.slot (fun _ _ => rfl)
  exact ⟨z,v,⟨run,rfl⟩,pc.trans lr,sp,parent.trans fp,
    link.trans lr,fun _ _ => rfl⟩

/-- Each pop restores the link used by the next window. Compute the
moves from the executed windows. Reuse the lifecycle slots after the
preserving setter. -/
def caught {t m noise} (p : DispatchTransit.Path t m noise) (stack : Words)
    (y : Data) : Tail := fun regs v final mem =>
  ∃ k b z s j g x endState,
    pop t (DispatchCapture.thunk.drop 16) ⟨regs,stack⟩ = some (a t,k) ∧
    k.reg 30 = shimPC+52 ∧
    pop (a t) (shim.drop 13) ⟨k.reg,p.w.slot⟩ = some (d t,b) ∧ b.reg 30 = doCallPC+60 ∧
    completeBody t noise ⟨b.reg,p.z.slot⟩ = some z ∧
    pop (d t) (doCall.drop 31) z.toData = some (r t,s) ∧ s.reg 30 = rustTryPC+32 ∧
    completeTry t noise ⟨s.reg,p.y.slot⟩ = some j ∧
    pop (r t) ((rustTry.drop 11).take 3) j.toData = some (c t,g) ∧ g.reg 30 = catchingPC+112 ∧
    completeCatch t noise ⟨g.reg,p.x.slot⟩ = some x ∧
    pop (c t) (catching.drop 59) x.toData = some (l t,endState) ∧
    endState.reg 30 = m.reg 30 ∧ endState.reg 29 = m.reg 29 ∧
    let moved := applyMoves x.moves (applyMoves z.moves v)
    DispatchOutcome.select moved (l t) = some 19 ∧
    DispatchOutcome.normal (l t) noise y moved = some (final,mem)

theorem wrapped {t m noise} (p : DispatchTransit.Path t m noise) (stack : Words)
    (saved : stack 64 = p.entry.reg 29) (link : stack 72 = p.entry.reg 30)
    (y : Data) (fp : y.slot 592 = l t+608+10832) (lr : y.slot 600 = setupPC+92)
    (path : DispatchResult.Verified p) (outer : DispatchOutcome.Verified t y) :
    Returns (l t) (out t) (caught p stack y) := by
  intro regs v ok
  obtain ⟨k,b,z,s,j,g,x,endState,rk,_,lk,rb,lb,rz,mz,rs,ls,rj,_,rg,lg,rx,mx,re,fe,le,_⟩ :=
    path stack regs saved link
  obtain ⟨sel,f,mem,rc,pc,sp,parent,ret,same⟩ := outer.1 v noise ok
  refine ⟨f,mem,?_,pc.trans lr,sp,parent.trans fp,ret.trans lr,same⟩
  refine ⟨k,b,z,s,j,g,x,endState,rk,lk,rb,lb,rz,rs,ls,rj,rg,lg,rx,re,le,fe,?_⟩
  rw [mx,mz]
  exact ⟨sel,rc⟩

/-- Join both adapters and the caller to the selected continuation. The
three small stack offsets are relative to their own frame bases. -/
def Connected (base parent frame pc : Nat) (h reg caller slots : Words)
    (flag : Bool) (tail : Tail) : Prop :=
  let b := parent-320
  ∃ m p, DispatchCaller.run (b+240) h 23 (DispatchCaller.start reg caller) flag = some m ∧
    DispatchNative.run b 15 (DispatchNative.start m.reg slots) = some p ∧
    DispatchNative.Forwarded b m.reg p ∧ p.reg 8 = reg 8 ∧
    ∀ (reply : Data), (∀ i, i = 208 ∨ i = 216 ∨ i = 224 ∨ i = 232 → reply.slot i = p.slot i) →
      ∀ z (v : Bytes), word v (p.reg 8) ≠ DispatchPanic.niche →
      ∃ mid done final mem,
        DispatchNative.run b 5 ⟨reply,p.reg 30,p.sp⟩ = some mid ∧
        mid.sp = 240 ∧ mid.pc = DispatchCaller.callerPC+68 ∧
        DispatchCaller.run (b+240) h 4 ⟨⟨mid.reg,m.slot⟩,mid.pc,0⟩ z = some done ∧
        done.pc = pc ∧ b+240+done.sp = parent ∧ done.reg 29 = frame ∧
        tail done.reg v final mem ∧
        final.pc = setupPC+92 ∧ final.sp = base+608 ∧
        final.reg 29 = base+608+10832 ∧ final.reg 30 = setupPC+92 ∧
        ∀ i, i < 120 → mem (base+608+6464+i) = v (p.reg 8+i)

theorem connected {raw d w world r base parent frame pc h caller slots flag wrap profile tail} {reg : Words}
    (low : 320 ≤ parent) (fp : reg 29 = frame) (lr : reg 30 = pc)
    (ran : DispatchHandoff.Reached raw d w world r h reg (parent-320) caller slots flag wrap profile)
    (finish : Returns base (reg 8) tail) :
    Connected base parent frame pc h reg caller slots flag tail := by
  obtain ⟨_,m,p,_,_,call,_,_,_,_,_,run,forward,buffer,resume,_⟩ := ran
  refine ⟨m,p,call,run,forward,buffer,?_⟩
  intro reply saved z v valid
  obtain ⟨mid,done,a',stack,ret,b',back,depth,parentFrame,_⟩ := resume reply saved z
  rw [buffer] at valid
  obtain ⟨final,mem,exec,atPC,sp,restored,link,same⟩ := finish done.reg v valid
  have align : parent-320+240+80 = parent := by omega
  exact ⟨mid,done,final,mem,a',stack,ret,b',back.trans lr,by rw [depth]; exact align,parentFrame.trans fp,
    exec,atPC,sp,restored,link,by rw [buffer]; exact same⟩

#print axioms direct
#print axioms wrapped
#print axioms connected

end Fastpq.Security.DispatchResume
