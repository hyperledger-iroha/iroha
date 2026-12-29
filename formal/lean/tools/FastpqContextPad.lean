import FastpqShaContext

/-! Graviola Blockwise<128>::md_pad_with_length in the arm64 verifier.
The input, trailer and return storage are distinct regions of the caller's
frame. Addresses are relative to the base of the callee's 464-byte frame.
The decoder covers the single-block branch. It stops on missing instructions,
unmodeled paths, invalid regions and uninitialized output slots. -/
namespace Fastpq.Security.ContextPad
open NoritoProof (Bytes)
set_option maxRecDepth 16384
set_option maxHeartbeats 2200000

def entry := 0x100e99cf4

def text : List Nat := [
  0xd10743ff,0xa9186ffc,0xa9195ff8,0xa91a57f6,0xa91b4ff4,0xa91c7bfd,
  0x910703fd,0xaa0203f5,0xaa0103f6,0xaa0003f4,0xaa0803f3,0xf9404000,
  0x52801008,0xcb000108,0xeb020117,0x54000389,0xf102041f,0x54001022,
  0x8b000298,0x52801008,0xaa1803e0,0x38001408,0xd10006e1,0x940ab36c,
  0x8b170300,0xaa1603e1,0xaa1503e2,0x940ab3ef,0xad420680,0x3c841260,
  0x3c851261,0xad430680,0x3c861260,0x3c871261,0xad400680,0x3c801260,
  0x3c811261,0xad410680,0x3c821260,0xf900429f,0x3c831261,0x3900027f,
  0x1400005a,0xb4000c80,0xf102001f,0x1a9f07f7,0x9a800401,0xeb00003f,
  0x54000b63,0xf102043f,0x54000b22,0x8b000280,0x52801001,0xaa1703e2,
  0x940ab3da,0xf9404288,0xab170100,0xf9004280,0x54000aa0,0x52801008,
  0xcb000109,0xf102013f,0x9a883137,0x8b0002e1,0xeb00003f,0x54000943,
  0xf102043f,0x54000902,0x8b000280,0xaa1703e1,0x940ab33d,0xf9404288,
  0x8b170108,0xf9004288,0xf102011f,0x54000881,0xf900429f,0x6f00e400,
  0xad0303e0,0xad0203e0,0xad0103e0,0xad0003e0,0xf10206bf,0x540008a2,
  0x910003e8,0xcb150108,0x91020100,0xaa1603e1,0xaa1503e2,0x940ab3b1,
  0xad4207e0,0xad0a07e0,0xad4307e0,0xad0b07e0,0xad4007e0,0xad0807e0,
  0xad4107e0,0xad0907e0,0xad400680,0xad410e82,0xad050fe2,0xad0407e0,
  0xad420680,0xad430e82,0xad070fe2,0xad0607e0,0xad4407e0,0xad450fe2,
  0x3c831263,0x3c821262,0x3c811261,0x3c801260,0xad4607e0,0xad470fe2,
  0x3c871263,0x3c861262,0x3c851261,0x3c841260,0xad4807e0,0xad490fe2,
  0x3c8b1263,0x3c8a1262,0x3c891261,0x3c881260,0xad4a07e0,0xad4b0fe2,
  0x3c8f1263,0x3c8e1262,0x3c8d1261,0x3c8c1260,0x52800028,0x39000268,
  0xa95c7bfd,0xa95b4ff4,0xa95a57f6,0xa9595ff8,0xa9586ffc,0x910743ff,
  0xd65f03c0]

def caller := 0x1d0
def trailer := caller + 0x20
def buffer := caller + 0x170
def result := caller + 0x200

theorem layout :
    caller % 16 = 0 ∧ 0x180+5*16 = caller ∧
    caller ≤ trailer ∧ trailer+16 ≤ buffer ∧ buffer+128+8 ≤ result ∧
    result+129 ≤ caller+784 ∧ entry+4*text.length = 0x100e99f20 := by decide

