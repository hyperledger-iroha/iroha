import Fastpq.Security.BodyLink

/-! Symbolic argument flow on the successful arm64 path into verify_bound.
The relation, slice, limit fields, successful decoded words and binding
are arbitrary values. The caller supplies a disjoint live stack. Calls
preserve that stack outside their output and clobber volatile registers.
Success is the external result used to choose each Try continuation.
The proof accessor returns its input pointer. -/

-- Rust: crates/fastpq_prover/src/backend/deep_engine.rs::fn verify_committed(
-- Rust: crates/fastpq_prover/src/backend/deep_engine.rs::fn verify_decoded(
-- Rust: crates/fastpq_prover/src/backend/deep_engine.rs::fn verify_bound(
-- Rust: crates/fastpq_prover/src/backend/deep_proof.rs::pub(super) fn proof(&self)
-- Rust: crates/fastpq_prover/src/backend/air/q77.rs::pub struct VerifierLimits {

namespace Fastpq.Security.BodyArguments
open Native.Abi (Relation)
open BodyDecoder
set_option maxRecDepth 16384
set_option maxHeartbeats 15000000

/-- Opaque words remain distinguishable from addresses and immediates. -/
inductive Cell (α : Type) where
  | val (x : α)
  | sp (offset : Nat)
  | num (n : Nat)
  | limits
  | dead

structure Inputs (α : Type) where
  relation : α
  bytes : α
  length : α
  returned : α
  limits : Nat → α
  decoded : Nat → α
  binding : α

structure State (α : Type) where
  reg : Nat → Cell α
  mem : Nat → Cell α

open Cell
variable {α : Type}

def entrySP := 0x8000
def wrapperSP := entrySP - 0x190
def closureSP := wrapperSP - 0x14b0
def decodedSP := closureSP - 0x290
def boundSP := decodedSP - 0x2960
def resultSlot := wrapperSP + 0x30
def proofSlot := closureSP + 0x228
def bindingSlot := decodedSP + 0x50

def initial (x : Inputs α) : State α :=
  ⟨fun i => match i with
   | 0 => val x.relation
   | 1 => val x.bytes
   | 2 => val x.length
   | 3 => limits
   | 8 => val x.returned
   | 31 => sp entrySP
   | _ => dead, fun _ => dead⟩

def put (s : State α) (i : Nat) (v : Cell α) : State α :=
  {s with reg := fun j => if j = i then v else s.reg j}

def clobber (s : State α) : State α :=
  {s with reg := fun j => if j ≤ 18 ∨ j = 30 then dead else s.reg j}

def read (x : Inputs α) (s : State α) (base : Cell α) (delta : Nat) : Cell α :=
  match base with
  | .sp a => s.mem (a + delta)
  | .limits => val (x.limits (delta / 8))
  | _ => dead

def write (s : State α) (a : Nat) (v : Cell α) : State α :=
  {s with mem := fun i => if i = a then v else s.mem i}

/-- Memory cells use byte addresses. A complete aligned word occupies
eight bytes, including any padding carried through a copy. -/
def block (s : State α) (dst n : Nat) (value : Nat → Cell α) : State α :=
  {s with mem := fun i =>
    if dst ≤ i ∧ i < dst+n then value (i-dst) else s.mem i}

theorem block_word (s : State α) (dst n : Nat) (value : Nat → Cell α)
    (j : Nat) (inside : 8*j < n) :
    (block s dst n value).mem (dst+8*j) = value (8*j) := by
  simp [block,inside]

/-- Decode the actual straight-line integer and memory operations.
The frame save with pre-indexing and the zero-register page probes are
handled before normal LDR, STR and nonnegative-offset STP. -/
def step (x : Inputs α) (s : State α) (w : Nat) : Option (State α) := do
  let d := w%32
  let b := s.reg (w/32%32)
  let imm := w/1024%4096
  if w = 0xa9be6ffc then
    let .sp a := s.reg 31 | none
    guard (32 ≤ a)
    let u := write (write s (a-32) (s.reg 28)) (a-24) (s.reg 27)
    return put u 31 (sp (a-32))
  if w = 0xf94003ff then return s
  if w/2^21 = 0xa9000000/2^21 then
    let .sp a := b | none
    let delta := 8*(w/2^15%128)
    guard (delta < 512)
    let t := write s (a+delta) (s.reg d)
    return write t (a+delta+8) (s.reg (w/1024%32))
  if w/2^23 = 0x91000000/2^23 ∨ w/2^23 = 0xd1000000/2^23 then
    let .sp a := b | none
    let delta := imm * (if w/2^22%2 = 0 then 1 else 4096)
    let plus := w/2^24 = 0x91
    guard (plus ∨ delta ≤ a)
    return put s d (sp (if plus then a+delta else a-delta))
  if w/2^22 = 0xf9400000/2^22 then
    guard (d ≠ 31)
    return put s d (read x s b (8*imm))
  if w/2^22 = 0xf9000000/2^22 then
    let .sp a := b | none
    return write s (a + 8*imm) (s.reg d)
  if w/2^21 = 0xaa000000/2^21 ∧ w%65536/32 = 31 then
    return put s d (s.reg (w/65536%32))
  if w/2^21 = 0x52800000/2^21 then
    return put s d (num (w/32%65536))
  none

def copy (x : Inputs α) (s : State α) (dst src : Cell α) (n : Nat) : Option (State α) := do
  let .sp a := dst | none
  guard (n % 8 = 0 ∧ a % 8 = 0 ∧ a+n ≤ entrySP)
  match src with
  | .sp b => guard (b % 8 = 0 ∧ b+n ≤ entrySP ∧ (a+n ≤ b ∨ b+n ≤ a))
  | .limits => guard (n ≤ 112)
  | _ => none
  return block (clobber s) a n (read x s src)

/-- The input buffer to each external success contract comes from its
argument registers. Only the opaque payload is supplied by the caller. -/
def callStep (x : Inputs α) (s : State α) (dest : Nat) (role : Role) : Option (State α) := do
  match role with
  | .silent =>
    if dest = 3924864 then
      let .num n := s.reg 2 | none
      copy x s (s.reg 0) (s.reg 1) n
    else if dest = 2147068 then
      return put (clobber s) 0 (s.reg 0)
    else if dest = 99220 then
      -- Result::map_err changes the success tag from usize::MAX to u16::MAX.
      let .num tag := read x s (s.reg 0) 0 | none
      guard (tag = 2^64-1)
      let .sp dst := s.reg 8 | none
      let t := write (clobber s) (dst+8) (read x s (s.reg 0) 8)
      return write t dst (num 65535)
    else none
  | .input .policy =>
    let .sp dst := s.reg 8 | none
    return write (clobber s) dst (num 65535)
  | .input .decoder =>
    let .sp dst := s.reg 8 | none
    return block (clobber s) dst 1096 fun i => val (x.decoded (i/8))
  | .input .binding =>
    let .sp dst := s.reg 8 | none
    return write (write (clobber s) (dst+8) (val x.binding)) dst (num (2^64-1))
  | .branch =>
    if dest = 0x390cd0 then copy x s (s.reg 8) (s.reg 0) 1096
    else if dest = 0x39182c ∨ dest = 0x399e00 then
      let .num tag := read x s (s.reg 0) 0 | none
      guard (tag = 65535)
      let .sp dst := s.reg 8 | none
      let t := write (clobber s) dst (num 65535)
      if dest = 0x39182c then
        return write t (dst+8) (read x s (s.reg 0) 8)
      else return t
    else none
  | _ => none

def straight (r : Relation) (x : Inputs α) (s : State α) (c : Code) (start stop : Nat) :
    Option (State α) := do
  let rs := ((BodyLink.records c).drop start).take (stop-start)
  guard (rs.length = stop-start)
  rs.foldlM (fun acc v => match v with
    | .same w => step x acc w
    | .call _ _ a b tag => callStep x acc (BodyLink.choose r a b) tag
    | .page .. => none) s

def wrapper (r : Relation) (x : Inputs α) :=
  ((Link.words (Link.slot r .committed)).take 14).foldlM (step x) (initial x)

def preflight (r : Relation) (x : Inputs α) : Option (State α) := do
  straight r x (← wrapper r x) .closure 0 24

theorem wrapper_args (r : Relation) (x : Inputs α) :
    (wrapper r x).map (fun s => (s.reg 0,s.reg 8,s.mem (wrapperSP+8),
      s.mem (wrapperSP+0xa0),s.mem (wrapperSP+0xa8),s.mem (wrapperSP+0xb0),
      s.mem (wrapperSP+0xb8))) =
    some (sp (wrapperSP+0xa0),sp resultSlot,val x.returned,
      val x.relation,val x.bytes,val x.length,limits) := by
  cases r <;> rfl

theorem preflight_args (r : Relation) (x : Inputs α) :
    (preflight r x).map (fun s => (s.reg 0,s.reg 1,s.reg 2,s.reg 8)) =
    some (val x.relation,val x.length,sp (closureSP+0x150),sp (closureSP+0xe8)) := by
  cases r <;> rfl

/-- Validate the tested return slot against the real LDRH/LDR and
BodyDecoder's tag or niche instruction sequence. The fallthrough B
supplies the successful continuation. Neither scratch register is
retained across this projection. -/
def advance (s : State α) (c : Code) (test continuation : Nat) : Option (State α) := do
  let code := BodyLink.records c
  let back := ((code.take test).map BodyDecoder.word).reverse
  let op ← BodyDecoder.read (BodyLink.bases c) test back (← code[test]?)
  let .sp a := s.reg 31 | none
  match op with
  | .tag16 _ =>
    let load ← back[4]?
    guard (load/32%32 = 31)
    let .num tag := s.mem (a + 2*(load/1024%4096)) | none
    guard (tag % 65536 = 65535)
  | .niche _ =>
    let load ← back[3]?
    guard (load/32%32 = 31)
    let .val _ := s.mem (a + 8*(load/1024%4096)) | none
  | _ => none
  let .same jump ← code[test+1]? | none
  let .jump target ← BodyDecoder.step [] (test+1) jump | none
  guard (target = continuation)
  return put (put s 8 dead) 9 dead

def decoder (r : Relation) (x : Inputs α) : Option (State α) := do
  let s ← straight r x (← preflight r x) .closure 24 28
  straight r x (← advance s .closure 33 53) .closure 53 62

def decoded (r : Relation) (x : Inputs α) : Option (State α) := do
  let s ← straight r x (← decoder r x) .closure 62 66
  straight r x (← advance s .closure 70 91) .closure 91 108

def forRelation (r : Relation) (x : Inputs α) : Option (State α) := do
  straight r x (← decoded r x) .decoded 0 10

def bound (r : Relation) (x : Inputs α) : Option (State α) := do
  let s ← straight r x (← forRelation r x) .decoded 10 18
  straight r x (← advance s .decoded 23 43) .decoded 43 50

def prelude (r : Relation) (x : Inputs α) : Option (State α) := do
  straight r x (← bound r x) .bound 0 19

theorem decoder_args (r : Relation) (x : Inputs α) :
    (decoder r x).map (fun s => (s.reg 0,s.reg 1,s.reg 2,s.reg 3,s.reg 8)) =
    some (val x.bytes,val x.length,val (x.limits 6),val (x.limits 13),
      sp (closureSP+0xab8)) := by cases r <;> rfl

theorem decoded_args (r : Relation) (x : Inputs α) :
    (decoded r x).map (fun s => (s.reg 0,s.reg 1,s.reg 2,s.reg 8)) =
    some (val x.relation,sp proofSlot,val x.length,sp resultSlot) := by cases r <;> rfl

theorem binding_args (r : Relation) (x : Inputs α) :
    (forRelation r x).map (fun s => (s.reg 0,s.reg 8)) =
    some (val x.relation,sp (decodedSP+0x128)) := by cases r <;> rfl

theorem bound_args (r : Relation) (x : Inputs α) :
    (bound r x).map (fun s => (s.reg 0,s.reg 1,s.reg 2,s.reg 3,s.reg 8,s.mem bindingSlot)) =
    some (val x.relation,sp proofSlot,val x.length,sp bindingSlot,sp resultSlot,val x.binding) := by
  cases r <;> rfl

theorem prelude_slots (r : Relation) (x : Inputs α) :
    (prelude r x).map (fun s =>
      (s.reg 31,s.mem (boundSP+0x328),s.mem (boundSP+0x330),
       s.mem (boundSP+0x338),s.mem (boundSP+0x340),s.mem (boundSP+0x348),
       s.mem (boundSP+0x350),s.reg 0,s.mem bindingSlot)) =
    some (sp boundSP,sp resultSlot,val x.relation,sp proofSlot,val x.length,
      sp bindingSlot,sp proofSlot,sp bindingSlot,val x.binding) := by cases r <;> rfl

def cells (s : State α) (addr count : Nat) :=
  (List.range count).map fun i => s.mem (addr + 8*i)

theorem limits_copy (r : Relation) (x : Inputs α) :
    (preflight r x).map (fun s => cells s (closureSP+0x150) 14) =
      some ((List.range 14).map fun i => val (x.limits i)) := by cases r <;> rfl

/-- All 1,096 bytes of the successful payload pass from the decoder
through Try and the two copies to the object borrowed by verify_bound. -/
theorem decoded_copy (r : Relation) (x : Inputs α) :
    (prelude r x).map (fun s => cells s proofSlot 137) =
      some ((List.range 137).map fun i => val (x.decoded i)) := by cases r <;> rfl

/-- The saved caller destination and the source of the final wrapper
copy remain distinct across all three active stack frames. -/
theorem result_pointers (r : Relation) (x : Inputs α) :
    (prelude r x).map (fun s =>
      (s.mem (wrapperSP+8),s.mem (wrapperSP+0x18),
       s.mem (closureSP+0x50),s.mem (decodedSP+0x20),s.mem (boundSP+0x328))) =
    some (val x.returned,sp resultSlot,sp resultSlot,sp resultSlot,sp resultSlot) := by
  cases r <;> rfl

/-- The observer has restored the wrapper SP. Generalize over every
register and stack location before the final memcpy setup. -/
def returnSetup (r : Relation) (x : Inputs α) (s : State α) :=
  (((Link.words (Link.slot r .committed)).drop 40).take 4).foldlM
    (step x) (put s 31 (sp wrapperSP))

theorem return_args (r : Relation) (x : Inputs α) (s : State α) :
    (returnSetup r x s).map (fun t => (t.reg 0,t.reg 1,t.reg 2)) =
      some (s.mem (wrapperSP+8),sp resultSlot,num 112) ∧
    (44,20) ∈ Link.fixups (Link.slot r .committed) := by
  cases r <;> exact ⟨rfl,by decide⟩

/-- Link the three actual BL sites to the stack observed at the start
of the binding clone in verify_bound. The size quantifier covers every
word of the decoder result, independently of its contents. -/
theorem forwarded (offset : UInt64) (r : Relation) (x : Inputs α) :
    (∃ w, Link.LoadedImage.fetch offset (Link.LoadedImage.pc offset (Link.slot r .committed) 14) =
        some w ∧ Link.LoadedImage.bl (Link.LoadedImage.pc offset (Link.slot r .committed) 14) w =
        some (BodyLink.pc offset r .closure 0,Link.LoadedImage.pc offset (Link.slot r .committed) 15)) ∧
    BodyLink.forward offset r .closure 108 .decoded ∧
    BodyLink.forward offset r .decoded 50 .bound ∧
    ∃ s, prelude r x = some s ∧ s.reg 31 = sp boundSP ∧
      s.mem (boundSP+0x328) = sp resultSlot ∧ s.mem (boundSP+0x330) = val x.relation ∧
      s.mem (boundSP+0x338) = sp proofSlot ∧ s.mem (boundSP+0x340) = val x.length ∧
      s.mem (boundSP+0x348) = sp bindingSlot ∧ s.mem (boundSP+0x350) = sp proofSlot ∧
      s.mem bindingSlot = val x.binding ∧ s.mem (wrapperSP+8) = val x.returned ∧
      ∀ j, j < 137 → s.mem (proofSlot+8*j) = val (x.decoded j) := by
  obtain ⟨a,b,c⟩ := BodyLink.forward_chain offset r
  have slots := prelude_slots r x
  have payload := decoded_copy r x
  have saved := result_pointers r x
  cases h : prelude r x with
  | none => simp [h] at slots
  | some s =>
    simp only [h,Option.map_some,Option.some.injEq,Prod.mk.injEq] at slots saved payload
    obtain ⟨reg31,ret,relation,proof,len,bind,borrow,_,context⟩ := slots
    refine ⟨a,b,c,s,rfl,reg31,ret,relation,proof,len,bind,borrow,context,saved.1,?_⟩
    intro j hj
    exact List.map_eq_map_iff.mp payload j (List.mem_range.mpr hj)

end Fastpq.Security.BodyArguments
