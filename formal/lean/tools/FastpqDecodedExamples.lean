import FastpqDecodedStorage

/-! Execute the decoded-proof destructor on byte-addressed memory. A fixed
set of 77 query positions collapses to five different group counts.
Payload values are zero because only the layout is under test. -/

-- Rust: crates/fastpq_prover/src/backend/deep_proof.rs::struct DecodedProof {
-- Rust: crates/fastpq_prover/src/backend/merkle_multiproof.rs::pub(super) fn new(
namespace Fastpq.Security.DecodedExamples
open DecodedHeap
open ProofArrays (DeepProof FriRound preflight)
open FieldRealization (Base Extension)
open ReportDrop (Owners)
open ReturnBytes (Memory)
set_option maxRecDepth 16384
set_option maxHeartbeats 3500000

def queries : List Nat := List.range 62 ++
  [128,256,384,512,1024,2048,4096,8192,16384,32768,65536,131072,262144,524288,1048576]

def zero : Base := ⟨0,by decide⟩
def cell : Extension := ⟨⟨zero,zero⟩,⟨zero,zero⟩⟩

/-- For these particular queries the discarded indices are multiples
of the new width. Each maps to index zero, which is already present. -/
def round (width arity siblings : Nat) : FriRound :=
  ⟨(queries.filter (· < width)).map fun i =>
     ⟨i,List.replicate (arity-1) cell⟩, List.replicate siblings 0⟩

def proof : DeepProof where
  rowRoot := 0
  pairRoot := 0
  friRoots := List.replicate 6 0
  ood := ⟨fun _ => cell,fun _ => cell,cell,cell⟩
  rows := queries.map fun i => ⟨i,fun _ => zero⟩
  quotients := queries.map fun i => ⟨i,cell,cell,cell⟩
  rowSiblings := List.replicate 199 0
  pairSiblings := List.replicate 199 0
  rounds := [round 524288 16 158,round 32768 16 92,round 4096 8 53,round 512 8 23,round 128 4 2]
  terminal := fun _ => cell

/-- Slot addresses are multiples of 8. Encode the captured Vec order
(capacity, pointer, length) directly, independently of the header reader.
The payload and the two guard bytes around each allocation are observable. -/
def memory (qs : List Request) : Memory :=
  let fields := qs.flatMap fun q =>
    [(q.slot,q.header.capacity),(q.slot+8,q.header.pointer),(q.slot+16,q.header.length)]
  fun i =>
    match fields.lookup (i - i%8) with
    | none => some 0xa5
    | some w => some ((w / 256^(i%8)).toUInt8)

def grants (qs : List Request) : Owners :=
  ⟨fun ptr => do
    let q ← qs.find? fun q => q.header.capacity != 0 && q.header.pointer == ptr
    return .allocation (q.stride * q.header.capacity) q.alignment⟩

def reserved : Request := ⟨64,8,32,⟨8192,2,4⟩⟩
def empty : Request := ⟨64,8,32,⟨8,0,0⟩⟩
def vacant : Request := ⟨64,8,32,⟨8192,0,4⟩⟩

def inspect (q : Request) : Option (Bool × List (Option UInt8)) := do
  let t ← step (grants [q],memory [q]) q
  return ((t.1.live q.header.pointer).isSome,[8191,8192,8256,8319,8320].map t.2)

/-- A zero length need not mean a zero allocation. The first and last
bytes of spare capacity disappear with the live elements. -/
theorem spare :
    inspect reserved = some (false,[some 0xa5,none,none,none,some 0xa5]) ∧
    inspect vacant = inspect reserved := by decide +kernel

theorem no_allocation :
    inspect empty = some (false,List.replicate 5 (some 0xa5)) ∧
    (retire (grants [],memory [empty]) [empty,empty]).isSome = true := by decide +kernel

theorem missing :
    (step (grants [],memory [reserved]) reserved).isNone = true ∧
    (step (grants [⟨64,8,32,⟨8192,2,2⟩⟩],memory [reserved]) reserved).isNone = true := by
  decide +kernel

theorem repeated :
    (retire (grants [reserved],memory [reserved]) [reserved,reserved]).isNone = true := by
  decide +kernel

/-- Changing an initialized length still invalidates a saved request,
even though the original allocation and its layout remain live. -/
theorem changed :
    (step (grants [reserved],memory [vacant]) reserved).isNone = true := by decide +kernel

/-- The largest allocation holds 77 rows of 2416 bytes. Allocate a
separate 256 KiB region per vector, outside the verifier stack. -/
def address (i : Nat) := 0x100000 + 0x40000*i

def vec (i offset alignment stride len cap : Nat) : Request :=
  ⟨BodyArguments.proofSlot + offset,alignment,stride,⟨address i,len,cap⟩⟩

def child (i offset alignment stride len cap : Nat) : Request :=
  ⟨address 18 + offset,alignment,stride,⟨address i,len,cap⟩⟩

/-- The five rounds each contain a group vector and a sibling vector.
The last sibling vector has two initialized entries and four slots. -/
def children : List Request :=
  [child 8 0 8 496 75 75,child 9 24 1 32 158 158,
   child 10 48 8 496 71 71,child 11 72 1 32 92 92,
   child 12 96 8 496 68 68,child 13 120 1 32 53 53,
   child 14 144 8 496 65 65,child 15 168 1 32 23 23,
   child 16 192 8 496 62 62,child 17 216 1 32 2 4]

def parent := vec 18 192 8 48 5 5
def dangling : Request := ⟨BodyArguments.proofSlot + 1024,8,16,⟨8,0,0⟩⟩

/-- Independent offsets, element layouts and capacity expectations. The
sibling plans grow geometrically, unlike the exact index reservations.
The terminal tree owns one index and has no siblings. -/
def fixture : List Request :=
  [vec 0 0 1 32 6 6,vec 1 24 8 32 301 301,vec 2 48 8 32 301 301,vec 3 72 8 32 2 4,
   vec 4 96 8 2416 77 77,vec 5 120 8 104 77 77,vec 6 144 1 32 199 199,vec 7 168 1 32 199 199] ++
  children ++ [parent,vec 19 216 8 32 128 128,
   vec 20 304 8 8 77 77,vec 21 328 8 16 199 256,
   vec 22 400 8 8 75 75,vec 23 424 8 8 71 71,vec 24 448 8 8 68 68,
   vec 25 472 8 8 65 65,vec 26 496 8 8 62 62,
   vec 27 520 8 8 75 75,vec 28 544 8 16 158 256,
   vec 29 616 8 8 71 71,vec 30 640 8 16 92 128,
   vec 31 712 8 8 68 68,vec 32 736 8 16 53 64,
   vec 33 808 8 8 65 65,vec 34 832 8 16 23 32,
   vec 35 904 8 8 62 62,vec 36 928 8 16 2 4,
   vec 37 1000 8 8 1 1,dangling]

/-- The independent descriptor list conforms to the five round shapes
and all twenty reservations made by the native Norito decoder. -/
theorem shape :
    fixture.length = 39 ∧ DecodedStorage.matchesProof proof fixture = true ∧
    ((fixture.take 20).map Request.bytes).sum = 410392 := by
  decide +kernel

/-- The parent covers the child's descriptor. After either release the
other allocation still has its grant, but only one order can read both. -/
theorem order :
    let child0 := child 8 0 8 496 75 75
    let state := (grants [parent,child0],memory [parent,child0])
    (retire state [child0,parent]).isSome = true ∧
    (retire state [parent,child0]).isNone = true := by decide +kernel

def check (label : String) (ok : Bool) : IO Unit := do
  unless ok do throw (IO.userError s!"DecodedHeap regression failed at {label}")

def validate : IO Unit := do
  let p := BodyArguments.proofSlot
  let m := memory fixture
  let sentinel := vec 39 1120 8 8 1 1
  let h := grants (sentinel :: fixture)
  check "preflight" (preflight proof)
  let some qs := schedule m p | throw (IO.userError "missing decoded schedule")
  check "39 exact descriptors" (qs.length == 39 && decide (qs = fixture))
  check "decoded shape and capacity" (DecodedStorage.matchesProof proof qs)
  check "38 nonempty allocations" (released qs == (List.range 38).map address)
  let serial := qs.take 20
  check "serial backing bytes" ((serial.map Request.bytes).sum == 410392)
  let bytes := (serial.map fun q => Runtime.Vec.capacity q.header.length 16 * 16 + q.bytes).sum
  check "serial backing and span bytes" (bytes == 441880)
  let some t := run h p m | throw (IO.userError "release rejected valid descriptors")
  for q in qs do
    let ptr := q.header.pointer
    check s!"grant {ptr}" (t.1.live ptr).isNone
    if q.bytes > 0 then
      check s!"full allocation {ptr}" (t.2 ptr == none && t.2 (ptr+q.bytes-1) == none)
      check s!"guard bytes {ptr}" (t.2 (ptr-1) == some 0xa5 && t.2 (ptr+q.bytes) == some 0xa5)
  check "unrelated allocation" (decide (t.1.live (address 39) = some (.allocation 8 8)))
  check "stack preserved" (decide (header t.2 parent.slot = some parent.header))
  check "child-before-parent" (retire (h,m) (children ++ [parent])).isSome
  check "parent-before-child" (retire (h,m) (parent :: children)).isNone
  check "missing final grant" (run (ReportDrop.consume h (address 37)) p m).isNone
  check "empty terminal" (step (grants [],m) dangling).isSome
  check "second release" (retire (h,m) (qs ++ [parent])).isNone
  check "missing child header" (schedule (fun i => if i = address 18+239 then none else m i) p).isNone
  let invalid := fun i => if i = parent.slot+16 then some (6 : UInt8) else m i
  check "length over capacity" (schedule invalid p).isNone
  for off in [0,8,16] do
    let changedMemory := fun i => if i = parent.slot+off then (m i).map (· + 1) else m i
    check s!"changed header +{off}" (retire (h,changedMemory) qs).isNone
  let shorter := fun i => if i = p+72 then some (2 : UInt8) else m i
  let some short := schedule shorter p | throw (IO.userError "valid smaller capacity refused")
  check "wrong Norito reservation" (!DecodedStorage.matchesProof proof short)
  check "wrong allocation grant" (retire (h,shorter) short).isNone
  let n := (released qs).length
  IO.println s!"DecodedHeap passed with {qs.length} descriptors, {n} releases and {bytes} decode bytes."

end Fastpq.Security.DecodedExamples

def main : IO Unit := Fastpq.Security.DecodedExamples.validate