/-- Positive immediates of the two BL instructions and all three branches. -/
theorem targets :
    0x940ab36c % 2^26 = 0xab36c ∧ entry+4*(23+0xab36c) = 0x101146b00 ∧
    0x940ab3ef % 2^26 = 0xab3ef ∧ entry+4*(27+0xab3ef) = 0x101146d1c ∧
    (0x54000389/32) % 2^19 = 28 ∧ entry+4*(15+28) = 0x100e99da0 ∧
    (0x54001022/32) % 2^19 = 129 ∧ entry+4*(17+129) = 0x100e99f3c ∧
    0x1400005a % 2^26 = 90 ∧ entry+4*(42+90) = 0x100e99f04 := by decide

/-- Only pairs touched by this procedure. X30 holds the return PC. -/
structure Saved where
  x19 : Nat := 0
  x20 : Nat := 0
  x21 : Nat := 0
  x22 : Nat := 0
  x23 : Nat := 0
  x24 : Nat := 0
  x27 : Nat := 0
  x28 : Nat := 0
  x29 : Nat := 0
  x30 : Nat := 0

/-- Volatile registers of the decoded routine. The stubs can independently
clobber them at each call site. X0 receives the destination from memcpy. -/
structure Scratch where
  x0 : Nat := 0
  x1 : Nat := 0
  x2 : Nat := 0
  x8 : Nat := 0
  c : Bool := false
  z : Bool := false
  q0 : Bytes := []
  q1 : Bytes := []

structure CPU where
  clobber : Nat → Scratch
  pc : Nat := 0
  sp : Nat := caller
  saved : Saved
  stack : Nat → Option (Nat × Nat) := fun _ => none
  x0 : Nat := buffer
  x1 : Nat := trailer
  x2 : Nat
  x8 : Nat := result
  c : Bool := false
  z : Bool := false
  q0 : Bytes := []
  q1 : Bytes := []
  buf : Bytes
  used : Nat
  slots : Nat → Option Bytes := fun _ => none
  tag : Option UInt8 := none
  returned : Option Nat := none

/-- Disjoint 16-byte stack slots, indexed by their byte addresses. -/
def stp (r : CPU) (k x y : Nat) : Option CPU := do
  let a := r.sp + k
  guard (r.sp = 0 ∧ k % 16 = 0 ∧ k + 16 ≤ caller)
  return {r with stack := fun p => if p = a then some (x,y) else r.stack p}

def ldp (r : CPU) (k : Nat) (f : Saved → Nat → Nat → Saved) : Option CPU := do
  let (x,y) ← r.stack (r.sp+k)
  return {r with saved := f r.saved x y}

def sub (x y : Nat) := if y ≤ x then x-y else x+2^64-y

theorem wrapping_sub (x y : Nat) (hx : x < 2^64) (hy : y < 2^64) :
    sub x y = (x + 2^64 - y) % 2^64 := by
  unfold sub
  split <;> omega

def put (buf : Bytes) (i n : Nat) (src : Bytes) :=
  buf.take i ++ src ++ buf.drop (i+n)

/-- Store only in the 128-byte payload. STRB uses the old X0 for the
write and advances it one byte before the following call to bzero. -/
def write (r : CPU) (n : Nat) (src : Bytes) : Option CPU := do
  guard (buffer ≤ r.x0 ∧ r.x0 + n ≤ buffer + 128)
  return {r with buf := put r.buf (r.x0-buffer) n src}

/-- The two forward BLs land on libc stubs. Model their byte effects on
the valid, disjoint regions. The frame must remain aligned at each call. -/
def call (r : CPU) (pc delta : Nat) (suffix : Bytes) (len : Nat) : Option CPU := do
  guard (r.sp = 0)
  let site := (pc,delta)
  let t := {r with saved := {r.saved with x30 := entry + 4 * (pc+1)}}
  let m ←
    if site = (23,0xab36c) then
      write t r.x1 (List.replicate r.x1 0)
    else if site = (27,0xab3ef) then do
      guard (r.x1 = trailer ∧ r.x2 ≤ len ∧ r.x1 + r.x2 ≤ r.x0)
      write t r.x2 (suffix.take r.x2)
    else none
  let v := r.clobber pc
  return {m with
    x0 := if pc = 27 then r.x0 else v.x0
    x1 := v.x1, x2 := v.x2, x8 := v.x8, c := v.c, z := v.z, q0 := v.q0, q1 := v.q1}

