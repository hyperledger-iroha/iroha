import FastpqInvCode
import FastpqInvLoop

/-! Register and stack dataflow for the interleaved matrix applications
in Graviola's arm64 inversion. Offsets in the stack frame count bytes.
Each row reads the same X7 and X8. The first row stores its low words
in place before the second has finished consuming the pair. -/
namespace Fastpq.Security.InvColumns
open InvOperands (Words load prepare)
open InvLinear (Result raw decode)
open InvMatrix (Mat)
open InvCode (Column firstRow secondRow)
set_option maxRecDepth 32768
set_option maxHeartbeats 3000000

abbrev Bank := Nat → Int

def put (b : Bank) (d : Nat) (v : Int) : Bank := fun i => if i = d then v else b i

def read (b : Bank) (off : Nat) : Words :=
  ⟨b off,b (off+8),b (off+16),b (off+24)⟩

def write (b : Bank) (off : Nat) (w : Words) : Bank :=
  put (put (put (put b off w.w0) (off+8) w.w1) (off+16) w.w2) (off+24) w.w3

structure State where
  r : Bank
  sp : Bank
  carry : Int

def zeroBank : Bank := fun _ => 0
def zeroState : State := ⟨zeroBank,zeroBank,0⟩

def State.set (s : State) (d : Nat) (v : Int) := {s with r := put s.r d v}

def State.get (s : State) (n : Nat) := if n = 31 then 0 else s.r n

/-- The fifth limb and the high limb of the low half have no stack spill.
The preceding three words were already stored in the operand's own slot. -/
def pending (s : State) (off lo hi : Nat) : Result :=
  ⟨⟨s.sp off,s.sp (off+8),s.sp (off+16),s.r lo⟩,s.r hi⟩

/-- InvFold models the weak reduction. X4 and the high half are dead
afterwards, so the routing proof allows arbitrary values there. X6 is
the temporary for EXTR, then the destination of the third limb on row 0. -/
def reduce (s : State) (dead : Bank) (row mid : Nat) (c : Column) : State :=
  let off := 64 + 32*row
  let w := load (InvFold.loose (decode (pending s off c.lo c.hi)))
  let t := ((s.set 6 (dead 6)).set 4 (dead 4)).set c.hi (dead c.hi)
  let u := (((t.set 0 w.w0).set 1 w.w1).set mid w.w2).set c.lo w.w3
  {u with sp := write u.sp off ⟨u.r 0,u.r 1,u.r mid,u.r c.lo⟩,carry := dead 31}

inductive Op where
  | ldr (d off : Nat)
  | str (d off : Nat)
  | eor (d n m : Nat)
  | bits (d n m : Nat)
  | asr (d n : Nat)
  | sub (d n m : Nat)
  | add (d n m : Nat)
  | mul (d n m : Nat)
  | umulh (d n m : Nat)
  | adds (d n m : Nat)
  | adc (d n m : Nat)
  | extr (d n m : Nat)
  | fold (row mid : Nat) (c : Column)

def encode : Op → List Nat
  | .ldr d off => [InvCode.ldr d off]
  | .str d off => [InvCode.str d off]
  | .eor d n m => [InvCode.eor d n m]
  | .bits d n m => [InvCode.bits d n m]
  | .asr d n => [InvCode.asr d n 63]
  | .sub d n m => [InvCode.sub d n m]
  | .add d n m => [InvCode.add d n m]
  | .mul d n m => [InvCode.mul d n m]
  | .umulh d n m => [InvCode.umulh d n m]
  | .adds d n m => [InvCode.adds d n m]
  | .adc d n m => [InvCode.adc d n m]
  | .extr d n m => [InvCode.extr d n m 59]
  | .fold row mid c => InvCode.reduce row mid c

