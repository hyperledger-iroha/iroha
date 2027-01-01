import FastpqDeployPreserveSlots

/-! The seven return instructions reload five pairs in reverse order,
deallocate the frame and return through X30. No live saved register
value is assumed at the start of the epilogue. -/
namespace Fastpq.Security.DeployPreserve.Pad
open ContextPad (Saved CPU)
open WideStack (Stack get sp)
open ScalarMachine (Caller)
open IteratorMapping (Process)
open DeployService (Resident)
open DeployPadReturn (Access padWords padWords_eq)
set_option maxRecDepth 26000
set_option maxHeartbeats 350000

structure Returned where
  mem : Process
  base : Nat
  pc : Nat
  saved : Saved

def pop (s base : Nat) (m : Process) (r : CPU) : Option Returned := do
  guard (r.pc = 132)
  let code ← padWords s m r.pc 7
  let stack ← load m base
  let out ← ContextPad.run (List.replicate 132 0 ++ code) [] 16 {r with stack} 7
  let pc ← out.returned
  return ⟨m,base-464+out.sp,pc,out.saved⟩

private theorem steps (base : Nat) (m : Process) (r : CPU) (v : Saved)
    (atRet : r.pc = 132) (atBase : r.sp = 0) (running : r.returned = none) :
    (do
      let out ← ContextPad.run (List.replicate 132 0 ++ ((DeployHash.pad.drop 132).take 7))
        [] 16 {r with stack := slots v} 7
      let pc ← out.returned
      return Returned.mk m (base-464+out.sp) pc out.saved) =
      some ⟨m,base-464+464,v.x30,v⟩ := by
  cases r
  simp only at atRet atBase running
  subst_vars
  rfl

theorem popped {a : Caller} {s cache height : Nat} {disk b d : Stack} {m : Process}
    (img : DeployConsumer.Image disk b height s) (ok : DeployBind.check DeployMach.fileSize disk = true)
    (h : Resident a s cache b m d) (lo : 464 ≤ sp a) (r : CPU)
    (atRet : r.pc = 132) (atBase : r.sp = 0) (running : r.returned = none)
    {v : Saved} (rd : load m (sp a) = some (slots v)) :
    pop s (sp a) m r = some ⟨m,sp a,v.x30,v⟩ := by
  have code := padWords_eq img ok h 132 7 (by rw [DeployHash.lengths.1]; decide)
  have go := steps (sp a) m r v atRet atBase running
  rw [Nat.sub_add_cancel lo] at go
  simpa only [pop,atRet,code,rd,guard,↓reduceIte,Option.pure_def,Option.bind_eq_bind,
    Option.bind_some] using go

#print axioms popped
end Fastpq.Security.DeployPreserve.Pad
