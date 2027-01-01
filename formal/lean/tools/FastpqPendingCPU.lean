import FastpqCarriedAdmission

/-! Project the forward 64–128 byte path of the arm64e platform copy.
X0, SP and LR are fixed. The Q register pairs are little-endian 32-byte
values. LDNP and STP use the ordinary memory effect, without modeling
cache hints or atomicity. Each data access must be permitted. -/
namespace Fastpq.Security.PendingCopy.Wide
open ImportMemory (Memory)
open PlatformMemory (load store)
open PlatformCPU (State Result limit Code minus branch)
set_option maxRecDepth 18000
set_option maxHeartbeats 850000

abbrev Access := Bool → Nat → Nat → Bool

structure Reg where
  pc : Nat
  x1 : Nat
  x2 : Nat
  x3 : Nat
  x4 : Nat
  x5 : Nat
  q01 : Nat
  q23 : Nat
  c : Bool
  z : Bool
  mem : Memory

def start (s : State) : Reg :=
  ⟨s.pc,s.x1,s.x2,s.x3,0,0,s.q0,0,s.c,s.z,s.mem⟩

def cmp (r : Reg) (x y : Nat) : Reg :=
  {r with pc := r.pc+4, c := decide (y ≤ x), z := decide (x = y)}

def sub (r : Reg) (n : Nat) : Reg := {cmp r r.x2 n with x2 := minus r.x2 n}

def cond (r : Reg) (w : Nat) (take : Bool) : Reg :=
  {r with pc := if take then branch r.pc w else r.pc+4}

def request (d : Nat) (r : Reg) (w : Nat) : Option (Bool × Nat) :=
  match w with
  | 0xac400c22 | 0xac400420 => some (false,r.x1)
  | 0xad000c02 => some (true,d)
  | 0xad000460 => some (true,r.x3)
  | 0xad010c62 => some (true,(r.x3+32)%limit)
  | _ => none

def allowed (allow : Access) (d : Nat) (r : Reg) (w : Nat) : Bool :=
  match request d r w with
  | none => true
  | some (wr,p) => allow wr p 32

/-- Forward disjoint path only. Offsets are relative to the symbol.
Masking the low five bits rounds an unsigned value down to 32 bytes. -/
def step (d : Nat) (r : Reg) (w : Nat) : Option Reg :=
  let t := {r with pc := r.pc+4}
  match w with
  | 0xcb010003 => some {t with x3 := minus d r.x1}
  | 0xeb02007f => some (cmp r r.x3 r.x2)
  | 0xaa0003e3 => some {t with x3 := d}
  | 0xf101005f => some (cmp r r.x2 64)
  | 0x54000e43 | 0x54000cc3 | 0x54000623 | 0x54000303 => some (cond r w (!r.c))
  | 0xcb000024 => some {t with x4 := minus r.x1 d}
  | 0xeb02009f => some (cmp r r.x4 r.x2)
  | 0xf140105f => some (cmp r r.x2 16384)
  | 0x91008063 => some {t with x3 := (r.x3+32)%limit}
  | 0x927be863 => some {t with x3 := r.x3/32*32}
  | 0xac400c22 => some {t with q23 := load r.mem r.x1 32}
  | 0xcb000065 => some {t with x5 := minus r.x3 d}
  | 0x8b050021 => some {t with x1 := (r.x1+r.x5)%limit}
  | 0xac400420 => some {t with q01 := load r.mem r.x1 32}
  | 0x91008021 => some {t with x1 := (r.x1+32)%limit}
  | 0xcb050042 => some {t with x2 := minus r.x2 r.x5}
  | 0xad000c02 => some {t with mem := store r.mem d 32 r.q23}
  | 0xf1010042 => some (sub r 64)
  | 0x540000e9 => some (cond r w (!r.c || r.z))
  | 0xad000460 => some {t with mem := store r.mem r.x3 32 r.q01}
  | 0xf1008042 => some (sub r 32)
  | 0x54ffff68 => some (cond r w (r.c && !r.z))
  | 0x8b020021 => some {t with x1 := (r.x1+r.x2)%limit}
  | 0x8b020063 => some {t with x3 := (r.x3+r.x2)%limit}
  | 0xad010c62 => some {t with mem := store r.mem ((r.x3+32)%limit) 32 r.q23}
  | _ => none

def run (allow : Access) (code : Code) (s : State) (r : Reg) : Nat → Option Result
  | 0 => none
  | n+1 => do
    let w ← code r.pc
    if w = 0xd65f03c0 then return ⟨s.lr,s.sp,s.x0,r.mem⟩
    if allowed allow s.x0 r w then run allow code s (← step s.x0 r w) n else none

theorem tick (allow : Access) (code : Code) (s : State) (r : Reg) (n w : Nat)
    (hit : code r.pc = some w) (next : w ≠ 0xd65f03c0)
    (safe : allowed allow s.x0 r w = true) :
    run allow code s r (n+1) = (step s.x0 r w).bind (fun t => run allow code s t n) := by
  rw [run,hit]
  simp only [Option.bind_eq_bind,Option.bind_some,next,↓reduceIte,Option.pure_def,safe]

theorem returned (allow : Access) (code : Code) (s : State) (r : Reg) (n : Nat)
    (hit : code r.pc = some 0xd65f03c0) :
    run allow code s r (n+1) = some ⟨s.lr,s.sp,s.x0,r.mem⟩ := by
  rw [run,hit]
  rfl

structure Safe (allow : Access) (s : State) : Prop where
  lo : 64 ≤ s.x2
  hi : s.x2 ≤ 128
  src : s.x1+s.x2 ≤ s.x0
  dst : s.x0+s.x2 < limit
  wr : ∀ i, i+32 ≤ s.x2 → allow true (s.x0+i) 32 = true
  rd : ∀ i, i+32 ≤ s.x2 → allow false (s.x1+i) 32 = true

def gap (d : Nat) := (d+32)/32*32-d

theorem distance (d : Nat) : 1 ≤ gap d ∧ gap d ≤ 32 ∧ d+gap d = (d+32)/32*32 := by
  unfold gap
  omega

#print axioms tick
#print axioms returned
#print axioms distance
end Fastpq.Security.PendingCopy.Wide
