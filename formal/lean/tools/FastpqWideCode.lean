import FastpqWideLimbs

/-! Live AArch64 state for the eight-word invocation of bignum_mod_n25519
in VerifyingKey::verify. PC counts instructions from the paired vector
load at offset 480. X0 and X2 are fixed, disjoint stack regions. Only C
of NZCV is read. Unknown instructions and failed loads stop execution. -/
namespace Fastpq.Security.WideCode
open WideLimbs (mul umulh adcs sbcs csel)
set_option maxRecDepth 16384
set_option maxHeartbeats 2500000

abbrev Quad := Nat × Nat × Nat × Nat

structure CPU where
  pc : Nat
  k : Nat
  x3 : Nat := 0
  x4 : Nat := 0
  x5 : Nat := 0
  x6 : Nat := 0
  x7 : Nat := 0
  x8 : Nat := 0
  x9 : Nat := 0
  x10 : Nat := 0
  x11 : Nat := 0
  x12 : Nat := 0
  x13 : Nat := 0
  c : Nat := 0
  output : List Nat := []

def start : CPU := {pc := 13, k := 8}

/-- Neither the temporary registers nor C survive as inputs to the next
iteration. X11 and X12 retain the two nontrivial constant words. -/
def jump (r : CPU) (pc : Nat) : CPU :=
  { pc, k := r.k, x3 := r.x3, x4 := r.x4, x5 := r.x5, x6 := r.x6,
    x11 := r.x11, x12 := r.x12 }

def insert16 (x y shift : Nat) :=
  x % 2^shift + y * 2^shift + x / 2^(shift+16) * 2^(shift+16)

