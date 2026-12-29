import FastpqDispatchCaller
import FastpqDispatchBorrow

/-! Join the native closure to the two arm64 adapters. Resolve the four
pointers by the source locations of the metered invocation. Neither the
register contents at the direct adapter nor a table of typed results is
a premise. The projection starts with a borrowed signed slice, the local
Initial clone and the reborrowed overlay of this invocation.
TODO: establish the meter's incoming addresses, provenance, allocation
and disjoint stack windows in a single loaded node execution. -/

-- Rust: crates/iroha_core/src/executor.rs::fn execute_metered_instructions(
namespace Fastpq.Security.DispatchHandoff
open DispatchNative
open DispatchBorrow (Frame)
open TransferDispatch (Ref stated)
open AuthenticatedExecution (Evidence)
open Iroha.Isi.Asset.Numeric (W)
open NoritoProof (Bytes)
abbrev Words := Nat → Nat
set_option maxHeartbeats 500000

/-- Base addresses of the four distinct objects in this projection.
x3 of the meter is its fee input. x4 is the base of the signed slice. -/
def Separate (r : Words) : Prop :=
  r 1 ≠ r 0 ∧ r 2 ≠ r 0 ∧ r 2 ≠ r 1 ∧ r 4 ≠ r 0 ∧ r 4 ≠ r 1 ∧ r 4 ≠ r 2

def resolve (r : Words) (f : Frame) (p : Nat) : Option Ref :=
  if p = r 0 then f.load .executor
  else if p = r 1 then f.load (.overlay (r 1))
  else if p = r 2 then f.load .authority
  else if p = r 4 then f.load (.item 0)
  else none

/-- The first four words of the five-word closure are read before the
direct call. The fifth points at the ordinal, unused on this branch. -/
structure Ready (r h g : Words) : Prop where
  absent : h (h (g 0)) = 0
  state : g 1 = r 1
  executor : h (g 0+8) = r 0
  signer : h (g 0+16) = r 2
  item : h (g 0+24) = r 4

variable {raw : Bytes} {d : Evidence} {w finalWorld : W} {r h g : Words}

theorem addresses (sep : Separate r) (ready : Ready r h g)
    {b m} (entered : DispatchCaller.Direct b h g m) :
    m.reg 0 = r 0 ∧ m.reg 1 = r 1 ∧ m.reg 2 = r 2 ∧ m.reg 3 = r 4 ∧
    ∀ f, resolve r f (m.reg 0) = f.load .executor ∧
      resolve r f (m.reg 1) = f.load (.overlay (r 1)) ∧
      resolve r f (m.reg 2) = f.load .authority ∧
      resolve r f (m.reg 3) = f.load (.item 0) := by
  obtain ⟨a,c,e,i,j,k⟩ := sep
  rw [entered.executor,entered.transaction,entered.authority,entered.item,
    ready.executor,ready.state,ready.signer,ready.item]
  simp [resolve,a,c,e,i,j,k]

/-- Both frames use the same physical SP at the handoff. The 240 bytes
for the adapters end at the start of the closure's 80-byte frame. On a
normal return, restore all three frames and preserve X0 and X1. X8 passes the
indirect result buffer on entry. -/
def Resume (b : Nat) (h g : Words) (m p : Cpu) : Prop :=
  ∀ out : Data, (∀ k, k = 208 ∨ k = 216 ∨ k = 224 ∨ k = 232 → out.slot k = p.slot k) →
    ∀ z, ∃ mid done,
      run b 5 ⟨out,p.reg 30,p.sp⟩ = some mid ∧
      mid.sp = 240 ∧ mid.pc = DispatchCaller.callerPC+68 ∧
      DispatchCaller.run (b+240) h 4 ⟨⟨mid.reg,m.slot⟩,mid.pc,0⟩ z = some done ∧
      done.pc = g 30 ∧ done.sp = 80 ∧ done.reg 29 = g 29 ∧ done.reg 30 = g 30 ∧
      done.reg 0 = out.reg 0 ∧ done.reg 1 = out.reg 1

theorem resume {b m p} (entered : DispatchCaller.Direct (b+240) h g m)
    (ret : Returns b m.reg p) : Resume b h g m p := by
  intro out saved z
  obtain ⟨mid,ran,pc,sp,_,_,a,c,_⟩ := ret out saved
  obtain ⟨done,exit,dest,top,fp,link,x,y,_⟩ := DispatchCaller.returned entered mid.reg z
  rw [← pc,entered.stack] at exit
  exact ⟨mid,done,ran,sp,pc.trans entered.link,exit,dest,top,fp,link,x.trans a,y.trans c⟩

def Reached (raw : Bytes) (d : Evidence) (w finalWorld : W)
    (r h g : Words) (b : Nat) (a slots : Words) (z wrapped profile : Bool) : Prop :=
  ∃ f m p, DispatchBorrow.prepare raw (r 1) wrapped profile = some f ∧
    f.call = some (stated d) ∧
    DispatchCaller.run (b+240) h 23 (DispatchCaller.start g a) z = some m ∧
    DispatchCaller.Direct (b+240) h g m ∧
    m.reg 0 = r 0 ∧ m.reg 1 = r 1 ∧ m.reg 2 = r 2 ∧ m.reg 3 = r 4 ∧
    run b 15 (start m.reg slots) = some p ∧ Forwarded b m.reg p ∧
    p.reg 8 = g 8 ∧ Resume b h g m p ∧
    (∀ s, let code := ((arguments b (resolve r f) p).bind TransferDispatch.policy).map
            (TransferDispatch.handler s)
          code = TransferDispatch.dispatch raw s ∧
          code.map (fun prog => prog.run w) = some (.ok ((),finalWorld))) ∧
    ∀ exit : DispatchBorrow.Exit Nat,
      let (block,after,outcome) := DispatchBorrow.finish f exit
      (block = 6 ∨ block = 8) ∧ outcome = exit ∧ after.load .executor = none ∧
        after.load (.overlay (r 1)) = none ∧ after.input = f.input ∧ after.call = none

theorem reached (signed : PaymentInput.extract raw = some d.tx)
    (single : d.tx.payload.instructions = [.transfer d.action])
    (native : Verified raw d w finalWorld) (sep : Separate r) (ready : Ready r h g)
    (b : Nat) (a slots : Words) (z wrapped profile : Bool) :
    Reached raw d w finalWorld r h g b a slots z wrapped profile := by
  let f := DispatchBorrow.active d.tx (r 1)
  have made := DispatchBorrow.frame signed single (r 1) wrapped profile
  have called := DispatchBorrow.call_eq signed single (r 1) wrapped profile
  rw [made,Option.bind_some] at called
  obtain ⟨m,ran,entered⟩ := DispatchCaller.direct (b+240) h g a z ready.absent
  obtain ⟨e,t,a',i,refs⟩ := addresses sep ready entered
  obtain ⟨p,stepped,supplied,ret,program⟩ := native b m.reg slots
  refine ⟨f,m,p,made,called,ran,entered,e,t,a',i,stepped,supplied,
    supplied.resultBuffer.trans entered.result,resume entered ret,?_,?_⟩
  · obtain ⟨xe,xt,xa,xi⟩ := refs f
    obtain ⟨he,ht,ha,hi⟩ := DispatchBorrow.loads single (r 1)
    exact program (resolve r f) (xe.trans he) (xt.trans ht) (xa.trans ha) (xi.trans hi)
  · intro exit
    obtain ⟨edge,res,dead,free,_,_,input,no⟩ := DispatchBorrow.released f exit
    exact ⟨edge,res,dead,free _,input,no⟩

#print axioms addresses
#print axioms resume
#print axioms reached

end Fastpq.Security.DispatchHandoff
