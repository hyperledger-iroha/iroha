import FastpqDeployCallerFetch
import FastpqDeployCallerEffect

/-! Follow the caller's branch to the first 23 instructions of padding.
These instructions read the copied cursor, write the marker and prepare
the bzero arguments. The first relocated BL is the next instruction. -/
namespace Fastpq.Security.DeployCaller
open IteratorMapping (Process)
open ScalarMachine (Caller)
open WideStack (Stack get)
open DecoderRefinement (little)
open DeployMach (fileSize)
open DeployHash (padEntry pad)
open DeployService (Resident)
set_option maxRecDepth 32000
set_option maxHeartbeats 1400000

variable {disk b d : Stack} {sp s cache : Nat} {a : Caller} {m : Process}

theorem padFetched (img : DeployConsumer.Image disk b sp s)
    (ok : DeployBind.check fileSize disk = true) (h : Resident a s cache b m d) :
    ContextLink.words m (s+padEntry) 23 = some (ContextPad.text.take 23) := by
  have first (n : Nat) (hn : n ≤ pad.length) :
      ContextLink.words m (s+padEntry) n = some (pad.take n) := by
    unfold ContextLink.words
    induction n with
    | zero => rfl
    | succ n ih =>
      have word : IteratorMapping.fetch m (s+padEntry+4*n) = some (pad[n]'hn) := by
        apply DeployService.fetched h
        apply DeployBind.callWord ok (img.text.afterReturn h.same) img.layout.page
          img.layout.fits (.inr rfl)
        exact List.getElem?_eq_getElem hn
      rw [List.range_succ,List.mapM_append,ih (by omega),List.take_succ_eq_append_getElem hn]
      simp only [List.mapM_cons,List.mapM_nil,word]
      rfl
  rw [first 23 (by rw [DeployHash.lengths.1]; decide)]
  rfl

/-- The local stack is relative to the verifier SP. ContextPad addresses
are relative to the padding SP, 464 bytes below it. Its LDR at word 11
uses the field immediately after the 128-byte buffer. -/
def padPrefix (m : Process) (base : Nat) (t : Call) : Option ContextPad.CPU := do
  let code ← ContextLink.words m t.pc 23
  let low := base-ContextPad.caller
  let offset := t.buffer-base
  let cpu : ContextPad.CPU := {
    saved := {x21 := t.saved, x30 := t.lr}
    clobber := fun _ => {}
    x0 := t.buffer-low
    x1 := t.trailer-low
    x2 := t.width
    x8 := t.result-low
    buf := get t.mem offset 128
    used := little (get t.mem (offset+128) 8) }
  ContextPad.run code (get t.mem (t.trailer-base) t.width) t.width cpu 23

private theorem marker (mem : Stack) :
    ContextPad.put (get mem 368 128) 96 1 [128] = get (PlatformSequence.tag mem 464) 368 128 := by
  rfl

theorem padReached (img : DeployConsumer.Image disk b sp s)
    (ok : DeployBind.check fileSize disk = true) (h : Resident a s cache b m d)
    (base : Nat) (t : Call) (room : 464 ≤ base) (pc : t.pc = s+padEntry)
    (x0 : t.buffer = base+368) (x1 : t.trailer = base+32) (x2 : t.width = 16)
    (x8 : t.result = base+512) (used : little (get t.mem 496 8) = 96) :
    ∃ r, padPrefix m base t = some r ∧ r.pc = 23 ∧ r.sp = 0 ∧
      r.x0 = ContextPad.buffer+97 ∧ base-464+r.x0 = base+465 ∧ r.x1 = 15 ∧ r.x2 = 16 ∧
      r.buf = ContextPad.put (get t.mem 368 128) 96 1 [128] ∧ r.buf[96]? = some 128 ∧
      r.buf = get (PlatformSequence.tag t.mem 464) 368 128 := by
  have addr : base-464+(ContextPad.buffer+97) = base+465 := by
    unfold ContextPad.buffer ContextPad.caller
    omega
  unfold padPrefix
  simp only [pc,padFetched img ok h,Option.bind_eq_bind,Option.bind_some,x0,x1,x2,x8,
    ContextPad.caller,show base+368-(base-464) = 832 by omega,
    show base+32-(base-464) = 496 by omega,show base+512-(base-464) = 976 by omega,
    Nat.add_sub_cancel_left,Nat.reduceAdd,used]
  exact ⟨_,rfl,rfl,rfl,rfl,addr,rfl,rfl,rfl,rfl,marker t.mem⟩

#print axioms padFetched
#print axioms padReached
end Fastpq.Security.DeployCaller
