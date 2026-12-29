import FastpqGroupLink

/-! Instruction schedule of Graviola's inline inversion, in 32-bit
words relative to the group entry. All memory offsets below are bytes.
The first branch enters the divsteps at 1413. Each of the next nine
rounds starts at 1147 with the two signed matrix applications. -/
namespace Fastpq.Security.InvCode
open GroupText (text entry)
set_option maxRecDepth 32768
set_option maxHeartbeats 2600000

/-- Register, shifted register, condition and unsigned memory fields. -/
def rn (op d n : Nat) := op + 32*n + d
def reg (op d n m : Nat) := rn op d n + 65536*m
def shift (op d n m count : Nat) := reg op d n m + 1024*count
def cond (op d n m cc : Nat) := reg op d n m + 4096*cc
def ldr (d off : Nat) := rn 0xf9400000 d 31 + 1024*(off/8)
def str (d off : Nat) := rn 0xf9000000 d 31 + 1024*(off/8)
def pair (op d e base off : Nat) := rn op d base + 1024*e + 32768*(off/8)
def ldp := pair 0xa9400000
def stp := pair 0xa9000000
def mov (d n : Nat) := reg 0xaa000000 d 31 n
def movz (d imm hw : Nat) := 0xd2800000 + d + 32*imm + hw*2^21
def imm (op d n value : Nat) := rn op d n + 1024*value
def add := reg 0x8b000000
def adds := reg 0xab000000
def adc := reg 0x9a000000
def adcs := reg 0xba000000
def sub := reg 0xcb000000
def bits := reg 0x8a000000
def eor := reg 0xca000000
def csel := cond 0x9a800000
def cneg (d n cc : Nat) := cond 0xda800400 d n n (cc ^^^ 1)
def csetm (d cc : Nat) := cond 0xda800000 d 31 31 (cc ^^^ 1)
def cinc (d n cc : Nat) := cond 0x9a800400 d n n (cc ^^^ 1)
def madd := shift 0x9b000000
def msub := shift 0x9b008000
def mul (d n m : Nat) := madd d n m 31
def umulh := reg 0x9bc07c00
def smulh := reg 0x9b407c00
def asr (d n r : Nat) := reg 0x9340fc00 d n r
def extr := shift 0x93c00000
def sbfx (d n lo width : Nat) := shift 0x93400000 d n lo (lo+width-1)
def mask (op d n rot len : Nat) := shift op d n rot (len-1)
def mi := 4
def pl := 5
def ne := 1
def ge := 10

/-- For each matrix coefficient, record the sign in X14..X17 and
replace X10..X13 by magnitudes. In the final application X0 also
carries the sign of the terminal first coordinate. -/
def signs (last : Bool) : List Nat :=
  (List.range 4).flatMap fun j =>
    let x := 10+j
    let m := 14+j
    [reg 0xeb000000 31 x 31,csetm m mi,cneg x x mi] ++
      if last then [eor m m 0] else []

def compensate (x dest : Nat) :=
  [bits 0 x (x+4),bits 1 (x+1) (x+5),add dest 0 1]

/-- Input and output register allocation for one of the eight
limb pairs. The low accumulators and carry registers rotate. -/
structure Column where
  incoming : Nat
  lo : Nat
  hi : Nat
  prior : Nat

def firstRow : List Column := [⟨9,4,2,0⟩,⟨2,2,6,4⟩,⟨6,6,5,2⟩,⟨5,5,3,6⟩]
def secondRow : List Column := [⟨19,5,3,0⟩,⟨3,3,4,5⟩,⟨4,4,2,3⟩,⟨2,2,5,4⟩]

