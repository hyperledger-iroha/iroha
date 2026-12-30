import FastpqDeployArgsTypes

/-! Build the physical copy requests from the context and input
pointers captured at the three update branches. The two calls inside
padding still use offsets from the callee's own stack pointer. -/
namespace Fastpq.Security.DeployArgs
open ScalarMachine (Caller)
open ImportBinder (Bank)
open ImportCalls (Site)
open ImportFrames (frame)
open PlatformExec (Job)
open DeployBind (Dispatch)
open WideStack (Stack)
open NoritoProof (Bytes)
set_option maxRecDepth 24000
set_option maxHeartbeats 900000

/-- The first update calls memcpy once. The next two updates also issue
a zero-length call at their respective one-past input pointers. -/
private def input (p : Plan) : Nat → Args
  | 0 => p.first
  | 1 | 2 => p.second
  | _ => p.third

def request (a : Caller) (reg : Nat → Bank) (x : Args)
    (i : Nat) (site : Site) (q : Dispatch) : Option Job := do
  guard (q.base = DeployService.deployedBase site ∧ q.site = ImportCalls.index site)
  match site, q.src with
  | .first, some off | .next, some off =>
    guard (q.target = DeployHash.copy ∧ off+q.len ≤ x.len)
    let src := x.src+off
    return PlatformTrace.make a reg i site (x.ctx+q.dst)
      (if q.len = 0 then src%PlatformCPU.limit else src) q.len
  | .clear, none =>
    guard (q.target = DeployHash.zero)
    return PlatformTrace.make a reg i site (frame a site+q.dst) 0 q.len
  | .trailer, some off =>
    guard (q.target = DeployHash.copy)
    return PlatformTrace.make a reg i site (frame a site+q.dst) (frame a site+off) q.len
  | _, _ => none

def jobs (a : Caller) (reg : Nat → Bank) (p : Plan) (qs : List Dispatch) :
    Option (List Job) := do
  guard (qs.length = ImportSchedule.sites.length)
  (qs.zip ImportSchedule.sites).zipIdx.mapM fun ((q,site),i) => request a reg (input p i) i site q

theorem converted {a : Caller} {b : Stack} {sig k msg : Bytes}
    (borrow : ChallengeInputs.Borrow a b sig k msg) (reg : Nat → Bank) (s : Nat) :
    jobs a reg (expected a s) DeployBind.imports = some (PlatformTrace.jobs a reg) := by
  rw [← PlatformTrace.addresses reg borrow.room,expected,borrow.length]
  rfl

#print axioms converted
end Fastpq.Security.DeployArgs
