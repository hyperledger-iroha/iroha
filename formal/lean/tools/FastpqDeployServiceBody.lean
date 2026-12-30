import FastpqPlatformFaults

/-! Short platform calls with the absolute link supplied by the deployed
BL. The short copy and clear routines consume the selected registers,
return to that link and preserve the caller's SP and destination.
Fetch and data permissions in invoke use the same process. -/
namespace Fastpq.Security.DeployService
open IteratorMapping (Process)
open ImportMemory (Memory)
open ImportCalls (symbol)
open ImportLoader (entry)
open PlatformExec (Job Safe bank effect)
open PlatformProcess (bytes allow replace)
open PlatformLink (Mapped fetch)
open PlatformFaults (first)
set_option maxRecDepth 16384
set_option maxHeartbeats 650000

def start (mem : Memory) (lr : Nat) (j : Job) : PlatformCPU.State :=
  ⟨0,bank j 0,bank j 1,bank j 2,bank j 3,bank j 6,j.regs 32,j.sp,lr,false,false,mem⟩

def invoke (m : Process) (lr pc : Nat) (j : Job) : Option Process := do
  let (link,sp,x0,t) ← PlatformProcess.run m pc (start (bytes m) lr j) 67
  guard (link = lr ∧ sp = j.sp ∧ x0 = j.dst)
  return t

variable {m : Process} {cache : Nat}

private theorem checked (h : Mapped m cache) (lr : Nat) (s : Memory) (j : Job)
    (safe : Safe j) (permit : Bool → Nat → Nat → Bool)
    (wr : ∀ i n, i+n ≤ j.len → permit true (j.dst+i) n = true)
    (rd : symbol j.site = .copy → ∀ i n, i+n ≤ j.len → permit false (j.src+i) n = true) :
    PlatformBus.run permit (fetch m cache (symbol j.site)) (start s lr j) 67 =
      some ⟨lr,j.sp,j.dst,effect s j⟩ := by
  obtain ⟨len,dst,src⟩ := safe
  let t := start s lr j
  cases sym : symbol j.site with
  | zero =>
    have n : t.x1 = j.len := by simp only [t,start,bank,sym]
    have q := PlatformClear.checked permit h t rfl (by rw [n]; exact len)
      (by rw [n]; exact dst) (by decide : 64 ≤ 67)
      (fun i k fit _ => wr i k (by rw [n] at fit; exact fit))
    rw [n] at q
    rw [effect,sym]
    exact q
  | copy =>
    obtain ⟨ptr,fit,sep⟩ := src sym
    have p : t.x1 = j.src := by simp only [t,start,bank,sym]
    have n : t.x2 = j.len := by simp only [t,start,bank,sym]
    have q := PlatformCopy.checked permit h t rfl (by rw [n]; exact len)
      (by rw [p];exact ptr) (by rw [p,n];exact fit) (by rw [n];exact dst)
      (by rw [p,n];exact sep) (Nat.le_refl 67)
      (fun i k span _ => wr i k (by rw [n] at span;exact span))
      (fun i k span _ => by rw [p]; exact rd sym i k (by rw [n] at span;exact span))
    rw [p,n] at q
    rw [effect,sym]
    exact q

theorem executed (h : Mapped m cache) (lr : Nat) (s : Memory) (j : Job) (safe : Safe j) :
    PlatformCPU.run (fetch m cache (symbol j.site)) (start s lr j) 67 =
      some ⟨lr,j.sp,j.dst,effect s j⟩ :=
  PlatformBus.erase _ _ _ _ (checked h lr s j safe (fun _ _ _ => true)
    (fun _ _ _ => rfl) (fun _ _ _ _ => rfl))

/-- Under the short-call bounds, failure is equivalent to a denied data
request. The first fault is computed from the register trace alone. -/
theorem faults (h : Mapped m cache) (lr : Nat) (j : Job) (safe : Safe j) :
    invoke m lr (entry cache (symbol j.site)) j =
      if (first m (fetch m cache (symbol j.site)) (start (bytes m) lr j) 67).isSome then none
      else some (replace m (effect (bytes m) j)) := by
  have result := PlatformProcess.run_eq (m := m) (base := entry cache (symbol j.site))
    (fuel := 67) (s := start (bytes m) lr j) rfl
  rw [PlatformFaults.classified] at result
  unfold invoke
  rw [result]
  change ((if (first m (fetch m cache (symbol j.site)) _ _).isSome
    then none else PlatformCPU.run (fetch m cache (symbol j.site)) _ _).map _).bind _ = _
  rw [executed h lr (bytes m) j safe]
  split <;> simp [guard]

theorem called (h : Mapped m cache) (lr : Nat) (j : Job) (safe : Safe j)
    (wr : allow m true j.dst j.len = true)
    (rd : symbol j.site = .copy → allow m false j.src j.len = true) :
    invoke m lr (entry cache (symbol j.site)) j = some (replace m (effect (bytes m) j)) := by
  have part {w p} (ok : allow m w p j.len = true) (i n : Nat) (fit : i+n ≤ j.len) :
      allow m w (p+i) n = true := by
    obtain ⟨room,perm⟩ := PlatformProcess.allow_iff.mp ok
    apply PlatformProcess.allowed (by omega)
    intro k hk
    rw [Nat.add_assoc]
    exact perm _ (by omega)
  have granted := checked h lr (bytes m) j safe (allow m) (part wr) (fun k => part (rd k))
  have step := PlatformProcess.executed (m := m) (base := entry cache (symbol j.site))
    (s := start (bytes m) lr j) rfl granted
  unfold invoke
  rw [step]
  simp only [Option.bind_some,guard,and_self,↓reduceIte,Option.bind_eq_bind,Option.pure_def]

#print axioms executed
#print axioms faults
#print axioms called
end Fastpq.Security.DeployService
