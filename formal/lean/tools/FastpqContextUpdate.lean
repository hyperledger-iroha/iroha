import FastpqShaContext

/-! Short 32-byte calls to Graviola 0.4.5 Sha512Context::update on arm64.
The instruction table ends at the panic call. Paths that would call the
compressor or panic are outside this interpreter and stop. The three
reachable paths use only the memcpy import. Context and source pointers
are offsets into separate live regions. Stack offsets are relative to
the bottom of the callee's 192-byte frame. The imported copy assumes a
normal return, permits arbitrary volatile registers, and preserves the
callee-saved registers. -/
namespace Fastpq.Security.ContextUpdate
open NoritoProof (Bytes)
open DecoderRefinement (writeLE)
set_option maxRecDepth 32768
set_option maxHeartbeats 4000000

def entry := 0x100e8e26c

def text : List Nat := [
  0xd10303ff,0xa9085ff8,0xa90957f6,0xa90a4ff4,0xa90b7bfd,0x9102c3fd,
  0xaa0203f4,0xaa0003f3,0xf9406000,0x92401848,0xaa080008,0xb4000748,
  0x91010277,0xb40008c0,0x52801008,0xcb000108,0xeb14011f,0x9a943116,
  0x8b0002c8,0xeb00011f,0x54000883,0xf102051f,0x54000842,0xcb160294,
  0x8b160035,0x8b0002e0,0xaa1603e2,0x940ae291,0xf9406268,0x8b160108,
  0xf9006268,0xf102011f,0x54000241,0xf900627f,0xad4206e0,0xad0207e0,
  0xad4306e0,0xad0307e0,0xad4006e0,0xad0007e0,0xad4106e0,0xad0107e0,
  0x910003e1,0xaa1303e0,0x52801002,0x94002f13,0xf9406668,0xb1000508,
  0xda9f3108,0xf9006668,0x92401a96,0xf279de97,0x54000120,0xaa1303e0,
  0xaa1503e1,0xaa1703e2,0x94002f08,0xf9406668,0xab541d08,0xda9f3108,
  0xf9006668,0x91010260,0x8b1702a1,0xaa1603e2,0x940ae26c,0xf9406268,
  0x8b160108,0xf9006268,0x14000009,0xb4000114,0xaa1303e0,0xaa1403e2,
  0x94002ef8,0xf9406668,0xab541d08,0xda9f3108,0xf9006668,0xa94b7bfd,
  0xa94a4ff4,0xa94957f6,0xa9485ff8,0x910303ff,0xd65f03c0,0xaa0103f5,
  0x92401a96,0xf279de97,0x54fffbe1,0x17ffffe6,0xf0005043,0x911f6063,
  0xaa0803e1,0x52801002,0x940ae0d7]

def copyEntry := 0x101146d1c

theorem calls : entry + 4*27 + 4*0xae291 = copyEntry ∧
    entry + 4*64 + 4*0xae26c = copyEntry ∧
    text.length = 93 ∧ (∀ w ∈ text, w < 2^32) := by decide +kernel

/-- The four fields at offsets 0, 64, 192 and 200. -/
structure Memory where
  iv : Bytes
  buf : Bytes
  used : Nat
  count : UInt64

structure Saved where
  x19 : Nat := 0
  x20 : Nat := 0
  x21 : Nat := 0
  x22 : Nat := 0
  x23 : Nat := 0
  x24 : Nat := 0
  x29 : Nat := 0
  x30 : Nat := 0

/-- Volatile state may differ after each imported call. -/
structure Scratch where
  x1 : Nat := 0
  x2 : Nat := 0
  x8 : Nat := 0
  lo : Bool := false
  eq : Bool := false

structure CPU where
  pc : Nat := 0
  sp : Nat := 192
  x0 : Nat := 0
  v : Scratch
  s : Saved
  mem : Memory
  spill128 : Option (Nat × Nat) := none
  spill144 : Option (Nat × Nat) := none
  spill160 : Option (Nat × Nat) := none
  spill176 : Option (Nat × Nat) := none
  transfers : List (Nat × Nat × Nat) := []

structure Receipt where
  sp : Nat
  saved : Saved
  mem : Memory
  transfers : List (Nat × Nat × Nat)

/-- BL to the memcpy stub. Check the source slice and the destination
inside the 128-byte buffer. The zero-length call can use the one-past
source pointer. The stub returns its original destination in X0. -/
def bl (src : Bytes) (span : Nat) (clobber : Nat → Scratch) (r : CPU)
    (delta : Nat) : Option CPU := do
  guard (entry + 4*r.pc + 4*delta = copyEntry)
  guard (r.sp = 0)
  let off := r.x0-64
  let n := r.v.x2
  let pos := r.v.x1
  guard (64 ≤ r.x0 ∧ off+n ≤ 128 ∧ pos+n ≤ span)
  let out := if n = 0 then r.mem.buf else
    r.mem.buf.take off ++ (src.drop pos).take n ++ r.mem.buf.drop (off+n)
  return {r with
    pc := r.pc+1, v := clobber r.pc, s := {r.s with x30 := entry+4*(r.pc+1)}
    mem := {r.mem with buf := out}, transfers := r.transfers ++ [(r.x0,pos,n)]}