def exec (dead : Bank) (s : State) : Op → State
  | .ldr d off => s.set d (s.sp off)
  | .str d off => {s with sp := put s.sp off (s.r d)}
  | .eor d n m => s.set d (InvOperands.eor (s.r n) (s.r m).toNat)
  | .bits d n m => s.set d (InvOperands.select (s.r m) (s.r n).toNat)
  | .asr d n => s.set d (InvOperands.mask (decide (2^63 ≤ s.r n)))
  | .sub d n m => s.set d ((if n = 31 then -s.r m else s.r n - s.r m)%2^64)
  | .add d n m => s.set d ((s.r n + s.r m)%2^64)
  | .mul d n m => s.set d ((s.r m * s.r n)%2^64)
  | .umulh d n m => s.set d (s.r m * s.r n / 2^64)
  | .adds d n m =>
    let p := InvLinear.adds (s.r n) (s.r m)
    {s.set d p.1 with carry := p.2}
  | .adc d n m => s.set d (InvLinear.adc (s.get n) (s.r m) s.carry)
  | .extr d n m => s.set d (InvExtract.extr (s.r n) (s.r m))
  | .fold row mid c => reduce s dead row mid c

def comp (x dest : Nat) : List Op :=
  [.bits 0 x (x+4),.bits 1 (x+1) (x+5),.add dest 0 1]

def limb (signed : Bool) (j row : Nat) (c : Column) : List Op :=
  let base := (if signed then 0 else 64) + 8*j
  let x := 10+2*row
  let take := fun i => if row = 0 then [Op.ldr (7+i) (base+32*i)] else []
  let adj := fun d m =>
    if signed then [Op.asr d 1,.bits d d m] else [.bits d (m+4) m]
  let first := if j = 3 then adj c.hi x ++ [.sub c.hi 31 c.hi] else []
  let second := if j = 3 then adj 0 (x+1) ++ [.sub c.hi c.hi 0] else []
  let spill := if signed || j == 3 then [] else [Op.str c.lo (base+32*row)]
  take 0 ++ [.eor 1 7 (x+4)] ++ first ++
    [.mul 0 1 x,.umulh 1 1 x,.adds c.lo c.incoming 0,.adc c.hi (if j = 3 then c.hi else 31) 1] ++
    take 1 ++ [.eor 1 8 (x+5)] ++ second ++
    [.mul 0 1 (x+1),.umulh 1 1 (x+1),.adds c.lo c.lo 0] ++ spill ++ [.adc c.hi c.hi 1]

def signedRow (j row : Nat) (c : Column) : List Op :=
  let off := 32*row+8*j
  limb true j row c ++
    (if j = 0 then [] else [.extr c.prior c.lo c.prior,.str c.prior (off-8)]) ++
    if j = 3 then [.extr c.lo c.hi c.lo,.str c.lo off] else []

def signedOps : List Op :=
  (firstRow.zip secondRow).zipIdx.flatMap fun ((a,b),j) =>
    signedRow j 0 a ++ signedRow j 1 b

def residueOps : List Op :=
  (firstRow.zip secondRow).zipIdx.flatMap fun ((a,b),j) =>
    limb false j 0 a ++ (if j = 3 then [.fold 0 6 a] else []) ++
    limb false j 1 b ++ (if j = 3 then [.fold 1 3 b] else [])

def updateOps := comp 10 9 ++ comp 12 19 ++ signedOps ++ residueOps
def terminalOps := comp 10 9 ++ firstRow.zipIdx.flatMap fun (c,j) => limb false j 0 c

def linked : Prop :=
  (GroupText.text.drop 1147).take 266 = InvCode.signs false ++ updateOps.flatMap encode ∧
  (GroupText.text.drop 2024).take 79 =
    [InvCode.ldr 0 0,InvCode.ldr 1 32,InvCode.mul 0 0 10,InvCode.madd 1 1 11 0,
     InvCode.asr 0 1 63] ++ InvCode.signs true ++ terminalOps.flatMap encode

theorem sites : linked := ⟨rfl,rfl⟩

