import FastpqPlatformCPU

/-! The memory request issued by each load and store on the two short
paths. A denied request stops at that instruction. Erasure gives the
register and byte-array semantics on every successful execution. -/
namespace Fastpq.Security.PlatformBus
open PlatformCPU (State Result Code finish step)
set_option maxRecDepth 8192

def access (s : State) (w : Nat) : Option (Bool × Nat × Nat) :=
  match w with
  | 0xf8408426 => some (false,s.x1,8)
  | 0x38401426 => some (false,s.x1,1)
  | 0xf8008466 | 0xf8008461 => some (true,s.x3,8)
  | 0x38001466 | 0x38001461 => some (true,s.x3,1)
  | _ => none

def allowed (allow : Bool → Nat → Nat → Bool) (s : State) (w : Nat) : Bool :=
  match access s w with
  | none => true
  | some (write,p,n) => allow write p n

def run (allow : Bool → Nat → Nat → Bool) (code : Code) (s : State) : Nat → Option Result
  | 0 => none
  | n+1 => do
    let w ← code s.pc
    if w = 0xd65f03c0 then return finish s
    if allowed allow s w then run allow code (← step s w) n else none

theorem tick (allow : Bool → Nat → Nat → Bool) (code : Code) (s : State) (n w : Nat)
    (hit : code s.pc = some w) (next : w ≠ 0xd65f03c0) (safe : allowed allow s w = true) :
    run allow code s (n+1) = (step s w).bind fun t => run allow code t n := by
  rw [run,hit]
  simp only [Option.bind_eq_bind,Option.bind_some,next,↓reduceIte,Option.pure_def,safe]

theorem ret (allow : Bool → Nat → Nat → Bool) (code : Code) (s : State) (n : Nat)
    (hit : code s.pc = some 0xd65f03c0) :
    run allow code s (n+1) = some (finish s) := by
  rw [run,hit]
  rfl

theorem erase (allow : Bool → Nat → Nat → Bool) (code : Code) (s : State) (n : Nat)
    {t : Result} (ok : run allow code s n = some t) : PlatformCPU.run code s n = some t := by
  induction n generalizing s with
  | zero => contradiction
  | succ n ih =>
    cases hit : code s.pc with
    | none => simp [run,hit] at ok
    | some w =>
      by_cases h : w = 0xd65f03c0
      · subst w
        rw [ret _ _ _ _ hit] at ok
        exact (PlatformCPU.ret _ _ _ hit).trans ok
      by_cases safe : allowed allow s w = true
      · rw [tick _ _ _ _ _ hit h safe] at ok
        rw [PlatformCPU.tick _ _ _ _ hit h]
        obtain ⟨u,hs,hu⟩ := Option.bind_eq_some_iff.mp ok
        rw [hs,Option.bind_some]
        exact ih u hu
      · simp [run,hit,h,safe] at ok

end Fastpq.Security.PlatformBus