def step (src : Bytes) (span : Nat) (clobber : Nat → Scratch) (r : CPU)
    (op : Nat) : Option CPU :=
  let t := {r with pc := r.pc+1}
  let s := r.s
  let v := r.v
  match op with
  | 0xd10303ff => if r.sp = 192 then some {t with sp := r.sp-192} else none
  | 0xa9085ff8 => if r.sp = 0 then some {t with spill128 := some (s.x24,s.x23)} else none
  | 0xa90957f6 => if r.sp = 0 then some {t with spill144 := some (s.x22,s.x21)} else none
  | 0xa90a4ff4 => if r.sp = 0 then some {t with spill160 := some (s.x20,s.x19)} else none
  | 0xa90b7bfd => if r.sp = 0 then some {t with spill176 := some (s.x29,s.x30)} else none
  | 0x9102c3fd => some {t with s := {s with x29 := r.sp+176}}
  | 0xaa0203f4 => some {t with s := {s with x20 := v.x2}}
  | 0xaa0003f3 => some {t with s := {s with x19 := r.x0}}
  | 0xf9406000 => if r.x0 = 0 then some {t with x0 := r.mem.used} else none
  | 0x92401848 => some {t with v := {v with x8 := v.x2 &&& 127}}
  | 0xaa080008 => some {t with v := {v with x8 := r.x0 ||| v.x8}}
  | 0xb4000748 => some {t with pc := if v.x8 = 0 then r.pc+58 else t.pc}
  | 0x91010277 => some {t with s := {s with x23 := s.x19+64}}
  | 0xb40008c0 => some {t with pc := if r.x0 = 0 then r.pc+70 else t.pc}
  | 0x52801008 => some {t with v := {v with x8 := 128}}
  | 0xcb000108 => some {t with v := {v with x8 := (v.x8+2^64-r.x0)%2^64}}
  | 0xeb14011f => some {t with v := {v with lo := decide (v.x8 < s.x20)}}
  | 0x9a943116 => some {t with s := {s with x22 := if v.lo then v.x8 else s.x20}}
  | 0x8b0002c8 => some {t with v := {v with x8 := (s.x22+r.x0)%2^64}}
  | 0xeb00011f => some {t with v := {v with lo := decide (v.x8 < r.x0)}}
  | 0x54000883 => some {t with pc := if v.lo then r.pc+68 else t.pc}
  | 0xf102051f => some {t with v := {v with lo := decide (v.x8 < 129)}}
  | 0x54000842 => some {t with pc := if v.lo then t.pc else r.pc+66}
  | 0xcb160294 => some {t with s := {s with x20 := (s.x20+2^64-s.x22)%2^64}}
  | 0x8b160035 => some {t with s := {s with x21 := v.x1+s.x22}}
  | 0x8b0002e0 => some {t with x0 := s.x23+r.x0}
  | 0xaa1603e2 => some {t with v := {v with x2 := s.x22}}
  | 0x940ae291 => bl src span clobber r 0xae291
  | 0xf9406268 => if s.x19 = 0 then some {t with v := {v with x8 := r.mem.used}} else none
  | 0x8b160108 => some {t with v := {v with x8 := (v.x8+s.x22)%2^64}}
  | 0xf9006268 => if s.x19 = 0 then some {t with mem := {r.mem with used := v.x8}} else none
  | 0xf102011f => some {t with v := {v with eq := decide (v.x8 = 128)}}
  | 0x54000241 => some {t with pc := if v.eq then t.pc else r.pc+18}
  | 0x92401a96 => some {t with s := {s with x22 := s.x20 &&& 127}}
  | 0xf279de97 =>
    let n := s.x20 &&& 0x7fffffffffffff80
    some {t with s := {s with x23 := n}, v := {v with eq := decide (n=0)}}
  | 0x54000120 => some {t with pc := if v.eq then r.pc+9 else t.pc}
  | 0x91010260 => some {t with x0 := s.x19+64}
  | 0x8b1702a1 => some {t with v := {v with x1 := s.x21+s.x23}}
  | 0x940ae26c => bl src span clobber r 0xae26c
  | 0x14000009 => some {t with pc := r.pc+9}
  | 0xa94b7bfd => do
    guard (r.sp=0)
    let p ← r.spill176
    return {t with s := {s with x29 := p.1, x30 := p.2}}
  | 0xa94a4ff4 => do
    guard (r.sp=0)
    let p ← r.spill160
    return {t with s := {s with x20 := p.1, x19 := p.2}}
  | 0xa94957f6 => do
    guard (r.sp=0)
    let p ← r.spill144
    return {t with s := {s with x22 := p.1, x21 := p.2}}
  | 0xa9485ff8 => do
    guard (r.sp=0)
    let p ← r.spill128
    return {t with s := {s with x24 := p.1, x23 := p.2}}
  | 0x910303ff => some {t with sp := r.sp+192}
  | 0xaa0103f5 => some {t with s := {s with x21 := v.x1}}
  | 0x54fffbe1 => some {t with pc := if v.eq then t.pc else r.pc-33}
  | 0x17ffffe6 => some {t with pc := r.pc-26}
  | _ => none