/-- The two stores to X0 overwrite the four zero words in increasing
address order. X7 first holds an offset relative to the input at X2.
After LDP it becomes a temporary arithmetic register. -/
def step (xs : List UInt64) (r : CPU) (word : Nat) : Option CPU :=
  let t := {r with pc := r.pc+1}
  match word with
  | 0xf100103f => some {t with c := (decide (4 ≤ r.k)).toNat}
  | 0x540007c3 => some {t with pc := if r.c = 0 then r.pc+62 else t.pc}
  | 0xd1001021 => some {t with k := (r.k+2^64-4)%2^64}
  | 0xd37df027 => some {t with x7 := (r.k*8)%2^64}
  | 0x8b0200e7 => if r.x7%8 = 0 then some {t with x7 := r.x7/8} else none
  | 0xa94118e5 => do
      let c ← xs[r.x7+2]?
      let d ← xs[r.x7+3]?
      return {t with x5 := c.toNat, x6 := d.toNat}
  | 0xa94010e3 => do
      let a ← xs[r.x7]?
      let b ← xs[r.x7+1]?
      return {t with x3 := a.toNat, x4 := b.toNat}
  | 0xd29a7dab => some {t with x11 := 0xd3ed}
  | 0xf2ab9eab => some {t with x11 := insert16 r.x11 0x5cf5 16}
  | 0xf2cc634b => some {t with x11 := insert16 r.x11 0x631a 32}
  | 0xf2eb024b => some {t with x11 := insert16 r.x11 0x5812 48}
  | 0xd2939acc => some {t with x12 := 0x9cd6}
  | 0xf2b45eec => some {t with x12 := insert16 r.x12 0xa2f7 16}
  | 0xf2df3bcc => some {t with x12 := insert16 r.x12 0xf9de 32}
  | 0xf2e29bcc => some {t with x12 := insert16 r.x12 0x14de 48}
  | 0xd37cfccd => some {t with x13 := r.x6/2^60}
  | 0x9240ecc6 => some {t with x6 := r.x6%2^60}
  | 0x9b0d7d67 => some {t with x7 := mul r.x11 r.x13}
  | 0x9b0d7d88 => some {t with x8 := mul r.x12 r.x13}
  | 0x9bcd7d69 => some {t with x9 := umulh r.x11 r.x13}
  | 0xab090108 =>
    let h := adcs r.x8 r.x9 0
    some {t with x8 := h.1, c := h.2}
  | 0x9bcd7d89 => some {t with x9 := umulh r.x12 r.x13}
  | 0x9a1f0129 => some {t with x9 := (adcs r.x9 0 r.c).1}
  | 0xeb070063 =>
    let h := sbcs r.x3 r.x7 1
    some {t with x3 := h.1, c := h.2}
  | 0xfa080084 =>
    let h := sbcs r.x4 r.x8 r.c
    some {t with x4 := h.1, c := h.2}
  | 0xfa0900a5 =>
    let h := sbcs r.x5 r.x9 r.c
    some {t with x5 := h.1, c := h.2}
  | 0xfa1f00c6 =>
    let h := sbcs r.x6 0 r.c
    some {t with x6 := h.1, c := h.2}
  | 0x9a9f3167 => some {t with x7 := csel r.x11 r.c}
  | 0x9a9f3188 => some {t with x8 := csel r.x12 r.c}
  | 0xab070063 =>
    let h := adcs r.x3 r.x7 0
    some {t with x3 := h.1, c := h.2}
  | 0xba080084 =>
    let h := adcs r.x4 r.x8 r.c
    some {t with x4 := h.1, c := h.2}
  | 0x924400e7 => some {t with x7 := r.x7 &&& 0x1000000000000000}
  | 0xba1f00a5 =>
    let h := adcs r.x5 0 r.c
    some {t with x5 := h.1, c := h.2}
  | 0x9a0700c6 => some {t with x6 := (adcs r.x6 r.x7 r.c).1}
  | 0xb4000341 => some (jump r (if r.k = 0 then r.pc+26 else t.pc))
  | 0x93c5f0cd => some {t with x13 := (r.x6*2^64+r.x5)/2^60%2^64}
  | 0x9240eca5 => some {t with x5 := r.x5%2^60}
  | 0xcb46f1ad => some {t with x13 := (r.x13+2^64-r.x6/2^60)%2^64}
  | 0x92440cc6 => some {t with x6 := r.x6/2^60*2^60}
  | 0x8b0600a5 => some {t with x5 := (r.x5+r.x6)%2^64}
  | 0xd1000421 => some {t with k := (r.k+2^64-1)%2^64}
  | 0xf861784d => xs[r.k]?.map fun d => {t with x13 := d.toNat}
  | 0xeb0701a7 =>
    let h := sbcs r.x13 r.x7 1
    some {t with x7 := h.1, c := h.2}
  | 0xfa080068 =>
    let h := sbcs r.x3 r.x8 r.c
    some {t with x8 := h.1, c := h.2}
  | 0xfa090089 =>
    let h := sbcs r.x4 r.x9 r.c
    some {t with x9 := h.1, c := h.2}
  | 0xfa1f00aa =>
    let h := sbcs r.x5 0 r.c
    some {t with x10 := h.1, c := h.2}
  | 0x9a9f3163 => some {t with x3 := csel r.x11 r.c}
  | 0x9a9f3184 => some {t with x4 := csel r.x12 r.c}
  | 0xab0300e3 =>
    let h := adcs r.x7 r.x3 0
    some {t with x3 := h.1, c := h.2}
  | 0x92440086 => some {t with x6 := r.x4 &&& 0x1000000000000000}
  | 0xba040104 =>
    let h := adcs r.x8 r.x4 r.c
    some {t with x4 := h.1, c := h.2}
  | 0xba1f0125 =>
    let h := adcs r.x9 0 r.c
    some {t with x5 := h.1, c := h.2}
  | 0x9a060146 => some {t with x6 := (adcs r.x10 r.x6 r.c).1}
  | 0xb5fffd01 => some (jump r (if r.k = 0 then t.pc else r.pc-24))
  | 0xa9001003 => some {t with output := [r.x3,r.x4]}
  | 0xa9011805 => some {t with output := r.output ++ [r.x5,r.x6]}
  | 0x1400000e => some {t with pc := r.pc+14}
  | _ => none

def run (text : List Nat) (xs : List UInt64) (r : CPU) : Nat → Option CPU
  | 0 => some r
  | n+1 => text[r.pc]?.bind fun w => (step xs r w).bind fun u => run text xs u n

theorem split (text : List Nat) (xs : List UInt64) (r : CPU) (n m : Nat) :
    run text xs r (n+m) = (run text xs r n).bind (fun u => run text xs u m) := by
  induction n generalizing r with
  | zero => rw [Nat.zero_add,run]; rfl
  | succ n ih =>
    rw [Nat.succ_add,run,run]
    simp only [ih,Option.bind_assoc]

end Fastpq.Security.WideCode
