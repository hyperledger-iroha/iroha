import Init

/-! Transaction-local trigger lifecycle scope, including the moves on Rust
unwind cleanup edges. The callback can change every field, even transferring
the journal out of the transaction. Its outer Except represents a normal
return or an unwinding Rust panic. An inner validation error is a normal
return. Pointer checks take their success edge on valid references.

TODO: connect the typed journal projections, the catch primitive and cleanup
landing pads to their representations in the linked image. -/

-- Rust: crates/iroha_core/src/state/trigger_lifecycle.rs::pub(crate) fn with_trigger_lifecycle_origin<
-- Rust: crates/iroha_core/src/smartcontracts/isi/triggers/set_lifecycle_journal.rs::pub(crate) fn lifecycle_origin(
-- Rust: crates/iroha_core/src/smartcontracts/isi/triggers/set_lifecycle_journal.rs::pub(crate) fn set_lifecycle_origin(
-- Rust: crates/iroha_core/src/smartcontracts/isi/triggers/set_lifecycle_journal.rs::pub(crate) fn refuse_lifecycle(
-- Rust: crates/iroha_core/src/smartcontracts/isi/triggers/set_lifecycle_journal.rs::fn fail(
namespace Fastpq.Security.DispatchScope
set_option maxRecDepth 8192
set_option maxHeartbeats 800000

inductive Policy where
  | consumeRepeat | removeDepleted | clearTimeRetry | advanceTimeRetry
  | exhaustTimeRetry | quarantinePipeline | consumeTimeProgress

inductive Origin where
  | directNetworkInstruction (item : UInt32)
  | derived (callback : Option UInt32)
  | invocationPolicy (callback : UInt32) (policy : Policy)

inductive Failure where
  | outputLimit (reason : String)
  | allocation (reason : String)
  | refused (reason : String)

structure Journal where
  origin : Origin
  refusal : Option Failure
  failedCallback : Bool

/-- Rest is the projection of all storage outside the fields touched or
tested here. In particular it includes callback effects and charges. -/
structure State (σ : Type) where
  journal : Option Journal
  sealed : Option Bool
  requiresTransfer : Bool
  rest : σ

variable {σ R P : Type}

def State.origin (s : State σ) : Option Origin := s.journal.map Journal.origin

def State.wrapped (s : State σ) : Bool := s.journal.isSome

theorem route {s : State σ} {tag : Nat} (h : tag % 256 = 255 ↔ s.journal = none) :
    decide (tag % 256 ≠ 255) = s.wrapped := by
  cases j : s.journal <;> simp [State.wrapped,h,j]

def State.setOrigin (s : State σ) (o : Origin) : State σ :=
  { s with journal := s.journal.map fun j => { j with origin := o } }

def Journal.fail (j : Journal) (failure : Failure) : Journal :=
  match j.refusal, failure with
  | none, _ | some (.outputLimit _), .refused _
  | some (.outputLimit _), .allocation _ => { j with refusal := some failure }
  | _, _ => j

def reason := "lifecycle execution scope unwound"

def State.refuse (s : State σ) (why : String) : State σ :=
  { s with sealed := s.sealed.map fun _ => true,
           journal := s.journal.map fun j => j.fail (.refused why) }

def State.failure (s : State σ) : Option Failure :=
  if s.sealed == some true then some (.refused "lifecycle mutation after output transfer")
  else s.journal.bind Journal.refusal

def State.allowsApply (s : State σ) : Bool :=
  (!s.requiresTransfer || s.sealed == some false) && s.sealed != some true &&
  s.journal.all (fun j => j.refusal.isNone && !j.failedCallback)

/-- A local refusal overrides an output limit. Earlier allocation failures
and local refusals keep their original reason. -/
def priority : Option Failure → Failure
  | some (.allocation why) => .allocation why
  | some (.refused why) => .refused why
  | _ => .refused reason

theorem refusal (s : State σ) (previous : Origin) :
    let t := (s.setOrigin previous).refuse reason
    t.journal = s.journal.map (fun j =>
      { j with origin := previous, refusal := some (priority j.refusal) }) ∧
    t.sealed = s.sealed.map (fun _ => true) ∧
    t.failure = (if s.sealed.isSome then
        some (.refused "lifecycle mutation after output transfer")
      else s.journal.map (fun j => priority j.refusal)) ∧
    t.allowsApply = !(s.requiresTransfer || s.sealed.isSome || s.journal.isSome) ∧
    t.rest = s.rest := by
  rcases s with ⟨(_ | ⟨_,(_ | (_ | _ | _)),_⟩),(_ | _),_,_⟩ <;>
    simp [State.setOrigin,State.refuse,State.failure,State.allowsApply,Journal.fail,priority]

theorem restored (s : State σ) (previous : Origin) :
    (s.setOrigin previous).origin = s.journal.map (fun _ => previous) ∧
    (s.setOrigin previous).failure = s.failure ∧
    (s.setOrigin previous).allowsApply = s.allowsApply ∧
    (s.setOrigin previous).rest = s.rest := by
  rcases s with ⟨(_ | _),_,_,_⟩ <;> exact ⟨rfl,rfl,rfl,rfl⟩

abbrev Callback (σ R P : Type) := State σ → State σ × Except P R

/-- Source evaluation. An absent journal bypasses catch_unwind even when
a transfer seal exists. The saved origin never overwrites other changes. -/
def source (s : State σ) (o : Origin) (run : Callback σ R P) : State σ × Except P R :=
  match s.origin with
  | none => run s
  | some old =>
    let (post,result) := run (s.setOrigin o)
    let restoredState := post.setOrigin old
    match result with
    | .ok r => (restoredState,.ok r)
    | .error panic => (restoredState.refuse reason,.error panic)

inductive Owner where
  | localPanic | returnValue | caughtPanic | closure
  deriving DecidableEq

/-- The three catch locals are _19, (_12 as Ok).0 and (_12 as Err).0.
Only the active variant of _12 is tested by cleanup bb19. -/
structure Flags where
  localPanic : Bool := false   -- _28
  returnValue : Bool := false  -- _29
  caughtPanic : Bool := false  -- _30
  closure : Bool := false      -- _31

def Flags.live (f : Flags) : Owner → Bool
  | .localPanic => f.localPanic
  | .returnValue => f.returnValue
  | .caughtPanic => f.caughtPanic
  | .closure => f.closure

/-- Successors in rustc order, with no block for unreachable or terminate. -/
inductive Op where
  | start (next : Nat)
  | check (next : Nat)
  | read (next unwind : Nat)
  | select (present absent invalid : Nat)
  | save (next : Nat)
  | install (next unwind : Nat)
  | invoke (next unwind : Nat)
  | guarded (next unwind : Nat)
  | arm (next : Nat)
  | restore (next unwind : Nat)
  | inspect (ok err invalid : Nat)
  | movePanic (next : Nat)
  | moveReturn (next : Nat)
  | refuse (next unwind : Nat)
  | resumeUnwind (next : Nat)
  | goto (next : Nat)
  | ret | resume | unreachable
  | drop (owner : Owner) (next : Nat)
  | live (owner : Owner) (moved held : Nat)
  | variant (ok err : Nat)

def code : Nat → Op
  | 0 => .start 25
  | 1 => .select 2 3 7
  | 2 => .save 24
  | 3 => .invoke 30 21
  | 4 => .guarded 5 21
  | 5 => .arm 23
  | 6 => .inspect 9 8 7
  | 8 => .movePanic 22
  | 9 => .moveReturn 11
  | 10 => .resumeUnwind 14
  | 11 => .ret
  | 12 => .resume
  | 13 => .drop .localPanic 19
  | 14 => .live .localPanic 19 13
  | 15 => .live .returnValue 21 16
  | 16 => .drop .returnValue 21
  | 17 => .live .caughtPanic 21 18
  | 18 => .drop .caughtPanic 21
  | 19 => .variant 15 17
  | 20 => .drop .closure 12
  | 21 => .live .closure 12 20
  | 22 => .check 29
  | 23 => .check 28
  | 24 => .check 27
  | 25 => .check 26
  | 26 => .read 1 21
  | 27 => .install 4 21
  | 28 => .restore 6 19
  | 29 => .refuse 10 14
  | 30 => .goto 11
  | _ => .unreachable

def successors (bb : Nat) : List Nat × Option Nat :=
  match code bb with
  | .start a | .check a | .save a | .arm a | .movePanic a | .moveReturn a
  | .goto a | .drop _ a => ([a],none)
  | .read a b | .install a b | .invoke a b | .guarded a b | .restore a b
  | .refuse a b => ([a],some b)
  | .resumeUnwind a => ([],some a)
  | .live _ a b | .variant a b => ([a,b],none)
  | .select a b c | .inspect a b c => ([a,b,c],none)
  | .ret | .resume | .unreachable => ([],none)

structure Cleanup where
  blocks : List Nat
  drops : List Owner
  terminated : Bool

/-- Unwind cleanups inspect only the active catch variant. A second panic
from a destructor terminates cleanup before reaching bb12. -/
def cleanup (flags : Flags) (caughtErr : Bool) (fails : Owner → Bool) :
    Nat → Nat → Option Cleanup
  | 0, _ => none
  | n+1, pc =>
    let visit := fun (q : Nat) => (cleanup flags caughtErr fails n q).map fun c =>
      { c with blocks := pc :: c.blocks }
    match code pc with
    | .resume => some ⟨[pc],[],false⟩
    | .live who moved held => visit (if flags.live who then held else moved)
    | .variant ok err => visit (if caughtErr then err else ok)
    | .drop who q =>
      if fails who then some ⟨[pc],[who],true⟩
      else (visit q).map fun c => { c with drops := who :: c.drops }
    | _ => none

/-- The two calls return to different places. Only a direct panic takes
the call's unwind edge. In bb4 the thunk returns its panic as _12.Err. -/
structure Call (σ : Type) where
  arg : State σ
  blocks : List Nat
  flags : Flags
  saved : Option Origin
  normal : Nat
  unwind : Nat

structure Entry (σ : Type) where
  state : State σ
  flags : Flags := {}
  read : Option Origin := none
  previous : Option Origin := none

def enter (o : Origin) : Nat → Nat → Entry σ → Option (Call σ)
  | 0, _, _ => none
  | n+1, pc, l =>
    let jump := fun (q : Nat) (x : Entry σ) => (enter o n q x).map fun c =>
      { c with blocks := pc :: c.blocks }
    let invoke := fun (saved : Option Origin) (next unwind : Nat) =>
      if l.flags.closure then
        some (Call.mk l.state [pc] { l.flags with closure := false } saved next unwind)
      else none
    match code pc with
    | .start q => jump q { l with flags := {closure := true} }
    | .check q => jump q l
    | .read q _ => jump q { l with read := l.state.origin }
    | .select present absent _ => jump (if l.read.isSome then present else absent) l
    | .save q => jump q { l with previous := l.read }
    | .install q _ => jump q { l with state := l.state.setOrigin o }
    | .invoke q u => invoke none q u
    | .guarded q u => l.previous.bind (fun old => invoke (some old) q u)
    | _ => none

structure Report (σ R P : Type) where
  state : State σ
  result : Except P R
  blocks : List Nat
  beforeRefusal : Option (State σ) := none

structure Locals (σ R P : Type) where
  state : State σ
  flags : Flags
  previous : Option Origin := none
  caught : Option (Except P R) := none  -- _12, discriminant survives the move
  panic : Option P := none             -- _19
  value : Option R := none             -- _0
  beforeRefusal : Option (State σ) := none

/-- A callback panic must resume with the same payload and no live
destructor. Reject paths which try to drop a moved value. -/
def propagate (l : Locals σ R P) (pc : Nat) (payload : P) : Option (Report σ R P) := do
  let err := match l.caught with | some (.error _) => true | _ => false
  let c ← cleanup l.flags err (fun _ => false) 8 pc
  guard (c.drops.isEmpty && !c.terminated)
  return ⟨l.state,.error payload,c.blocks,l.beforeRefusal⟩

def leave : Nat → Nat → Locals σ R P → Option (Report σ R P)
  | 0, _, _ => none
  | n+1, pc, l =>
    let record := fun (r : Report σ R P) => { r with blocks := pc :: r.blocks }
    let jump := fun (q : Nat) (x : Locals σ R P) => (leave n q x).map record
    match code pc with
    | .arm q => jump q { l with flags := { l.flags with returnValue := true, caughtPanic := true } }
    | .check q | .goto q => jump q l
    | .restore q _ => l.previous.bind fun old => jump q { l with state := l.state.setOrigin old }
    | .inspect ok err invalid =>
      jump (match l.caught with
        | some (.ok _) => ok
        | some (.error _) => err
        | none => invalid) l
    | .moveReturn q => do
      let some (.ok r) := l.caught | none
      guard l.flags.returnValue
      jump q { l with value := some r,
                      flags := { l.flags with returnValue := false, caughtPanic := false } }
    | .movePanic q => do
      let some (.error p) := l.caught | none
      guard l.flags.caughtPanic
      jump q { l with panic := some p,
                      flags := { l.flags with caughtPanic := false, localPanic := true } }
    | .refuse q _ =>
      jump q { l with state := l.state.refuse reason, beforeRefusal := some l.state }
    | .resumeUnwind q => do
      guard l.flags.localPanic
      let p ← l.panic
      (propagate { l with flags := { l.flags with localPanic := false }, panic := none } q p).map record
    | .ret => l.value.map fun r => ⟨l.state,.ok r,[pc],l.beforeRefusal⟩
    | _ => none

def finish (c : Call σ) (result : State σ × Except P R) : Option (Report σ R P) :=
  let l : Locals σ R P := ⟨result.1,c.flags,c.saved,none,none,none,none⟩
  let follow := match c.saved, result.2 with
    | none, .ok r => leave 10 c.normal { l with value := some r }
    | none, .error p => propagate l c.unwind p
    | some _, caught => leave 10 c.normal { l with caught := some caught }
  follow.map fun r => { r with blocks := c.blocks ++ r.blocks }

/-- Exactly one FnOnce call, on the state selected by the entry blocks. -/
def mir (s : State σ) (o : Origin) (run : Callback σ R P) : Option (Report σ R P) := do
  let c ← enter o 9 0 {state := s}
  finish c (run c.arg)

def direct (s : State σ) : Call σ :=
  ⟨s,[0,25,26,1,3],{},none,30,21⟩

def guarded (s : State σ) (o previous : Origin) : Call σ :=
  ⟨s.setOrigin o,[0,25,26,1,2,24,27,4],{},some previous,5,21⟩

theorem entry (s : State σ) (o : Origin) :
    enter o 9 0 {state := s} = some (match s.origin with
      | none => direct s
      | some old => guarded s o old) := by
  rcases s with ⟨(_ | _),_,_,_⟩ <;> rfl

theorem installed {s : State σ} {previous : Origin} (h : s.origin = some previous) (o : Origin) :
    (guarded s o previous).arg.origin = some o ∧
    (guarded s o previous).arg.rest = s.rest := by
  rcases s with ⟨(_ | _),_,_,_⟩
  · contradiction
  · exact ⟨rfl,rfl⟩

def directTrace : Except P R → List Nat
  | .ok _ => [0,25,26,1,3,30,11]
  | .error _ => [0,25,26,1,3,21,12]

theorem bypass {s : State σ} (absent : s.origin = none) (o : Origin)
    {run : Callback σ R P} {post result} (exec : run s = (post,result)) :
    mir s o run = some ⟨post,result,directTrace result,none⟩ := by
  unfold mir
  rw [entry,absent]
  change finish (direct s) (run s) = _
  rw [exec]
  cases result <;> rfl

/-- R may itself be a Result. Both Ok and Err move through bb9. -/
theorem returned {s : State σ} {previous : Origin} (saved : s.origin = some previous)
    {o : Origin} {run : Callback σ R P} {post r} (exec : run (s.setOrigin o) = (post,.ok r)) :
    mir s o run = some ⟨post.setOrigin previous,.ok r,
      [0,25,26,1,2,24,27,4,5,23,28,6,9,11],none⟩ := by
  unfold mir
  rw [entry,saved]
  change finish (guarded s o previous) (run (s.setOrigin o)) = _
  rw [exec]
  rfl

/-- bb28 restores before the result is inspected. bb29 sees that state.
bb10 transfers the same panic to the unwinder. bb14, bb19, bb17 and bb21
all bypass their drop blocks. -/
theorem panicked {s : State σ} {previous : Origin} (saved : s.origin = some previous)
    {o : Origin} {run : Callback σ R P} {post p} (exec : run (s.setOrigin o) = (post,.error p)) :
    mir s o run = some ⟨(post.setOrigin previous).refuse reason,.error p,
      [0,25,26,1,2,24,27,4,5,23,28,6,8,22,29,10,14,19,17,21,12],
      some (post.setOrigin previous)⟩ := by
  unfold mir
  rw [entry,saved]
  change finish (guarded s o previous) (run (s.setOrigin o)) = _
  rw [exec]
  rfl

theorem correspondence (s : State σ) (o : Origin) (run : Callback σ R P) :
    (mir s o run).map (fun r => (r.state,r.result)) = some (source s o run) := by
  unfold source
  cases saved : s.origin with
  | none =>
    cases exec : run s with
    | mk post result => rw [bypass saved o exec]; rfl
  | some previous =>
    cases exec : run (s.setOrigin o) with
    | mk post result =>
      cases result with
      | ok _ => rw [returned saved exec]; rfl
      | error _ => rw [panicked saved exec]; rfl

/-- Distinguish an unwind of a helper call itself from a callback panic
returned by catch_unwind. Start at the actual unwind successor of the call. -/
def helperCleanup (pc : Nat) (flags : Flags) (caughtErr : Bool) (fails : Owner → Bool) :=
  (successors pc).2.bind (cleanup flags caughtErr fails 8)

def oneDrop (fails : Owner → Bool) (who : Owner) (throughDrop after : List Nat) : Cleanup :=
  if fails who then ⟨throughDrop,[who],true⟩
  else ⟨throughDrop ++ after,[who],false⟩

def HelperPaths (fails : Owner → Bool) : Prop :=
  let fresh : Flags := { closure := true }
  let armed : Flags := { returnValue := true, caughtPanic := true }
  let moved : Flags := { returnValue := true, localPanic := true }
  helperCleanup 26 fresh false fails = some (oneDrop fails .closure [21,20] [12]) ∧
  helperCleanup 27 fresh false fails = some (oneDrop fails .closure [21,20] [12]) ∧
  helperCleanup 4 {} false fails = some ⟨[21,12],[],false⟩ ∧
  helperCleanup 28 armed false fails = some (oneDrop fails .returnValue [19,15,16] [21,12]) ∧
  helperCleanup 28 armed true fails = some (oneDrop fails .caughtPanic [19,17,18] [21,12]) ∧
  helperCleanup 29 moved true fails = some (oneDrop fails .localPanic [14,13] [19,17,21,12])

theorem helperPaths (fails : Owner → Bool) : HelperPaths fails := by
  let table := fun (p r c f : Bool) (who : Owner) => match who with
    | .localPanic => p
    | .returnValue => r
    | .caughtPanic => c
    | .closure => f
  have eq : fails = table (fails .localPanic) (fails .returnValue)
      (fails .caughtPanic) (fails .closure) := by
    funext who
    cases who <;> rfl
  rw [eq]
  cases fails .localPanic <;> cases fails .returnValue <;>
    cases fails .caughtPanic <;> cases fails .closure <;>
    exact ⟨rfl,rfl,rfl,rfl,rfl,rfl⟩

def Verified : Prop :=
  (∀ {σ : Type} {s : State σ} {tag : Nat},
    (tag % 256 = 255 ↔ s.journal = none) → decide (tag % 256 ≠ 255) = s.wrapped) ∧
  (∀ {σ R P : Type} (s : State σ) (o : Origin) (run : Callback σ R P),
    (mir s o run).map (fun r => (r.state,r.result)) = some (source s o run)) ∧
  (∀ {σ : Type} (s : State σ) (o : Origin),
    enter o 9 0 {state := s} = some (match s.origin with
      | none => direct s
      | some old => guarded s o old)) ∧
  (∀ {σ R P : Type} {s : State σ} {old o : Origin} {run : Callback σ R P} {post p},
    s.origin = some old → run (s.setOrigin o) = (post,.error p) →
    mir s o run = some ⟨(post.setOrigin old).refuse reason,.error p,
      [0,25,26,1,2,24,27,4,5,23,28,6,8,22,29,10,14,19,17,21,12],
      some (post.setOrigin old)⟩) ∧
  (∀ {σ : Type} (s : State σ) (old : Origin),
    let t := (s.setOrigin old).refuse reason
    t.journal = s.journal.map (fun j =>
      { j with origin := old, refusal := some (priority j.refusal) }) ∧
    t.allowsApply = !(s.requiresTransfer || s.sealed.isSome || s.journal.isSome)) ∧
  (∀ fails, HelperPaths fails)

theorem verified : Verified :=
  ⟨@route, @correspondence, @entry, fun h e => panicked h e,
    fun s old => ⟨(refusal s old).1,(refusal s old).2.2.2.1⟩, helperPaths⟩

#print axioms route
#print axioms refusal
#print axioms restored
#print axioms entry
#print axioms installed
#print axioms bypass
#print axioms returned
#print axioms panicked
#print axioms correspondence
#print axioms helperPaths
#print axioms verified

end Fastpq.Security.DispatchScope
