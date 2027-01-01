import FastpqDeployPreserveImports

/-! The first 23 padding instructions see the verifier's actual input
pointers, cursor, link and saved bank. The 15 words after memcpy read
the resulting block, produce a tag and clear the cursor. -/
namespace Fastpq.Security.DeployPreserve.Pad
open ContextPad (Saved CPU)
open NoritoProof (Bytes)
open WideStack (Stack get sp)
open ScalarMachine (Caller)
open IteratorMapping (Process)
open DeployCaller (Call padFetched)
open DeployService (Resident)
open DeployPadReturn (padWords padWords_eq)
open DeployHash (padEntry pad)
open DecoderRefinement (little)
set_option maxRecDepth 32000
set_option maxHeartbeats 550000

def start (m : Process) (base : Nat) (t : Call) (v : GuardSave.Bank) : Option CPU := do
  let code ← ContextLink.words m t.pc 23
  let low := base-ContextPad.caller
  let off := t.buffer-base
  let r : CPU := {
    saved := incoming v t.saved t.lr
    clobber := fun _ => {}
    x0 := t.buffer-low
    x1 := t.trailer-low
    x2 := t.width
    x8 := t.result-low
    buf := get t.mem off 128
    used := little (get t.mem (off+128) 8) }
  ContextPad.run code (get t.mem (t.trailer-base) t.width) t.width r 23

variable {disk b d : Stack} {height s cache : Nat} {a : Caller} {m : Process}

theorem started (img : DeployConsumer.Image disk b height s)
    (ok : DeployBind.check DeployMach.fileSize disk = true) (h : Resident a s cache b m d)
    (base : Nat) (t : Call) (v : GuardSave.Bank) (room : 464 ≤ base) (pc : t.pc = s+padEntry)
    (x0 : t.buffer = base+368) (x1 : t.trailer = base+32) (x2 : t.width = 16)
    (x8 : t.result = base+512) (used : little (get t.mem 496 8) = 96) :
    start m base t v = some (clear (incoming v t.saved t.lr) (get t.mem 368 128)) := by
  unfold start
  simp only [pc,padFetched img ok h,Option.bind_eq_bind,Option.bind_some,x0,x1,x2,x8,
    ContextPad.caller,show base+368-(base-464) = 832 by omega,
    show base+32-(base-464) = 496 by omega,show base+512-(base-464) = 976 by omega,
    Nat.add_sub_cancel_left,Nat.reduceAdd,used]
  rfl

def transfer (s : Nat) (r : CPU) (block : Bytes) (code : List Nat) : Option (CPU × Bytes) := do
  guard (r.pc = 27)
  let next := r.pc+1
  let t := {r with pc := next, saved := {r.saved with x30 := s+padEntry+4*next}, buf := block}
  let out ← ContextPad.run (List.replicate 28 0 ++ code) [] 16 t 15
  let object ← ContextPad.output out
  return (out,object)

def emit (s : Nat) (a : Caller) (m : Process) (r : CPU) : Option (CPU × Bytes) := do
  let block ← PlatformMapped.readBlock a m
  let code ← padWords s m (r.pc+1) 15
  transfer s r block code

private theorem body (s : Nat) (r : Saved) (buf block : Bytes) :
    ∃ t, transfer s (copy s r buf) block ((pad.drop 28).take 15) =
      some (t,0::ContextPad.collect block) ∧
      t.pc = 132 ∧ t.sp = 0 ∧ t.returned = none ∧ t.saved.x19 = 976 ∧ t.used = 0 :=
  ⟨_,rfl,rfl,rfl,rfl,rfl,rfl⟩

theorem emitted (img : DeployConsumer.Image disk b height s)
    (ok : DeployBind.check DeployMach.fileSize disk = true) (h : Resident a s cache b m d)
    (r : Saved) (buf : Bytes) {block : Bytes} (len : block.length = 128)
    (read : PlatformMapped.readBlock a m = some block) :
    ∃ t, emit s a m (copy s r buf) = some (t,0::block) ∧
      t.pc = 132 ∧ t.sp = 0 ∧ t.returned = none ∧ t.saved.x19 = 976 ∧ t.used = 0 := by
  have first := padWords_eq img ok h 28 15 (by rw [DeployHash.lengths.1]; decide)
  simpa only [emit,read,show (copy s r buf).pc+1 = 28 by rfl,first,Option.bind_eq_bind,
    Option.bind_some,ContextPad.copied block len] using body s r buf block

#print axioms started
#print axioms emitted
end Fastpq.Security.DeployPreserve.Pad
