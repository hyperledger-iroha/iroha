import FastpqDispatchCapture
import FastpqDispatchCopy

/-! arm64 transport across the metered closure's catch boundary.
Register and private spill operations use the caller decoder. Each
memcpy contributes its actual argument triple to a byte-copy trace.
The import may change every scratch register. The modeled frame
pointer and saved words survive it. Transfer into a panic landing pad
still requires the host unwinder.
TODO: derive stack ownership, import effects and exception delivery
from the loaded node. -/

-- Rust: crates/iroha_core/src/state/trigger_lifecycle.rs::pub(crate) fn with_trigger_lifecycle_origin<
namespace Fastpq.Security.DispatchUnwind
open DispatchNative (Data put store save restore)
open DispatchCopy (Bytes copy)
set_option maxRecDepth 16384
set_option maxHeartbeats 750000

def catchingPC : Nat := 0x2d42f3c
def catching : List Nat :=
  [0xa9be6ffc, 0xa9017bfd, 0x910043fd, 0xd10883ff, 0xf90013e8, 0xaa0003e1,
   0xd10103a0, 0xf90017e0, 0x52800608, 0xaa0803e2, 0xf9001fe2, 0x94000000,
   0xf94017e1, 0xf9401fe2, 0x910303e0, 0xf9001be0, 0x94000000, 0xf9401be1,
   0xf9401fe2, 0x910123e0, 0xf90023e0, 0x94000000, 0xf94023e1, 0x90000000,
   0x91000000, 0x90000002, 0x91000042, 0x94000000, 0x37000260, 0x14000001,
   0x910123e1, 0xd102e3a0, 0xf90007e0, 0x52800f08, 0xaa0803e2, 0xf9000fe2,
   0x94000000, 0xf94007e1, 0xf9400fe2, 0x910403e0, 0xf9000be0, 0x94000000,
   0xf94013e0, 0xf9400be1, 0xf9400fe2, 0x94000000, 0x1400000d, 0xf94013e9,
   0xf94027ea, 0xf9402be8, 0xf9007bea, 0xf9007fe8, 0xf9407bea, 0xf9407fe8,
   0xf900052a, 0xf9000928, 0x92800028, 0xf9000128, 0x14000001, 0x910883ff,
   0xa9417bfd, 0xa8c26ffc, 0xd65f03c0]

def rustTryPC : Nat := 0xa810314
def rustTry : List Nat :=
  [0xd10083ff, 0xa9017bfd, 0x910043fd, 0xaa0003e8, 0xaa0103e0, 0xf90003e0,
   0xf90007e2, 0xd63f0100, 0x14000001, 0x52800008, 0x12000100, 0xa9417bfd,
   0x910083ff, 0xd65f03c0, 0xf94007e8, 0xaa0003e1, 0xf94003e0, 0xd63f0100,
   0x52800028, 0x12000100, 0xa9417bfd, 0x910083ff, 0xd65f03c0]

def doCallPC : Nat := 0x4d0c4d8
def doCall : List Nat :=
  [0xd107c3ff, 0xa91d6ffc, 0xa91e7bfd, 0x910783fd, 0xaa0003e1, 0xf90013e1,
   0x9100e3e0, 0xf90007e0, 0x52800608, 0xaa0803e2, 0x94000000, 0xf94007e0,
   0x910383e8, 0xf9000be8, 0x94000000, 0xf9400be1, 0xd10223a0, 0xf9000fe0,
   0x52800f08, 0xaa0803e2, 0xf9001be2, 0x94000000, 0xf9400fe1, 0xf9401be2,
   0x9101a3e0, 0xf90017e0, 0x94000000, 0xf94013e0, 0xf94017e1, 0xf9401be2,
   0x94000000, 0xa95e7bfd, 0xa95d6ffc, 0x9107c3ff, 0xd65f03c0]

def doCatchPC : Nat := 0x4d14fcc
def doCatch : List Nat :=
  [0xd100c3ff, 0xa9027bfd, 0x910083fd, 0xf90007e0, 0xaa0103e0, 0x94000000,
   0xf9000be0, 0xf81f83a1, 0x14000002, 0x94000000, 0xf94007e9, 0xf85f83a8,
   0xf9400bea, 0xf900012a, 0xf9000528, 0xa9427bfd, 0x9100c3ff, 0xd65f03c0]

