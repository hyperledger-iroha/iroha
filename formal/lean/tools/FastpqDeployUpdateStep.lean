import FastpqDeployUpdateSource
import FastpqDeployUpdateTrace
import FastpqDeployUpdateFetch
import FastpqDeployUpdateBank

/-! Execute one update in the current process. Use the fetched callee
with the current source bytes and the cursor from the mapped context.
Suspend before the reloads with the emitted stack pairs and cursor.
The same instruction steps produce the requests sent to the library. -/
namespace Fastpq.Security.DeployUpdate
open IteratorMapping (Process)
open PlatformProcess (allow bytes)
open ContextUpdate (Saved CPU Scratch)
open NoritoProof (Bytes)
open ScalarMachine (Caller)
open WideStack (Stack sp)
open ImportBinder (Bank)
open DeployArgs (Args Op source)
open DeployBind (Dispatch)
set_option maxRecDepth 26000
set_option maxHeartbeats 900000

structure State where
  proc : Process
  base : Nat
  regs : Saved

structure Pending where
  args : Args
  code : List Nat
  result : CPU
  calls : List Dispatch

def lost (v : Bank) (pc : Nat) : Scratch :=
  ⟨v (pc*5),v (pc*5+1),v (pc*5+2),decide (v (pc*5+3)%2 = 1),decide (v (pc*5+4)%2 = 1)⟩

/-- The four stack pairs live at frame offsets 128 through 191.
Their typed slots are local to the callee interpreter. -/
def accessible (m : Process) (base ctx : Nat) :=
  decide (192 ≤ base) && allow m true (base-64) 64 &&
    allow m false (base-64) 64 && allow m false ctx 208

def prepare (s : Nat) (u : State) (ops : List Op) (v : Bank) : Option Pending := do
  let x ← issueAt s u.base u.regs ops
  let code ← fetch u.proc x.target
  guard (accessible u.proc u.base x.ctx)
  let raw ← source u.proc x.src x.len
  let c := read (bytes u.proc) x.ctx
  let start := ContextUpdate.start c {u.regs with x30 := x.link} x.len
  let (r,qs) ← run code raw x.len (lost v) start [] 44
  return ⟨x,code,r,qs⟩

theorem bindSome {α β : Type} {v : α} {x : Option α} {f : α → Option β} {out : Option β}
    (ok : x = some v) (rest : f v = out) : (x >>= f) = out := by
  rw [ok]
  exact rest

theorem guardBool {p : Bool} (h : p = true) : (guard p : Option Unit) = some () := by
  simp only [guard,h,↓reduceIte,Option.pure_def]

def memory (raw : Bytes) : ContextUpdate.Memory :=
  ⟨ChallengeLink.ivBytes.map Nat.toUInt8,buf raw,raw.length,0⟩

def ready (x : Args) (r : CPU) (raw : Bytes) : Pending :=
  ⟨x,ContextUpdate.text,r,if raw.length = 0 then DeployBind.initial else DeployBind.later raw.length⟩

variable {disk b d : Stack} {a : Caller} {m : Process} {height s cache : Nat} {raw chunk : Bytes}

private theorem allowed (h : Frame a s cache b m d raw) (low : 464 ≤ sp a) :
    accessible m (sp a) (sp a+96) = true := by
  have wr := h.acc true (sp a-64) 64 (by omega) (by omega)
  have rd := h.acc false (sp a-64) 64 (by omega) (by omega)
  have ctx := h.acc false (sp a+96) 208 (by omega) (by omega)
  simp only [accessible,show 192 ≤ sp a by omega,decide_true,wr,rd,ctx,Bool.and_self]

theorem prepared (img : DeployConsumer.Image disk b height s)
    (ok : DeployBind.check DeployMach.fileSize disk = true)
    (h : Frame a s cache b m d raw) (low : 464 ≤ sp a) (v : Bank)
    {ops : List Op} {r : Saved} {x : Args}
    (issue : issueAt s (sp a) r ops = some x)
    (target : x.target = s+DeployReloc.updateEntry) (ctx : x.ctx = sp a+96)
    (len : x.len = 32) (input : Input a b x.src chunk)
    (pos : raw.length = 0 ∨ raw.length = 32 ∨ raw.length = 64) :
    ∃ t, prepare s ⟨m,sp a,r⟩ ops v = some (ready x t raw) ∧
      Stopped t {r with x30 := x.link} (ContextUpdate.applied (memory raw) chunk) raw.length := by
  have code := fetched img ok h.live
  have access := allowed h low
  have loaded := input.loaded h
  have view := h.view
  rw [← target] at code
  rw [← ctx] at access view
  rw [← len] at loaded
  obtain ⟨t,steps,stop⟩ := replay (ChallengeLink.ivBytes.map Nat.toUInt8) (buf raw)
    raw.length 0 chunk {r with x30 := x.link} (lost v) pos
  refine ⟨t,?_,stop⟩
  unfold prepare
  refine bindSome issue ?_
  refine bindSome code ?_
  refine bindSome (guardBool access) ?_
  refine bindSome loaded ?_
  have e : run ContextUpdate.text chunk x.len (lost v)
      (ContextUpdate.start (read (bytes m) x.ctx) {r with x30 := x.link} x.len) [] 44 =
        some (t,(ready x t raw).calls) := by
    rw [view,len]
    exact steps
  refine bindSome e ?_
  rfl

#print axioms prepared
end Fastpq.Security.DeployUpdate
