import FastpqDeployNormalHashInput

/-! Step S up to either BL, with early stops for the other two tag
paths. Project the conditions consumed within each block. No page
faults or probe effects are modeled by the total byte stack. -/
namespace Fastpq.Security.DeployFlow.Normal.Step
open GuardSave (CPU set)
open WideStack (Stack get)
open DeployFile (instructions)
open DeployConsumer (Image)
open DeployVerify (contents readCode)
set_option maxHeartbeats 1200000
set_option maxRecDepth 24000

def entry : Nat := 0x105bc6fc0
def start : List Nat :=
  [0xa9ba6ffc,0xa90167fa,0xa9025ff8,0xa90357f6,0xa9044ff4,0xa9057bfd,0x910143fd,
   0xd12943ff,0xf94003ff,0xaa0203f3,0xaa0103f6,0xaa0003f4,0xf9401c35,0xf9400028,
   0x39406029,0xf100091f,0x7a400920,0x1a9f17e8,0x540000a1]
def size : List Nat := [0xf940eaa9,0xf101013f,0x1a9f17fc,0x14000002]
def clear : List Nat := [0x5280001c]
def tag : List Nat :=
  [0xd103c3ba,0x52993ff8,0x72a77358,0xb9408a79,0x5286c009,0x72b88ca9,
   0x0b090329,0x5280004a,0x6b18033f,0x1a8a8129,0x7100053f,0x54000d2c]
def ticket : List Nat := [0x9121e3fb,0x34000249]
def gate : List Nat := [0xf94022d7,0xf10002ff,0x1a9c03e8,0x360014c8]
def prepared : List Nat := [0x912363e8,0xaa1603e0,0x97ffd5f7]
def normal : List Nat := [0x9121e3e0,0xaa1503e1,0x97fff1fd]

def check (disk : Stack) : Bool :=
  HashReturn.check disk && contents disk entry start && contents disk 0x105bc700c size &&
    contents disk 0x105bc701c clear && contents disk 0x105bc7020 tag &&
    contents disk 0x105bc7050 ticket && contents disk 0x105bc709c gate &&
    contents disk 0x105bc70ac prepared && contents disk 0x105bc7340 normal

theorem base {disk : Stack} (ok : check disk = true) : HashReturn.check disk = true := by
  simp only [check,Bool.and_eq_true_iff] at ok
  exact ok.1.1.1.1.1.1.1.1

structure Code (m : Stack) (s : Nat) : Prop where
  first : instructions m s (s+entry) 19 = some start
  len : instructions m s (s+0x105bc700c) 4 = some size
  no : instructions m s (s+0x105bc701c) 1 = some clear
  kind : instructions m s (s+0x105bc7020) 12 = some tag
  test : instructions m s (s+0x105bc7050) 2 = some ticket
  choose : instructions m s (s+0x105bc709c) 4 = some gate
  key : instructions m s (s+0x105bc70ac) 3 = some prepared
  tx : instructions m s (s+0x105bc7340) 3 = some normal

theorem fetched {s h : Nat} {disk m : Stack} (ok : check disk = true) (img : Image disk m h s) :
    Code m s := by
  simp only [check,Bool.and_eq_true_iff] at ok
  exact ⟨readCode img (by decide) (by decide) (by decide) ok.1.1.1.1.1.1.1.2,
    readCode img (by decide) (by decide) (by decide) ok.1.1.1.1.1.1.2,
    readCode img (by decide) (by decide) (by decide) ok.1.1.1.1.1.2,
    readCode img (by decide) (by decide) (by decide) ok.1.1.1.1.2,
    readCode img (by decide) (by decide) (by decide) ok.1.1.1.2,
    readCode img (by decide) (by decide) (by decide) ok.1.1.2,
    readCode img (by decide) (by decide) (by decide) ok.1.2,
    readCode img (by decide) (by decide) (by decide) ok.2⟩

inductive Op where
  | core (op : GuardSave.Op)
  | push (x y dec : Nat)
  | ldr (d n off : Nat)
  | ldrb (d n off : Nat)
  | ldrw (d n off : Nat)
  | cmpX (n imm : Nat)
  | ccmpEq (n imm : Nat)
  | csetEq (d : Nat)
  | bne (off : Nat)
  | b (off : Nat)
  | subX (d n off : Nat)
  | movz (d imm : Nat)
  | movk (d hi : Nat)
  | addW (d n m : Nat)
  | cmpW (n m : Nat)
  | selHi (d n m : Nat)
  | cmpI (n imm : Nat)
  | bgt (off : Nat)
  | cbz (d off : Nat)
  | selEq (d n m : Nat)
  | tbz0 (d off : Nat)
  | back (bytes : Nat)
  deriving DecidableEq, Repr

