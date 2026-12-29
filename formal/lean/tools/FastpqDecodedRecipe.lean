import FastpqDecodedImage

/-! Recover the normal cleanup schedule from the linked DecodedProof destructor.
Each record saves its receiver at SP+8. Every BL destroys the current argument,
so the next field requires a reload and, for nonzero offsets, an ADD.
Slice loops are handled separately from the straight-line wrappers. -/

-- Rust: crates/fastpq_prover/src/backend/deep_proof.rs::struct DeepProof {
-- Rust: crates/fastpq_prover/src/backend/deep_proof.rs::struct FriRound {
-- Rust: crates/fastpq_prover/src/backend/deep_proof.rs::struct OpeningPlans {
-- Rust: crates/fastpq_prover/src/backend/merkle_multiproof.rs::struct MultiproofPlan {
namespace Fastpq.Security.DecodedRecipe
open DecodedImage (words root dropCommitments dropIndices dropIndexSlice deallocate)
set_option maxRecDepth 16384
set_option maxHeartbeats 3500000

structure Field where
  offset : Nat
  alignment : Nat
  stride : Nat
  deriving Repr, DecidableEq

structure Task where
  field : Field
  nested : List Field := []
  deriving Repr, DecidableEq

def flat (off a width : Nat) : Task := ⟨⟨off,a,width⟩,[]⟩

def called (base i w : Nat) : Option Nat :=
  if w / 2^26 = 37 then some (Link.branch (base+4*i) w) else none

def literal (reg w : Nat) : Option Nat :=
  if w / 2^21 = 0x294 ∧ w%32 = reg then some (w/32 % 65536) else none

def children (base : Nat) : Nat → Nat → Option Nat → List (Nat × Nat) →
    Option (List (Nat × Nat))
  | 0,_,_,_ => none
  | fuel+1,i,arg,acc => do
    let w ← (words base)[i]?
    if w = 0xa9427bfd then
      guard ((words base)[i+1]? == some 0x9100c3ff && (words base)[i+2]? == some 0xd65f03c0)
      return acc.reverse
    match ReportCode.decode (base+4*i) i w with
    | .jump j => children base fuel j none acc
    | .ldr 0 31 8 => children base fuel (i+1) (some 0) acc
    | .ldr 8 31 8 =>
      let .plus 0 8 k := ReportCode.decode (base+4*(i+1)) (i+1) (← (words base)[i+1]?) | none
      children base fuel (i+2) (some k) acc
    | .call dst => children base fuel (i+1) none ((dst,← arg)::acc)
    | _ => none

def record (base : Nat) := do
  guard ((words base).take 4 == [0xd100c3ff,0xa9027bfd,0x910083fd,0xf90007e0])
  children base 40 4 (some 0) []

def storage (base : Nat) : Option (Nat × Nat) := do
  let [0xa9bf7bfd,0x910003fd,bl,0xa8c17bfd,0xd65f03c0] := words base | none
  let leaf ← called base 2 bl
  let [0xa9bf7bfd,0x910003fd,a,0xaa0803e1,w,0xaa0803e2,call,0xa8c17bfd,0xd65f03c0] :=
    words leaf | none
  guard (called leaf 6 call == some deallocate)
  return (← literal 8 a,← literal 8 w)

/-- Decode the stride and call destination of the slice loop. Check the
zeroed cursor, length comparison, scaled address, increment before call,
back edge and return. Ignore the separate unwind loop after RET. -/
def slice (base : Nat) : Option (Nat × Nat) := do
  let [0xd10103ff,0xa9037bfd,0x9100c3fd,0xf90007e0,0xf9000be1,0xf9000fff,0x14000001,
      0xf9400be9,0xf9400fe8,0xeb090108,0x54000180,0x14000001,0xf94007e8,0xf9400fe9,
      stride,0x9b0a7d29,0x8b090100,0xf9400fe8,0x91000508,0xf9000fe8,call,0x17fffff2,
      0xa9437bfd,0x910103ff,0xd65f03c0] := (words base).take 25 | none
  return (← literal 10 stride,← called base 20 call)

def arrayCall (base : Nat) : Option (Nat × Nat) := do
  let [0xa9bf7bfd,0x910003fd,n,0xaa0803e1,call,0xa8c17bfd,0xd65f03c0] := words base | none
  return (← literal 8 n,← called base 4 call)

def element (base : Nat) : Option (Option (Nat × Nat)) := do
  if words base == [0xd65f03c0] then return none
  let [0xa9bf7bfd,0x910003fd,0xaa0003e8,0xf9400500,0xf9400901,call,0xa8c17bfd,0xd65f03c0] :=
    words base | none
  return some (← slice (← called base 5 call))

def compile : Nat → Nat → Nat → Option (List Task)
  | 0,_,_ => none
  | depth+1,base,p => do
    if base = dropCommitments then return [flat p 1 32]
    if base = dropIndices then return [flat p 8 8]
    if let some (n,target) := arrayCall base then
      let (stride,callee) ← if target = dropIndexSlice then some (24,dropIndices) else slice target
      return (← (List.range n).mapM fun i => compile depth callee (p + stride*i)).flatten
    let calls ← record base
    if let [(elements,0),(raw,0)] := calls then
      let (a,width) ← storage raw
      match ← element elements with
      | none => return [flat p a width]
      | some (stride,callee) =>
        guard (stride = width)
        let fields ← compile depth callee 0
        guard (fields.all fun f => f.nested.isEmpty && decide (f.field.offset+24 ≤ stride))
        return [⟨⟨p,a,width⟩,fields.map Task.field⟩]
    else
      return (← calls.mapM fun s => compile depth s.1 (p+s.2)).flatten

def proof : List Task :=
  [flat 0 1 32,flat 24 8 32,flat 48 8 32,flat 72 8 32,flat 96 8 2416,flat 120 8 104,
   flat 144 1 32,flat 168 1 32,⟨⟨192,8,48⟩,[⟨0,8,496⟩,⟨24,1,32⟩]⟩,flat 216 8 32]

def plan (p : Nat) : List Task := [flat p 8 8,flat (p+24) 8 16]

def plans : List Task :=
  plan 304 ++ ((List.range 5).map fun i => flat (400+24*i) 8 8) ++
    ((List.range 5).flatMap fun i => plan (520+96*i)) ++ plan 1000

def program := compile 7 root 0

theorem slices :
    slice 0x7d168 = some (48,0x7a2f0) ∧ slice 0x7d2e0 = some (96,0x7ae5c) ∧
    arrayCall 0x71040 = some (5,0x7d2e0) ∧ arrayCall 0x70f7c = some (5,dropIndexSlice) := by
  decide +kernel

theorem decoded : program = some (proof ++ plans) := by decide +kernel

theorem covered :
    proof.length = 10 ∧ plans.length = 19 ∧
    ((proof ++ plans).map Task.field).Pairwise (fun a b => a.offset+24 ≤ b.offset) ∧
    (proof ++ plans).all (fun t => decide (t.field.offset % 8 = 0 ∧
      t.field.offset+24 ≤ 1096 ∧ 0 < t.field.stride)) = true := by decide +kernel

theorem receiver (r : Native.Abi.Relation) :
    ReportExit.plan r .closure = some ([(118,root,0x228)],0x1490,0x14b0) ∧
    BodyArguments.proofSlot = BodyArguments.closureSP+0x228 ∧
    BodyArguments.proofSlot + 1096 ≤ BodyArguments.wrapperSP - 32 :=
  ⟨(ReportExit.cleanup r).2.2,rfl,by decide⟩

/-- LD/STR at SP+24 implements this cursor. Model wrapped 64-bit address
arithmetic even though allocation validity rules wrapping out. -/
def cursor (p stride n : Nat) : Nat → Nat → Option (List Nat)
  | 0,_ => none
  | fuel+1,i =>
    if i = n then some []
    else (cursor p stride n fuel ((i+1)%2^64)).map
      (fun tail => (p + (i*stride)%2^64)%2^64 :: tail)

theorem loop (p stride n i left : Nat) (count : n = i+left) (width : n < 2^64)
    (fits : p+n*stride ≤ 2^64) (positive : 0 < stride) :
    cursor p stride n (left+1) i =
      some (List.ofFn (fun j : Fin left => p+(i+j.val)*stride)) := by
  induction left generalizing i with
  | zero => subst n; simp [cursor]
  | succ k ih =>
    have before : i < n := by omega
    have lt := Nat.mul_lt_mul_of_pos_right before positive
    have small : i*stride < 2^64 := by omega
    have addr : p+i*stride < 2^64 := by omega
    rw [cursor]
    split
    · omega
    · rw [Nat.mod_eq_of_lt (show i+1 < 2^64 by omega),ih _ (by omega),
        Option.map_some,Nat.mod_eq_of_lt small,Nat.mod_eq_of_lt addr,List.ofFn_succ]
      simp [Nat.add_comm,Nat.add_left_comm]

end Fastpq.Security.DecodedRecipe
