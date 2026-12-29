import FastpqGuardText
import FastpqGuardSquare
import FastpqGuardProduct

/-! Lower the 130-word exponentiation helper to field calls. The frame
pointer is SP+480, X19 and X20 hold the input and output and X21 points
to SP+360. A temporary copy occupies SP+400. Each slot holds five u64s.
TODO: refine the field-call ABI to individual load and store effects. -/
namespace Fastpq.Security.GuardPower
open GuardText (pow58Entry squareNEntry productEntry)
open StrictField (Fp)
set_option maxRecDepth 16384
set_option maxHeartbeats 1800000

inductive Op where
  | copy (src : Nat)
  | sq (dst src count : Nat)
  | mul (dst a b : Nat)

/-- Distinct names for the caller's two field buffers. -/
def input := 512
def output := 552

def body : List Op := [
  .copy input, .sq 0 400 1, .copy 0, .sq 240 400 2,
  .mul 280 240 input, .mul 400 280 0, .sq 240 400 1, .mul 40 240 280,
  .copy 40, .sq 240 400 5, .mul 320 240 40,
  .copy 320, .sq 240 400 10, .mul 80 240 320,
  .copy 80, .sq 240 400 20, .mul 120 240 80,
  .sq 400 120 10, .mul 360 400 320,
  .copy 360, .sq 240 400 50, .mul 160 240 360,
  .copy 160, .sq 240 400 100, .mul 200 240 160,
  .sq 400 200 50, .mul 240 400 360,
  .sq 400 240 2, .mul output 400 input]

def address (r off : Nat) :=
  if off = input then 0xaa1303e0+r
  else if off = output then 0xaa1403e0+r
  else if off ≤ 240 then 0x910003e0+1024*off+r
  else 0xd10003a0+1024*(480-off)+r

def branch (i target : Nat) := 0x94000000 + (target-(pow58Entry+4*i))/4

def copyWords (src : Nat) : List Nat :=
  let pair := 0xad3d87a0
  let last := 0xf81d03a8
  match src with
  | 512 => [0xad400400,pair,0xf9401008,last]
  | 40 => [0x3cc283e0,0x3cc383e1,pair,0xf94027e8,last]
  | 320 => [0xad7b07a0,pair,0xf85803a8,last]
  | 360 => [0xad4006a0,pair,0xf85a83a8,last]
  | n => [0xad4007e0+n/16*32768,pair,0xf94003e8+(n+32)/8*1024,last]

def encode (i : Nat) : Op → List Nat
  | .copy src => copyWords src
  | .sq dst src n =>
    [address 0 dst,address 1 src,0x52800002+32*n,branch (i+3) squareNEntry]
  | .mul dst a b =>
    let setup := if dst = output then [address 0 a,address 8 dst]
      else [address 8 dst,address 0 a]
    setup ++ [address 1 b,branch (i+3) productEntry]

def assemble (i : Nat) : List Op → List Nat
  | [] => [0xa95e7bfd,0xa95d4ff4,0xa95c57f6,0x9107c3ff,0xd65f03c0]
  | op::ops =>
    let ws := encode i op
    ws ++ assemble (i+ws.length) ops

def code := [0xd107c3ff,0xa91c57f6,0xa91d4ff4,0xa91e7bfd,0x910783fd,
  0xaa0003f3,0xaa0803f4,0xd101e3b5] ++ assemble 8 body

theorem linked : code = GuardText.pow58 := by decide +kernel

structure Frame (α : Type) where
  slot : Nat → Option α

def put {α} (f : Frame α) (i : Nat) (v : α) : Frame α :=
  ⟨fun j => if j = i then some v else f.slot j⟩

def execute {α} (sq : α → Nat → α) (mul : α → α → α) (f : Frame α) :
    Op → Option (Frame α)
  | .copy src => do return put f 400 (← f.slot src)
  | .sq dst src n => do
    let v := sq (← f.slot src) n
    return put (put f src v) dst v
  | .mul dst a b => do return put f dst (mul (← f.slot a) (← f.slot b))

/-- The callee spills the new limbs through X1 and copies them to X0.
This remains true even when only the destination is live afterwards. -/
theorem both {α} (sq : α → Nat → α) (mul : α → α → α) (f : Frame α)
    (src dst n : Nat) (x : α) (ok : f.slot src = some x) :
    ∃ g, execute sq mul f (.sq dst src n) = some g ∧
      g.slot src = some (sq x n) ∧ g.slot dst = some (sq x n) := by
  refine ⟨put (put f src (sq x n)) dst (sq x n),?_,?_,?_⟩
  · rw [execute,ok]; rfl
  · simp [put]
  · simp [put]

def eval {α} (sq : α → Nat → α) (mul : α → α → α) (x : α) : Option α := do
  let f ← body.foldlM (execute sq mul) (put ⟨fun _ => none⟩ input x)
  f.slot output

def chain {α} (sq : α → Nat → α) (mul : α → α → α) (x : α) : α :=
  let z2 := sq x 1
  let z9 := mul (sq z2 2) x
  let t5 := mul (sq (mul z9 z2) 1) z9
  let t10 := mul (sq t5 5) t5
  let t20 := mul (sq t10 10) t10
  let t40 := mul (sq t20 20) t20
  let t50 := mul (sq t40 10) t10
  let t100 := mul (sq t50 50) t50
  let t200 := mul (sq t100 100) t100
  let t250 := mul (sq t200 50) t50
  mul (sq t250 2) x

theorem initialized {α} (sq : α → Nat → α) (mul : α → α → α) (x : α) :
    eval sq mul x = some (chain sq mul x) := by rfl

def slot (i : Nat) := i%40 == 0 && i+40 ≤ 448
def safe : Op → Bool
  | .copy src => src == input || slot src
  | .sq dst src n => slot dst && slot src && dst != src && 0 < n && n < 2^32
  | .mul dst a b => (slot dst || dst == output) && slot a && (slot b || b == input) &&
      dst != a && dst != b

theorem ranges : body.all safe = true := by decide +kernel

def run (x : Fp) := (eval GuardSquare.run GuardProduct.run x).get
  (by rw [initialized]; rfl)

theorem correct (x : Fp) : run x = FiatPoint.pow58 x := by
  simp only [run,initialized,Option.get_some]
  have sq : GuardSquare.run = FiatPoint.sqN := funext fun x => funext (GuardSquare.correct x)
  have mul : GuardProduct.run = FiatPoint.mul := funext fun x => funext (GuardProduct.correct x)
  rw [sq,mul]
  rfl

end Fastpq.Security.GuardPower
