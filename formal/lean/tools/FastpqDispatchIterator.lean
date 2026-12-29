import FastpqDispatchBorrow
import FastpqDispatchNative

/-! The two arm64 next methods reached by the metered instruction loop.
The text uses the section offsets of two distinct objects as a test
placement. A BR26 patch connects them. Register X0 names the base of
one writable iterator with three 64-bit fields. The machine tracks all
uses of this base and the 112 bytes of private stack separately. Stack
addresses are relative to the low end of that window.

TODO: derive the actual placement, incoming slice, iterator ownership
and stack separation from the linked caller. The overflow block calls an
external panic routine and lies beyond the ordinary two returns. -/

-- Rust: crates/iroha_core/src/executor.rs::fn execute_metered_instructions(
namespace Fastpq.Security.DispatchIterator
set_option maxRecDepth 12288
set_option maxHeartbeats 175000

def enumerateNextPC : Nat := 0x893a74
def enumerateNext : List Nat :=
  [0xd10143ff, 0xa9047bfd, 0x910103fd, 0xf9000fe0, 0x94000000, 0xf81f83a0,
   0xf85f83a8, 0xf1000108, 0x9a9f07e8, 0x37000048, 0x1400000e, 0xf9400fe8,
   0xf85f83a9, 0xf81f03a9, 0xf85f03a9, 0xf90003e9, 0xf9400909, 0xf90007e9,
   0xf9400909, 0x91000528, 0xf9000be8, 0xeb090108, 0x54000223, 0x14000008,
   0xf90017ff, 0x14000001, 0xf94013e0, 0xf94017e1, 0xa9447bfd, 0x910143ff,
   0xd65f03c0, 0xf94003e8, 0xf94007e9, 0xf9400bea, 0xf9400feb, 0xf900096a,
   0xf90013e9, 0xf90017e8, 0x17fffff4, 0x90000000, 0x91000000, 0x94000000]

def sliceNextPC : Nat := 0x7e9f74
def sliceNext : List Nat :=
  [0xd10083ff, 0xf90003e0, 0xf9400008, 0xf90007e8, 0xf9400408, 0xf9000be8,
   0x14000001, 0xf94007e8, 0xf9400be9, 0xeb090108, 0x540000e0, 0x14000001,
   0xf94003e9, 0xf94007e8, 0x91004108, 0xf9000128, 0x14000003, 0xf9000fff,
   0x14000007, 0xf94007e8, 0xf9000fe8, 0x14000001, 0xf9400fe0, 0x910083ff,
   0xd65f03c0, 0x17fffffd]

def meterBufferPC : Nat := 0x86ac524
def meterBuffer : List Nat :=
  [0x912043ea, 0xf9016bea]

def meterSlicePC : Nat := 0x86aca7c
def meterSlice : List Nat :=
  [0xf9417fe1, 0xf9417be0, 0x94000000, 0xf900fbe0, 0xf900ffe1, 0x14000006]

def meterEnumeratePC : Nat := 0x86acaa8
def meterEnumerate : List Nat :=
  [0xf940ffe1, 0xf940fbe0, 0x913363e8, 0x94000000, 0x14000001, 0x913303e8,
   0x913363e0, 0x94000000, 0x14000001, 0xf9416be8, 0x3dc12d00, 0x3d813900,
   0xf9466be8, 0xf90683e8, 0x14000001]

def sliceIterPC : Nat := 0x59a210
def sliceIter : List Nat :=
  [0xa9bf7bfd, 0x910003fd, 0x94000000, 0xa8c17bfd, 0xd65f03c0]

def iterNewPC : Nat := 0x7b6e58
def iterNew : List Nat :=
  [0xd10083ff, 0xf90007e0, 0xf9000be1, 0x14000001, 0xf94007e8, 0xf9400be9,
   0x8b091108, 0xf9000fe8, 0x14000001, 0xf94007e0, 0xf9400fe1, 0x910083ff,
   0xd65f03c0]

def enumerateInitPC : Nat := 0x862af4
def enumerateInit : List Nat :=
  [0xf9000100, 0xf9000501, 0xf900091f, 0xd65f03c0]

def intoIterPC : Nat := 0x557740
def intoIter : List Nat :=
  [0xaa0803e9, 0x3dc00000, 0x3d800120, 0xf9400808, 0xf9000928, 0xd65f03c0]

def fetch (pc : Nat) : Option Nat := do
  guard (pc % 4 = 0)
  if Nat.ble enumerateNextPC pc then
    let w ← enumerateNext[(pc-enumerateNextPC)/4]?
    if pc = enumerateNextPC+16 then DispatchNative.relocate w pc sliceNextPC else some w
  else
    guard (Nat.ble sliceNextPC pc)
    sliceNext[(pc-sliceNextPC)/4]?

theorem target :
    (fetch (enumerateNextPC+16)).map (DispatchNative.destination (enumerateNextPC+16)) =
      some sliceNextPC := by rfl

structure Cursor where
  ptr : Nat
  stop : Nat
  count : Nat

structure File extends DispatchNative.Data where
  cursor : Cursor
  address : Nat
  valid : Prop
  zero : Bool
  low : Bool

structure Cpu extends File where
  pc : Nat
  sp : Nat

def put (f : File) (i v : Nat) : File :=
  {f with toData := DispatchNative.put f.toData i v}

def spill (f : File) (k v : Nat) : File :=
  {f with toData := DispatchNative.store f.toData k v}

/-- The only non-stack memory operand is a field of this iterator.
Each use must establish that its base register names that allocation. -/
def access (f : File) (rn : Nat) : File :=
  {f with valid := f.valid ∧ f.reg rn = f.address}

/-- The two frame-relative slots use X29 after its prologue assignment. -/
def fp (f : File) : File := {f with valid := f.valid ∧ f.reg 29 = 96}

def subs (f : File) (x y : Nat) : File :=
  put {f with zero := x == y, low := Nat.blt x y} 8 ((x + 2^64 - y) % 2^64)

inductive Next where
  | go (pc sp : Nat) (step : File → File)
  | branch (yes no : Nat) (test : File → Bool)
  | ret

/-- Decode the captured opcodes. Unknown instructions, including the
panic sequence, stop interpretation. -/
def decode (pc s : Nat) : Option Next := do
  let w ← fetch pc
  let t := pc + 4
  let plain := Next.go t s
  let store := fun r k => plain fun f => spill f (s+k) (f.reg r)
  let load := fun r k => plain fun f => put f r (f.slot (s+k))
  match w with
  | 0xd10143ff => guard (s = 112); return .go t (s-80) id
  | 0xa9047bfd => return plain fun f => {f with toData := DispatchNative.save f.toData (s+64)}
  | 0x910103fd => return plain fun f => put f 29 (s+64)
  | 0xf9000fe0 => return store 0 24
  | 0xf81f83a0 => return plain fun f => spill (fp f) 88 (f.reg 0)
  | 0xf85f83a8 => return plain fun f => put (fp f) 8 (f.slot 88)
  | 0xf1000108 => return plain fun f => {f with zero := f.reg 8 == 0, low := false}
  | 0x9a9f07e8 => return plain fun f => put f 8 (if f.zero then 0 else 1)
  | 0x37000048 => return .branch (pc+8) t fun f => f.reg 8 % 2 == 1
  | 0xf9400fe8 => return load 8 24
  | 0xf85f83a9 => return plain fun f => put (fp f) 9 (f.slot 88)
  | 0xf81f03a9 => return plain fun f => spill (fp f) 80 (f.reg 9)
  | 0xf85f03a9 => return plain fun f => put (fp f) 9 (f.slot 80)
  | 0xf90003e9 => return store 9 0
  | 0xf9400909 => return plain fun f => put (access f 8) 9 f.cursor.count
  | 0xf90007e9 => return store 9 8
  | 0x91000528 => return plain fun f => put f 8 ((f.reg 9 + 1) % 2^64)
  | 0xf9000be8 => return store 8 16
  | 0xeb090108 => return plain fun f => subs f (f.reg 8) (f.reg 9)
  | 0x54000223 => return .branch (pc+68) t File.low
  | 0xf90017ff => return plain fun f => spill f (s+40) 0
  | 0xf94013e0 => return load 0 32
  | 0xf94017e1 => return load 1 40
  | 0xa9447bfd => return plain fun f => {f with toData := DispatchNative.restore f.toData (s+64)}
  | 0x910143ff => guard (s = 32); return .go t (s+80) id
  | 0xd65f03c0 =>
    if pc = sliceNextPC+96 then
      return .go (enumerateNextPC+20) s fun f =>
        {f with valid := f.valid ∧ f.reg 30 = enumerateNextPC+20}
    return .ret
  | 0xf94003e8 => return load 8 0
  | 0xf94007e9 => return load 9 8
  | 0xf9400bea => return load 10 16
  | 0xf9400feb => return load 11 24
  | 0xf900096a => return plain fun f =>
    {access f 11 with cursor := {f.cursor with count := f.reg 10}}
  | 0xf90013e9 => return store 9 32
  | 0xf90017e8 => return store 8 40
  | 0xd10083ff => guard (s = 32); return .go t (s-32) id
  | 0xf90003e0 => return store 0 0
  | 0xf9400008 => return plain fun f => put (access f 0) 8 f.cursor.ptr
  | 0xf90007e8 => return store 8 8
  | 0xf9400408 => return plain fun f => put (access f 0) 8 f.cursor.stop
  | 0xf94007e8 => return load 8 8
  | 0xf9400be9 => return load 9 16
  | 0x540000e0 => return .branch (pc+28) t File.zero
  | 0xf94003e9 => return load 9 0
  | 0x91004108 => return plain fun f => put f 8 ((f.reg 8 + 16) % 2^64)
  | 0xf9000128 => return plain fun f =>
    {access f 9 with cursor := {f.cursor with ptr := f.reg 8}}
  | 0xf9000fff => return plain fun f => spill f (s+24) 0
  | 0xf9000fe8 => return store 8 24
  | 0xf9400fe0 => return load 0 24
  | 0x910083ff => guard (s = 0); return .go t (s+32) id
  | _ =>
    if w / 2^26 = 5 then return .go (DispatchNative.destination pc w) s id
    guard (w / 2^26 = 37 ∧ pc = enumerateNextPC+16)
    return .go (DispatchNative.destination pc w) s fun f => put f 30 t

def run : Nat → Cpu → Option Cpu
  | 0, m => some m
  | n+1, ⟨f,pc,s⟩ => do
    match ← decode pc s with
    | .go t k g => run n ⟨g f,t,k⟩
    | .branch y n' test => run n ⟨f,if test f then y else n',s⟩
    | .ret => run n ⟨f,f.reg 30,s⟩

def start (r stack : Nat → Nat) (c : Cursor) : Cpu :=
  ⟨⟨⟨r,stack⟩,c,r 0,True,false,false⟩,enumerateNextPC,112⟩

def atTest (r a : Nat → Nat) (c : Cursor) : File :=
  let m := start r a c
  ((run 15 m).getD m).toFile

private theorem enter (r a : Nat → Nat) (c : Cursor) (n : Nat) :
    run (n+16) (start r a c) =
      run n ⟨atTest r a c,if c.ptr == c.stop then sliceNextPC+68 else sliceNextPC+44,0⟩ := by
  rfl

structure Yield (r : Nat → Nat) (p : Nat) (m : Cpu) : Prop where
  valid : m.valid
  index : m.reg 0 = 0
  item : m.reg 1 = p
  advanced : m.cursor = ⟨p+16,p+16,1⟩
  pc : m.pc = r 30
  stack : m.sp = 112
  fp : m.reg 29 = r 29
  link : m.reg 30 = r 30

structure Empty (r : Nat → Nat) (p n : Nat) (m : Cpu) : Prop where
  valid : m.valid
  item : m.reg 1 = 0
  advanced : m.cursor = ⟨p,p,n⟩
  pc : m.pc = r 30
  stack : m.sp = 112
  fp : m.reg 29 = r 29
  link : m.reg 30 = r 30

def point (m : Cpu) (k : Nat) := ((run k m).getD m).toFile

private theorem zeroBranch (f : File) (n : Nat) :
    let m : Cpu := ⟨f,sliceNextPC+68,0⟩
    run (n+11) m = run n ⟨point m 10,enumerateNextPC+40,32⟩ := by
  let m : Cpu := ⟨f,sliceNextPC+68,0⟩
  let x := point m 10
  have e : run (n+11) m =
      run n ⟨x, if x.reg 8 % 2 == 1 then enumerateNextPC+44 else enumerateNextPC+40,32⟩ := by rfl
  have z : x.reg 8 = 0 := by rfl
  rw [z] at e
  exact e

/-- None is encoded by X1 = 0. X0 is read from a spare stack slot
and has no index meaning on this branch. -/
theorem exhausted (r stack : Nat → Nat) (p n : Nat) :
    ∃ m, run 35 (start r stack ⟨p,p,n⟩) = some m ∧ Empty r p n m := by
  rw [show 35 = 19+16 from rfl, enter]
  simp only [beq_self_eq_true, ↓reduceIte]
  rw [show 19 = 8+11 from rfl,zeroBranch]
  let m : Cpu := ⟨atTest r stack ⟨p,p,n⟩,sliceNextPC+68,0⟩
  let base : Cpu := ⟨point m 10,enumerateNextPC+40,32⟩
  refine ⟨(run 8 base).getD base, ?_, ?_⟩
  · rfl
  constructor
  · exact ⟨⟨⟨⟨⟨trivial,rfl⟩,rfl⟩,rfl⟩,rfl⟩,rfl⟩
  all_goals rfl

private theorem pointerBranch (f : File) (n : Nat) (p : Nat) (ptr : f.slot 8 = p)
    (positive : p ≠ 0) :
    let m : Cpu := ⟨f,sliceNextPC+44,0⟩
    run (n+17) m = run n ⟨point m 16,enumerateNextPC+44,32⟩ := by
  let m : Cpu := ⟨f,sliceNextPC+44,0⟩
  let x := point m 16
  have e : run (n+17) m =
      run n ⟨x, if x.reg 8 % 2 == 1 then enumerateNextPC+44 else enumerateNextPC+40,32⟩ := by rfl
  have z : x.reg 8 = (if f.slot 8 == 0 then 0 else 1) := by rfl
  rw [ptr, beq_eq_false_iff_ne.mpr positive] at z
  rw [z] at e
  exact e

private theorem noOverflow (f : File) (n : Nat) (count : f.cursor.count = 0) :
    let m : Cpu := ⟨f,enumerateNextPC+44,32⟩
    run (n+12) m = run n ⟨point m 11,enumerateNextPC+92,32⟩ := by
  let m : Cpu := ⟨f,enumerateNextPC+44,32⟩
  let x := point m 11
  have e : run (n+12) m =
      run n ⟨x, if x.low then enumerateNextPC+156 else enumerateNextPC+92,32⟩ := by rfl
  have z : x.low = Nat.blt ((f.cursor.count + 1) % 2^64) f.cursor.count := by rfl
  rw [count] at z
  rw [z] at e
  exact e

private theorem exitSome (f : File) :
    let m : Cpu := ⟨f,enumerateNextPC+92,32⟩
    run 14 m = some ((run 14 m).getD m) := by rfl

theorem singleton (r stack : Nat → Nat) (p : Nat) (positive : p ≠ 0)
    (fits : p+16 < 2^64) :
    ∃ m, run 59 (start r stack ⟨p,p+16,0⟩) = some m ∧ Yield r p m := by
  rw [show 59 = 43+16 from rfl, enter]
  have diff : p ≠ p+16 := by omega
  simp only [beq_eq_false_iff_ne.mpr diff, Bool.false_eq_true, ↓reduceIte]
  let m : Cpu := ⟨atTest r stack ⟨p,p+16,0⟩,sliceNextPC+44,0⟩
  let x := point m 16
  rw [show 43 = 26+17 from rfl,pointerBranch m.toFile 26 p rfl positive]
  rw [show 26 = 14+12 from rfl,noOverflow x 14 rfl]
  let y := point ⟨x,enumerateNextPC+44,32⟩ 11
  let base : Cpu := ⟨y,enumerateNextPC+92,32⟩
  refine ⟨(run 14 base).getD base, exitSome y, ?_⟩
  constructor
  · exact ⟨⟨⟨⟨⟨⟨⟨⟨⟨⟨⟨⟨trivial,rfl⟩,rfl⟩,rfl⟩,rfl⟩,rfl⟩,rfl⟩,rfl⟩,rfl⟩,rfl⟩,rfl⟩,rfl⟩,rfl⟩
  · rfl
  · rfl
  · change Cursor.mk ((p+16) % 2^64) (p+16) 1 = _
    rw [Nat.mod_eq_of_lt fits]
  all_goals rfl

/- The caller sets up one scratch pointer, performs the metering work,
then reloads the slice from two preserved spill slots. Shift the model
symbols by 2 MiB for the cross-object BR26 comparison. Both unshifted
and shifted placements give the same internal model displacements. -/
namespace Build

def model (pc : Nat) : Nat := pc + 0x200000

def lookup (pc : Nat) : Option Nat := do
  guard (pc % 4 = 0)
  let atWord := fun (base : Nat) (xs : List Nat) => xs[(pc-base)/4]?
  let w ←
    if Nat.ble meterEnumeratePC pc then atWord meterEnumeratePC meterEnumerate
    else if Nat.ble meterSlicePC pc then atWord meterSlicePC meterSlice
    else if Nat.ble meterBufferPC pc then atWord meterBufferPC meterBuffer
    else if Nat.ble (model enumerateInitPC) pc then atWord (model enumerateInitPC) enumerateInit
    else if Nat.ble (model iterNewPC) pc then atWord (model iterNewPC) iterNew
    else if Nat.ble (model sliceIterPC) pc then atWord (model sliceIterPC) sliceIter
    else if Nat.ble (model intoIterPC) pc then atWord (model intoIterPC) intoIter
    else none
  if pc = meterSlicePC+8 then DispatchNative.relocate w pc (model sliceIterPC)
  else if pc = model sliceIterPC+8 then DispatchNative.relocate w pc (model iterNewPC)
  else if pc = meterEnumeratePC+12 then DispatchNative.relocate w pc (model enumerateInitPC)
  else if pc = meterEnumeratePC+28 then DispatchNative.relocate w pc (model intoIterPC)
  else some w

/-- Check all four cross-object calls, including the nested slice constructor. -/
theorem edges :
    (lookup (meterSlicePC+8)).map (DispatchNative.destination (meterSlicePC+8)) =
      some (model sliceIterPC) ∧
    (lookup (model sliceIterPC+8)).map (DispatchNative.destination (model sliceIterPC+8)) =
      some (model iterNewPC) ∧
    (lookup (meterEnumeratePC+12)).map (DispatchNative.destination (meterEnumeratePC+12)) =
      some (model enumerateInitPC) ∧
    (lookup (meterEnumeratePC+28)).map (DispatchNative.destination (meterEnumeratePC+28)) =
      some (model intoIterPC) := by
  exact ⟨rfl,rfl,rfl,rfl⟩

structure Mem extends DispatchNative.Data where
  q : Nat × Nat
  valid : Prop

def write (f : Mem) (rd v : Nat) : Mem :=
  {f with toData := DispatchNative.put f.toData rd v}

def store (f : Mem) (k v : Nat) : Mem :=
  {f with toData := DispatchNative.store f.toData k v}

def vectorLoad (f : Mem) (k : Nat) := {f with q := (f.slot k, f.slot (k+8))}
def vectorStore (f : Mem) (k : Nat) := store (store f k f.q.1) (k+8) f.q.2

structure Action where
  pc : Nat
  sp : Nat
  step : Mem → Mem

def action (pc s : Nat) : Option Action := do
  let w ← lookup pc
  let t := pc+4
  let basic := Action.mk t s
  let save := fun r k => basic fun f => store f (s+k) (f.reg r)
  let load := fun r k => basic fun f => write f r (f.slot (s+k))
  let addr := fun r k => basic fun f => write f r (s+k)
  let ret := fun target => Action.mk target s fun f =>
    {f with valid := f.valid ∧ f.reg 30 = target}
  match w with
  | 0x912043ea => return addr 10 0x810
  | 0xf9016bea => return save 10 0x2d0
  | 0xf9417fe1 => return load 1 0x2f8
  | 0xf9417be0 => return load 0 0x2f0
  | 0xf900fbe0 => return save 0 0x1f0
  | 0xf900ffe1 => return save 1 0x1f8
  | 0xf940ffe1 => return load 1 0x1f8
  | 0xf940fbe0 => return load 0 0x1f0
  | 0x913363e8 => return addr 8 0xcd8
  | 0x913303e8 => return addr 8 0xcc0
  | 0x913363e0 => return addr 0 0xcd8
  | 0xf9416be8 => return load 8 0x2d0
  | 0x3dc12d00 => return basic fun f => vectorLoad f (f.reg 8 + 0x4b0)
  | 0x3d813900 => return basic fun f => vectorStore f (f.reg 8 + 0x4e0)
  | 0xf9466be8 => return load 8 0xcd0
  | 0xf90683e8 => return save 8 0xd00
  | 0xa9bf7bfd =>
    guard (s = 48)
    return ⟨t,s-16,fun f => {f with toData := DispatchNative.save f.toData (s-16)}⟩
  | 0x910003fd => return addr 29 0
  | 0xa8c17bfd =>
    guard (s = 32)
    return ⟨t,s+16,fun f => {f with toData := DispatchNative.restore f.toData s}⟩
  | 0xd10083ff => guard (s = 32); return ⟨t,s-32,id⟩
  | 0xf90007e0 => return save 0 8
  | 0xf9000be1 => return save 1 16
  | 0xf94007e8 => return load 8 8
  | 0xf9400be9 => return load 9 16
  | 0x8b091108 => return basic fun f => write f 8 ((f.reg 8 + 16 * f.reg 9) % 2^64)
  | 0xf9000fe8 => return save 8 24
  | 0xf94007e0 => return load 0 8
  | 0xf9400fe1 => return load 1 24
  | 0x910083ff => guard (s = 0); return ⟨t,s+32,id⟩
  | 0xf9000100 => return basic fun f => store f (f.reg 8) (f.reg 0)
  | 0xf9000501 => return basic fun f => store f (f.reg 8 + 8) (f.reg 1)
  | 0xf900091f => return basic fun f => store f (f.reg 8 + 16) 0
  | 0xaa0803e9 => return basic fun f => write f 9 (f.reg 8)
  | 0x3dc00000 => return basic fun f => vectorLoad f (f.reg 0)
  | 0x3d800120 => return basic fun f => vectorStore f (f.reg 9)
  | 0xf9400808 => return basic fun f => write f 8 (f.slot (f.reg 0 + 16))
  | 0xf9000928 => return basic fun f => store f (f.reg 9 + 16) (f.reg 8)
  | 0xd65f03c0 =>
    if pc = model iterNewPC+48 then return ret (model sliceIterPC+12)
    if pc = model sliceIterPC+16 then return ret (meterSlicePC+12)
    if pc = model enumerateInitPC+12 then return ret (meterEnumeratePC+16)
    guard (pc = model intoIterPC+20)
    return ret (meterEnumeratePC+32)
  | _ =>
    if w / 2^26 = 5 then return ⟨DispatchNative.destination pc w,s,id⟩
    guard (w / 2^26 = 37)
    return ⟨DispatchNative.destination pc w,s,fun f => write f 30 t⟩

structure Result extends Mem where
  pc : Nat
  sp : Nat

def execute : Nat → Result → Option Result
  | 0, x => some x
  | n+1, ⟨f,pc,s⟩ => do
    let a ← action pc s
    execute n ⟨a.step f,a.pc,a.sp⟩

/-- The metered frame starts above 48 bytes of private helper stack.
The instruction-slice pointer and length occupy the X4 and X5 spills.
The buffer address, pointer and length survive intervening metering. -/
def setup (p len : Nat) (r stack : Nat → Nat) : Option Result := do
  let init := Mem.mk ⟨r,stack⟩ (0,0) True
  let pre ← execute 2 ⟨init,meterBufferPC,48⟩
  let f := store (store pre.toMem (48+0x2f0) p) (48+0x2f8) len
  execute 49 ⟨f,meterSlicePC,48⟩

def Result.cursor (m : Result) : Cursor :=
  ⟨m.slot (48+0xcf0), m.slot (48+0xcf8), m.slot (48+0xd00)⟩

def after (p len : Nat) (r stack : Nat → Nat) :=
  (setup p len r stack).getD ⟨⟨⟨r,stack⟩,(0,0),False⟩,0,0⟩

theorem complete (p len : Nat) (r stack : Nat → Nat) :
    setup p len r stack = some (after p len r stack) := by rfl

theorem fields (p len : Nat) (r stack : Nat → Nat) :
    let m := after p len r stack
    m.valid ∧ m.pc = meterEnumeratePC+60 ∧ m.sp = 48 ∧ m.reg 29 = r 29 ∧
    m.cursor = ⟨p,(p + 16*len) % 2^64,0⟩ := by
  exact ⟨⟨⟨⟨⟨trivial,rfl⟩,rfl⟩,rfl⟩,rfl⟩,rfl,rfl,rfl,rfl⟩

end Build

def construct (p len : Nat) (stack : Nat → Nat) : Option Cursor :=
  (Build.setup p len (fun _ => 0) stack).map Build.Result.cursor

theorem constructed (p len : Nat) (stack : Nat → Nat) (fits : p+16*len < 2^64) :
    construct p len stack = some ⟨p,p+16*len,0⟩ := by
  rw [construct,Build.complete,Option.map_some,(Build.fields ..).2.2.2.2,Nat.mod_eq_of_lt fits]

theorem initialized (r stack : Nat → Nat) (p : Nat) (positive : p ≠ 0)
    (fits : p+16 < 2^64) :
    ∃ m, (construct p 1 stack).bind (fun c => run 59 (start r stack c)) = some m ∧
      Yield r p m := by
  rw [constructed p 1 stack fits, Option.bind_some]
  exact singleton r stack p positive fits

/-- X1 is the optional element pointer. A present value names the
original slot, while X0 supplies the index. The remaining length and
count are independent of any value returned in X0 on exhaustion. -/
def Matches (p : Nat) (m : Cpu) : Option (Nat × DispatchBorrow.Place × Nat) → Prop
  | some (i,.item k,n) => m.reg 0 = i ∧ m.reg 1 = p + 16*k ∧ m.reg 1 ≠ 0 ∧
      m.cursor.count = n ∧ m.cursor.ptr = p + 16*n
  | some _ => False
  | none => m.reg 1 = 0 ∧ m.cursor.ptr = m.cursor.stop

/-- Feed the returned cursor to the second call on the same iterator.
The surrounding loop may change every scratch word and all other
registers. Both outcomes agree with the borrowed singleton traversal. -/
theorem enumerated (r stack : Nat → Nat) (p : Nat) (positive : p ≠ 0)
    (fits : p+16 < 2^64) (x : TransactionAuth.Instruction) :
    ∃ m, (construct p 1 stack).bind (fun c => run 59 (start r stack c)) = some m ∧
      Yield r p m ∧ Matches p m (DispatchBorrow.next [x] 0) ∧
      ∀ r' stack' : Nat → Nat, r' 0 = r 0 →
        ∃ n, run 35 (start r' stack' m.cursor) = some n ∧
          Empty r' (p+16) 1 n ∧ Matches p n (DispatchBorrow.next [x] 1) := by
  obtain ⟨m,ran,y⟩ := initialized r stack p positive fits
  obtain ⟨one,last⟩ := DispatchBorrow.singleton x
  refine ⟨m,ran,y,?_,?_⟩
  · rw [one]
    simp [Matches,y.index,y.item,y.advanced,positive]
  intro r' stack' _
  rw [y.advanced,last]
  obtain ⟨n,done,e⟩ := exhausted r' stack' (p+16) 1
  exact ⟨n,done,e,e.item,by rw [e.advanced]⟩

#print axioms enumerated
#print axioms target
#print axioms singleton
#print axioms exhausted
#print axioms Build.edges
#print axioms Build.complete
#print axioms Build.fields
#print axioms constructed
#print axioms initialized

end Fastpq.Security.DispatchIterator