def lane (buf : Bytes) (k : Nat) := (buf.drop k).take 16

def loadQ (r : CPU) (k : Nat) : Option CPU := do
  guard (r.saved.x20 = buffer ∧ k + 32 ≤ 128)
  return {r with q0 := lane r.buf k, q1 := lane r.buf (k+16)}

/-- Each unaligned STUR uses one complete 16-byte slot after the tag. -/
def storeQ (r : CPU) (k : Nat) (q : Bytes) : Option CPU := do
  guard (r.saved.x19 = result ∧ k % 16 = 1 ∧ k + 16 ≤ 129)
  return {r with slots := fun a => if a = k then some q else r.slots a}

def step (suffix : Bytes) (len : Nat) (r : CPU) (w : Nat) : Option CPU :=
  let t := {r with pc := r.pc+1}
  let s := r.saved
  match w with
  | 0xd10743ff => some {t with sp := sub r.sp 0x1d0}
  | 0xa9186ffc => stp t 0x180 s.x28 s.x27
  | 0xa9195ff8 => stp t 0x190 s.x24 s.x23
  | 0xa91a57f6 => stp t 0x1a0 s.x22 s.x21
  | 0xa91b4ff4 => stp t 0x1b0 s.x20 s.x19
  | 0xa91c7bfd => stp t 0x1c0 s.x29 s.x30
  | 0x910703fd => some {t with saved := {s with x29 := r.sp+0x1c0}}
  | 0xaa0203f5 => some {t with saved := {s with x21 := r.x2}}
  | 0xaa0103f6 => some {t with saved := {s with x22 := r.x1}}
  | 0xaa0003f4 => some {t with saved := {s with x20 := r.x0}}
  | 0xaa0803f3 => some {t with saved := {s with x19 := r.x8}}
  | 0xf9404000 => if r.x0 = buffer then some {t with x0 := r.used} else none
  | 0x52801008 => some {t with x8 := 128}
  | 0xcb000108 => some {t with x8 := sub r.x8 r.x0}
  | 0xeb020117 =>
    let flags := {t with c := decide (r.x2 ≤ r.x8), z := decide (r.x8 = r.x2)}
    some {flags with saved := {s with x23 := sub r.x8 r.x2}}
  | 0x54000389 => some {t with pc := if !r.c || r.z then r.pc+28 else t.pc}
  | 0xf102041f => some {t with c := decide (129 ≤ r.x0), z := decide (r.x0 = 129)}
  | 0x54001022 => some {t with pc := if r.c then r.pc+129 else t.pc}
  | 0x8b000298 => some {t with saved := {s with x24 := s.x20+r.x0}}
  | 0xaa1803e0 => some {t with x0 := s.x24}
  | 0x38001408 => do
    let u ← write t 1 [UInt8.ofNat r.x8]
    return {u with x0 := r.x0+1}
  | 0xd10006e1 => some {t with x1 := sub s.x23 1}
  | 0x940ab36c => call t r.pc 0xab36c suffix len
  | 0x940ab3ef => call t r.pc 0xab3ef suffix len
  | 0x8b170300 => some {t with x0 := s.x24+s.x23}
  | 0xaa1603e1 => some {t with x1 := s.x22}
  | 0xaa1503e2 => some {t with x2 := s.x21}
  | 0xad420680 => loadQ t 64
  | 0x3c841260 => storeQ t 65 r.q0
  | 0x3c851261 => storeQ t 81 r.q1
  | 0xad430680 => loadQ t 96
  | 0x3c861260 => storeQ t 97 r.q0
  | 0x3c871261 => storeQ t 113 r.q1
  | 0xad400680 => loadQ t 0
  | 0x3c801260 => storeQ t 1 r.q0
  | 0x3c811261 => storeQ t 17 r.q1
  | 0xad410680 => loadQ t 32
  | 0x3c821260 => storeQ t 33 r.q0
  | 0xf900429f => if s.x20 = buffer then some {t with used := 0} else none
  | 0x3c831261 => storeQ t 49 r.q1
  | 0x3900027f => if s.x19 = result then some {t with tag := some 0} else none
  | 0x1400005a => some {t with pc := r.pc+90}
  | 0xa95c7bfd => ldp t 0x1c0 fun a x y => {a with x29 := x, x30 := y}
  | 0xa95b4ff4 => ldp t 0x1b0 fun a x y => {a with x20 := x, x19 := y}
  | 0xa95a57f6 => ldp t 0x1a0 fun a x y => {a with x22 := x, x21 := y}
  | 0xa9595ff8 => ldp t 0x190 fun a x y => {a with x24 := x, x23 := y}
  | 0xa9586ffc => ldp t 0x180 fun a x y => {a with x28 := x, x27 := y}
  | 0x910743ff => some {t with sp := r.sp + 0x1d0}
  | 0xd65f03c0 => some {t with returned := some s.x30}
  | _ => none

