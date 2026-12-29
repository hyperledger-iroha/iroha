import FastpqHeapBridge

/-! Project the retained opening-plan headers from vector temporaries.
The same constructor and clone frames are reused, so the input is a tape
of the live temporaries at each call, indexed separately by invocation.
Addresses in this tape and the private scratch frames are local coordinates.
The four output records use the actual decoder stack coordinates.

The collector contract below deposits each successful plan in its own
element of the temporary Vec. Allocation, growth and the iterator that
implements collect are outside this projection. FastpqPlanObject checks
the machine copies on either side of this contract. -/

-- Rust: crates/fastpq_prover/src/backend/deep_proof.rs::fn new(queries: &[usize])
-- Rust: crates/fastpq_prover/src/backend/merkle_multiproof.rs::struct MultiproofPlan {
namespace Fastpq.Security.PlanMoves
open ReturnBytes (Memory)
open DecodeMoves (plansSP piece Transfer execute)
open BodyArguments (entrySP proofSlot)
set_option maxRecDepth 16384
set_option maxHeartbeats 3000000

/-- Only opening-plan slots use the tape. Other descriptors stay at the
original Norito and backing-store addresses. -/
def origin (p : Nat) := if p < 0x2500 then p - 0x1400 else p

def splitVec (src dst : Nat) : List Transfer :=
  [⟨src,dst,16⟩,⟨src+16,dst+16,8⟩]

/-- Frame-relative offsets for the successful constructor. SP+0x1130
holds the extended indices and SP+0x7d8 the siblings. The two copies
interleave in the final struct before the 96-byte Result payload move. -/
def ctorSP := 0x2600
def constructor (out : Nat) : List Transfer :=
  let s := ctorSP
  splitVec (s+0x1130) (s+0x1320) ++ splitVec (s+0x7d8) (s+0x1340) ++
  splitVec (s+0x1320) (s+0x12c0) ++ splitVec (s+0x1340) (s+0x12d8) ++
  [⟨s+0x12c0,out+8,96⟩]

def makePlan (p out : Nat) : List Transfer :=
  [⟨origin p,ctorSP+0x1130,24⟩,⟨origin p+24,ctorSP+0x7d8,24⟩] ++ constructor out

def fromSP := plansSP - 0xa0
def trySP := fromSP - 0x1b0
def loopSP := trySP - 0x160
def cloneSlot := loopSP - 0x30 + 8

def indexMoves (i : Nat) : List Transfer :=
  let s := loopSP
  splitVec cloneSlot (s+0x70) ++
  splitVec (s+0x70) (s-0x20) ++ splitVec (s-0x20) (s+0x58) ++
  splitVec (s+0x58) (s+0xb0) ++ splitVec (s+0xb0) (s+0x40) ++
  splitVec (s+0x40) (s+0x90) ++ splitVec (s+0x90) (s+0x110) ++
  splitVec (s+0x110) (s+0xf0) ++ splitVec (s+0xf0) (s+0xd0) ++
  splitVec (s+0xd0) (trySP+0x20+24*i)

def fromArray : List Transfer :=
  [⟨trySP+0x20,trySP+0x118,120⟩,⟨trySP+0x118,trySP+0xa0,120⟩,
   ⟨trySP+0xa0,fromSP+0x18,120⟩,⟨fromSP+0x18,(piece .indices).src,120⟩]

def indices : List Transfer :=
  (List.range 5).flatMap (fun i =>
    ⟨origin ((piece .indices).src+24*i),cloneSlot,24⟩ :: indexMoves i) ++ fromArray

/-- Local names for the iterator Result slot and the collected Vec data.
They are disjoint scratch intervals, independent of allocator addresses. -/
def resultSlot := 0x3f00
def dataSlot := 0x4000
def collectOne (i : Nat) : List Transfer :=
  makePlan ((piece .rounds).src+96*i) resultSlot ++ [⟨resultSlot+8,dataSlot+96*i,96⟩]

def tryInto : List Transfer :=
  let s := plansSP-0x10-0x240
  [⟨dataSlot,s+0x38,480⟩,⟨s+0x38,plansSP+0x588,480⟩,
   ⟨plansSP+0x588,(piece .rounds).src,480⟩]

def moves : List Transfer :=
  makePlan (piece .initial).src (plansSP+0x1e8) ++ indices ++
  (List.range 5).flatMap collectOne ++ tryInto ++
  makePlan (piece .terminal).src (plansSP+0xf28)

def produce (m : Memory) := execute moves m

theorem aligned : moves.all DecodeMoves.aligned = true := by decide +kernel

def tracked (p : Nat) : Bool :=
  decide (DecodeMoves.origin moves.reverse p 16 = some (origin p) ∧
    DecodeMoves.origin moves.reverse (p+16) 8 = some (origin p+16))

theorem slots : (DecodedRecipe.proof ++ DecodedRecipe.plans).all
    (fun t => tracked (HeapBridge.origin (proofSlot+t.field.offset))) = true := by
  decide +kernel

theorem moved (m : Memory) (p i : Nat) (ok : tracked p = true) (hi : i < 24) :
    produce m (p+i) = m (origin p+i) := by
  simp only [tracked,decide_eq_true_eq] at ok
  by_cases h : i < 16
  · exact DecodeMoves.origin_ok m moves.reverse _ _ _ ok.1 i h
  obtain ⟨j,rfl⟩ := Nat.exists_eq_add_of_le (Nat.le_of_not_gt h)
  rw [← Nat.add_assoc,← Nat.add_assoc]
  exact DecodeMoves.origin_ok m moves.reverse _ _ _ ok.2 j (by omega)

theorem restored (m : Memory) (p : Nat) (h : HeapBridge.Slot p) :
    DecodedHeap.header (produce m) (HeapBridge.origin p) =
      DecodedHeap.header m (origin (HeapBridge.origin p)) := by
  rcases h with high | ⟨t,mem,rfl⟩
  · have gt : ¬p < 0x2500 := by unfold entrySP at high; omega
    simp only [HeapBridge.origin,origin,high,gt,↓reduceIte]
    apply DecodeMoves.header_eq
    intro j _
    exact DecodeMoves.outside m moves aligned _ (by omega)
  · apply DecodeMoves.header_eq
    exact fun i hi => moved m _ _ (List.all_eq_true.mp slots t mem) hi

theorem assembled (m : Memory) (p : Nat) (h : HeapBridge.Slot p) :
    DecodedHeap.header (execute DecodeMoves.allMoves (produce m)) p =
      DecodedHeap.header m (origin (HeapBridge.origin p)) :=
  (HeapBridge.restored _ _ h).trans (restored m p h)

end Fastpq.Security.PlanMoves