def run (code : List Nat) (src : Bytes) (span : Nat) (clobber : Nat → Scratch)
    (r : CPU) : Nat → Option Receipt
  | 0 => none
  | n+1 => do
    let op ← code[r.pc]?
    if op = 0xd65f03c0 then
      return ⟨r.sp,r.s,r.mem,r.transfers⟩
    run code src span clobber (← step src span clobber r op) n

def start (mem : Memory) (s : Saved) (span : Nat) : CPU :=
  {s, mem, v := {x2 := span}}

def trace (used : Nat) : List (Nat × Nat × Nat) :=
  if used = 0 then [(64,0,32)] else [(64+used,0,32),(64,32,0)]

def applied (m : Memory) (src : Bytes) : Memory :=
  {m with buf := m.buf.take m.used ++ src.take 32 ++ m.buf.drop (m.used+32), used := m.used+32}

private theorem tick (op : Nat) (src : Bytes) (lost : Nat → Scratch) (r : CPU) (n : Nat)
    (atPC : text[r.pc]? = some op) (next : op ≠ 0xd65f03c0) :
    run text src 32 lost r (n+1) =
      (step src 32 lost r op).bind (fun u => run text src 32 lost u n) := by
  rw [run,atPC]
  simp only [Option.bind_eq_bind,Option.bind_some,next,↓reduceIte] <;> rfl

