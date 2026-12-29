import FastpqPlatformMemory

/-! AArch64 instructions on the short paths of the loaded platform
memmove and bzero. PC is a byte offset from the symbol entry. Register
values are unsigned, loads and stores may be unaligned, and the branch
immediate is a signed 19-bit word displacement. Only C and Z are live.
RET returns the caller's absolute link. -/
namespace Fastpq.Security.PlatformCPU
open ImportMemory (Memory)
open PlatformMemory (load store)
set_option maxRecDepth 16384
set_option maxHeartbeats 400000

abbrev Code := Nat → Option Nat
def limit : Nat := 2^64

structure State where
  pc : Nat
  x0 : Nat
  x1 : Nat
  x2 : Nat
  x3 : Nat
  x6 : Nat
  q0 : Nat
  sp : Nat
  lr : Nat
  c : Bool
  z : Bool
  mem : Memory

structure Result where
  pc : Nat
  sp : Nat
  x0 : Nat
  mem : Memory

def finish (s : State) : Result := ⟨s.lr,s.sp,s.x0,s.mem⟩

def minus (x y : Nat) := if y ≤ x then x-y else x+limit-y

def branch (pc w : Nat) :=
  let k := w / 32 % 524288
  if k < 262144 then pc+4*k else pc-4*(524288-k)

def cmp (s : State) (x y : Nat) : State :=
  {s with pc := s.pc+4, c := decide (y ≤ x), z := decide (x = y)}

def cond (s : State) (w : Nat) (take : Bool) : State :=
  {s with pc := if take then branch s.pc w else s.pc+4}

def sub (s : State) (k : Nat) := {cmp s s.x2 k with x2 := minus s.x2 k}

def plus (s : State) (k : Nat) :=
  let v := (s.x2+k)%limit
  {s with pc := s.pc+4, x2 := v, c := decide (limit ≤ s.x2+k), z := decide (v = 0)}

def postLoad (s : State) (n : Nat) : State :=
  {s with pc := s.pc+4, x6 := load s.mem s.x1 n, x1 := (s.x1+n)%limit}

def postStore (s : State) (n value : Nat) : State :=
  {s with pc := s.pc+4, mem := store s.mem s.x3 n value, x3 := (s.x3+n)%limit}

/-- Unknown encodings have no successor. The register fields and addressing
modes in each literal are fixed by the machine word, independent of PC. -/
def step (s : State) (w : Nat) : Option State :=
  match w with
  | 0xcb010003 => some {s with pc := s.pc+4, x3 := minus s.x0 s.x1}
  | 0xeb02007f => some (cmp s s.x3 s.x2)
  | 0xaa0103e2 => some {s with pc := s.pc+4, x2 := s.x1}
  | 0x6e201c00 => some {s with pc := s.pc+4, q0 := 0}
  | 0xca010021 => some {s with pc := s.pc+4, x1 := 0}
  | 0xaa0003e3 => some {s with pc := s.pc+4, x3 := s.x0}
  | 0xf101005f => some (cmp s s.x2 64)
  | 0x54000e43 | 0x54000cc3 | 0x54000803 => some (cond s w (!s.c))
  | 0xf1002042 => some (sub s 8)
  | 0x54ffffa2 | 0x54ffffc2 => some (cond s w s.c)
  | 0xb1002042 => some (plus s 8)
  | 0x540000a0 | 0x54000080 => some (cond s w s.z)
  | 0xf8408426 => some (postLoad s 8)
  | 0xf8008466 => some (postStore s 8 s.x6)
  | 0xf8008461 => some (postStore s 8 s.x1)
  | 0x38401426 => some (postLoad s 1)
  | 0x38001466 => some (postStore s 1 s.x6)
  | 0x38001461 => some (postStore s 1 s.x1)
  | 0xf1000442 => some (sub s 1)
  | 0x54ffffa1 | 0x54ffffc1 => some (cond s w (!s.z))
  | _ => none

def run (code : Code) (s : State) : Nat → Option Result
  | 0 => none
  | n+1 => do
    let w ← code s.pc
    if w = 0xd65f03c0 then return finish s
    run code (← step s w) n

theorem tick (code : Code) (s : State) (n w : Nat)
    (hit : code s.pc = some w) (next : w ≠ 0xd65f03c0) :
    run code s (n+1) = (step s w).bind fun t => run code t n := by
  rw [run,hit]
  simp only [Option.bind_eq_bind,Option.bind_some,next,↓reduceIte,Option.pure_def]

theorem ret (code : Code) (s : State) (n : Nat)
    (hit : code s.pc = some 0xd65f03c0) : run code s (n+1) = some (finish s) := by
  rw [run,hit]
  rfl

theorem disjoint {d p n : Nat} (fit : p+n ≤ limit) (sep : p+n ≤ d ∨ d+n ≤ p) :
    n ≤ minus d p := by
  unfold minus
  split <;> omega

theorem restore {n : Nat} (small : n < 8) : (minus n 8+8)%limit = n := by
  unfold minus limit
  simp only [show ¬8 ≤ n by omega,↓reduceIte]
  omega

theorem inc {x k : Nat} (h : x+k < limit) : (x+k)%limit = x+k := Nat.mod_eq_of_lt h

end Fastpq.Security.PlatformCPU