/-- Two products per output row and limb. The second row reuses X7,X8.
For f,g the signed top words are taken after the EOR. For the modular
cofactors the sign masks themselves supply the top correction. -/
def products (exact : Bool) (j row : Nat) (c : Column) : List Nat :=
  let base := if exact then 0 else 64
  let x := 10+2*row
  let addr := base+8*j
  let load := fun r => if row = 0 then [ldr (7+r) (addr+32*r)] else []
  let adjust := fun d m =>
    if exact then [asr d 1 63,bits d d m] else [bits d (m+4) m]
  let top := j == 3
  let start := if top then adjust c.hi x ++ [sub c.hi 31 c.hi] else []
  let finish := if top then adjust 0 (x+1) ++ [sub c.hi c.hi 0] else []
  let spill := if exact || top then [] else [str c.lo (addr+32*row)]
  load 0 ++ [eor 1 7 (x+4)] ++ start ++
    [mul 0 1 x,umulh 1 1 x,adds c.lo c.incoming 0,adc c.hi (if top then c.hi else 31) 1] ++
    load 1 ++ [eor 1 8 (x+5)] ++ finish ++
    [mul 0 1 (x+1),umulh 1 1 (x+1),adds c.lo c.lo 0] ++ spill ++ [adc c.hi c.hi 1]

/-- Each EXTR consumes the next carry word before the previous word
is overwritten. The final limb emits two quotient words. -/
def quotient (j row : Nat) (c : Column) : List Nat :=
  let off := 32*row + 8*j
  products true j row c ++
    (if j = 0 then [] else [extr c.prior c.lo c.prior 59,str c.prior (off-8)]) ++
    if j = 3 then [extr c.lo c.hi c.lo 59,str c.lo off] else []

def exactRows :=
  (firstRow.zip secondRow).zipIdx.flatMap fun ((a,b),j) => quotient j 0 a ++ quotient j 1 b

/-- Weak reduction of one signed cofactor by 2^255−19. -/
def reduce (row mid : Nat) (c : Column) :=
  let off := 64+32*row
  [extr 6 c.hi c.lo 63,ldp 0 1 31 off,shift 0x8b800000 6 6 c.hi 63,
   movz c.hi 19 0,mul 4 6 c.hi,shift 0x8b000000 c.lo c.lo 6 63,smulh c.hi 6 c.hi,
   ldr mid (off+16),adds 0 0 4,adcs 1 1 c.hi,asr c.hi c.hi 63,adcs mid mid c.hi,
   adc c.lo c.lo c.hi,stp 0 1 31 off,stp mid c.lo 31 (off+16)]

def cofactorRows :=
  (firstRow.zip secondRow).zipIdx.flatMap fun ((a,b),j) =>
    products false j 0 a ++ (if j = 3 then reduce 0 6 a else []) ++
    products false j 1 b ++ (if j = 3 then reduce 1 3 b else [])

def update := signs false ++ compensate 10 9 ++ compensate 12 19 ++ exactRows ++ cofactorRows

/-- The low twenty bits are packed together with two signed 21-bit
coefficient fields. TST initializes the parity condition for the first step. -/
def pack :=
  [mask 0x92400000 4 2 0 20,mask 0xb2400000 4 4 23 23,
   mask 0x92400000 5 3 0 20,mask 0xb2400000 5 5 2 2,mask 0xf2400000 31 5 0 1]

/-- CCMP substitutes NZCV = 8 on even input. Otherwise GE tests the
signed delta in X1. Except on the last step, bit one of the sum gives
the next parity before the arithmetic shift. -/
def divstep (last : Bool) :=
  [csel 6 4 31 ne,cond 0xfa400000 8 1 31 ne,cneg 1 1 ge,cneg 6 6 ge,
   csel 4 5 4 ge,add 5 5 6,imm 0x91000000 1 1 2] ++
  (if last then [] else [mask 0xf2400000 31 5 63 1]) ++ [asr 5 5 1]

def repeated (n : Nat) := (List.replicate n (divstep false)).flatten

