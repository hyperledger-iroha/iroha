import FastpqDeployGroupHelperMemory
import FastpqDeployGroupHelperBlock
import FastpqDeployGroupHelperFits

/-! Interpret the nineteen field blocks of the final point addition.
Each instruction reads the current process. Only the reference schedule
uses the array of fields. X22 and X23 name the same four field slots. -/
namespace Fastpq.Security.DeployGroup.Helper
open IteratorMapping (Process)
open GroupScan (Field)
open GroupSites (Call Kind code epadd)
open GroupOps (State Address)
open GroupSchedule (Memory write eval field)
open GroupWords (Fits)
set_option maxRecDepth 24000
set_option maxHeartbeats 1300000

private def supported : Kind → Bool
  | .plus | .minus | .twice | .constant | .product => true
  | _ => false

private theorem isKind {k : Kind} (yes : supported k = true) : HelperKind k := by
  cases k <;> simp [supported,HelperKind] at *

def permitted (c : Call) : Prop :=
  supported c.kind = true ∧ slot c.args.left.base c.args.left.offset ∧
    slot c.args.right.base c.args.right.offset ∧ slot c.args.dst.base c.args.dst.offset ∧
    (c.args.dst.base = 22 ∨ c.args.dst.base = 31)
  deriving Decidable

theorem epadd_permitted : ∀ c ∈ epadd, permitted c := by decide +kernel

def step (h : Nat) (st : Process × State) (c : Call) : Option (Process × State) :=
  helperBlock c.kind st.1 (addr h c.args.left) (addr h c.args.right) (addr h c.args.dst) st.2

def assign (mem : Memory) (c : Call) :=
  write true false mem c.args.dst (eval field mem c)

variable {h : Nat} {m : Process} {mem : Memory}

theorem readFits {x : Field} {p : Nat} (read : getField m p = some x) : Fits x := by
  unfold getField at read
  obtain ⟨_,_,read⟩ := Option.bind_eq_some_iff.mp read
  obtain ⟨_,_,read⟩ := Option.bind_eq_some_iff.mp read
  rw [← Option.some.inj read]
  exact ⟨UInt64.toNat_lt _,UInt64.toNat_lt _,UInt64.toNat_lt _,UInt64.toNat_lt _⟩

theorem step_eq (access : Allowed h m) (reads : Represents h m mem)
    (regs : State) {c : Call} (ok : permitted c) :
    ∃ z, step h (m,regs) c = some z ∧ Writes h m z.1 ∧ Represents h z.1 (assign mem c) := by
  obtain ⟨good,left,right,target,dst⟩ := ok
  have hx := reads _ _ left
  have hy := reads _ _ right
  let x := mem c.args.left.base c.args.left.offset
  let y := mem c.args.right.base c.args.right.offset
  let next := (code c.kind).foldl (GroupOps.step x y) regs
  have fit : Fits next.out := helperFits (isKind good) (readFits hx) (readFits hy) regs
  have produced : next.out = eval field mem c :=
    congrFun (congrFun (GroupSchedule.registers (fun _ _ => regs)) mem) c
  obtain ⟨u,done,w,repr⟩ := put access reads target (by omega) fit
  refine ⟨(u,next),?_,w,?_⟩
  · dsimp only [step,addr]
    rw [helperBlock_eq hx hy]
    change (putField m (addr h c.args.dst) next.out).map (fun t => (t,next)) = _
    rw [done]; rfl
  · rw [assign,← produced]
    exact repr

theorem run_eq (access : Allowed h m) (reads : Represents h m mem)
    (regs : State) (cs : List Call) (ok : ∀ c ∈ cs, permitted c) :
    ∃ z, cs.foldlM (step h) (m,regs) = some z ∧ Writes h m z.1 ∧
      Represents h z.1 (cs.foldl assign mem) := by
  induction cs generalizing m mem regs with
  | nil => exact ⟨(m,regs),rfl,.refl _,reads⟩
  | cons c cs ih =>
    obtain ⟨⟨u,r⟩,done,w,post⟩ := step_eq access reads regs (ok c (by simp))
    obtain ⟨z,rest,v,final⟩ := ih (w.allowed access) post r
      (fun k hk => ok k (List.mem_cons_of_mem c hk))
    refine ⟨z,?_,w.trans v,final⟩
    rw [List.foldlM_cons,done]
    exact rest

#print axioms epadd_permitted
#print axioms readFits
#print axioms step_eq
#print axioms run_eq
end Fastpq.Security.DeployGroup.Helper