def stack (sp : Bank) (f g u v : Int) : Bank :=
  write (write (write (write sp 0 (load f)) 32 (load g)) 64 (load u)) 96 (load v)

def sign (r : Bank) (b : Bool) (d : Nat) (x : Int) : Bank :=
  let c := prepare b x
  put (put r d c.size) (d+4) c.bits

def start (s : State) (b : Bool) (m : Mat) (f g u v : Int) : State :=
  let p := sign (sign s.r b 10 m.x.a) b 11 m.x.b
  let q := sign (sign p b 12 m.y.a) b 13 m.y.b
  ⟨q,stack s.sp f g u v,s.carry⟩

def terminalRun (s : State) (dead : Bank) (b : Bool) (m : Mat) (f g u v : Int) : Result :=
  pending (terminalOps.foldl (exec dead) (start s b m f g u v)) 64 5 3

/-- The first three columns omit both zero subtractions. -/
def first3 (c u v : Int) :=
  let a := InvLinear.adds c (u%2^64)
  let h := InvLinear.adc 0 (u/2^64) a.2
  let b := InvLinear.adds a.1 (v%2^64)
  (b.1,InvLinear.adc h (v/2^64) b.2)

theorem first3_eq (c u v : Int) : first3 c u v = InvLinear.column c u v 0 0 := by
  simp only [first3,InvLinear.column,InvLinear.adc,Int.neg_zero,Int.zero_emod,
    Int.sub_zero,Int.emod_emod]

/-- Per-row reference for the instruction ordering. The two ANDs
that seed the carry read magnitude before mask. -/
def mult (signed flip : Bool) (a b x y : Int) :=
  let i := prepare flip a
  let j := prepare flip b
  let p := InvOperands.input i x
  let q := InvOperands.input j y
  let c := (InvOperands.select i.bits i.size.toNat + InvOperands.select j.bits j.size.toNat)%2^64
  let l := first3 c (i.size*p.w0) (j.size*q.w0)
  let m := first3 l.2 (i.size*p.w1) (j.size*q.w1)
  let n := first3 m.2 (i.size*p.w2) (j.size*q.w2)
  let t := InvLinear.column n.2 (i.size*p.w3) (j.size*q.w3)
    (InvOperands.correction signed i p) (InvOperands.correction signed j q)
  Result.mk ⟨l.1,m.1,n.1,t.1⟩ t.2

theorem mult_eq (signed flip : Bool) (a b x y : Int) :
    mult signed flip a b x y = raw signed flip a b x y := by
  simp only [mult,first3_eq,raw,InvLinear.evaluate,InvLinear.body,InvOperands.carry,
    InvOperands.select,Int.toNat_natCast,Nat.and_comm]

private theorem terminal_run (s : State) (dead : Bank) (b : Bool) (m : Mat) (f g u v : Int) :
    terminalRun s dead b m f g u v = mult false b m.x.a m.x.b u v := by rfl

structure Slots where
  f : Words
  g : Words
  u : Words
  v : Words

def slots (sp : Bank) : Slots := ⟨read sp 0,read sp 32,read sp 64,read sp 96⟩

def updateRun (s : State) (dead : Bank) (m : Mat) (f g u v : Int) : State :=
  updateOps.foldl (exec dead) (start s false m f g u v)

/-- Symbolic execution at all 16 output addresses. The second row
must retain its incoming X2 and the common X7,X8 across the first
fold even for arbitrary values of the dead registers. -/
private theorem update_run (s : State) (dead : Bank) (m : Mat) (f g u v : Int) :
    slots (updateRun s dead m f g u v).sp =
      ⟨InvExtract.shift (mult true false m.x.a m.x.b f g),
       InvExtract.shift (mult true false m.y.a m.y.b f g),
       load (InvFold.loose (decode (mult false false m.x.a m.x.b u v))),
       load (InvFold.loose (decode (mult false false m.y.a m.y.b u v)))⟩ := by rfl