-- Infer each word from text at the current PC before reducing its effects.
local macro "march " : tactic => `(tactic| (
  rw [tick _ _ _ _ _ (by rfl) (by decide)]
  simp +decide only [step,start,bl,Option.bind_some,Option.bind_eq_bind,guard,pure,Pure.pure,↓reduceIte,
    Nat.reduceAdd,Nat.reduceSub,Nat.reducePow,Nat.reduceMod,Nat.reduceAnd,Nat.reduceOr,Nat.reduceMul]))

/-- For nonzero cursors the replay includes both guards at 0x100e8e2bc and 0x100e8e2c4.
The first call reaches RET in 33 instructions and the others in 50.
All saved registers, the stack pointer and the full IV and block count
survive every choice of scratch register contents after each BL. -/
theorem replay (iv buf : Bytes) (used : Nat) (count : UInt64) (src : Bytes)
    (s : Saved) (lost : Nat → Scratch) (pos : used = 0 ∨ used = 32 ∨ used = 64) :
    run text src 32 lost (start ⟨iv,buf,used,count⟩ s 32) 50 =
      some ⟨192,s,applied ⟨iv,buf,used,count⟩ src,trace used⟩ := by
  rcases pos with rfl | rfl | rfl
  · iterate 32 march
    rfl
  · iterate 49 march
    rfl
  · iterate 49 march
    rfl

/-- Give the callee the complete layout of the live context and the
actual length of the disjoint source slice. Its scratch frame and
source do not alias the context. -/
def invoke (code : List Nat) (m : Memory) (src : Bytes) (s : Saved)
    (lost : Nat → Scratch) : Option Receipt :=
  if m.iv.length = 64 ∧ m.buf.length = 128 ∧ m.used < 128 ∧ src.length = 32 then
    run code src src.length lost (start m s src.length) 50
  else none

theorem invoke_eq (iv buf : Bytes) (used : Nat) (count : UInt64) (src : Bytes)
    (s : Saved) (lost : Nat → Scratch) (ivSize : iv.length = 64) (size : buf.length = 128)
    (pos : used = 0 ∨ used = 32 ∨ used = 64) (width : src.length = 32) :
    invoke text ⟨iv,buf,used,count⟩ src s lost =
      some ⟨192,s,⟨iv,buf.take used ++ src ++ buf.drop (used+32),used+32,count⟩,trace used⟩ := by
  have seen : src.take 32 = src := List.take_of_length_le (by omega)
  have bound : used < 128 := by omega
  simp only [invoke,ivSize,size,bound,width,and_self,↓reduceIte,
    replay iv buf used count src s lost pos,applied,seen]

/-- Project only the two varying fields. The replay above quantifies
over the IV, count, incoming saved registers and all import clobbers. -/
def execute (code : List Nat) (buf : Bytes) (used : Nat) (src : Bytes) : Option (Bytes × Nat) :=
  (invoke code ⟨List.replicate 64 0,buf,used,0⟩ src {} (fun _ => {})).map
    (fun r => (r.mem.buf,r.mem.used))

theorem execute_eq (buf : Bytes) (used : Nat) (src : Bytes)
    (size : buf.length = 128) (pos : used = 0 ∨ used = 32 ∨ used = 64)
    (width : src.length = 32) :
    execute text buf used src = some (buf.take used ++ src ++ buf.drop (used+32),used+32) := by
  unfold execute
  rw [invoke_eq _ _ _ _ _ _ _ (by simp) size pos width]
  rfl

def Memory.bytes (m : Memory) : Bytes :=
  m.iv ++ m.buf ++ writeLE 8 m.used ++ writeLE 8 m.count.toNat

/-- The two changed byte ranges begin at 64 + used and 192. Both the
incoming and outgoing layouts contain precisely the same bytes before,
between and after those two writes, including any caller-owned data. -/
theorem frame (left right iv buf : Bytes) (used : Nat) (count : UInt64) (src : Bytes)
    (s : Saved) (lost : Nat → Scratch) (ivSize : iv.length = 64) (size : buf.length = 128)
    (pos : used = 0 ∨ used = 32 ∨ used = 64) (width : src.length = 32) :
    let m : Memory := ⟨iv,buf,used,count⟩
    let a := left ++ iv ++ buf.take used
    let old := (buf.drop used).take 32
    let b := buf.drop (used+32)
    let c := writeLE 8 count.toNat ++ right
    a.length = left.length + 64 + used ∧ old.length = 32 ∧
    (a ++ src ++ b).length = left.length + 192 ∧
    ((a ++ src ++ b) ++ writeLE 8 (used+32)).length = left.length + 200 ∧
    left ++ m.bytes ++ right = a ++ old ++ b ++ writeLE 8 used ++ c ∧
    (invoke text m src s lost).map (fun r => left ++ r.mem.bytes ++ right) =
      some (a ++ src ++ b ++ writeLE 8 (used+32) ++ c) := by
  dsimp only
  rw [invoke_eq iv buf used count src s lost ivSize size pos width]
  have split : buf.take used ++ (buf.drop used).take 32 ++ buf.drop (used+32) = buf := by
    rw [List.append_assoc,← List.drop_drop,List.take_append_drop,List.take_append_drop]
  refine ⟨?_,?_,?_,?_,?_,?_⟩
  · simp only [List.length_append,List.length_take,ivSize,size]; omega
  · simp only [List.length_take,List.length_drop,size]; omega
  · simp only [List.length_append,List.length_take,List.length_drop,ivSize,size,width]; omega
  · simp only [List.length_append,List.length_take,List.length_drop,ivSize,size,width,
      CompactFields.width]; omega
  · rw [List.append_assoc (left ++ iv) (buf.take used),
      List.append_assoc (left ++ iv) (_ ++ _),split]
    simp only [Memory.bytes,List.append_assoc]
  · simp only [Memory.bytes,Option.map_some,List.append_assoc]

/-- Correspondence with the Rust-level blockwise update for all live
buffers, including those with an arbitrary unused tail. -/
theorem refines (buf : Bytes) (used : Nat) (src : Bytes) (count : UInt64) (calls : List Bytes)
    (size : buf.length = 128) (pos : used = 0 ∨ used = 32 ∨ used = 64)
    (width : src.length = 32) :
    (execute text buf used src).map (fun p => ShaContext.Context.mk ⟨p.1,p.2⟩ count calls) =
      some (ShaContext.update ⟨⟨buf,used⟩,count,calls⟩ src) := by
  rw [execute_eq buf used src size pos width]
  have allBytes : src.take 32 = src := List.take_of_length_le (by omega)
  have noRest : src.drop 32 = [] := List.drop_eq_nil_of_le (by omega)
  rcases pos with rfl | rfl | rfl <;>
    simp +decide only [Option.map_some,ShaContext.update,ShaContext.leading,ShaContext.take,
      ShaContext.remainder,ShaContext.blocks,ShaContext.trailing,width,↓reduceIte,
      Nat.reduceAdd,Nat.reduceSub,Nat.reduceAnd,Nat.reduceMod,Nat.min_def,List.take_zero,
      List.drop_zero,List.nil_append,List.length_nil,List.isEmpty_nil,
      allBytes,noRest] <;> rfl

end Fastpq.Security.ContextUpdate