def shimPC : Nat := 0xa2d2cb8
def shim : List Nat :=
  [0xd10183ff, 0xa9057bfd, 0x910143fd, 0xf9000be8, 0xaa0003e1, 0x910083e0,
   0xf90007e0, 0x52800608, 0xaa0803e2, 0x94000000, 0xf94007e0, 0xf9400be8,
   0x94000000, 0xa9457bfd, 0x910183ff, 0xd65f03c0]

abbrev Words := Nat → Nat

structure Move where
  dst : Nat
  src : Nat
  count : Nat

def applyMoves : List Move → Bytes → Bytes
  | [], m => m
  | op::ops, m => applyMoves ops (copy m op.dst op.src op.count)

structure Frame extends Data where
  moves : List Move

/-- The only call instructions evaluated by run are the named memcpy
relocations. Other calls end a segment, with the saved LR installed at
the next entry. -/
def imports : List Nat :=
  [catchingPC+44,catchingPC+64,catchingPC+84,catchingPC+144,catchingPC+164,
   catchingPC+180,doCallPC+40,doCallPC+84,doCallPC+104,doCallPC+120,shimPC+36]

def step (sp pc w : Nat) (scratch : Nat → Words) (m : Frame) : Option Frame := do
  if w = 0x94000000 then
    guard (pc ∈ imports)
    let op : Move := ⟨m.reg 0,m.reg 1,m.reg 2⟩
    return ⟨put ⟨scratch pc,m.slot⟩ 29 (m.reg 29),m.moves ++ [op]⟩
  if w / 2^22 = 0xd1000000 / 2^22 then
    guard (w % 32 = 0 ∧ w / 32 % 32 = 29)
    return ⟨put m.toData 0 (m.reg 29 - w / 1024 % 4096),m.moves⟩
  let next ← match w with
    | 0xaa0003e8 => some (put m.toData 8 (m.reg 0))
    | 0xaa0103e0 => some (put m.toData 0 (m.reg 1))
    | 0x12000100 => some (put m.toData 0 (m.reg 8 % 2))
    | 0xf81f83a1 => some (store m.toData (m.reg 29 - sp - 8) (m.reg 1))
    | 0xf85f83a8 => some (put m.toData 8 (m.slot (m.reg 29 - sp - 8)))
    | _ => DispatchCapture.step sp (scratch pc) w m.toData
  return ⟨next,m.moves⟩

def run (sp pc : Nat) (scratch : Nat → Words) : List Nat → Frame → Option Frame
  | [], m => some m
  | w::ws, m => (step sp pc w scratch m).bind (run sp (pc+4) scratch ws)

/-- Five independent stack frames, counted up from the catch thunk's SP. -/
def c (t : Nat) := t+704
def r (t : Nat) := t+672
def d (t : Nat) := t+176
def a (t : Nat) := t+80
def l (t : Nat) := t+1280
def u (t : Nat) := a t+32
def out (t : Nat) := d t+224

def catchMoves (t : Nat) : List Move :=
  [⟨c t+496,l t+288,48⟩,⟨c t+192,c t+496,48⟩,⟨c t+72,c t+192,48⟩]

def callbackMoves (t : Nat) : List Move :=
  [⟨d t+56,c t+72,48⟩,⟨u t,d t+56,48⟩]

def forward (t : Nat) (m : Bytes) := applyMoves (callbackMoves t) (applyMoves (catchMoves t) m)

/-- The two large prologues save X28 and X27 below the frame record. -/
def big (m : Data) (base off : Nat) : Frame :=
  let saved := save (store (store m (off-16) (m.reg 28)) (off-8) (m.reg 27)) off
  ⟨put saved 29 (base+off),[]⟩

def small (m : Data) (base off : Nat) : Frame :=
  ⟨put (save m off) 29 (base+off),[]⟩

def catchEntry (t : Nat) (m : Data) (scratch : Nat → Words) : Option Frame := do
  guard (catching.take 4 = [0xa9be6ffc,0xa9017bfd,0x910043fd,0xd10883ff])
  run (c t) (catchingPC+16) scratch ((catching.drop 4).take 19) (big m (c t) 560)

