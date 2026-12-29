import FastpqGuardField
import FastpqGuardWiring
import FastpqGuardControl

/-! Decode the address calculations and direct calls of in_prime_preimage.
Local slots use byte offsets from the adjusted SP. The three names past the
304-byte frame stand for the caller's read-only inputs. PC-relative loads
use the unslid image addresses. The compiler records arithmetic only when
the inline instructions match their checked register programs. -/
namespace Fastpq.Security.GuardPre
open GuardText (preimageEntry preimage squareNEntry productEntry pow58Entry toBytesEntry
  slopeEntry unitEntry)
set_option maxRecDepth 24576
set_option maxHeartbeats 2400000

def upSlot := 304+360
def wpSlot := 304+304
def eSlot := 304+216

inductive Op where
  | twice (dst src : Nat)
  | add (dst x y : Nat)
  | sub (dst x y : Nat)
  | sq (dst src count : Nat)
  | mul (dst x y : Nat)
  | copy (dst src : Nat)
  | pow (dst src : Nat)
  | pack (dst src : Nat)
  | equal (x y : Nat)
  deriving BEq, DecidableEq, Repr

/-- Register values that describe addresses or an immediate square count.
A helper call invalidates all volatile registers. -/
structure Cursor where
  reg : Nat → Option Nat
  emitted : List Op

def set (s : Cursor) (r v : Nat) : Cursor :=
  {s with reg := fun i => if i = r then some v else s.reg i}

def emit (s : Cursor) (op : Op) : Cursor :=
  ⟨fun i => if i < 19 ∨ i = 30 then none else s.reg i,op :: s.emitted⟩

def lowerCall (s : Cursor) (dest : Nat) : Option Cursor := do
  let a ← s.reg 0
  if dest = pow58Entry then return emit s (.pow (← s.reg 8) a)
  let b ← s.reg 1
  if dest = productEntry then return emit s (.mul (← s.reg 8) a b)
  if dest = squareNEntry then return emit s (.sq a b (← s.reg 2))
  if dest = toBytesEntry then return emit s (.pack a b)
  none

/-- Decode ADD/SUB immediate, MOV from X registers, MOVZ, the positive
ADRP displacements in this function, and BL with signed displacement. -/
def step (s : Cursor) (i w : Nat) : Option Cursor := do
  let pc := preimageEntry+4*i
  if w/2^26 = 37 then return ← lowerCall s (GuardControl.target pc w)
  let d := w%32
  guard (d ≠ 31)
  let k := w/1024%4096
  if w/2^22 = 0x244 then return set s d ((← s.reg (w/32%32))+k)
  if w/2^22 = 0x344 then
    let a ← s.reg (w/32%32)
    guard (k ≤ a)
    return set s d (a-k)
  if w/2^21 = 0x550 ∧ w/32%2048 = 31 then return set s d (← s.reg (w/65536%32))
  if w/2^21 = 0x294 then return set s d (w/32%65536)
  if w/2^31 = 1 ∧ w/2^24%32 = 16 ∧ w/2^23%2 = 0 then
    return set s d ((pc/4096+w/2^29%4+4*(w/32%2^19))*4096)
  none

def setup (s : Cursor) (i : Nat) (ws : List Nat) :=
  (ws.zipIdx i).foldlM (fun t (w,j) => step t j w) s

/-- Strict has FP = SP + 576. Express both in coordinates relative to
the new SP, then propagate the three argument registers through the
last SUB and two ADDs in the caller. The caller's X29 is set again
in the prologue. -/
def initial : Option Cursor := do
  let r : Cursor := ⟨fun i => if i = 31 then some 304 else if i = 29 then some (304+576)
    else none, []⟩
  let s ← setup r 356 ((GuardText.strict.drop 356).take 3)
  let bl := GuardText.strict[359]!
  guard (bl/2^26 = 37 ∧ GuardControl.target (GuardText.strictEntry+4*359) bl = preimageEntry)
  return set s 31 0

theorem caller :
    initial.map (fun s => (s.reg 0,s.reg 1,s.reg 2,s.reg 31)) =
      some (some upSlot,some wpSlot,some eSlot,some 0) := by decide +kernel

/-- The opening and closing pairs describe the same saves in opposite order. -/
def saves := [(28,27,240),(22,21,256),(20,19,272),(29,30,288)]

