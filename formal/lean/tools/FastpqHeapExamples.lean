import FastpqHeapLifetime
import FastpqHeapBridge
import FastpqDecodeObject
import FastpqDecodedExamples

/-! Start from the 77 positions. Only allocation addresses are taken
from the independently specified destructor fixture. -/
namespace Fastpq.Security.HeapExamples
open DecodedExamples (address check proof fixture)
open HeapBridge
open DecodedHeap (run schedule released)
open BodyArguments (proofSlot)

def backing (i : Nat) :=
  if i = 8 then address 18 else if 9 ≤ i ∧ i ≤ 18 then address (i-1) else address i

/-- Exercise local drops, final and shared Arc drops and the lifetime of
the rounds allocation against the independent fixture. -/
def table : ReportDrop.Owners :=
  ⟨fun p => if p < 0x60000 then (ReturnCleanup.owners 320).live p
    else if p < 0x100000 then (PrefixRelease.Example.binding 448).live p
    else (HeapWrite.alloc fixture).live p⟩

def probe (h : ReportDrop.Owners) (weak len strong box : Nat) : Option Bool := do
  let seed := PrefixRelease.Example.memory weak len strong
  let m := HeapWrite.store (PrefixRelease.put seed 0x60010 box) fixture
  let g ← SingleHeap.derive h m
  let z ← DecodedReturn.trace g m
  return z.requests == fixture &&
    (fixture.all fun q => (List.range 24).all fun i => z.bindingExit (q.slot+i) == m (q.slot+i)) &&
    (List.range 240).all (fun i => z.finalState.2 (backing 8+i) == none) &&
    g.proof.live (backing 8) == some (.allocation 240 8)

#guard probe table 1 257 2 0x70000 == some true
#guard probe table 2 257 2 0x70000 == some true
#guard probe table 1 257 3 0x70000 == some true
#guard probe table 1 0 2 (backing 8) == some true
#guard (probe (ReportDrop.consume table (backing 8)) 1 257 2 0x70000).isNone
#guard (probe (ReportDrop.consume table (backing 9)) 1 257 2 0x70000).isNone
#guard (probe table 1 240 2 (backing 8)).isNone

def validate : IO Unit := do
  let m : ReturnBytes.Memory := fun _ => some 0xa5
  let qs := dst backing proof
  check "preflight" (ProofArrays.preflight proof)
  check "capacity, position, layout and pointer" (decide (qs = fixture))
  check "constructed slots" (decide (Placed backing proof))
  check "lifetime" (HeapWrite.check qs)
  let before := HeapWrite.store m (src backing proof)
  let ready := build m backing proof
  let owners := HeapWrite.alloc (src backing proof)
  for r in [Native.Abi.Relation.transfer,.effect] do
    let some after := DecodeObject.replayMoves r before | throw (IO.userError "copy trace")
    check "linked descriptors" (decide (schedule after proofSlot = some fixture))
    for x in [DecodeObject.Niche.taken,.proofTry,.proofOk,.checkTry,.checkOk,
        .plansTry,.plansOk,.decodedTry,.decodedOk] do
      let pc := DecodeObject.testPC r x before
      check "success branch" (pc.isSome && pc == DecodeObject.expectedPC (DecodeObject.site r x).code)
  let some last := run owners proofSlot ready | throw (IO.userError "destruction")
  for q in qs do
    check "grant" (last.1.live q.header.pointer).isNone
    if q.bytes > 0 then
      check "allocation" (last.2 q.header.pointer == none &&
        last.2 (q.header.pointer+q.bytes-1) == none)
  let same := fun i => if i = 19 then backing 0 else backing i
  check "aliased allocation" (!HeapWrite.check (dst same proof))
  let odd := fun i => if i = 8 then backing 8+1 else backing i
  check "unaligned round allocation" (!decide (Placed odd proof))
  let input := (DecodeMoves.piece .deep).src
  let absent := fun i => if i = input then none else before i
  let some broken := DecodeObject.replayMoves .effect absent | throw (IO.userError "missing copy trace")
  check "incomplete capacity" (schedule broken proofSlot).isNone
  let bad := fun i => if input ≤ i ∧ i < input+8 then some (255 : UInt8) else before i
  check "reserved niche" (DecodeObject.testPC .effect .taken bad !=
    DecodeObject.expectedPC (DecodeObject.site .effect .taken).code)
  IO.println s!"Retained heap passed with {qs.length} descriptors, {(released qs).length} releases and 18 branches."

#eval validate

end Fastpq.Security.HeapExamples
