import FastpqPlatformProcess
import FastpqPlatformSlices

/-! Execute the destination returned by the import stub. Both fetch and
data now use the current process. No external data array enters invoke.
The caller checks its link register, stack pointer and returned pointer. -/
namespace Fastpq.Security.PlatformAccess
open IteratorMapping (Process Completion)
open PlatformExec (Job state bank effect Safe)
open PlatformProcess (bytes replace allow)
open PlatformSlices (Live Ready)
open ScalarMachine (Caller)
open ImportMemory (Memory)
open ImportCalls (symbol nextPC)
open ImportLoader (entry)
set_option maxRecDepth 16384
set_option maxHeartbeats 420000

def Stored (a : Caller) (m : Process) (s : Memory) : Prop :=
  ∀ p, Live a p → m p = some ⟨s p,3,none⟩

def invoke (m : Process) (slide pc : Nat) (j : Job) : Option Process := do
  let (link,sp,x0,t) ← PlatformProcess.run m pc (state (bytes m) slide j) 67
  guard (link = nextPC slide j.site ∧ sp = j.sp ∧ x0 = j.dst)
  return t

variable {a : Caller} {s : Memory} {m : Process} {cache slide : Nat}

theorem grant (h : Stored a m s) (write : Bool) {p n : Nat} (fit : p+n ≤ 2^64)
    (all : ∀ i, i < n → Live a (p+i)) :
    allow m write p n = true := by
  refine PlatformProcess.allowed fit (fun i hi => ⟨_,h _ (all i hi),?_⟩)
  cases write <;> simp [PlatformProcess.permit,IteratorMapping.writable,IteratorMapping.executable,IteratorMapping.readable]

theorem traced (code : PlatformLink.Mapped m cache) (slide : Nat)
    (j : Job) (safe : Safe j) (wr : allow m true j.dst j.len = true)
    (rd : symbol j.site = .copy → allow m false j.src j.len = true) :
    PlatformBus.run (allow m) (PlatformLink.fetch m cache (symbol j.site))
        (state (bytes m) slide j) 67 =
      some ⟨nextPC slide j.site,j.sp,j.dst,effect (bytes m) j⟩ := by
  have part {w p} (ok : allow m w p j.len = true) (i n : Nat) (fit : i+n ≤ j.len) :
      allow m w (p+i) n = true := by
    obtain ⟨room,perm⟩ := PlatformProcess.allow_iff.mp ok
    apply PlatformProcess.allowed (by omega)
    intro k hk
    rw [Nat.add_assoc]
    exact perm _ (by omega)
  obtain ⟨len,dst,src⟩ := safe
  let t := state (bytes m) slide j
  cases sym : symbol j.site with
  | zero =>
    have n : t.x1 = j.len := by simp only [t,state,bank,sym]
    have q := PlatformClear.checked (allow m) code t rfl (by rw [n]; exact len)
      (by rw [n]; exact dst) (by decide : 64 ≤ 67)
      (fun i k h _ => part wr i k (by rw [n] at h; exact h))
    rw [n] at q
    rw [effect,sym]
    exact q
  | copy =>
    obtain ⟨ptr,fit,sep⟩ := src sym
    have p : t.x1 = j.src := by simp only [t,state,bank,sym]
    have n : t.x2 = j.len := by simp only [t,state,bank,sym]
    have q := PlatformCopy.checked (allow m) code t rfl (by rw [n];exact len)
      (by rw [p];exact ptr) (by rw [p,n];exact fit) (by rw [n];exact dst)
      (by rw [p,n];exact sep) (Nat.le_refl 67)
      (fun i k h _ => part wr i k (by rw [n] at h; exact h))
      (fun i k h _ => by rw [p]; exact part (rd sym) i k (by rw [n] at h;exact h))
    rw [p,n] at q
    rw [effect,sym]
    exact q

theorem called (code : PlatformLink.Mapped m cache) (slide : Nat)
    (j : Job) (safe : Safe j) (wr : allow m true j.dst j.len = true)
    (rd : symbol j.site = .copy → allow m false j.src j.len = true) :
    invoke m slide (entry cache (symbol j.site)) j = some (replace m (effect (bytes m) j)) := by
  have step := PlatformProcess.executed (m := m) (base := entry cache (symbol j.site))
    (s := state (bytes m) slide j) rfl (traced code slide j safe wr rd)
  unfold invoke
  rw [step]
  simp only [Option.bind_some,guard,and_self,↓reduceIte,Option.bind_eq_bind,Option.pure_def]

end Fastpq.Security.PlatformAccess
