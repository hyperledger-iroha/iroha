import FastpqDeployArgsTypes
import FastpqDeploySpillReturn

/-! Run a short update until its first paired reload. The same steps
produce the four saved pairs, new cursor and copy requests. The caller
uses the process left by those copies to finish the epilogue. -/
namespace Fastpq.Security.DeployUpdate
open NoritoProof (Bytes)
open ContextUpdate (CPU Receipt Saved Scratch step start text bl trace applied)
open DeployBind (Dispatch observe initial later)
open DeployReloc (updateEntry)
set_option maxRecDepth 36000
set_option maxHeartbeats 4800000

/-- Stop at the first reload. Consume fuel only for instructions executed.
The epilogue receives the same fetched code and the stopped CPU. -/
def run (code : List Nat) (src : Bytes) (span : Nat) (lost : Nat → Scratch) (r : CPU)
    (acc : List Dispatch) : Nat → Option (CPU × List Dispatch)
  | 0 => if r.pc = 77 then some (r,acc) else none
  | fuel+1 => do
    if r.pc = 77 then return (r,acc)
    let op ← code[r.pc]?
    let t ← step src span lost r op
    let qs := observe updateEntry ContextUpdate.entry r.pc op r.x0 r.v.x1 r.v.x2 t.pc t.s.x30 acc
    run code src span lost t qs fuel

private theorem tick (op : Nat) (src : Bytes) (lost : Nat → Scratch) (r : CPU)
    (acc : List Dispatch) (n : Nat) (atPC : text[r.pc]? = some op) (next : r.pc ≠ 77) :
    run text src 32 lost r acc (n+1) =
      (step src 32 lost r op).bind (fun t =>
        run text src 32 lost t (observe updateEntry ContextUpdate.entry r.pc op r.x0
          r.v.x1 r.v.x2 t.pc t.s.x30 acc) n) := by
  rw [run]
  simp only [next,↓reduceIte,atPC,Option.bind_eq_bind,Option.bind_some] <;> rfl

-- Infer the instruction at the current PC before reducing register effects.
local macro "advanceUpdate " : tactic => `(tactic| (
  rw [tick _ _ _ _ _ _ (by rfl) (by exact of_decide_eq_true rfl)]
  simp +decide only [step,start,bl,Option.bind_some,Option.bind_eq_bind,guard,pure,Pure.pure,
    ↓reduceIte,Nat.reduceAdd,Nat.reduceSub,Nat.reducePow,Nat.reduceMod,Nat.reduceAnd,
    Nat.reduceOr,Nat.reduceMul]))

structure Stopped (r : CPU) (s : Saved) (m : ContextUpdate.Memory) (used : Nat) : Prop where
  pc : r.pc = 77
  sp : r.sp = 0
  slots : DeploySpill.slots r = some (DeploySpill.encode s)
  mem : r.mem = m
  copies : r.transfers = trace used

theorem replay (iv buf : Bytes) (used : Nat) (count : UInt64) (src : Bytes)
    (s : Saved) (lost : Nat → Scratch) (pos : used = 0 ∨ used = 32 ∨ used = 64) :
    ∃ r, run text src 32 lost (start ⟨iv,buf,used,count⟩ s 32) [] 44 =
      some (r,if used = 0 then initial else later used) ∧
      Stopped r s (applied ⟨iv,buf,used,count⟩ src) used := by
  rcases pos with rfl | rfl | rfl
  · iterate 27 advanceUpdate
    exact ⟨_,rfl,⟨rfl,rfl,rfl,rfl,rfl⟩⟩
  · iterate 44 advanceUpdate
    exact ⟨_,rfl,⟨rfl,rfl,rfl,rfl,rfl⟩⟩
  · iterate 44 advanceUpdate
    exact ⟨_,rfl,⟨rfl,rfl,rfl,rfl,rfl⟩⟩

#print axioms replay
end Fastpq.Security.DeployUpdate
