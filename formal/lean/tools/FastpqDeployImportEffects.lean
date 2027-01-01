import FastpqDeployCallerCalls

/-! Track the X27,X28 pair through the fetched short platform paths.
The register destinations are read from the word, including the base
writeback on post-indexed byte and doubleword accesses. PlatformCPU
supplies the control, projected data registers and memory operations. -/
namespace Fastpq.Security.DeployPreserve.Imports
open PlatformCPU (State step minus limit)
open PlatformProcess (bytes allow commit)
open IteratorMapping (Process fetch)
open PlatformExec (Job)
set_option maxRecDepth 20000
set_option maxHeartbeats 500000

abbrev Pair := UInt64 × UInt64

def assign (r : Pair) (d x : Nat) : Pair :=
  if d = 27 then (x.toUInt64,r.2) else if d = 28 then (r.1,x.toUInt64) else r

/-- The literal source and arithmetic fields of each form come from
the supported platform instructions. Decode the destination separately.
The compare aliases have Rd = 31. SIMD zeroing has no integer destination. -/
def effect (s : State) (w : Nat) (r : Pair) : Option Pair :=
  let d := w%32
  let n := w/32%32
  let imm := w/1024%4096
  if w/32 = 0xcb010003/32 then some (assign r d (minus s.x0 s.x1))
  else if w/32 = 0xeb02007f/32 then some (assign r d (minus s.x3 s.x2))
  else if w/32 = 0xaa0103e2/32 then some (assign r d s.x1)
  else if w/32 = 0xca010021/32 then some (assign r d (s.x1 ^^^ s.x1))
  else if w/32 = 0xaa0003e3/32 then some (assign r d s.x0)
  else if w/2^22 = 0xf1000000/2^22 ∧ n = 2 then some (assign r d (minus s.x2 imm))
  else if w/2^22 = 0xb1000000/2^22 ∧ n = 2 then some (assign r d ((s.x2+imm)%limit))
  else if w = 0x6e201c00 ∨ (w/2^24 = 0x54 ∧ w/16%2 = 0) then some r
  else if w/1024 = 0xf8408426/1024 ∨ w/1024 = 0x38401426/1024 then
    let width := w/4096%512
    if n = 1 then
      some (assign (assign r d (PlatformMemory.load s.mem s.x1 width)) n ((s.x1+width)%limit))
    else none
  else if w/1024 = 0xf8008466/1024 ∨ w/1024 = 0x38001466/1024 then
    if n = 3 then some (assign r n ((s.x3+w/4096%512)%limit)) else none
  else none

theorem effect_eq {s t : State} {w : Nat} (ok : step s w = some t) (r : Pair) :
    effect s w r = some r := by
  unfold step at ok
  split at ok <;> cases ok <;> rfl

abbrev Result := Nat × Nat × Nat × Process

/-- The changing process provides instruction fetch and data reads.
RET X30 reads the platform link and changes no general-purpose register. -/
def run (m : Process) (base : Nat) (regs : State) (r : Pair) : Nat → Option (Result × Pair)
  | 0 => none
  | n+1 => do
    let s := {regs with mem := bytes m}
    let w ← fetch m (base+s.pc)
    if w = 0xd65f03c0 then return ((s.lr,s.sp,s.x0,m),r)
    guard (PlatformBus.allowed (allow m) s w)
    let t ← step s w
    let next ← effect s w r
    run (commit m s w t.mem) base t next n

theorem run_eq (m : Process) (base : Nat) (regs : State) (r : Pair) (n : Nat) :
    run m base regs r n = (PlatformProcess.run m base regs n).map (fun t => (t,r)) := by
  induction n generalizing m regs with
  | zero => rfl
  | succ n ih =>
    let s := {regs with mem := bytes m}
    rw [run,PlatformProcess.run]
    cases fetch m (base+s.pc) with
    | none => rfl
    | some w =>
      by_cases ret : w = 0xd65f03c0
      · simp only [Option.bind_eq_bind,Option.bind_some,ret,↓reduceIte,Option.pure_def,
          Option.map_some]
      by_cases yes : PlatformBus.allowed (allow m) s w = true
      · cases ok : step s w with
        | none =>
          simp only [Option.bind_eq_bind,Option.bind_some,ret,↓reduceIte,guard,Option.pure_def,
            show PlatformBus.allowed (allow m) {regs with mem := bytes m} w = true from yes,
            show step {regs with mem := bytes m} w = none from ok,Option.bind_none,Option.map_none]
        | some t =>
          simp only [Option.bind_eq_bind,Option.bind_some,ret,↓reduceIte,guard,Option.pure_def,
            show PlatformBus.allowed (allow m) {regs with mem := bytes m} w = true from yes,
            show step {regs with mem := bytes m} w = some t from ok,
            show effect {regs with mem := bytes m} w r = some r from effect_eq ok r,ih]
      · simp only [Option.bind_eq_bind,Option.bind_some,ret,↓reduceIte,guard,
          show ¬ PlatformBus.allowed (allow m) {regs with mem := bytes m} w = true from yes] <;> rfl

def invoke (m : Process) (lr pc : Nat) (j : Job) (r : Pair) : Option (Process × Pair) := do
  let ((link,sp,x0,t),next) ← run m pc (DeployService.start (bytes m) lr j) r 67
  guard (link = lr ∧ sp = j.sp ∧ x0 = j.dst)
  return (t,next)

theorem invoke_eq (m : Process) (lr pc : Nat) (j : Job) (r : Pair) :
    invoke m lr pc j r = (DeployService.invoke m lr pc j).map (fun t => (t,r)) := by
  unfold invoke DeployService.invoke
  rw [run_eq]
  cases PlatformProcess.run m pc (DeployService.start (bytes m) lr j) 67 with
  | none => rfl
  | some v =>
    obtain ⟨link,sp,x0,t⟩ := v
    by_cases ok : link = lr ∧ sp = j.sp ∧ x0 = j.dst <;> simp [guard,ok] <;> rfl

#print axioms effect_eq
#print axioms run_eq
#print axioms invoke_eq
end Fastpq.Security.DeployPreserve.Imports
