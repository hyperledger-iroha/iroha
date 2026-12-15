import Sumeragi.DriverTick

/-! Operational meaning of the compiler-derived Kernel::next_input decision.
Opaque local identifiers can represent arbitrary complete Events, including
Ticks or Messages in the local FIFO. The ingress pairs retain both components.
Normal clock, queue and lock calls supply the leaves of the compiled method. -/
namespace Sumeragi.InputMachine

inductive Word where | sample | wake
inductive Compare where | le | lt
inductive Part where | peer | payload
inductive Return where | absent | tick | local | message (sender msg : Part)
inductive Code where
  | sampleClock (next : Code)
  | readWake (next : Code)
  | test (op : Compare) (lhs rhs : Word) (yes no : Code)
  | pollLocal (empty found : Code)
  | lock (next : Code)
  | pollIngress (empty found : Code)
  | unlock (next : Code)
  | ret (value : Return)

inductive Observed where | timer | localEvent (id : Nat) | message (peer payload : Nat)
  deriving DecidableEq, Repr
inductive Call where | sampleClock | readWake | pollLocal | lock | pollIngress | unlock
  deriving DecidableEq, Repr

structure State where
  clock : Nat
  localEvents : List Nat
  ingress : List (Nat × Nat)
  deriving DecidableEq, Repr

structure Registers where
  event : Option Nat := none
  pair : Option (Nat × Nat) := none

structure Result where
  state : State
  output : Option Observed
  calls : List Call
  deriving DecidableEq, Repr

def record (c : Call) (r : Result) := {r with calls := c :: r.calls}
def Word.get (sample wake : Nat) : Word → Nat | .sample => sample | .wake => wake
def Compare.eval : Compare → Nat → Nat → Bool
  | .le, x, y => decide (x ≤ y)
  | .lt, x, y => decide (x < y)
def Part.get (p : Nat × Nat) : Part → Nat | .peer => p.1 | .payload => p.2

def Code.run (sample wake : Nat) (s : State) (r : Registers) : Code → Result
  | .sampleClock k => record .sampleClock (k.run sample wake {s with clock := sample} r)
  | .readWake k => record .readWake (k.run sample wake s r)
  | .test op x y yes no => if op.eval (x.get sample wake) (y.get sample wake)
      then yes.run sample wake s r else no.run sample wake s r
  | .pollLocal no yes => record .pollLocal (match s.localEvents with
      | [] => no.run sample wake s r
      | id :: rest => yes.run sample wake {s with localEvents := rest} {r with event := some id})
  | .lock k => record .lock (k.run sample wake s r)
  | .pollIngress no yes => record .pollIngress (match s.ingress with
      | [] => no.run sample wake s r
      | p :: rest => yes.run sample wake {s with ingress := rest} {r with pair := some p})
  | .unlock k => record .unlock (k.run sample wake s r)
  | .ret v =>
    let out := match v with
      | .absent => none
      | .tick => some .timer
      | .local => r.event.map Observed.localEvent
      | .message a b => r.pair.map fun p => .message (a.get p) (b.get p)
    ⟨s,out,[]⟩

/-- Concrete queue, clock, payload and lock observations for O5. -/
def expected (sample wake : Nat) (s : State) : Result :=
  let sampled := {s with clock := sample}
  if wake ≤ sample then ⟨sampled,some .timer,[.sampleClock,.readWake]⟩
  else match s.localEvents with
    | id :: rest => ⟨{sampled with localEvents := rest},some (.localEvent id),
                      [.sampleClock,.readWake,.pollLocal]⟩
    | [] =>
      let calls := [.sampleClock,.readWake,.pollLocal,.lock,.pollIngress,.unlock]
      match s.ingress with
      | [] => ⟨sampled,none,calls⟩
      | (peer,msg) :: rest => ⟨{sampled with ingress := rest},some (.message peer msg),calls⟩

/-- Forget the peer and primitive call trace at the existing DriverTick boundary. -/
def State.queues (s : State) : DriverTick.Queues := ⟨s.localEvents,s.ingress.map Prod.snd⟩
def Result.selection (r : Result) : Option (DriverTick.Source × DriverTick.Queues) :=
  r.output.map fun o => (match o with
    | .timer => .timer | .localEvent id => .localEvent id | .message _ msg => .message msg, r.state.queues)

theorem expected_selection (core : DriverTick.Core) (s : State) (now : DriverTick.Millis) :
    (expected now.val (DriverTick.coreWakeup core) s).selection = DriverTick.nextInput core s.queues now := by
  rcases s with ⟨old,localEvents,ingress⟩
  by_cases due : DriverTick.coreWakeup core ≤ now.val
  · rw [(DriverTick.selectsTimer _ _ _).mpr due]
    simp [expected,due,Result.selection,State.queues]
  have early := Nat.lt_of_not_ge due
  cases localEvents with
  | cons id rest =>
    simpa [expected,due,Result.selection,State.queues] using
      (DriverTick.selectsLocal core now early id rest (ingress.map Prod.snd)).symm
  | nil =>
    cases ingress with
    | cons row rest =>
      simpa [expected,due,Result.selection,State.queues] using
        (DriverTick.selectsIngress core now early row.2 (rest.map Prod.snd)).symm
    | nil =>
      simpa [expected,due,Result.selection,State.queues] using (DriverTick.selectsEmpty core now early).symm

/-- Control flow of the wrapper compiled against the applied-height, custody,
reducer and routing interfaces. An accepted input carries the value returned
by admission. The other continuation has no admitted value. -/
inductive HandleCode where
  | done
  | store (next : HandleCode)
  | readApplied (next : HandleCode)
  | admit (accepted refused : HandleCode)
  | reduce (next : HandleCode)
  | route (next : HandleCode)

inductive HandleCall (E A : Type) where
  | store (sample : Nat)
  | readApplied (height : Nat)
  | admit (height : Nat) (event : E)
  | reduce (sample : Nat) (event : E)
  | route (actions : List A)
  deriving DecidableEq, Repr

def handleCall (c : HandleCall E A) (r : Nat × List (HandleCall E A)) :=
  (r.1, c :: r.2)

def runHandle {E A : Type} (code : HandleCode) (old now applied : Nat) (event : E)
    (admit : Nat → E → Option E) (reduce : Nat → E → List A) : Nat × List (HandleCall E A) :=
  walk old event [] code
where
  walk (clock : Nat) (current : E) (actions : List A) : HandleCode → Nat × List (HandleCall E A)
    | .done => (clock, [])
    | .store k => handleCall (.store now) (walk now current actions k)
    | .readApplied k => handleCall (.readApplied applied) (walk clock current actions k)
    | .admit yes no => handleCall (.admit applied current) (match admit applied current with
        | some accepted => walk clock accepted actions yes
        | none => walk clock current actions no)
    | .reduce k => handleCall (.reduce now current) (walk clock current (reduce now current) k)
    | .route k => handleCall (.route actions) (walk clock current actions k)

end Sumeragi.InputMachine