def tryEntry (t : Nat) (m : Data) (scratch : Nat → Words) : Option Frame := do
  guard (rustTry.take 3 = [0xd10083ff,0xa9017bfd,0x910043fd])
  run (r t) (rustTryPC+12) scratch ((rustTry.drop 3).take 4) (small m (r t) 16)

def callEntry (t : Nat) (m : Data) (scratch : Nat → Words) : Option Frame := do
  guard (doCall.take 4 = [0xd107c3ff,0xa91d6ffc,0xa91e7bfd,0x910783fd])
  run (d t) (doCallPC+16) scratch ((doCall.drop 4).take 10) (big m (d t) 480)

def shimEntry (t : Nat) (m : Data) (scratch : Nat → Words) : Option Frame := do
  guard (shim.take 3 = [0xd10183ff,0xa9057bfd,0x910143fd])
  run (a t) (shimPC+12) scratch ((shim.drop 3).take 9) (small m (a t) 80)

structure Catching (t : Nat) (m : Data) (x : Frame) : Prop where
  fp : x.reg 29 = c t+560
  data : x.reg 1 = c t+72
  result : x.slot 32 = m.reg 8
  saved : x.slot 560 = m.reg 29
  link : x.slot 568 = m.reg 30
  moves : x.moves = catchMoves t

theorem catching_ok (t : Nat) (m : Data) (scratch : Nat → Words)
    (ptr : m.reg 0 = l t+288) :
    ∃ x, catchEntry t m scratch = some x ∧ Catching t m x := by
  let x := (catchEntry t m scratch).getD (big m (c t) 560)
  refine ⟨x,rfl,rfl,rfl,rfl,rfl,rfl,?_⟩
  change [Move.mk (c t+560-64) (m.reg 0) 48,⟨c t+192,c t+560-64,48⟩,
    ⟨c t+72,c t+192,48⟩] = _
  rw [ptr,show c t+560-64 = c t+496 by omega]
  rfl

structure Trying (t : Nat) (m : Data) (x : Frame) : Prop where
  fp : x.reg 29 = r t+16
  invoke : x.reg 8 = m.reg 0
  argument : x.reg 0 = m.reg 1
  data : x.slot 0 = m.reg 1
  cleanup : x.slot 8 = m.reg 2
  saved : x.slot 16 = m.reg 29
  link : x.slot 24 = m.reg 30

theorem trying_ok (t : Nat) (m : Data) (scratch : Nat → Words) :
    ∃ x, tryEntry t m scratch = some x ∧ Trying t m x := by
  exact ⟨(tryEntry t m scratch).getD (small m (r t) 16),rfl,rfl,rfl,rfl,rfl,rfl,rfl,rfl⟩

structure Calling (t : Nat) (m : Data) (x : Frame) : Prop where
  fp : x.reg 29 = d t+480
  argument : x.reg 0 = d t+56
  result : x.reg 8 = out t
  output : x.slot 16 = out t
  data : x.slot 32 = m.reg 0
  saved : x.slot 480 = m.reg 29
  link : x.slot 488 = m.reg 30
  moves : x.moves = [⟨d t+56,m.reg 0,48⟩]

theorem calling_ok (t : Nat) (m : Data) (scratch : Nat → Words) :
    ∃ x, callEntry t m scratch = some x ∧ Calling t m x := by
  exact ⟨(callEntry t m scratch).getD (big m (d t) 480),rfl,rfl,rfl,rfl,rfl,rfl,rfl,rfl,rfl⟩

structure Shimming (t : Nat) (m : Data) (x : Frame) : Prop where
  fp : x.reg 29 = a t+80
  argument : x.reg 0 = u t
  result : x.reg 8 = m.reg 8
  saved : x.slot 80 = m.reg 29
  link : x.slot 88 = m.reg 30
  moves : x.moves = [⟨u t,m.reg 0,48⟩]

theorem shimming_ok (t : Nat) (m : Data) (scratch : Nat → Words) :
    ∃ x, shimEntry t m scratch = some x ∧ Shimming t m x := by
  exact ⟨(shimEntry t m scratch).getD (small m (a t) 80),rfl,rfl,rfl,rfl,rfl,rfl,rfl⟩

#print axioms catching_ok
#print axioms trying_ok
#print axioms calling_ok
#print axioms shimming_ok

end Fastpq.Security.DispatchUnwind