theorem rows (s : State) (dead : Bank) (m : Mat) (f g u v : Int) :
    slots (updateRun s dead m f g u v).sp =
      ⟨InvExtract.shift (raw true false m.x.a m.x.b f g),
       InvExtract.shift (raw true false m.y.a m.y.b f g),
       load (InvFold.loose (InvLinear.combine false m.x.a m.x.b u v)),
       load (InvFold.loose (InvLinear.combine false m.y.a m.y.b u v))⟩ := by
  rw [update_run]
  simp only [mult_eq,InvLinear.combine]

/-- The terminal ASR test uses just the first stored limb in each slot. -/
def lowSign (m : Mat) (sp : Bank) := InvSign.flip m.x (sp 0) (sp 32)

theorem lowSign_eq (m : Mat) (sp : Bank) (f g u v : Int) :
    lowSign m (stack sp f g u v) = InvSign.flip m.x f g := by
  have low (x : Int) : BitVec.ofInt 64 (x%2^64) = BitVec.ofInt 64 x := by
    apply BitVec.eq_of_toNat_eq
    rw [BitVec.toNat_ofInt,BitVec.toNat_ofInt,show (↑((2:Nat)^64) : Int) = 2^64 by rfl,
      Int.emod_emod]
  change InvSign.flip m.x (f%2^64) (g%2^64) = _
  simp only [InvSign.flip,InvSign.flag,low]

def terminal (s : State) (dead : Bank) (m : Mat) (f g u v : Int) : Result :=
  terminalRun s dead (lowSign m (stack s.sp f g u v)) m f g u v

theorem terminal_eq (s : State) (dead : Bank) (m : Mat) (f g u v : Int) :
    terminal s dead m f g u v = raw false (InvSign.flip m.x f g) m.x.a m.x.b u v := by
  rw [terminal,terminal_run,mult_eq,lowSign_eq]

open InvLoop (Frame)
open InvOperands (unpack)

def frame (d : Int) (w : Slots) : Frame :=
  ⟨⟨d,(unpack w.f).bmod (2^256),(unpack w.g).bmod (2^256)⟩,unpack w.u,unpack w.v⟩

def spill (s : State) (dead : Bank) (a : Frame) (d : Int) (m : Mat) :=
  frame d (slots (updateRun s dead m a.s.f a.s.g a.u a.v).sp)

private theorem folded (x : Int) :
    unpack (load (InvFold.loose x)) = InvFold.loose x := by
  rw [(InvOperands.loaded _).2,InvFold.loose,InvFold.fold_eq,Int.emod_emod]

theorem spill_eq (s : State) (dead : Bank) (a : Frame) (d : Int) (m : Mat) :
    spill s dead a d m = InvLoop.spill a d m := by
  rw [spill,rows]
  simp only [frame,folded]
  rfl

def advance (s : State) (dead : Bank) (a : Frame) :=
  let t := InvCombine.batch a.s
  spill s dead a t.1 t.2

theorem advance_eq (s : State) (dead : Bank) (a : Frame) :
    advance s dead a = InvLoop.advance a :=
  spill_eq s dead a _ _

def last (s : State) (dead : Bank) (a : Frame) :=
  InvFold.canonical (decode (terminal s dead (InvCombine.batch a.s).2 a.s.f a.s.g a.u a.v))

theorem last_eq (s : State) (dead : Bank) (a : Frame) :
    last s dead a = InvLoop.last a := by
  rw [last,terminal_eq]
  rfl

def Checked : Prop :=
  linked ∧
  ∀ s : State, ∀ dead : Bank, ∀ a : Frame,
    (∀ d m, spill s dead a d m = InvLoop.spill a d m) ∧
    advance s dead a = InvLoop.advance a ∧ last s dead a = InvLoop.last a

theorem checked : Checked :=
  ⟨sites,fun s dead a => ⟨spill_eq s dead a,advance_eq s dead a,last_eq s dead a⟩⟩

end Fastpq.Security.InvColumns
