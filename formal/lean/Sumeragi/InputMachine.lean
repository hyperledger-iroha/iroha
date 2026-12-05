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

/-- A control transfer to Core and its returned action vector, observed at the
driver's routing boundary. Event and action types preserve arbitrary payloads. -/
inductive HandleOp where | store | reduce | route
inductive HandleCall (E A : Type) where
  | store (sample : Nat)
  | reduce (sample : Nat) (event : E)
  | route (actions : List A)
  deriving DecidableEq, Repr

def runHandle {E A : Type} (code : List HandleOp) (old now : Nat) (event : E)
    (reduce : Nat → E → List A) : Nat × List (HandleCall E A) :=
  walk old [] code
where
  walk (clock : Nat) (actions : List A) : List HandleOp → Nat × List (HandleCall E A)
    | [] => (clock, [])
    | op :: rest =>
      let (time,buffer,call) := match op with
        | .store => (now,actions,HandleCall.store now)
        | .reduce => (clock,reduce now event,.reduce now event)
        | .route => (clock,actions,.route actions)
      let (finalClock,calls) := walk time buffer rest
      (finalClock,call :: calls)

end Sumeragi.InputMachine
