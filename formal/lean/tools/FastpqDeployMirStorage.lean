import FastpqDeployMirProgram

/-! Check the local access projection of the optimized verifier MIR.
Storage and initialization are distinct. A moved local can be killed,
or written again while live, but cannot be read before the write. -/
namespace Fastpq.Security.DeployMir
set_option maxRecDepth 32000
set_option maxHeartbeats 1200000

structure Frame where
  live : List Nat
  ready : List Nat
  deriving DecidableEq, Repr

def initial : Frame :=
  ⟨(List.range 62).filter (fun i => !temporary.contains i), [1,2,3]⟩

def update (s : Frame) : Event → Option Frame
  | .live i => do
    guard (i ∈ temporary ∧ i ∉ s.live)
    return ⟨i::s.live,s.ready⟩
  | .dead i => do
    guard (i ∈ temporary ∧ i ∈ s.live)
    return ⟨s.live.erase i,s.ready.erase i⟩
  | .use inputs moved write => do
    guard (inputs.all fun i => s.live.contains i && s.ready.contains i)
    guard (moved.all inputs.contains)
    let left := s.ready.filter (fun i => !moved.contains i)
    match write with
    | none => return ⟨s.live,left⟩
    | some i =>
      guard (i ∈ s.live)
      return ⟨s.live,i::left.erase i⟩

def next (t : Exit) (tags : List Nat) : Option (Nat × List Nat) :=
  match t with
  | .call _ pc _ | .go pc => some (pc,tags)
  | .branch cases alt => do
    let tag::rest := tags | none
    return ((cases.lookup tag).getD alt,rest)
  | .done | .impossible => none

/-- Consume exactly the supplied branch discriminants, recording the
basic blocks actually visited. Guard the return read as well. -/
def run : Nat → Nat → List Nat → Frame → Option (List Nat × Frame)
  | 0,_,_,_ => none
  | fuel+1,pc,tags,s => do
    let b ← program[pc]?
    let after ← b.events.foldlM update s
    if b.term = .done then
      guard (tags.isEmpty && after.ready.contains 0)
      return ([pc],after)
    else
      let (dest,rest) ← next b.term tags
      let (trace,final) ← run fuel dest rest after
      return (pc::trace,final)

def checked (tags path : List Nat) : Bool :=
  match run path.length 0 tags initial with
  | some (trace,s) => trace == path && s.live == initial.live && s.ready.contains 0
  | none => false

def shortPath := [0,1,13,15,2,3,16,12]

def fullPath (equal : Bool) :=
  [0,1,13,15,2,3,17,5,6,7,18,8,20,19,if equal then 9 else 10,11,12]

def calls (path : List Nat) :=
  path.filterMap fun i => do
    let b ← program[i]?
    match b.term with
    | .call f _ policy => some (f,policy)
    | _ => none

def allCalls : List (Service × Bool) :=
  [(.split,true),(.unwrap,true),(.scalar,true),(.digest,true),(.reduce,true),
   (.negate,true),(.group,false),(.compress,true),(.rawEq,false)]

theorem shortStorage :
    checked [32,0] shortPath = true ∧ calls shortPath = allCalls.take 3 := by
  decide +kernel

theorem fullStorage (b : Bool) :
    checked [32,1,32,b.toNat] (fullPath b) = true ∧ calls (fullPath b) = allCalls := by
  cases b <;> decide +kernel

theorem returned {tags path} (ok : checked tags path = true) :
    ∃ frame, run path.length 0 tags initial = some (path,frame) ∧
      frame.live = initial.live ∧ 0 ∈ frame.ready := by
  unfold checked at ok
  cases e : run path.length 0 tags initial with
  | none => simp [e] at ok
  | some q =>
    rcases q with ⟨trace,state⟩
    simp [e] at ok
    exact ⟨state,by rw [ok.1.1],ok.1.2,ok.2⟩

#print axioms shortStorage
#print axioms fullStorage
#print axioms returned
end Fastpq.Security.DeployMir