/-- Round at bit 20 and extract the 21-bit coefficient pair. The last
group shifts by one more bit because it contains nineteen steps. -/
def unpack (x s : Nat) :=
  [imm 0x91400000 x 4 256,sbfx x x s 21,movz (x+3) 16 1,
   shift 0x8b000000 (x+3) (x+3) (x+3) 21,add (x+1) 4 (x+3),asr (x+1) (x+1) (s+21),
   imm 0x91400000 (x+2) 5 256,sbfx (x+2) (x+2) s 21,add (x+3) 5 (x+3),
   asr (x+3) (x+3) (s+21)]

def apply20 (x : Nat) :=
  [mul 6 x 2,mul 7 (x+1) 3,mul 2 (x+2) 2,mul 3 (x+3) 3,
   add 4 6 7,add 5 2 3,asr 2 4 20,asr 3 5 20]

def twenty (x : Nat) := pack ++ repeated 19 ++ divstep true ++ unpack x 21 ++ apply20 x

/-- Words 1915..1922 multiply the two 20-step matrices. Neither MUL nor
MADD writes NZCV. The TST at 1913 still supplies NE to CSEL at 1923. -/
def compose40 :=
  [mul 2 12 8,mul 3 12 9,mul 6 14 8,mul 7 14 9,
   madd 8 13 10 2,madd 9 13 11 3,madd 16 15 10 6,madd 17 15 11 7]

/-- MNEG is MSUB with XZR as minuend. This last composition stores
the 59-step matrix in X10..X13, cancelling the last negation. -/
def compose59 :=
  [msub 2 12 8 31,msub 3 12 9 31,msub 4 14 8 31,msub 5 14 9 31,
   msub 10 13 16 2,msub 11 13 17 3,msub 12 15 16 4,msub 13 15 17 5]

def nineteen :=
  pack ++ repeated 10 ++ compose40 ++ repeated 8 ++ divstep true ++ unpack 12 22 ++ compose59

def rounds := [mov 1 22,ldr 2 0,ldr 3 32] ++ twenty 8 ++ twenty 12 ++ nineteen

/-- Save twice-delta, subtract one from X21 and branch back to 1147
on NE. The displacement is a signed 19-bit count of words. -/
def branch :=
  [mov 22 1,imm 0xf1000000 21 21 1,0x54000000 + 32*(2^19-(2023-1147)) + ne]

/-- The last block uses the sign of the first row's signed product.
Only that row is needed for the final cofactor. -/
def terminalRow :=
  [ldr 0 0,ldr 1 32,mul 0 0 10,madd 1 1 11 0,asr 0 1 63] ++
    signs true ++ compensate 10 9 ++ firstRow.zipIdx.flatMap (fun (c,j) => products false j 0 c)

/-- The exit reduction uses CINC on PL followed by CSEL on MI,
subtraction through SBC and a 63-bit mask. X20 restores the output
address after the multiplication uses all four low registers. -/
def finalReduce :=
  [extr 6 3 5 63,ldp 0 1 31 64,reg 0xea000000 31 3 3,cinc 6 6 pl,movz 3 19 0,
   mul 4 6 3,shift 0x8b000000 5 5 6 63,smulh 6 6 3,ldr 2 80,
   adds 0 0 4,adcs 1 1 6,asr 6 6 63,adcs 2 2 6,adcs 5 5 6,csel 3 3 31 mi,
   reg 0xeb000000 0 0 3,reg 0xfa000000 1 1 31,reg 0xfa000000 2 2 31,
   reg 0xda000000 5 5 31,mask 0x92400000 5 5 0 63,mov 4 20,stp 0 1 4 0,stp 2 5 4 16]

def body := update ++ rounds ++ branch ++ terminalRow ++ finalReduce
def check (words : List Nat) : Bool := (words.drop 1147).take 979 == body

