import Std

/-! Deploy allocation units 0 and 1 at e3ab3bf1dc1a. Follow reservation
and charge drops to the atomic update, then the capacity and release calls.
A finite prefix can end before any successful update. An acquire failure of
weak CAS supplies the next observation, including a spurious failure.

TODO: derive the modification order, ownership and control-charge bounds,
stable loads and mutex observations from the linked runtime. The model
stops at the wake callees. It neither assumes nor proves waiter progress.
Destruction of the last shared route is a separate drop-glue operation. -/

-- Rust: crates/iroha_allocation/src/lib.rs::impl Drop for AllocationReservation
-- Rust: crates/iroha_allocation/src/lib.rs::impl Drop for AllocationCharge
-- Rust: crates/iroha_allocation/src/lib.rs::impl Drop for RetainedAttemptCredits
-- Rust: crates/iroha_allocation/src/lib.rs::impl RefundRoute
-- Rust: crates/iroha_allocation/src/lib.rs::impl Pool
-- Rust: crates/iroha_allocation/src/release.rs::pub(crate) fn capacity_returned(
-- Rust: crates/iroha_allocation/src/release.rs::impl Drop for SignalAfterRelease
namespace Fastpq.Security.DeployRefund

set_option maxRecDepth 4096
set_option maxHeartbeats 650000
abbrev Load := Nat → Nat

structure Layout where
  reservationOwner : Nat
  chargeOwner : Nat
  bytes : Nat
  pool : Nat
  credits : Nat
  reserved : Nat
  notification : Nat
  previous : Nat
  pending : Nat
  tag : Nat
  sequence : Nat
  deriving DecidableEq

def code : Layout := ⟨0,16,8,8,16,72,16,8,16,16,24⟩
def modulus : Nat := 2^64
def closed : Nat := modulus - 1

/-- A failed weak comparison may read exactly the expected value. -/
structure Sample where
  old : Nat
  won : Bool
  deriving DecidableEq, Repr

inductive Credit where
  | zero
  | retained (bank old bytes : Nat)
  | returned (pool bytes : Nat)
  deriving DecidableEq, Repr

inductive Event where
  | acquire (bank observed : Nat)
  | miss (bank expected proposed read : Nat)
  | publish (bank expected proposed : Nat)
  | exchange (bank old new : Nat)
  | subtract (address bytes : Nat)
  | capacity (address : Nat)
  deriving DecidableEq, Repr

structure Trace where
  events : List Event
  outcome : Option Credit

def prepend (e : Event) (t : Trace) : Trace := ⟨e :: t.events,t.outcome⟩

def give (pool bytes : Nat) : Trace :=
  ⟨[.subtract (pool+code.reserved) bytes,.capacity (pool+code.notification)],
    some (.returned pool bytes)⟩

/-- Blocks 11 and 14. An inconsistent success observation has no return.
The LLVM add is modular, including on a failed comparison. -/
def loop (bank pool bytes held : Nat) (history : List Sample) : Trace :=
  if held = closed then give pool bytes else
  match history with
  | [] => ⟨[],none⟩
  | s :: more =>
    let next := (held+bytes) % modulus
    if s.won then
      if s.old = held then ⟨[.publish bank held next],some (.retained bank held bytes)⟩
      else ⟨[],none⟩
    else prepend (.miss bank held next s.old) (loop bank pool bytes s.old more)

def refund (m : Load) (route bytes initial : Nat) (history : List Sample) : Trace :=
  if bytes = 0 then ⟨[],some .zero⟩ else
  let bank := route+code.credits
  prepend (.acquire bank initial) (loop bank (m (route+code.pool)) bytes initial history)

def dropReservation (m : Load) (p initial : Nat) (history : List Sample) :=
  refund m (m (p+code.reservationOwner)) (m (p+code.bytes)) initial history

def dropCharge (m : Load) (p initial : Nat) (history : List Sample) :=
  refund m (m (p+code.chargeOwner)) (m (p+code.bytes)) initial history

def run (m : Load) (p initial : Nat) (history : List Sample) :=
  (dropReservation m p initial history).outcome

/-- Keep only operations that modify a credit word. -/
def updates (t : Trace) := t.events.filter fun e => match e with
  | .publish .. | .subtract .. | .exchange .. => true
  | _ => false

def expected : Option Credit → List Event
  | some (.retained bank old n) => [.publish bank old ((old+n)%modulus)]
  | some (.returned pool n) => [.subtract (pool+code.reserved) n]
  | _ => []

def targets (bank pool bytes : Nat) (c : Credit) :=
  (∃ old, old ≠ closed ∧ c = .retained bank old bytes) ∨ c = .returned pool bytes

theorem loopLaw (bank pool bytes held : Nat) (history : List Sample) :
    let t := loop bank pool bytes held history
    updates t = expected t.outcome ∧ ∀ c, t.outcome = some c → targets bank pool bytes c := by
  induction history generalizing held with
  | nil =>
    rw [loop]
    split
    · exact ⟨rfl,fun _ h => .inr (Option.some.inj h).symm⟩
    · exact ⟨rfl,fun _ h => by contradiction⟩
  | cons s more ih =>
    rw [loop]
    split
    · exact ⟨rfl,fun _ h => .inr (Option.some.inj h).symm⟩
    · next openBank =>
      dsimp only
      split
      · split
        · exact ⟨rfl,fun _ h => .inl ⟨held,openBank,(Option.some.inj h).symm⟩⟩
        · exact ⟨rfl,fun _ h => by contradiction⟩
      · exact ih s.old

/-- Every completed, nonzero refund performs exactly one monetary update,
regardless of failed attempts. A stopped prefix has performed none. -/
theorem single (m : Load) (route bytes initial : Nat) (history : List Sample) :
    let t := refund m route bytes initial history
    updates t = expected t.outcome ∧ ∀ c, t.outcome = some c →
      (bytes = 0 ∧ c = .zero) ∨
      (bytes ≠ 0 ∧ targets (route+16) (m (route+8)) bytes c) := by
  rw [refund]
  split
  · next hz => exact ⟨rfl,fun _ h => .inl ⟨hz,(Option.some.inj h).symm⟩⟩
  · next hn =>
    have law := loopLaw (route+16) (m (route+8)) bytes initial history
    exact ⟨law.1,fun c h => .inr ⟨hn,law.2 c h⟩⟩

theorem destination {m : Load} {p initial : Nat} {history : List Sample} {c : Credit}
    (done : run m p initial history = some c) :
    (m (p+8) = 0 ∧ c = .zero) ∨ (m (p+8) ≠ 0 ∧
      ((∃ old, old ≠ closed ∧ c = .retained (m p+16) old (m (p+8))) ∨
        c = .returned (m (m p+8)) (m (p+8)))) :=
  (single m (m p) (m (p+8)) initial history).2 c done

theorem charge {m : Load} {p initial : Nat} {history : List Sample} {c : Credit}
    (done : (dropCharge m p initial history).outcome = some c) :
    (m (p+8) = 0 ∧ c = .zero) ∨
    (m (p+8) ≠ 0 ∧ targets (m (p+16)+16) (m (m (p+16)+8)) (m (p+8)) c) :=
  (single m (m (p+16)) (m (p+8)) initial history).2 c done

theorem empty (m : Load) (p initial : Nat) (history : List Sample) (zero : m (p+8) = 0) :
    dropReservation m p initial history = ⟨[],some .zero⟩ := by
  change refund m (m p) (m (p+8)) initial history = _
  rw [zero]; rfl

theorem observedClosed (m : Load) (route bytes : Nat) (history : List Sample)
    (nz : bytes ≠ 0) :
    refund m route bytes closed history =
      prepend (.acquire (route+16) closed) (give (m (route+8)) bytes) := by
  simp only [refund,nz,↓reduceIte]
  rw [loop.eq_def]; simp [code]

theorem retry (bank pool bytes held seen : Nat) (history : List Sample) (active : held ≠ closed) :
    loop bank pool bytes held (⟨seen,false⟩ :: history) =
      prepend (.miss bank held ((held+bytes)%modulus) seen)
        (loop bank pool bytes seen history) := by
  rw [loop]; simp only [active,↓reduceIte]; rfl

theorem publish (m : Load) (route bytes held : Nat) (history : List Sample)
    (nz : bytes ≠ 0) (active : held ≠ closed) :
    refund m route bytes held (⟨held,true⟩ :: history) =
      ⟨[.acquire (route+16) held,.publish (route+16) held ((held+bytes)%modulus)],
        some (.retained (route+16) held bytes)⟩ := by
  simp only [refund,nz,↓reduceIte]
  rw [loop.eq_def]
  simp [active,prepend,code]

/-- The nonzero control charge remains in the pool while an attempt is
open. The increment cannot wrap or manufacture the closing sentinel. -/
theorem room (held bytes control reserved : Nat) (nonzero : 0 < control)
    (owned : held+bytes+control ≤ reserved) (bounded : reserved ≤ closed) :
    (held+bytes)%modulus = held+bytes ∧ held+bytes < closed := by
  have small : held+bytes < closed := by omega
  exact ⟨Nat.mod_eq_of_lt (Nat.lt_trans small (by decide : closed < modulus)),small⟩

def sub64 (old bytes : Nat) := (old + modulus - bytes) % modulus

theorem enough (old bytes : Nat) (held : bytes ≤ old) (bound : old < modulus) :
    sub64 old bytes = old-bytes := by
  unfold sub64
  rw [show old + modulus - bytes = old - bytes + modulus by omega, Nat.add_mod_right]
  exact Nat.mod_eq_of_lt (by omega)

/-- RetainedAttemptCredits::drop exchanges the credits before checking zero. -/
def close (m : Load) (route held : Nat) : Trace :=
  prepend (.exchange (route+code.credits) held closed)
    (if held = 0 then ⟨[],some .zero⟩ else give (m (route+code.pool)) held)

def returnedBytes (t : Trace) := (t.events.map fun e => match e with
  | .subtract _ bytes => bytes
  | _ => 0).sum

theorem closedBytes (m : Load) (route held : Nat) : returnedBytes (close m route held) = held := by
  by_cases zero : held = 0
  · subst held; rfl
  · simp [returnedBytes,close,zero,prepend,give]

/-- Two adjacent linearization orders. In the first, the exchange reads
the successful deposit. In the second, the failed comparison reads the
exchange's sentinel. Other threads may have run before either pair. -/
theorem orders (m : Load) (route held bytes : Nat) (nz : bytes ≠ 0)
    (fit : held+bytes < closed) :
    let first := refund m route bytes held [⟨held,true⟩]
    let second := refund m route bytes held [⟨closed,false⟩]
    returnedBytes first + returnedBytes (close m route ((held+bytes)%modulus)) = held+bytes ∧
    returnedBytes (close m route held) + returnedBytes second = held+bytes ∧
    second.outcome = some (.returned (m (route+8)) bytes) := by
  have active : held ≠ closed := by omega
  have fits : held + bytes < modulus := Nat.lt_trans fit (by decide : closed < modulus)
  dsimp only
  rw [publish m route bytes held [] nz active,closedBytes,closedBytes,Nat.mod_eq_of_lt fits]
  simp only [refund,nz,↓reduceIte]
  rw [retry _ _ _ _ _ _ active,loop]
  simp [prepend,give,returnedBytes,code]

/-- The pointer compared with the TLS records is Arc base + 16. -/
inductive Wake where
  | pending (address : Nat)
  | released (notification : Nat) (poison : Bool)
  deriving DecidableEq

def scan (m : Load) (target head : Nat) : Nat → Option Wake
  | 0 => none
  | fuel+1 =>
    if head = 0 then some (.released target false)
    else if m head = target then some (.pending (head+code.pending))
    else scan m target (m (head+code.previous)) fuel

inductive Chain (m : Load) : Nat → List Nat → Prop where
  | nil : Chain m 0 []
  | next {node rest} : node ≠ 0 → Chain m (m (node+8)) rest → Chain m node (node :: rest)

/-- Notify only the innermost matching scope. Otherwise tag zero enters
SignalAfterRelease::drop and supplies false to released. -/
theorem notification (m : Load) (pool head : Nat) (nodes : List Nat)
    (chain : Chain m head nodes) :
    scan m (pool+16) head (nodes.length+1) =
      some (match nodes.find? (fun n => m n == pool+16) with
        | none => .released (pool+16) false
        | some n => .pending (n+16)) := by
  induction chain with
  | nil => rfl
  | @next node rest live _ ih =>
    rw [List.length_cons, scan, List.find?_cons]
    simp only [live,↓reduceIte]
    by_cases eq : m node = pool+16
    · simp [eq,code]
    · simp only [eq,↓reduceIte,show (m node == pool+16) = false by simp [eq]]
      exact ih

/-- Unit 1 after mutex acquisition and poison recovery. Tag zero
enters expect_failed. Tag one advances the sequence with uadd.sat,
unlocks and calls unpark_before with the new cutoff. -/
inductive Capacity where
  | expectFailed
  | unpark (state cutoff : Nat)
  deriving DecidableEq

def capacity (m : Load) (notification guard : Nat) :=
  if m (guard+code.tag) = 1 then
    Capacity.unpark (m (notification+8)) (min (m (guard+code.sequence)+1) closed)
  else .expectFailed

theorem notified (m : Load) (pool guard : Nat) (present : m (guard+16) = 1) :
    capacity m (pool+16) guard =
      .unpark (m (pool+16+8)) (min (m (guard+24)+1) closed) := by
  simp [capacity,code,present]

theorem noSequence (m : Load) (pool guard : Nat) (absent : m (guard+16) = 0) :
    capacity m (pool+16) guard = .expectFailed := by
  simp [capacity,code,absent]

#print axioms loopLaw
#print axioms single
#print axioms destination
#print axioms charge
#print axioms empty
#print axioms observedClosed
#print axioms retry
#print axioms publish
#print axioms room
#print axioms enough
#print axioms closedBytes
#print axioms orders
#print axioms notification
#print axioms notified
#print axioms noSequence
end Fastpq.Security.DeployRefund
