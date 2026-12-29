import FastpqDeployReserve

/-! The normal and exceptional control paths of reserve_bytes. A value
written before a failing destructor is distinct from a returned value.
The read-guard, notification and reference-count paths use the offsets,
branch tests and result stores of allocation unit 0.

TODO: refine the observed contended lock operations, token construction,
indirect token destructor and unwinder. Atomic observations are per
operation. They need not describe one instantaneous snapshot. -/

-- Rust: crates/iroha_allocation/src/lib.rs::fn reserve_bytes(
namespace Fastpq.Security.DeployRequest
open DeployReserve
open DeployLimit (Word Observation)
open DeployContext (read64)
open DeployResult (Image)
set_option maxRecDepth 4096
set_option maxHeartbeats 650000

structure LockTrace where
  load : Word
  attempts : List Observation
  contendedReturned : Bool

def acquired (op : Word → Option Word) (h : LockTrace) : Bool :=
  match DeployLimit.step op h.load h.attempts with
  | none => false
  | some (.exchanged _ _) => true
  | some (.contended _) => h.contendedReturned

structure Calls where
  enter : LockTrace
  leave : LockTrace
  observed : Bool
  dropped : Bool
  /-- A second unwind during cleanup aborts the process. -/
  guardPanic : Bool

inductive Exit where
  | pending
  | abort
  | raised
  | returned (answer : Answer)
  deriving DecidableEq

inductive Event where
  | observe (address : Nat)
  | reserve (address old new : Nat)
  | spend (address amount : Nat)
  | peak (address value : Nat)
  | clone (address old : Nat)
  | store (answer : Answer)
  | dropToken (data callback : Nat)
  | unlock (address : Nat)
  deriving DecidableEq

structure Trace where
  events : List Event
  exit : Exit

def prepend (es : List Event) (t : Trace) : Trace := ⟨es ++ t.events,t.exit⟩

def finish (x : Inputs) (c : Calls) (pending : Option Answer) : Trace :=
  let events := [Event.unlock (root x + 48)]
  if c.guardPanic then
    ⟨events, if pending.isSome then .raised else .abort⟩
  else if acquired DeployLimit.release c.leave then
    ⟨events, pending.elim .raised Exit.returned⟩
  else ⟨events,.pending⟩

def direct (x : Inputs) (c : Calls) (a : Answer) :=
  prepend [.store a] (finish x c (some a))

def clone (x : Inputs) (c : Calls) (slow : Bool) :=
  prepend [.clone (route x) x.strong.toNat] (
    if x.strong.toNat > maxBeforeClone then ⟨[],.abort⟩
    else if slow then
      prepend [.store .grant,.dropToken (read64 x.token 0) (read64 x.token 24)]
        (finish x c (if c.dropped then some .grant else none))
    else direct x c .grant)

def debits (x : Inputs) :=
  if retained x = 0 then ([] : List Event) else [.spend (route x + 16) (retained x)]

def slow (x : Inputs) (c : Calls) :=
  prepend [.observe (root x + 16)] (
    if !c.observed then finish x c none
    else match race x with
    | none => ⟨[],.pending⟩
    | some (.short _ visible) => direct x c (.capacity visible)
    | some (.won old value) =>
      prepend ([.reserve (root x + 72) old value] ++ debits x ++ [.peak (root x + 80) value])
        (clone x c true))

def run (x : Inputs) (c : Calls) : Trace :=
  if !(acquired DeployLimit.acquire c.enter) then ⟨[],.pending⟩
  else if DeployLimit.guard x.m x.budget 0 ≠ 0 then finish x c none
  else if x.bytes.toNat > limit x then direct x c .exceeds
  else if prepaid x then
    prepend [.spend (route x+16) (retained x)] (clone x c false)
  else slow x c

def returned (x : Inputs) (c : Calls) : Option Image :=
  match (run x c).exit with
  | .returned a => some (reply x a)
  | _ => none

def Opened (x : Inputs) (c : Calls) :=
  acquired DeployLimit.acquire c.enter = true ∧ x.m (root x+56) = 0

def Released (c : Calls) :=
  c.guardPanic = false ∧ acquired DeployLimit.release c.leave = true

def Enough (x : Inputs) (c : Calls) :=
  prepaid x ∨ (¬prepaid x ∧ c.observed = true ∧ c.dropped = true ∧
    ∃ previous installed, race x = some (.won previous installed))

theorem released (x : Inputs) (c : Calls) (pending : Option Answer) (a : Answer) :
    (finish x c pending).exit = .returned a ↔ Released c ∧ pending = some a := by
  unfold finish Released
  cases pending <;> cases hp : c.guardPanic <;>
    cases h : acquired DeployLimit.release c.leave <;> simp

theorem writes (x : Inputs) (c : Calls) (a b : Answer) :
    (direct x c a).exit = .returned b ↔ Released c ∧ a = b := by
  change (finish x c (some a)).exit = .returned b ↔ _
  rw [released,Option.some.injEq]

theorem cloned (x : Inputs) (c : Calls) (delayed : Bool) (a : Answer) :
    (clone x c delayed).exit = .returned a ↔
    Released c ∧ x.strong.toNat ≤ maxBeforeClone ∧ (delayed = true → c.dropped = true) ∧
      a = .grant := by
  unfold clone
  simp only [prepend]
  split
  · next large => simp [Nat.not_le.mpr large]
  · next ok =>
    cases delayed <;> cases drop : c.dropped <;>
      simp [released,direct,prepend,Nat.le_of_not_gt ok,eq_comm (a := Answer.grant)]

theorem slowGrant (x : Inputs) (c : Calls) :
    (slow x c).exit = .returned .grant ↔
    Released c ∧ x.strong.toNat ≤ maxBeforeClone ∧ c.observed = true ∧ c.dropped = true ∧
      ∃ previous installed, race x = some (.won previous installed) := by
  unfold slow
  cases seen : c.observed
  · simp [prepend,released]
  · cases result : race x with
    | none => simp [prepend]
    | some out =>
      cases out <;> simp [prepend,writes,cloned]

theorem success (x : Inputs) (c : Calls) :
    (run x c).exit = .returned .grant ↔
    Opened x c ∧ Released c ∧ x.bytes.toNat ≤ limit x ∧
      x.strong.toNat ≤ maxBeforeClone ∧ Enough x c := by
  have flag := (DeployLimit.fields x.m x.budget).1
  change (DeployLimit.guard x.m x.budget 0 = 0 ↔ x.m (root x+56) = 0) at flag
  unfold run Opened Enough
  cases entry : acquired DeployLimit.acquire c.enter
  · simp
  · simp only [Bool.not_true,Bool.false_eq_true,↓reduceIte,true_and]
    by_cases clean : DeployLimit.guard x.m x.budget 0 = 0
    · by_cases bound : x.bytes.toNat ≤ limit x
      · by_cases fast : prepaid x
        · simp [clean,flag.mp clean,Nat.not_lt.mpr bound,bound,fast,prepend,cloned]
        · simp [clean,flag.mp clean,Nat.not_lt.mpr bound,bound,fast,slowGrant]
      · simp [clean,Nat.lt_of_not_ge bound,bound,writes]
    · simp [clean,mt flag.mpr clean,released]

theorem result (x : Inputs) (c : Calls) (out : Image)
    (done : returned x c = some out) :
    (read64 out 0 = sentinel ↔ (run x c).exit = .returned .grant) ∧
    (read64 out 0 = sentinel → out = reply x .grant) := by
  unfold returned at done
  cases h : (run x c).exit <;> rw [h] at done <;> try contradiction
  cases done
  rw [header]
  exact ⟨by simp,by intro eq; rw [eq]⟩

theorem exceeds (x : Inputs) (c : Calls) :
    (run x c).exit = .returned .exceeds ↔
      Opened x c ∧ Released c ∧ x.bytes.toNat > limit x := by
  have flag := (DeployLimit.fields x.m x.budget).1
  change (DeployLimit.guard x.m x.budget 0 = 0 ↔ x.m (root x+56) = 0) at flag
  unfold run Opened
  cases entry : acquired DeployLimit.acquire c.enter
  · simp
  · by_cases clean : DeployLimit.guard x.m x.budget 0 = 0
    · by_cases large : x.bytes.toNat > limit x
      · simp [clean,flag.mp clean,large,writes]
      · simp only [clean,flag.mp clean,large,ne_eq,not_true_eq_false,Bool.not_true,
          Bool.false_eq_true,↓reduceIte,and_false]
        split
        · simp [prepend,cloned]
        · cases seen : c.observed <;> cases r : race x with
          | none => simp [slow,prepend,released,r,seen]
          | some out => cases out <;> simp [slow,seen,prepend,writes,released,cloned,r]
    · simp [clean,mt flag.mpr clean,released]

theorem shortfall (x : Inputs) (c : Calls) (amount : Nat) :
    (slow x c).exit = .returned (.capacity amount) ↔
      Released c ∧ c.observed = true ∧ ∃ seen, race x = some (.short seen amount) := by
  unfold slow
  cases seen : c.observed
  · simp [prepend,released]
  · cases r : race x with
    | none => simp [prepend]
    | some out => cases out <;> simp [prepend,writes,cloned]

theorem capacity (x : Inputs) (c : Calls) (amount : Nat) :
    (run x c).exit = .returned (.capacity amount) ↔
    Opened x c ∧ Released c ∧ x.bytes.toNat ≤ limit x ∧ ¬prepaid x ∧
    c.observed = true ∧ ∃ old, race x = some (.short old amount) := by
  have flag := (DeployLimit.fields x.m x.budget).1
  change (DeployLimit.guard x.m x.budget 0 = 0 ↔ x.m (root x+56) = 0) at flag
  unfold run Opened
  cases entry : acquired DeployLimit.acquire c.enter
  · simp
  · by_cases clean : DeployLimit.guard x.m x.budget 0 = 0
    · by_cases bound : x.bytes.toNat ≤ limit x
      · by_cases fast : prepaid x
        · simp [clean,flag.mp clean,Nat.not_lt.mpr bound,fast,prepend,cloned]
        · simp [clean,flag.mp clean,Nat.not_lt.mpr bound,bound,fast,shortfall]
      · simp [clean,Nat.lt_of_not_ge bound,bound,writes]
    · simp [clean,mt flag.mpr clean,released]

theorem capacityFields (x : Inputs) (c : Calls) (amount : Nat)
    (out : (run x c).exit = .returned (.capacity amount)) :
    ∃ seen, needed x > limit x - seen ∧ amount = seen - retained x ∧
      (run x c).events =
        [.observe (root x+16),.store (.capacity amount),.unlock (root x+48)] := by
  obtain ⟨⟨entry,flag⟩,_,fits,slowPath,seen,old,h⟩ := (capacity x c amount).mp out
  have good := (DeployLimit.fields x.m x.budget).1.mpr flag
  obtain ⟨lack,eq⟩ := DeployReserve.short h
  refine ⟨old,lack,eq,?_⟩
  simp [run,entry,good,Nat.not_lt.mpr fits,slowPath,slow,seen,h,prepend,direct,finish]
  repeat' first | rfl | split

theorem tokenFailure (x : Inputs) (c : Calls) (safe : x.strong.toNat ≤ maxBeforeClone)
    (fails : c.dropped = false) (unlocked : Released c) :
    (clone x c true).exit = .raised ∧
    (clone x c true).events =
      [.clone (route x) x.strong.toNat,.store .grant,
       .dropToken (read64 x.token 0) (read64 x.token 24),.unlock (root x+48)] := by
  simp [clone,Nat.not_lt.mpr safe,prepend,finish,fails,unlocked.1,unlocked.2]

theorem cloneAbort (x : Inputs) (c : Calls) (slowPath : Bool)
    (full : x.strong.toNat > maxBeforeClone) :
    clone x c slowPath = ⟨[.clone (route x) x.strong.toNat],.abort⟩ := by
  simp [clone,full,prepend]

theorem poisoned (x : Inputs) (c : Calls) (lock : acquired DeployLimit.acquire c.enter = true)
    (bad : x.m (root x+56) ≠ 0) (unlocked : Released c) :
    run x c = ⟨[.unlock (root x+48)],.raised⟩ := by
  have failed := mt (DeployLimit.fields x.m x.budget).1.mp bad
  simp only [run,lock,Bool.not_true,Bool.false_eq_true,↓reduceIte,failed,ne_eq,not_false_eq_true]
  simp [finish,unlocked.1,unlocked.2]

#print axioms exceeds
#print axioms shortfall
#print axioms capacity
#print axioms capacityFields
#print axioms tokenFailure
#print axioms cloneAbort
#print axioms poisoned
#print axioms released
#print axioms writes
#print axioms cloned
#print axioms slowGrant
#print axioms success
#print axioms result
end Fastpq.Security.DeployRequest