def run (code : List Nat) (suffix : Bytes) (len : Nat) (r : CPU) : Nat → Option CPU
  | 0 => some r
  | fuel+1 => do
    guard r.returned.isNone
    let w ← code[r.pc]?
    let t ← step suffix len r w
    run code suffix len t fuel

def output (r : CPU) : Option Bytes := do
  let tag ← r.tag
  let blocks ← [1,17,33,49,65,81,97,113].mapM r.slots
  return tag :: blocks.flatten

structure Effect where
  buf : Bytes
  used : Nat
  out : Bytes
  saved : Saved
  sp : Nat
  ret : Nat

def invoke (code : List Nat) (buf : Bytes) (used : Nat) (suffix : Bytes)
    (len : Nat) (saved : Saved) (clobber : Nat → Scratch) : Option Effect := do
  let r ← run code suffix len {buf, used, x2 := len, saved, clobber} 50
  let ret ← r.returned
  let out ← output r
  return ⟨r.buf,r.used,out,r.saved,r.sp,ret⟩

def machineWith (code : List Nat) (buf : Bytes) (used : Nat) (suffix : Bytes)
    (saved : Saved) (clobber : Nat → Scratch) : Option Effect := do
  guard (buf.length = 128 ∧ used < 2^64 ∧ suffix.length ≤ 128)
  invoke code buf used suffix suffix.length saved clobber

def machine (code : List Nat) (buf : Bytes) (used : Nat) (suffix : Bytes)
    (saved : Saved) := machineWith code buf used suffix saved (fun _ => {})

def execute (code : List Nat) (buf : Bytes) (used : Nat) (suffix : Bytes) : Option Bytes :=
  (machine code buf used suffix {}).map Effect.out

def writes (buf suffix : Bytes) :=
  put (put (put buf 96 1 [128]) 97 15 (List.replicate 15 0)) 112 16 (suffix.take 16)

def collect (b : Bytes) :=
  [lane b 0,lane b 16,lane b 32,lane b 48,lane b 64,lane b 80,lane b 96,lane b 112].flatten

/-- The first 43 instructions take both checks by fallthrough, skip the
two-block case and run the seven instructions of the epilogue. -/
theorem route (buf suffix : Bytes) (saved : Saved) (clobber : Nat → Scratch) :
    invoke text buf 96 suffix 16 saved clobber =
      some ⟨writes buf suffix,0,0 :: collect (writes buf suffix),saved,caller,saved.x30⟩ := by
  rfl

theorem padded (buf suffix : Bytes) (size : buf.length = 128) (tail : suffix.length = 16) :
    writes buf suffix = buf.take 96 ++ [128] ++ List.replicate 15 0 ++ suffix := by
  have front : (buf.take 96 ++ [128]).length = 97 := by simp [size]
  let z := List.replicate 15 (0 : UInt8)
  have mid : (buf.take 96 ++ [128] ++ z).length = 112 := by
    rw [List.length_append,front,List.length_replicate]
  have fine : (put (put buf 96 1 [128]) 97 15 z).length = 128 := by
    simp only [put,List.length_append,List.length_take,List.length_drop,size,List.length_cons,
      List.length_nil,z,List.length_replicate]
    rfl
  unfold writes
  rw [put,List.drop_eq_nil_of_le (Nat.le_of_eq fine),List.append_nil,List.take_of_length_le
    (Nat.le_of_eq tail),put,put,List.take_left' front,List.take_left' mid]

