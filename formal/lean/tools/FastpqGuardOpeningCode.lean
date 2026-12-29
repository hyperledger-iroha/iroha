import FastpqGuardSchedule
import FastpqGuardLive
import FastpqGuardRead
import FastpqGuardCanonical
import FastpqGuardPre

/-! Byte addresses for the opening of is_strict_encoding. Walk the same
instruction stream and use the same origin bank as GuardSchedule. Keep
the two destinations of square_n, the copies, and the pack buffers that
are no longer needed once the field dependencies have been recovered.
The first 304 bytes belong to the future preimage call. -/
namespace Fastpq.Security.GuardOpening
open GuardOrigins (State base disp)
open GuardText (strict curveEntry zeroEntry differenceEntry)
set_option maxRecDepth 32768
set_option maxHeartbeats 3500000

inductive Op where
  | canonical
  | frame (fp x21 : Nat)
  | key (dst : Nat)
  | read (dst src : Nat)
  | copy (dst src : Nat)
  | square (dst src count : Nat)
  | delta
  | mul (dst literal src : Nat)
  | incr
  | pack (dst src : Nat)
  | compare (left right : Nat)
  | offset
  deriving DecidableEq, BEq, Repr

def localPtr (s : State) (r : Nat) : Option Nat := do
  let p ← base s r
  guard (p < 592)
  return 304+p

def pairAddress (s : State) (w stride : Nat) : Option Nat := do
  let p ← base s (w/32%32)
  return 304 + disp p (w/32768%128) 128 stride

/-- The LDURs load 16 bytes each, then the LDR/STR pair copies the
last limb. The three displacements must describe a single field. -/
def copyAddress (s : State) : List Nat → Option Op
  | a::b::c::d::e::_ => do
    let p := a/4096%512
    let q ← pairAddress s c 16
    guard (p+16 < 256 ∧ a = 0x3cc003e0 + p*4096 ∧ b = 0x3cc003e1 + (p+16)*4096)
    guard (c = 0xad0006a0 + c/32768%128*32768)
    guard (d = 0xf94003e8 + (p+32)/8*1024 ∧ p%8 = 0)
    guard (e = 0xf90003e8 + e/1024%4096*1024 ∧ 304+e/1024%4096*8 = q+32)
    return .copy q (304+p)
  | _ => none

def compareAddress (s : State) : List Nat → Option Op
  | a::b::c::d::_ => do
    let p ← pairAddress s a 8
    let q ← pairAddress s b 8
    guard ((← pairAddress s c 8) = p+16 ∧ (← pairAddress s d 8) = q+16)
    return .compare p q
  | _ => none

/-- GuardSchedule.step checks each instruction, BL target, inline slice,
and the rejection edges. Retain the operational arguments at each site.
Comparison execution follows the four loads, CMP/CCMP and B.EQ. -/
def lower (s : State) (i : Nat) (ws : List Nat) (out : List Op) : Option (List Op) := do
  match i with
  | 10 => return .canonical :: out
  | 12 => return .frame (← localPtr s 29) (← localPtr s 21) :: out
  | 14 =>
    let a::b::_ := ws | none
    guard (a = 0xad400660 ∧ b = 0xad0006a0 + b/32768%128*32768)
    guard ((← base s 19) = GuardOrigins.keyBase)
    return .key (← pairAddress s b 16) :: out
  | 18 => return .read (← localPtr s 8) (← localPtr s 0) :: out
  | 19 => return (← copyAddress s ws) :: out
  | 27 =>
    let .imm n := s.x 2 | none
    return .square (← localPtr s 0) (← localPtr s 1) n :: out
  | 28 => return .delta :: out
  | 64 | 155 => return .mul (← localPtr s 8) (← base s 0) (← localPtr s 1) :: out
  | 65 => return .incr :: out
  | 89 | 93 | 105 | 109 =>
    let p ← base s 1
    return .pack (← localPtr s 0) (if p = zeroEntry then p else 304+p) :: out
  | 94 | 110 => return (← compareAddress s ws) :: out
  | 119 => return .offset :: out
  | _ => return out

def visit : Nat → Nat → State → List Nat → List Op → Option (List Op)
  | 0,_,_,_,_ => none
  | fuel+1,i,s,ws,out => do
    if i = 156 then return out.reverse
    let (n,t) ← GuardSchedule.step i s ws
    let acc ← lower s i ws out
    visit fuel (i+n) t (ws.drop n) acc

def decode (ws : List Nat) : Option (List Op) := do
  guard (ws.take 8 == GuardSchedule.prologue)
  let fp := ws[6]!/1024%4096 + ws[7]!/1024%4096
  visit 80 8 (GuardOrigins.init fp) (ws.drop 8) []

def body : List Op :=
  [.canonical,.frame 880 560,.key 608,.read 360 608,.copy 608 360,
   .square 400 608 1,.delta,.mul 608 curveEntry 400,.incr,
   .pack 704 440,.pack 608 zeroEntry,.compare 704 608,
   .pack 704 360,.pack 608 zeroEntry,.compare 704 608,
   .offset,.mul 744 differenceEntry 440]

theorem decoded : decode strict = some body := by rfl

end Fastpq.Security.GuardOpening