/-- The setup initializes X21 and the signed doubled delta X22, then
skips the matrix update on the first of ten passes. -/
theorem entryControl :
    (text.drop 1144).take 3 = [movz 21 10 0,movz 22 1 0,0x14000000 + (1413-1146)] ∧
    (text.drop 2021).take 3 = branch ∧
    2023 - (2^19 - (branch[2]?.getD 0)/32%2^19) = 1147 :=
  ⟨rfl,rfl,rfl⟩

theorem sizes :
    update.length = 266 ∧ rounds.length = 608 ∧ (twenty 8).length = 202 ∧
    (twenty 12).length = 202 ∧ nineteen.length = 201 ∧
    terminalRow.length = 79 ∧ finalReduce.length = 23 :=
  ⟨rfl,rfl,rfl,rfl,rfl,rfl,rfl⟩

def stepPc (i : Nat) :=
  if i < 20 then 1421+9*i else if i < 40 then 1623+9*(i-20)
  else 1825+9*(i-40) + (if i < 50 then 0 else 8)

def endsGroup (i : Nat) := i == 19 || i == 39 || i == 58

theorem stepSites : ∀ j : Fin 59,
    (rounds.drop (stepPc j.val - 1413)).take (divstep (endsGroup j.val)).length =
      divstep (endsGroup j.val) := by
  decide +kernel

/-- Bits 31..21 and bit 15 identify X-register MADD, including MUL
with XZR as addend. These instructions leave the flags unchanged and
do not overwrite X1, X4 or X5 between the shift and the next selection. -/
def preserves (w : Nat) :=
  (w &&& 0xffe08000) == 0x9b000000 && w%32 != 1 && w%32 != 4 && w%32 != 5

theorem interleaved :
    (text.drop 1913).take 11 = [mask 0xf2400000 31 5 63 1,asr 5 5 1] ++
      compose40 ++ [csel 6 4 31 ne] ∧ compose40.length = 8 ∧ compose40.all preserves = true :=
  ⟨rfl,rfl,by decide +kernel⟩

theorem sites : (text.drop 1147).take 979 = body ∧ body.length = 979 := ⟨rfl,rfl⟩

theorem checked : check text = true := beq_iff_eq.mpr sites.1

theorem mapped {m : IteratorMapping.Process} {slide : Nat} (h : GroupLink.Mapped m slide)
    (v : ScalarLink.Valid slide) :
    ∃ ws, ContextLink.words m (slide+entry) 5546 = some ws ∧
      check ws = true ∧ (ws.drop 1147).take 979 = body :=
  ⟨text,GroupLink.group h v,checked,sites.1⟩

def Checked (m : IteratorMapping.Process) (slide : Nat) : Prop :=
  (∃ ws, ContextLink.words m (slide+entry) 5546 = some ws ∧
    check ws = true ∧ (ws.drop 1147).take 979 = body) ∧
  body.length = 979 ∧ update.length = 266 ∧ rounds.length = 608 ∧
  (text.drop 1144).take 3 = [movz 21 10 0,movz 22 1 0,0x14000000 + (1413-1146)] ∧
  (text.drop 2021).take 3 = branch ∧
  2023 - (2^19 - (branch[2]?.getD 0)/32%2^19) = 1147 ∧
  (text.drop 1913).take 11 = [mask 0xf2400000 31 5 63 1,asr 5 5 1] ++
      compose40 ++ [csel 6 4 31 ne] ∧ compose40.length = 8 ∧ compose40.all preserves = true ∧
  ∀ j : Fin 59, (rounds.drop (stepPc j.val - 1413)).take (divstep (endsGroup j.val)).length =
      divstep (endsGroup j.val)

theorem schedule {m : IteratorMapping.Process} {slide : Nat} (h : GroupLink.Mapped m slide)
    (v : ScalarLink.Valid slide) : Checked m slide :=
  ⟨mapped h v,sites.2,sizes.1,sizes.2.1,entryControl.1,entryControl.2.1,entryControl.2.2,
    interleaved.1,interleaved.2.1,interleaved.2.2,stepSites⟩

end Fastpq.Security.InvCode
