import FastpqDeployCallerFetch
import FastpqDeployCallerMachine

/-! Check the caller's SP-relative loads and stores against the process
map. A paired instruction covers both adjacent lanes. In particular,
the counter load at offset 496 reads all 16 bytes through offset 511. -/
namespace Fastpq.Security.DeployCaller
open ScalarMachine (Caller)
open IteratorMapping (Process)
open WideStack (Stack sp)
open DeployService (Resident)
open PlatformProcess (allow replace bytes)
set_option maxRecDepth 18000
set_option maxHeartbeats 500000

private def request : Op → Option (Bool × Nat × Nat)
  | .ldrQ _ p => some (false,p,16)
  | .strQ _ p => some (true,p,16)
  | .ldpQ _ _ p => some (false,p,32)
  | .stpQ _ _ p => some (true,p,32)
  | .ldpX _ _ p => some (false,p,16)
  | .stpX _ _ p => some (true,p,16)
  | .add .. | .lsr .. | .lsl .. | .adds .. | .adc .. | .rev .. | .mov .. | .bl .. => none

def access (a : Caller) (m : Process) (op : Op) : Bool :=
  match request op with
  | some (write,p,n) => allow m write (sp a+p) n
  | none => true

private def inside (op : Op) : Bool :=
  match request op with
  | some (_,p,n) => decide (p+n ≤ 512)
  | none => true

private theorem bounds : program.all inside = true := by decide +kernel

variable {a : Caller} {s cache : Nat} {b d : Stack} {m : Process}

/-- Stores change only the data projection. Replacing bytes preserves
each cell's permission bits and leaves absent cells unmapped, so these
checks also apply after any number of stores in the fixed mapping. -/
private theorem retained (room : PlatformBorrow.Regions a) (h : Resident a s cache b m d)
    (v : Stack) : program.all (access a (replace m v)) = true := by
  have limit := room.frame
  apply List.all_eq_true.mpr
  intro op mem
  have bound := List.all_eq_true.mp bounds op mem
  cases e : request op with
  | none => simp only [access,e]
  | some req =>
    obtain ⟨write,p,n⟩ := req
    simp only [inside,e,decide_eq_true_eq] at bound
    simp only [access,e,PlatformProcess.allow_replace]
    exact PlatformAccess.grant h.stored write (by omega) (fun i hi => .inl (by omega))

theorem permitted (room : PlatformBorrow.Regions a) (h : Resident a s cache b m d) :
    program.all (access a m) = true := by
  simpa only [PlatformProcess.replace_bytes] using retained room h (bytes m)

#print axioms permitted
end Fastpq.Security.DeployCaller
