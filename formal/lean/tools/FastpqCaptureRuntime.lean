import FastpqTransitionRefund
import FastpqPortKey

/-! Byte ownership before a funded row enters the sort. A failed frame can
leave a split charge, a live allocation, or neither. Locals drop in reverse
order on early return. Once a row enters the buffer, field order applies.
The model takes codec measurements, emitted chunks and allocator outcomes as
inputs. It accounts for the nested buffers after row-array allocation and
projects away non-frame checks, outer storage and unrelated allocations. -/
-- Rust: crates/fastpq_prover/src/gadgets/public_transfer_statement/execution_effect/funded_preparation.rs::fn frame<
-- Rust: crates/fastpq_prover/src/gadgets/public_transfer_statement/execution_effect/funded_preparation.rs::fn build_rows(
-- Rust: crates/iroha_allocation/src/allocation/buffer.rs::pub fn from_reservation(
-- Rust: crates/iroha_allocation/src/allocation/buffer.rs::pub fn append(
namespace Fastpq.Security.CaptureRuntime
open NoritoProof (Bytes)
open TransitionWire (Transition Operation)
open TransitionStorage
set_option maxHeartbeats 1200000
set_option maxRecDepth 8192

structure Codec where
  measured : Option Nat
  grant : Bool
  chunks : List Bytes
  finished : Bool

structure Field where
  label : Slot
  leader : Bytes
  limit : Nat
  codec : Codec

def Field.bytes (f : Field) := f.leader ++ f.codec.chunks.flatten

def Field.Valid (f : Field) :=
  f.codec.measured = some f.codec.chunks.flatten.length ∧ f.codec.finished = true ∧
  f.bytes.length ≤ f.limit ∧ f.bytes.length < 2^63 ∧
  (f.bytes.length = 0 ∨ f.codec.grant = true)

/-- Each append checks capacity against the initialized prefix before
copying the entire chunk. -/
def append (cap : Nat) (init : Bytes) : List Bytes → Option Bytes
  | [] => some init
  | chunk :: more =>
    if chunk.length > cap - init.length then none
    else append cap (init ++ chunk) more

theorem appended {n : Nat} {bs dest : Bytes} {chunks : List Bytes} (size : bs.length ≤ n) :
    append n bs chunks = some dest ↔
      dest = bs ++ chunks.flatten ∧ dest.length ≤ n := by
  induction chunks generalizing bs with
  | nil => simp [append,eq_comm]; grind
  | cons x xs ih =>
    rw [append,List.flatten_cons,← List.append_assoc]
    split
    · simp only [reduceCtorEq,false_iff]
      rintro ⟨rfl,h⟩
      simp only [List.length_append] at h
      omega
    · exact ih (by rw [List.length_append];omega)

inductive Error where
  | measure | overflow | limit | allocation (reason : Failure) | writer | short
  deriving DecidableEq

inductive Outcome (α : Type) where
  | done (a : α) (left : Nat)
  | refused (slot : Slot) (reason : Error) (left : Nat) (events : List Event)

def backing (pool : Nat) (f : Field) (n : Nat) : Ticket := ⟨pool,f.label,n,1⟩

def frame (pool credits : Nat) (f : Field) : Outcome Charged :=
  let fail := Outcome.refused (α := Charged) f.label
  match f.codec.measured with
  | none => fail .measure credits []
  | some n =>
    let needed := f.leader.length + n
    let ticket := backing pool f needed
    if 2^64 ≤ needed then fail .overflow credits []
    else if f.limit < needed then fail .limit credits []
    else match reserve ticket credits f.codec.grant with
      | .failed reason left events => fail (.allocation reason) left events
      | .ready _ left =>
        match append needed [] (f.leader :: f.codec.chunks) with
        | none => fail .writer left (close ticket)
        | some data =>
          if !f.codec.finished then fail .writer left (close ticket)
          else if data.length ≠ needed then fail .short left (close ticket)
          else .done ⟨⟨data,ticket⟩,ticket⟩ left

variable {pool credits left : Nat} {f : Field} {b : Charged}
    {atSlot : Slot} {reason : Error} {events : List Event}

theorem framed : frame pool credits f = .done b left ↔
    f.Valid ∧ b = buffer pool f.label f.bytes ∧ left + f.bytes.length = credits := by
  have written (n : Nat) (bytes : Bytes) :
      append n [] (f.leader :: f.codec.chunks) = some bytes ↔
        bytes = f.bytes ∧ bytes.length ≤ n := appended (Nat.zero_le _)
  constructor
  · intro ok
    unfold frame at ok
    dsimp only at ok
    split at ok
    · contradiction
    next n measured =>
      split at ok
      · contradiction
      split at ok
      · contradiction
      split at ok
      · contradiction
      next saved =>
        obtain ⟨layout,fit,given,rem⟩ := reserve_iff.mp saved
        simp only [backing] at layout fit given rem
        split at ok
        · contradiction
        next bytes out =>
          have eq := ((written _ _).mp out).1
          subst bytes
          split at ok
          · contradiction
          split at ok
          · contradiction
          next done same =>
            have size := Decidable.of_not_not same
            have counted : f.codec.chunks.flatten.length = n := by
              simp only [Field.bytes,List.length_append] at size
              omega
            cases ok
            refine ⟨⟨by rw [counted];exact measured,by simpa using done,
              by omega,by omega,by rw [size];exact given⟩,?_,by omega⟩
            simp only [buffer,backing,size]
  · rintro ⟨⟨measured,finished,bound,layout,given⟩,rfl,account⟩
    have len : f.leader.length + f.codec.chunks.flatten.length = f.bytes.length :=
      (List.length_append).symm
    have pass : reserve (backing pool f f.bytes.length) credits f.codec.grant = .ready () left :=
      reserve_iff.mpr ⟨layout,by simp only [backing];omega,given,by simp only [backing];omega⟩
    have out := (written f.bytes.length f.bytes).mpr ⟨rfl,Nat.le_refl _⟩
    simp only [frame,measured,len,show ¬ 2^64 ≤ f.bytes.length by omega,
      Nat.not_lt_of_ge bound,↓reduceIte,pass,out,finished,Bool.not_true,reduceCtorEq,
      ne_eq,not_true_eq_false]
    rfl

def Partial (pool : Nat) (f : Field) (credits left : Nat) (reason : Error) (events : List Event) :=
  (events = [] ∧ left = credits ∧ reason ≠ .allocation .allocator ∧
    reason ≠ .writer ∧ reason ≠ .short) ∨
  ∃ n, f.codec.measured = some n ∧
    let t := backing pool f (f.leader.length + n)
    left + t.bytes = credits ∧
    ((reason = .allocation .allocator ∧ events = [.refund t]) ∨
      ((reason = .writer ∨ reason = .short) ∧ events = close t))

theorem refused (stop : frame pool credits f = .refused atSlot reason left events) :
    atSlot = f.label ∧ Partial pool f credits left reason events ∧
      left + returned events = credits := by
  unfold frame at stop
  dsimp only at stop
  split at stop
  · cases stop; exact ⟨rfl,.inl ⟨rfl,rfl,by decide,by decide,by decide⟩,rfl⟩
  next n h =>
    split at stop
    · cases stop; exact ⟨rfl,.inl ⟨rfl,rfl,by decide,by decide,by decide⟩,rfl⟩
    split at stop
    · cases stop; exact ⟨rfl,.inl ⟨rfl,rfl,by decide,by decide,by decide⟩,rfl⟩
    split at stop
    · next bad =>
      obtain ⟨total,hb⟩ := reserve_failure bad
      cases stop
      refine ⟨rfl,?_,total⟩
      rcases hb with ⟨rfl,rfl,_⟩|⟨rfl,rfl,no⟩
      · exact .inr ⟨n,h,by simpa [returned] using total,.inl ⟨rfl,rfl⟩⟩
      · exact .inl ⟨rfl,rfl,by simpa using no,by simp,by simp⟩
    next pass =>
      obtain ⟨_,fit,_,rem⟩ := reserve_iff.mp pass
      split at stop
      · cases stop;exact ⟨rfl,.inr ⟨n,h,by omega,.inr ⟨.inl rfl,rfl⟩⟩,
          by simp only [close,returned];omega⟩
      split at stop
      · cases stop;exact ⟨rfl,.inr ⟨n,h,by omega,.inr ⟨.inl rfl,rfl⟩⟩,
          by simp only [close,returned];omega⟩
      split at stop
      · cases stop;exact ⟨rfl,.inr ⟨n,h,by omega,.inr ⟨.inr rfl,rfl⟩⟩,
          by simp only [close,returned];omega⟩
      contradiction

structure Leg where
  key : Codec
  pre : Codec
  post : Codec
  operation : Operation

def key (cap i : Nat) (x : Leg) : Field := ⟨.key i, PortKey.domain,cap,x.key⟩
def pre (i : Nat) (x : Leg) : Field := ⟨.pre i,[],512,x.pre⟩
def post (i : Nat) (x : Leg) : Field := ⟨.post i,[],512,x.post⟩

def transition (x : Leg) : Transition :=
  ⟨PortKey.domain ++ x.key.chunks.flatten,x.pre.chunks.flatten,x.post.chunks.flatten,x.operation⟩

def Valid (cap : Nat) (x : Leg) :=
  (key cap 0 x).Valid ∧ (pre 0 x).Valid ∧ (post 0 x).Valid

def cost (x : Leg) :=
  (transition x).key.length + (transition x).pre.length + (transition x).post.length

/-- Early returns drop already initialized local variables in reverse
order. The caller still owns the older rows in the outer buffer. -/
def make (pool cap i credits : Nat) (x : Leg) : Outcome Input :=
  match frame pool credits (key cap i x) with
  | .refused slot e r es => .refused slot e r es
  | .done k r => match frame pool r (pre i x) with
    | .refused slot e s es => .refused slot e s (es ++ close k.charge)
    | .done a s => match frame pool s (post i x) with
      | .refused slot e t es => .refused slot e t (es ++ close a.charge ++ close k.charge)
      | .done b t => .done ⟨k,a,b,x.operation⟩ t

variable {cap i : Nat} {x : Leg} {u : Input}

theorem made : make pool cap i credits x = .done u left ↔
    Valid cap x ∧ u = input pool (transition x,i) ∧ left + cost x = credits := by
  have total : cost x = (key cap i x).bytes.length + (pre i x).bytes.length +
      (post i x).bytes.length := rfl
  constructor
  · intro ok
    unfold make at ok
    split at ok
    · contradiction
    next first =>
      split at ok
      · contradiction
      next second =>
        split at ok
        · contradiction
        next third =>
          obtain ⟨h1,rfl,n1⟩ := framed.mp first
          obtain ⟨h2,rfl,n2⟩ := framed.mp second
          obtain ⟨h3,rfl,n3⟩ := framed.mp third
          cases ok
          exact ⟨⟨h1,h2,h3⟩,rfl,by omega⟩
  · rintro ⟨⟨h1,h2,h3⟩,rfl,rem⟩
    let a := pre i x
    let b := post i x
    let k := key cap i x
    have first : frame pool credits k =
        .done (buffer pool k.label k.bytes) (left + b.bytes.length + a.bytes.length) :=
      framed.mpr ⟨h1,rfl,by dsimp only [k,a,b]; omega⟩
    have second : frame pool (left + b.bytes.length + a.bytes.length) a =
        .done (buffer pool a.label a.bytes) (left + b.bytes.length) :=
      framed.mpr ⟨h2,rfl,rfl⟩
    have third : frame pool (left + b.bytes.length) b =
        .done (buffer pool b.label b.bytes) left :=
      framed.mpr ⟨h3,rfl,rfl⟩
    dsimp only [k,a,b] at first second third
    simp only [make,first,second,third]
    rfl

/-- Dropping the failed frame comes first. In particular an allocator
refusal refunds only the split charge, without releasing a missing Vec. -/
def LocalFailure (pool cap i credits : Nat) (x : Leg) (s : Slot) (e : Error)
    (left : Nat) (events : List Event) :=
  let u := input pool (transition x,i)
  ∃ localEvents,
    (s = .key i ∧ Partial pool (key cap i x) credits left e localEvents ∧ events = localEvents) ∨
    (s = .pre i ∧ (key cap i x).Valid ∧
      Partial pool (pre i x) (credits - u.key.charge.bytes) left e localEvents ∧
      events = localEvents ++ close u.key.charge) ∨
    (s = .post i ∧ (key cap i x).Valid ∧ (pre i x).Valid ∧
      Partial pool (post i x) (credits - u.key.charge.bytes - u.pre.charge.bytes) left e localEvents ∧
      events = localEvents ++ close u.pre.charge ++ close u.key.charge)

private theorem release_bytes (pool : Nat) (f : Field) :
    returned (close (buffer pool f.label f.bytes).charge) = f.bytes.length := by
  simp [close,returned,buffer]

theorem local_failure (failed : make pool cap i credits x = .refused atSlot reason left events) :
    LocalFailure pool cap i credits x atSlot reason left events ∧
      left + returned events = credits := by
  unfold make at failed
  split at failed
  · next bad =>
    cases failed
    obtain ⟨s,h,r⟩ := refused bad
    exact ⟨⟨_,.inl ⟨s,h,rfl⟩⟩,r⟩
  next k one =>
    obtain ⟨h1,rfl,r1⟩ := framed.mp one
    have n1 : credits - (input pool (transition x,i)).key.charge.bytes = k := by
      change credits - (key cap i x).bytes.length = k
      omega
    split at failed
    · next bad =>
      cases failed
      obtain ⟨s,h,r⟩ := refused bad
      refine ⟨⟨_,.inr (.inl ⟨s,h1,?_,rfl⟩)⟩,?_⟩
      · rw [n1];exact h
      · rw [returned_append,release_bytes];omega
    next a two =>
      obtain ⟨h2,rfl,r2⟩ := framed.mp two
      have n2 : k - (input pool (transition x,i)).pre.charge.bytes = a := by
        change k - (pre i x).bytes.length = a
        omega
      split at failed
      · next bad =>
        cases failed
        obtain ⟨s,h,r⟩ := refused bad
        refine ⟨⟨_,.inr (.inr ⟨s,h1,h2,?_,rfl⟩)⟩,?_⟩
        · rw [n1,n2];exact h
        · rw [returned_append,returned_append,release_bytes,release_bytes];omega
      contradiction

/-- The outer preallocated array has one slot per leg. Its own allocation
and release are outside this nested-buffer projection. -/
def build (pool cap i credits : Nat) (acc : List Input) : List Leg → Outcome (List Input)
  | [] => .done acc credits
  | x :: xs => match make pool cap i credits x with
    | .done next rem => build pool cap (i+1) rem (acc ++ [next]) xs
    | .refused slot e rem es => .refused slot e rem (es ++ acc.flatMap dropInput)

def owners (pool i : Nat) (xs : List Leg) :=
  ((xs.map transition).zipIdx i).map (input pool)

def demand (xs : List Leg) := nesting (xs.map transition)

private theorem charge (x : Leg) (xs : List Leg) :
    demand (x::xs) = cost x + demand xs := by
  simp only [demand,nesting,cost,List.map_cons,List.sum_cons]

variable {xs : List Leg} {acc result : List Input}

theorem built : build pool cap i credits acc xs = .done result left ↔
    (∀ x ∈ xs, Valid cap x) ∧ result = acc ++ owners pool i xs ∧
      left + demand xs = credits := by
  induction xs generalizing acc credits i with
  | nil => simp [build,owners,demand,nesting,eq_comm]
  | cons x xs ih =>
    have own : owners pool i (x :: xs) =
        input pool (transition x,i) :: owners pool (i+1) xs := rfl
    rw [build,own,charge]
    constructor
    · intro ok
      split at ok
      · next good =>
        obtain ⟨hx,rfl,first⟩ := made.mp good
        obtain ⟨h,rfl,rest⟩ := ih.mp ok
        exact ⟨List.forall_mem_cons.mpr ⟨hx,h⟩,by simp,by omega⟩
      contradiction
    · rintro ⟨all,rfl,bill⟩
      obtain ⟨hx,h⟩ := List.forall_mem_cons.mp all
      have ok : make pool cap i credits x =
          .done (input pool (transition x,i)) (left + demand xs) :=
        made.mpr ⟨hx,rfl,by omega⟩
      simp only [ok]
      exact ih.mpr ⟨h,by simp,rfl⟩

private theorem interrupted
    (bad : build pool cap i credits acc xs = .refused atSlot reason left events) :
    ∃ prior current later rem localEvents,
      xs = prior ++ current :: later ∧ (∀ y ∈ prior, Valid cap y) ∧
      rem + demand prior = credits ∧
      LocalFailure pool cap (i + prior.length) rem current atSlot reason left localEvents ∧
      left + returned localEvents = rem ∧
      events = localEvents ++ (acc ++ owners pool i prior).flatMap dropInput := by
  induction xs generalizing acc credits i with
  | nil => contradiction
  | cons x xs ih =>
    rw [build] at bad
    split at bad
    · next good =>
      obtain ⟨hx,rfl,bill⟩ := made.mp good
      obtain ⟨ys,y,tail,r,es,rfl,h,charged,why,refund,order⟩ := ih bad
      refine ⟨x::ys,y,tail,r,es,rfl,List.forall_mem_cons.mpr ⟨hx,h⟩,?_,?_,refund,?_⟩
      · rw [charge]; omega
      · rw [List.length_cons,show i + (ys.length+1) = i+1+ys.length by omega]
        exact why
      · change events = es ++
          (acc ++ (input pool (transition x,i) :: owners pool (i+1) ys)).flatMap dropInput
        simpa only [List.append_assoc,List.cons_append,List.nil_append] using order
    · next stop =>
      cases bad
      obtain ⟨error,bill⟩ := local_failure stop
      exact ⟨[],x,xs,credits,_,rfl,by simp,rfl,error,bill,by simp [owners]⟩

/-- The first refused leg determines every nested cleanup event. Older
rows drop only after the failed leg's local owners. Unspent parent credit
plus all refunds recovers exactly the original budget, including a null
allocator return after a successful split. -/
theorem failure
    (bad : build pool cap 0 credits [] xs = .refused atSlot reason left events) :
    left + returned events = credits ∧
    ∃ prior current later rem localEvents,
      xs = prior ++ current :: later ∧ (∀ y ∈ prior, Valid cap y) ∧
      rem + demand prior = credits ∧
      LocalFailure pool cap prior.length rem current atSlot reason left localEvents ∧
      events = localEvents ++ drainRest pool 0 (prior.map transition) := by
  obtain ⟨ys,y,tail,r,es,eq,h,bill,why,total,order⟩ := interrupted bad
  rw [Nat.zero_add] at why
  change events = es ++ drainRest pool 0 (ys.map transition) at order
  refine ⟨?_,ys,y,tail,r,es,eq,h,bill,why,order⟩
  rw [order,returned_append,drain_refund]
  unfold demand at bill
  omega

/-- Every live byte vector drops immediately before refunding its original
charge. A null allocator reply has one leading refund with no vector. -/
def Paired (pool : Nat) (slot : Slot) (e : Error) (es : List Event) :=
  ∃ ts : List Ticket,
    if e = .allocation .allocator then
      ∃ n, es = .refund ⟨pool,slot,n,1⟩ :: ts.flatMap close
    else es = ts.flatMap close

private theorem chain {es : List Event} (ok : Paired pool atSlot reason es) (ts : List Ticket) :
    Paired pool atSlot reason (es ++ ts.flatMap close) := by
  obtain ⟨first,h⟩ := ok
  refine ⟨first ++ ts,?_⟩
  rw [List.flatMap_append]
  split at h
  · next bad =>
    obtain ⟨n,rfl⟩ := h
    split
    · exact ⟨n,rfl⟩
    · contradiction
  · next good =>
    split
    · contradiction
    · rw [h]

private theorem pair_frame (h : Partial pool f credits left reason events) :
    Paired pool f.label reason events := by
  rcases h with ⟨rfl,_,no,_,_⟩|⟨n,_,_,h⟩
  · exact ⟨[],by split <;> first | contradiction | rfl⟩
  · rcases h with ⟨rfl,rfl⟩|⟨h,rfl⟩
    · exact ⟨[],by simp only [↓reduceIte];exact ⟨f.leader.length+n,rfl⟩⟩
    · refine ⟨[backing pool f (f.leader.length+n)],?_⟩
      rcases h with rfl|rfl <;> rfl

private theorem pair_local
    (h : LocalFailure pool cap i credits x atSlot reason left events) :
    Paired pool atSlot reason events := by
  obtain ⟨es,h⟩ := h
  let u := input pool (transition x,i)
  rcases h with ⟨rfl,p,rfl⟩|⟨rfl,_,p,rfl⟩|⟨rfl,_,_,p,rfl⟩
  · exact pair_frame p
  · exact chain (pair_frame p) [u.key.charge]
  · exact chain (chain (pair_frame p) [u.pre.charge]) [u.key.charge]

private theorem dropped (pool i : Nat) (ys : List Transition) :
    drainRest pool i ys = (packed pool ys.length (ys.zipIdx i)).ledger.flatMap close := by
  induction ys generalizing i with
  | nil => rfl
  | cons y ys ih =>
    let u := input pool (y,i)
    change dropInput u ++ drainRest pool (i+1) ys =
      (originals (row pool (y,i)) ++
        (packed pool ys.length (ys.zipIdx (i+1))).ledger).flatMap close
    rw [ih,List.flatMap_append]
    rfl

theorem paired (bad : build pool cap 0 credits [] xs = .refused atSlot reason left events) :
    Paired pool atSlot reason events := by
  obtain ⟨_,ys,_,_,_,_,_,_,_,localFail,order⟩ := failure bad
  rw [order,dropped]
  exact chain (pair_local localFail) _

private theorem total {xs ys : List Nat} (p : xs.Perm ys) : xs.sum = ys.sum := by
  induction p with
  | nil => rfl
  | cons _ _ ih => rw [List.sum_cons,List.sum_cons,ih]
  | swap a b xs => simp only [List.sum_cons];omega
  | trans _ _ ih₁ ih₂ => exact ih₁.trans ih₂

open TransitionRefund (State run Action claims release closed)

/-- The failed attempt can retire at any cut among the actual refunds,
the unused remainder and unrelated live charges. The proof constructs
a final state for every such placement of the closing swap. -/
theorem recover {control : Nat} {s : State}
    (bad : build pool cap 0 credits [] xs = .refused atSlot reason left events)
    (valid : TransitionRefund.Valid control s) (active : s.word ≠ closed)
    (outside before after : List Nat) (live : s.live = outside.sum + credits)
    (order : (before ++ after).Perm (outside ++ left :: claims events)) :
    ∃ u, run s (before.map Action.drop ++ .close :: after.map Action.drop) = some u ∧
      TransitionRefund.Valid control u ∧ u.word = closed ∧ u.live = 0 ∧
      u.pending ≤ u.reserved ∧ (release u u.pending).reserved = control + u.other := by
  apply TransitionRefund.any_cut valid active
  rw [total order,List.sum_append,List.sum_cons,TransitionRefund.claims_sum,(failure bad).1,live]

end Fastpq.Security.CaptureRuntime