def pair (code : Nat) (p : Nat × Nat × Nat) :=
  GuardInlineOps.pair code p.1 p.2.1 31 (p.2.2/8)

def opening := (0xd10003ff + 304*1024) :: saves.map (pair 0xa9000000)
def closing := saves.reverse.map (pair 0xa9400000) ++ [0x910003ff + 304*1024,0xd65f03c0]

/-- Two unscaled vector loads, paired store, and a final u64 copy.
Recover both offsets and require all three pieces to agree. -/
def copied (s : Cursor) : List Nat → Option Cursor
  | [a,b,c,d,e] => do
    let fp ← s.reg 29
    let src := a/4096%512
    let dst := fp+16*(c/32768%128)-2048
    guard (src < 240 ∧ dst ≤ 200 ∧ dst+2048 = fp+16*(c/32768%128))
    guard (a = 0x3cc003e0+src*4096 ∧ b = 0x3cc003e1+(src+16)*4096)
    guard (c = 0xad0007a0 + c/32768%128*32768 ∧ 64 ≤ c/32768%128)
    guard (d = 0xf94003e8 + d/1024%4096*1024 ∧ d/1024%4096*8 = src+32)
    guard (e = 0xf80003a8 + e/4096%512*4096 ∧ 256 ≤ e/4096%512 ∧
      fp+e/4096%512 = dst+32+512)
    return emit s (.copy dst src)
  | _ => none

/-- Decode the LDP sources of the four-word comparison. -/
def pairAddress (fp w x y : Nat) : Option Nat := do
  let k := w/32768%128
  guard (w = GuardInlineOps.pair 0xa9400000 x y 29 k ∧ k ≥ 64 ∧ 1024 ≤ fp+8*k)
  return fp+8*k-1024

def finish (s : Cursor) : List Nat → Option (List Op)
  | a::b::c::d::rest => do
    let fp ← s.reg 29
    let x ← pairAddress fp a 8 9
    let y ← pairAddress fp b 10 11
    let u ← pairAddress fp c 12 13
    let v ← pairAddress fp d 14 15
    guard (u = x+16 ∧ v = y+16)
    guard (rest == GuardCompare.sequence ++ [0x1a9f17e0] ++ closing)
    return (.equal x y :: s.emitted).reverse
  | _ => none

/-- The three inlined arithmetic slices expose their inputs through
X2, X21 and SP, respectively. X22 is live across all intervening calls. -/
def decode (ws : List Nat) : Option (List Op) := do
  guard (ws.take 5 == opening)
  let s ← setup (← initial) 5 ((ws.drop 5).take 4)
  guard (s.reg 29 == some 288)
  guard ((ws.drop 9).take 27 == GuardInlineOps.twiceE.map GuardInlineOps.encode)
  let s := set (emit s (.twice 160 (← s.reg 2))) 22 19
  let s ← setup s 36 ((ws.drop 36).take 4)
  guard (s.reg 22 == some 19)
  guard ((ws.drop 40).take 29 == GuardInlineOps.addition.map GuardInlineOps.encode)
  let s := emit s (.add 120 (← s.reg 21) 80)
  let s ← setup s 69 ((ws.drop 69).take 13)
  guard (s.reg 22 == some 19)
  guard ((ws.drop 82).take 37 == GuardInlineOps.difference.map GuardInlineOps.encode)
  let s := emit s (.sub 0 40 80)
  let s ← setup s 119 ((ws.drop 119).take 12)
  let s ← copied s ((ws.drop 131).take 5)
  let s ← setup s 136 ((ws.drop 136).take 18)
  finish s (ws.drop 154)

def body : List Op := [
  .twice 160 eSlot, .sq 80 160 1, .add 120 upSlot 80,
  .mul 40 upSlot wpSlot, .mul 160 slopeEntry eSlot, .mul 80 160 120,
  .sub 0 40 80, .mul 160 0 120, .sq 80 160 1, .mul 40 80 120,
  .copy 160 40, .pow 80 160, .sq 160 80 1, .mul 80 160 40,
  .pack 208 80, .pack 160 unitEntry, .equal 208 160]

theorem decoded : decode preimage = some body := by decide +kernel

end Fastpq.Security.GuardPre
