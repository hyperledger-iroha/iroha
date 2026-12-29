import FastpqPlanResidual
import FastpqLocalLayout

/-! Exercise every early collect exit on 77 consecutive positions.
All positions are below the smallest folded width (128), so the same
indices occur in every round. The field payloads are irrelevant to
these destructor checks. -/
namespace Fastpq.Security.ResidualReplay
open LocalLayout (address)
open PlanResidual
open HeapWrite (alloc)
open HeapGrants (Safe)
open PlanCollect (collect)
open FieldRealization (Base Extension)
open ProofArrays (DeepProof FriRound)

def positions := List.range 77
def zero : Base := ⟨0,by decide⟩
def cell : Extension := ⟨⟨zero,zero⟩,⟨zero,zero⟩⟩

def siblings (depth : Nat) :=
  List.replicate (ProofArrays.layout depth 0 positions).length 0

def folded (i : Nat) : FriRound :=
  let geometry := ProofArrays.shape i
  ⟨positions.map (fun j => ⟨j,List.replicate (geometry.2-1) cell⟩),
    siblings geometry.1.log2⟩

def proof : DeepProof where
  rowRoot := 0
  pairRoot := 0
  friRoots := List.replicate 6 0
  ood := ⟨fun _ => cell,fun _ => cell,cell,cell⟩
  rows := positions.map (fun j => ⟨j,fun _ => zero⟩)
  quotients := positions.map (fun j => ⟨j,cell,cell,cell⟩)
  rowSiblings := siblings 23
  pairSiblings := siblings 23
  rounds := (List.range 5).map folded
  terminal := fun _ => cell

def base : ReturnBytes.Memory := fun _ => some 0xa5
def u := 0x30000000
def tape := PlanEntry.tape base address proof

def errorTest (i : Fin 5) : Bool := Id.run do
  let pos := if i.val = 0 then 8 else u
  let all := inventory address proof pos i i.val []
  let prior := PlanResidual.retained address proof []
  let active := owned address proof pos i
  let first := if i.val = 0 then none else some u
  let exit := collect proof base tape ⟨first,none⟩ (fun x => if x.index = i then some 7 else none)
  let some (.error j e trace final) := finish (alloc all) exit | return false
  return decide (Safe all) && j == i && e == 7 && trace == active &&
    trace.length == 2*i.val+1 && (DecodedHeap.released active).all (fun p => (final.1.live p).isNone) &&
    active.all (fun q => q.bytes == 0 || (final.2 q.header.pointer).isNone &&
      (final.2 (q.header.pointer+q.bytes-1)).isNone) &&
    prior.all (fun q => q.bytes == 0 ||
      (final.1.live q.header.pointer == some (.allocation q.bytes q.alignment) &&
       final.2 q.header.pointer == some 0xa5))

def abortTest (i : Fin 5) : Bool := Id.run do
  let pos := if i.val = 0 then 8 else u
  let all := inventory address proof pos i (i.val+1) []
  let first := if i.val = 0 then none else some u
  let exit := collect proof base tape ⟨first,none⟩ (fun _ => (none : Option Nat))
  let some (.abort j h v) := finish (alloc all) exit | return false
  return j == i && v.len == i.val && v.ptr == pos &&
    all.all (fun q => q.bytes == 0 || h.live q.header.pointer == some (.allocation q.bytes q.alignment))

def validate : IO Unit := do
  unless ProofArrays.preflight proof && decide (HeapBridge.Placed address proof) do
    throw (IO.userError "invalid plan fixture")
  for i in List.finRange 5 do
    unless errorTest i do throw (IO.userError s!"failed residual {i}")
  for i in ([0,4] : List (Fin 5)) do
    unless abortTest i do throw (IO.userError s!"failed abort {i}")
  let before := PlanCollect.before base tape u 1
  let h := alloc (inventory address proof u 1 1 [])
  let some (trace,_) := dispose h before | throw (IO.userError "normal disposal failed")
  unless DecodedHeap.released trace == [address 27,address 28,u] do
    throw (IO.userError "wrong release order")
  for p in [address 27,address 28,u] do
    unless (dispose (ReportDrop.consume h p) before).isNone do
      throw (IO.userError s!"missing grant accepted at {p}")
  let tiny := SingleHeap.restrictAt h u (.allocation 96 8)
  unless (dispose tiny before).isNone do
    throw (IO.userError "release sized to len accepted")
  let wrong := SingleHeap.restrictAt h (address 28)
    (.allocation (PlanCollect.request address proof 0 .siblings).bytes 16)
  unless (dispose wrong before).isNone do
    throw (IO.userError "wrong alignment accepted")
  for offset in [0,8,16,24,32,40] do
    let unreadable := {before with mem := fun p => if p = u+offset then none else before.mem p}
    unless (dispose h unreadable).isNone do throw (IO.userError "unreadable descriptor accepted")
  let headersOnly := {before with mem := fun p => if u+48 ≤ p then none else before.mem p}
  unless (dispose h headersOnly).isSome do
    throw (IO.userError "destructor used scalar fields or unused slots")
  IO.println "Five residuals, two aborts, drop order, grants and descriptor reads passed."

#eval validate

end Fastpq.Security.ResidualReplay