/-- The selected forms use 32-bit CSEL and CCMP (EQ, fallback NZCV=0),
forward conditional displacements and backward BL displacements. -/
def decode (w : Nat) : Option Op :=
  let d := w%32
  let n := w/32%32
  let m := w/65536%32
  let v := w/1024%4096
  let b := w/1024%32
  let target := 4*(w/32%262144)
  if w/2^21 = 0xa9a00000/2^21 ∧ n = 31 ∧ d < 31 ∧ b < 31 then
    some (.push d b (8*(128-w/32768%128)))
  else if w/2^22 = 0xf9400000/2^22 then some (.ldr d n (8*v))
  else if w/2^22 = 0x39400000/2^22 ∧ d < 31 then some (.ldrb d n v)
  else if w/2^22 = 0xb9400000/2^22 ∧ d < 31 then some (.ldrw d n (4*v))
  else if w/2^22 = 0xf1000000/2^22 ∧ n < 31 ∧ d = 31 then some (.cmpX n v)
  else if w/2^21 = 0x7a400000/2^21 ∧ w/1024%64 = 2 ∧ d = 0 ∧ n < 31 then some (.ccmpEq n m)
  else if w/32 = 0x1a9f17e0/32 ∧ d < 31 then some (.csetEq d)
  else if w/2^23 = 0x54000000/2^23 ∧ d = 1 then some (.bne target)
  else if w/2^25 = 0x14000000/2^25 then some (.b (4*(w%2^25)))
  else if w/2^22 = 0xd1000000/2^22 ∧ n < 31 ∧ d < 31 then some (.subX d n v)
  else if w/2^21 = 0x52800000/2^21 ∧ d < 31 then some (.movz d (w/32%65536))
  else if w/2^21 = 0x72a00000/2^21 ∧ d < 31 then some (.movk d (w/32%65536))
  else if w/2^21 = 0x0b000000/2^21 ∧ w/1024%64 = 0 ∧ d < 31 ∧ n < 31 ∧ m < 31 then
    some (.addW d n m)
  else if w/2^21 = 0x6b000000/2^21 ∧ w/1024%64 = 0 ∧ d = 31 ∧ n < 31 ∧ m < 31 then
    some (.cmpW n m)
  else if w/2^21 = 0x1a800000/2^21 ∧ w/1024%64 = 32 ∧ d < 31 then some (.selHi d n m)
  else if w/2^22 = 0x71000000/2^22 ∧ d = 31 ∧ n < 31 then some (.cmpI n v)
  else if w/2^23 = 0x54000000/2^23 ∧ d = 12 then some (.bgt target)
  else if w/2^23 = 0x34000000/2^23 ∧ d < 31 then some (.cbz d target)
  else if w/2^21 = 0x1a800000/2^21 ∧ w/1024%64 = 0 ∧ d < 31 then some (.selEq d n m)
  else if w/2^18 = 0x36000000/2^18 ∧ d < 31 then some (.tbz0 d (4*(w/32%8192)))
  else if w/2^25 = 0x96000000/2^25 then some (.back (4*(2^26-w%2^26)))
  else (GuardSave.decode w).map Op.core

def prelude : List Op :=
  [.push 28 27 96,.core (.stp 26 25 16),.core (.stp 24 23 32),.core (.stp 22 21 48),
   .core (.stp 20 19 64),.core (.stp 29 30 80),.core (.addSP 29 80),.core (.subSP 2640),
   .ldr 31 31 0,.core (.mov 19 2),.core (.mov 22 1),.core (.mov 20 0),.ldr 21 1 56,
   .ldr 8 1 0,.ldrb 9 1 24,.cmpX 8 2,.ccmpEq 9 0,.csetEq 8,.bne 20]
def lengthOps : List Op := [.ldr 9 21 464,.cmpX 9 64,.csetEq 28,.b 8]
def tagOps : List Op := [.subX 26 29 240,.movz 24 51711,.movk 24 15258,.ldrw 25 19 136,
  .movz 9 13824,.movk 9 50277,.addW 9 25 9,.movz 10 2,.cmpW 25 24,.selHi 9 9 10,
  .cmpI 9 1,.bgt 420]
def selectOps : List Op := [.ldr 23 22 64,.cmpX 23 0,.selEq 8 31 28,.tbz0 8 664]

theorem decoded :
    start.mapM decode = some prelude ∧ size.mapM decode = some lengthOps ∧
    clear.mapM decode = some [.movz 28 0] ∧ tag.mapM decode = some tagOps ∧
    ticket.mapM decode = some [.core (.addSP 27 2168),.cbz 9 72] ∧
    gate.mapM decode = some selectOps ∧
    prepared.mapM decode = some [.core (.addSP 8 2264),.core (.mov 0 22),.back 43044] ∧
    normal.mapM decode = some [.core (.addSP 0 2168),.core (.mov 1 21),.back 14348] := by
  decide +kernel

#print axioms base
#print axioms fetched
#print axioms decoded
end Fastpq.Security.DeployFlow.Normal.Step
