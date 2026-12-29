import FastpqDispatchNative

/-! The compiled closure of the metered instruction loop, including the
Option<&mut AttachmentCustody> niche test. The environment and custody
slot are outside the private 80-byte frame. The direct path executes
through the call instruction. For a present attachment the proof stops
at the other basic block, before any transfer-specific operation.
TODO: connect the attachment branch and its destructor to native execution. -/

-- Rust: crates/iroha_core/src/executor.rs::fn execute_metered_instructions(
namespace Fastpq.Security.DispatchCaller
open DispatchNative
set_option maxRecDepth 8192
set_option maxHeartbeats 800000

def callerPC : Nat := 0x6038218
def caller : List Nat :=
  [0xd10143ff, 0xa9047bfd, 0x910103fd, 0xf81e83a8, 0xf81f03a0, 0xf81f83a1,
   0xf9400000, 0x94000000, 0x37000140, 0x14000001, 0xf85f83a1, 0xf85e83a8,
   0xf85f03a9, 0xf9400520, 0xf9400922, 0xf9400d23, 0x94000000, 0x14000016,
   0xf85f03a8, 0xf9400509, 0xf90013e9, 0xf9400909, 0xf90007e9, 0xf9400d09,
   0xf9000be9, 0xf9401109, 0xf9400129, 0xf9000fe9, 0xf9400100, 0x94000000,
   0xf85e83a8, 0xf85f83a1, 0xf94007e2, 0xf9400be3, 0xf9400fe4, 0xaa0003e5,
   0xf94013e0, 0x94000000, 0x14000001, 0xa9447bfd, 0x910143ff, 0xd65f03c0]

def custodyPC : Nat := 0x6495584
def custody : List Nat :=
  [0xf9400008, 0xf1000108, 0x9a9f07e8, 0xf1000508, 0x1a9f17e0, 0xd65f03c0]

def fetch (pc : Nat) : Option Nat := do
  guard (pc % 4 = 0)
  if Nat.ble custodyPC pc then
    custody[(pc - custodyPC)/4]?
  else
    guard (Nat.ble callerPC pc)
    let w ← caller[(pc - callerPC)/4]?
    if pc = callerPC+28 then relocate w pc custodyPC
    else if pc = callerPC+64 then relocate w pc entryPC
    else if w = 0x94000000 then none
    else some w

/-- Loads of closure fields and the option use the external word map.
The private frame is addressed relative to its base. FP is set to
SP+64 and is unchanged throughout the test. Only the Z flag is live. -/
abbrev Heap := Nat → Nat

inductive Next where
  | go (pc sp : Nat) (effect : Nat → Heap → Data → Bool → Data × Bool)
  | test (fall taken : Nat)
  | ret

def decode (pc s : Nat) : Option Next := do
  let w ← fetch pc
  let t := pc + 4
  let plain := fun (f : Data → Data) => Next.go t s fun _ _ m z => (f m,z)
  let load := fun (dst src off : Nat) =>
    Next.go t s fun _ h m z => (put m dst (h (m.reg src + off)),z)
  let spill := fun (src off : Nat) =>
    Next.go t s fun b _ m z => (store m (m.reg 29 - b - off) (m.reg src),z)
  let reload := fun (dst off : Nat) =>
    Next.go t s fun b _ m z => (put m dst (m.slot (m.reg 29 - b - off)),z)
  match w with
  | 0xd10143ff => guard (s = 80); return .go t 0 fun _ _ m z => (m,z)
  | 0xa9047bfd => guard (s = 0); return plain (fun m => save m (s+64))
  | 0x910103fd => return .go t s fun b _ m z => (put m 29 (b+s+64), z)
  | 0xf81e83a8 => return spill 8 24
  | 0xf81f03a0 => return spill 0 16
  | 0xf81f83a1 => return spill 1 8
  | 0xf9400000 => return load 0 0 0
  | 0xf9400008 => return load 8 0 0
  | 0xf1000108 => return .go t s fun _ _ m _ => (m, m.reg 8 == 0)
  | 0x9a9f07e8 => return .go t s fun _ _ m z => (put m 8 (if z then 0 else 1),z)
  | 0xf1000508 => return .go t s fun _ _ m _ =>
      (put m 8 ((m.reg 8 + 2^64 - 1) % 2^64), m.reg 8 == 1)
  | 0x1a9f17e0 => return .go t s fun _ _ m z => (put m 0 (if z then 1 else 0),z)
  | 0x37000140 => return .test t (pc + (w / 32 % 2^14)*4)
  | 0x14000001 | 0x14000016 =>
      return .go (destination pc w) s fun _ _ m z => (m,z)
  | 0xf85f83a1 => return reload 1 8
  | 0xf85e83a8 => return reload 8 24
  | 0xf85f03a9 => return reload 9 16
  | 0xf9400520 => return load 0 9 8
  | 0xf9400922 => return load 2 9 16
  | 0xf9400d23 => return load 3 9 24
  | 0xa9447bfd => guard (s = 0); return plain (fun m => restore m (s+64))
  | 0x910143ff => guard (s = 0); return .go t 80 fun _ _ m z => (m,z)
  | 0xd65f03c0 => return .ret
  | _ =>
    guard (w / 2^26 = 37)
    return .go (destination pc w) s fun _ _ m z => (put m 30 t,z)

def run (b : Nat) (h : Heap) : Nat → Cpu → Bool → Option Cpu
  | 0, m, _ => some m
  | n+1, ⟨m,pc,s⟩, z => do
    match ← decode pc s with
    | .go p k f =>
      let (v,z') := f b h m z
      run b h n ⟨v,p,k⟩ z'
    | .test f t => run b h n ⟨m,if m.reg 0 % 2 = 0 then f else t,s⟩ z
    | .ret => run b h n ⟨m,m.reg 30,s⟩ z

def start (r a : Nat → Nat) : Cpu := ⟨⟨r,a⟩,callerPC,80⟩

def saved (b : Nat) (r a : Nat → Nat) : Data :=
  let x := put (save ⟨r,a⟩ 64) 29 (b+64)
  let k := b+64-b
  store (store (store x (k-24) (r 8)) (k-16) (r 0)) (k-8) (r 1)

def tested (b : Nat) (h : Heap) (r a : Nat → Nat) : Data :=
  let x := put (put (saved b r a) 0 (h (r 0))) 30 (callerPC+32)
  let v := h (h (r 0))
  let y := put (put x 8 v) 8 (if v == 0 then 0 else 1)
  let a := y.reg 8
  put (put y 8 ((a + 2^64 - 1) % 2^64)) 0 (if a == 1 then 1 else 0)

theorem checked (b : Nat) (h : Heap) (r a : Nat → Nat) (z : Bool) :
    run b h 14 (start r a) z = some ⟨tested b h r a,callerPC+32,0⟩ := by
  rfl

private theorem resume (b : Nat) (h : Heap) (r a : Nat → Nat) (z : Bool) (n : Nat) :
    ∃ z', run b h (n+14) (start r a) z =
      run b h n ⟨tested b h r a,callerPC+32,0⟩ z' := by
  exact ⟨(if h (h (r 0)) == 0 then 0 else 1 : Nat) == 1, rfl⟩

private theorem choose (b : Nat) (h : Heap) (x : Data) (z : Bool) (n : Nat) :
    run b h (n+1) ⟨x,callerPC+32,0⟩ z =
      run b h n ⟨x, if x.reg 0 % 2 = 0 then callerPC+36 else callerPC+72,0⟩ z := by
  rw [run]
  rfl

theorem branch (b : Nat) (h : Heap) (r a : Nat → Nat) (z : Bool) :
    (run b h 15 (start r a) z).map Cpu.pc =
      some (if h (h (r 0)) = 0 then callerPC+36 else callerPC+72) := by
  obtain ⟨_,eq⟩ := resume b h r a z 1
  rw [eq, choose]
  by_cases t : h (h (r 0)) = 0 <;> simp [run,tested,put,t]

def supplied (b : Nat) (h : Heap) (x : Data) : Data :=
  let k := b+64-b
  let v := x.slot (k-16)
  let y := put (put (put x 1 (x.slot (k-8))) 8 (x.slot (k-24))) 9 v
  let y := put (put (put y 0 (h (v+8))) 2 (h (v+16))) 3 (h (v+24))
  put y 30 (callerPC+68)

structure Direct (b : Nat) (h : Heap) (r : Nat → Nat) (m : Cpu) : Prop where
  pc : m.pc = entryPC
  stack : m.sp = 0
  executor : m.reg 0 = h (r 0 + 8)
  transaction : m.reg 1 = r 1
  authority : m.reg 2 = h (r 0 + 16)
  item : m.reg 3 = h (r 0 + 24)
  result : m.reg 8 = r 8
  fp : m.reg 29 = b + 64
  link : m.reg 30 = callerPC + 68
  savedFP : m.slot 64 = r 29
  savedLink : m.slot 72 = r 30

theorem direct (b : Nat) (h : Heap) (r a : Nat → Nat) (z : Bool)
    (empty : h (h (r 0)) = 0) :
    ∃ m, run b h 23 (start r a) z = some m ∧ Direct b h r m := by
  obtain ⟨z',eq⟩ := resume b h r a z 9
  have clear : (tested b h r a).reg 0 = 0 := by simp [tested,put,empty]
  rw [eq, choose, clear]
  simp only [Nat.zero_mod, ↓reduceIte]
  refine ⟨⟨supplied b h (tested b h r a),entryPC,0⟩, ?_, ?_⟩
  · rfl
  have atSlot : b+64-b = 64 := Nat.add_sub_cancel_left b 64
  unfold supplied tested saved
  simp only [atSlot]
  constructor <;> rfl

/-- The four remaining instructions skip the attachment arm and restore
the original pair. They may follow any normal result of the adapter. -/
theorem returned {b h r m} (p : Direct b h r m) (out : Nat → Nat) (z : Bool) :
    ∃ done, run b h 4 ⟨⟨out,m.slot⟩,m.reg 30,m.sp⟩ z = some done ∧
      done.pc = r 30 ∧ done.sp = 80 ∧ done.reg 29 = r 29 ∧ done.reg 30 = r 30 ∧
      done.reg 0 = out 0 ∧ done.reg 1 = out 1 ∧ done.slot = m.slot := by
  rw [p.link,p.stack]
  exact ⟨⟨restore ⟨out,m.slot⟩ 64,m.slot 72,80⟩,rfl,p.savedLink,rfl,p.savedFP,
    p.savedLink,rfl,rfl,rfl⟩

#print axioms checked
#print axioms branch
#print axioms direct
#print axioms returned

end Fastpq.Security.DispatchCaller
