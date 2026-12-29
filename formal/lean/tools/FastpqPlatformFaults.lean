import FastpqPlatformAccess

/-! Characterize every refusal along the captured short paths. Decode
the next request from the register trace, without using the checked run
to predict success. A fault records the PC offset, access kind, address
and byte count of the first refused request. -/
namespace Fastpq.Security.PlatformFaults
open IteratorMapping (Process)
open PlatformCPU (Code State Result)
open PlatformProcess (allow bytes replace)
open PlatformExec (state Job Safe effect)
open ImportCalls (symbol nextPC)
open ImportLoader (entry)
set_option maxRecDepth 16384
set_option maxHeartbeats 250000

structure Fault where
  pc : Nat
  write : Bool
  address : Nat
  width : Nat

/-- Walk the unguarded register trace in program order. Falling off
the trace is distinct from identifying a forbidden data request. -/
def first (m : Process) (code : Code) (s : State) : Nat → Option Fault
  | 0 => none
  | n+1 => (code s.pc).bind fun w =>
    if w = 0xd65f03c0 then none else
    let next := fun _ : Unit => (PlatformCPU.step s w).bind fun u => first m code u n
    match PlatformBus.access s w with
    | none => next ()
    | some (write,p,k) =>
      if allow m write p k then next () else some ⟨s.pc,write,p,k⟩

theorem classified (m : Process) (code : Code) (s : State) (n : Nat) :
    PlatformBus.run (allow m) code s n =
      if (first m code s n).isSome then none else PlatformCPU.run code s n := by
  induction n generalizing s with
  | zero => rfl
  | succ n ih =>
    rw [PlatformBus.run,PlatformCPU.run,first]
    cases hit : code s.pc with
    | none => rfl
    | some w =>
      simp only [Option.bind_eq_bind,Option.bind_some,Option.pure_def]
      by_cases stop : w = 0xd65f03c0
      · subst w; rfl
      simp only [stop,↓reduceIte,PlatformBus.allowed]
      have next : ((PlatformCPU.step s w).bind fun t => PlatformBus.run (allow m) code t n) =
          if ((PlatformCPU.step s w).bind fun t => first m code t n).isSome then none
          else ((PlatformCPU.step s w).bind fun t => PlatformCPU.run code t n) := by
        cases PlatformCPU.step s w with
        | none => rfl
        | some t => exact ih t
      by_cases no : PlatformBus.access s w = none
      · simp only [no,↓reduceIte]
        exact next
      obtain ⟨⟨write,p,k⟩,req⟩ := Option.ne_none_iff_exists'.mp no
      by_cases granted : allow m write p k = true
      · simp only [req,granted,↓reduceIte]
        exact next
      · simp [req,granted]


theorem reason {m : Process} {code : Code} {s : State} {n : Nat} {f : Fault}
    (h : first m code s n = some f) : allow m f.write f.address f.width = false := by
  induction n generalizing s with
  | zero => contradiction
  | succ n ih =>
    rw [first] at h
    cases hit : code s.pc with
    | none => simp [hit] at h
    | some w =>
      by_cases stop : w = 0xd65f03c0
      · simp [hit,stop] at h
      simp only [hit,stop,↓reduceIte,Option.bind_some] at h
      cases req : PlatformBus.access s w with
      | none =>
        rw [req] at h
        obtain ⟨_,_,found⟩ := Option.bind_eq_some_iff.mp h
        exact ih found
      | some arg =>
        obtain ⟨write,p,k⟩ := arg
        cases grant : allow m write p k with
        | false =>
          simp only [req,grant,Bool.false_eq_true,↓reduceIte,Option.some.injEq] at h
          subst f; exact grant
        | true =>
          simp only [req,grant,↓reduceIte] at h
          obtain ⟨_,_,found⟩ := Option.bind_eq_some_iff.mp h
          exact ih found

/-- For any mapped short disjoint call, a refusal is exactly a data
fault. This includes zero lengths and address-limit source pointers. -/
theorem invoke {m : Process} {cache : Nat} (h : PlatformLink.Mapped m cache)
    (slide : Nat) (j : Job) (safe : Safe j) :
    PlatformAccess.invoke m slide (entry cache (symbol j.site)) j =
      if (first m (PlatformLink.fetch m cache (symbol j.site))
          (state (bytes m) slide j) 67).isSome then none
      else some (replace m (effect (bytes m) j)) := by
  have result := PlatformProcess.run_eq (m := m) (base := entry cache (symbol j.site))
    (fuel := 67) (s := state (bytes m) slide j) rfl
  rw [classified] at result
  unfold PlatformAccess.invoke
  rw [result]
  change ((if (first m (PlatformLink.fetch m cache (symbol j.site)) _ _).isSome
    then none else PlatformCPU.run (PlatformLink.fetch m cache (symbol j.site)) _ _).map _).bind _ = _
  rw [PlatformExec.executed h slide (bytes m) j safe]
  split <;> simp [guard]

end Fastpq.Security.PlatformFaults
