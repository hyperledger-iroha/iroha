import FastpqDeployPadReturnSlots
import FastpqDeployPadReturnFetch

/-! Derive the saved return address and the arguments of the second
platform call from the deployed padding routine. Addresses in the
padding interpreter are relative to its own stack pointer. -/
namespace Fastpq.Security.DeployPadReturn
open IteratorMapping (Process)
open ScalarMachine (Caller)
open NoritoProof (Bytes)
open WideStack (Stack get sp)
open DeployCaller (Call padPrefix padFetched)
open DeployService (Resident)
open DeployHash (padEntry pad)
open DecoderRefinement (little)
set_option maxRecDepth 30000
set_option maxHeartbeats 1600000

def link (s : Nat) := s+DeployReloc.entry+4*112

def atClear (base s : Nat) (buf : Bytes) : ContextPad.CPU :=
  { clobber := fun _ => {}
    pc := 23, sp := 0
    saved := {x19 := 976, x20 := 832, x21 := 16, x22 := 496, x23 := 16, x24 := 928, x29 := 448, x30 := link s}
    stack := slots (base+512) (link s)
    x0 := 929, x1 := 15, x2 := 16, x8 := 128
    buf := ContextPad.put buf 96 1 [128], used := 96 }

variable {disk b d : Stack} {height s cache : Nat} {a : Caller} {m : Process}

theorem captured (img : DeployConsumer.Image disk b height s)
    (ok : DeployBind.check DeployMach.fileSize disk = true) (h : Resident a s cache b m d)
    (base : Nat) (t : Call) (room : 464 ≤ base) (pc : t.pc = s+padEntry)
    (x0 : t.buffer = base+368) (x1 : t.trailer = base+32) (x2 : t.width = 16)
    (x8 : t.result = base+512) (saved : t.saved = base+512) (lr : t.lr = link s)
    (used : little (get t.mem 496 8) = 96) :
    padPrefix m base t = some (atClear base s (get t.mem 368 128)) := by
  unfold padPrefix
  simp only [pc,padFetched img ok h,Option.bind_eq_bind,Option.bind_some,x0,x1,x2,x8,saved,lr,
    ContextPad.caller,show base+368-(base-464) = 832 by omega,
    show base+32-(base-464) = 496 by omega,show base+512-(base-464) = 976 by omega,
    Nat.add_sub_cancel_left,Nat.reduceAdd,used]
  rfl

/-- The three setup instructions use only the callee-saved bank.
The platform runner handles the two BLs and supplies the resulting bytes. -/
def setup (s : Nat) (m : Process) (r : ContextPad.CPU) : Option ContextPad.CPU := do
  guard (r.pc = 23)
  let code ← padWords s m (r.pc+1) 3
  let t := {r with pc := r.pc+1, saved := {r.saved with x30 := s+padEntry+4*(r.pc+1)}}
  ContextPad.run (List.replicate (r.pc+1) 0 ++ code) [] 16 t 3

def atCopy (base s : Nat) (buf : Bytes) : ContextPad.CPU :=
  let r := atClear base s buf
  {r with pc := 27, x0 := 944, x1 := 496, x2 := 16, saved := {r.saved with x30 := s+padEntry+4*24}}

theorem setup_eq (img : DeployConsumer.Image disk b height s)
    (ok : DeployBind.check DeployMach.fileSize disk = true) (h : Resident a s cache b m d)
    (base : Nat) (buf : Bytes) :
    setup s m (atClear base s buf) = some (atCopy base s buf) := by
  have e := padWords_eq img ok h 24 3 (by rw [DeployHash.lengths.1]; decide)
  unfold setup
  simp only [show (atClear base s buf).pc = 23 by rfl,Nat.reduceAdd,guard,↓reduceIte,
    Option.pure_def,Option.bind_eq_bind,Option.bind_some,e]
  rfl

#print axioms captured
#print axioms setup_eq
end Fastpq.Security.DeployPadReturn