theorem copied (b : Bytes) (size : b.length = 128) : collect b = b := by
  have join (i : Nat) : lane b i ++ b.drop (i+16) = b.drop i := by
    rw [lane,← List.drop_drop,List.take_append_drop]
  have last : lane b 112 = b.drop 112 :=
    List.take_of_length_le (by rw [List.length_drop,size]; decide)
  simp only [collect,List.flatten_cons,List.flatten_nil,List.append_nil,last]
  rw [join 96,join 80,join 64,join 48,join 32,join 16,join 0,List.drop_zero]

theorem exact_state_with (buf suffix : Bytes) (saved : Saved) (clobber : Nat → Scratch)
    (size : buf.length = 128) (tail : suffix.length = 16) :
    let out := buf.take 96 ++ [128] ++ List.replicate 15 0 ++ suffix
    machineWith text buf 96 suffix saved clobber = some ⟨out,0,0 :: out,saved,caller,saved.x30⟩ := by
  have n : (writes buf suffix).length = 128 := by
    rw [padded buf suffix size tail]
    simp [size,tail]
  have start (code : List Nat) : machineWith code buf 96 suffix saved clobber =
      invoke code buf 96 suffix 16 saved clobber := by
    unfold machineWith
    rw [size,tail]
    rfl
  refine (start text).trans ((route buf suffix saved clobber).trans ?_)
  rw [copied _ n,padded _ _ size tail]

theorem exact_state (buf suffix : Bytes) (saved : Saved) (size : buf.length = 128)
    (tail : suffix.length = 16) :
    let out := buf.take 96 ++ [128] ++ List.replicate 15 0 ++ suffix
    machine text buf 96 suffix saved = some ⟨out,0,0 :: out,saved,caller,saved.x30⟩ := by
  exact exact_state_with buf suffix saved (fun _ => {}) size tail

theorem exact_pad (buf suffix : Bytes) (size : buf.length = 128) (tail : suffix.length = 16) :
    execute text buf 96 suffix = some (0 :: (buf.take 96 ++ [128] ++ List.replicate 15 0 ++ suffix)) := by
  rw [execute,exact_state buf suffix {} size tail]
  rfl

theorem single (raw : Bytes) (size : raw.length = 96) :
    execute text (ShaContext.pending raw).block.buffer 96
      (DecoderRefinement.writeLE 16 (ShaContext.bits (ShaContext.pending raw))).reverse =
      some (0 :: SignatureInput.Sha.pad raw) := by
  obtain ⟨n,_,h⟩ := ShaContext.capacity raw (by omega)
  rw [size] at h
  have bits : ShaContext.bits (ShaContext.pending raw) = 768 := by
    simp only [ShaContext.bits,ShaContext.pending,size]; rfl
  rw [bits,exact_pad _ _ n (by rw [List.length_reverse,CompactFields.width]),h]
  simp only [SignatureInput.Sha.pad,List.append_assoc]
  rfl

/-- The bytes seen by the caller coincide with the projection of
FinalBlocks used by the Rust context, including the discriminant. -/
theorem correspondence (raw : Bytes) (size : raw.length = 96) :
    let b := (ShaContext.pending raw).block
    let suffix := (DecoderRefinement.writeLE 16 (ShaContext.bits (ShaContext.pending raw))).reverse
    execute text b.buffer b.used suffix =
      (ShaContext.mdPad b suffix).map (fun pair => 0 :: pair.2) := by
  dsimp only
  have used : (ShaContext.pending raw).block.used = 96 := size
  rw [used,single _ size,ShaContext.single _ size]
  rfl

end Fastpq.Security.ContextPad
