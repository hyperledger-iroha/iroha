import FastpqTransitionWire

/-! Ownership of funded execution-effect transitions. The two outer buffers
are allocated from the same reservation. Rows already own three charged
byte vectors when they reach Transitions::push. Slot labels distinguish
allocations even when two rows have identical bytes. They record logical
ownership, not native addresses. A release event denotes dropping a Vec,
including the empty case where no allocator call is made. -/

-- Rust: crates/fastpq_prover/src/gadgets/public_transfer_statement/execution_effect/funded_preparation.rs::pub(super) struct Transitions {
-- Rust: crates/iroha_allocation/src/allocation/buffer.rs::pub fn from_reservation(
-- Rust: crates/iroha_allocation/src/allocation/buffer.rs::pub unsafe fn into_allocation_parts(
-- Rust: crates/iroha_allocation/src/allocation/buffer.rs::pub fn push_reserved(
-- Rust: crates/iroha_allocation/src/lib.rs::pub fn try_split(
namespace Fastpq.Security.TransitionStorage
open NoritoProof (Bytes)
open TransitionWire (Transition Operation)
set_option maxHeartbeats 1700000
set_option maxRecDepth 8192

inductive Slot where
  | values | ledger
  | key (i : Nat) | pre (i : Nat) | post (i : Nat)
  deriving DecidableEq

structure Ticket where
  pool : Nat
  slot : Slot
  bytes : Nat
  alignment : Nat
  deriving DecidableEq

inductive Event where
  | release (allocation : Ticket)
  | refund (charge : Ticket)
  deriving DecidableEq

def close (t : Ticket) := [Event.release t,.refund t]

/-- Size and alignment of the 64-bit Rust layouts. The operation field
occupies 80 bytes, including space for variants outside this path. -/
def valueTicket (pool count : Nat) : Ticket := ⟨pool,.values,152 * count,8⟩
def ledgerTicket (pool count : Nat) : Ticket := ⟨pool,.ledger,24 * (3 * count),8⟩

structure VectorOwner where
  data : Bytes
  original : Ticket

structure Charged where
  vector : VectorOwner
  charge : Ticket

def buffer (pool : Nat) (slot : Slot) (data : Bytes) : Charged :=
  let t : Ticket := ⟨pool,slot,data.length,1⟩
  ⟨⟨data,t⟩,t⟩

def intoParts (b : Charged) := (b.vector,b.charge)

structure Input where
  key : Charged
  pre : Charged
  post : Charged
  op : Operation

structure Row where
  key : VectorOwner
  pre : VectorOwner
  post : VectorOwner
  op : Operation

def Row.data (x : Row) : Transition := ⟨x.key.data,x.pre.data,x.post.data,x.op⟩
def originals (x : Row) := [x.key.original,x.pre.original,x.post.original]

def input (pool : Nat) (x : Transition × Nat) : Input :=
  ⟨buffer pool (.key x.2) x.1.key,buffer pool (.pre x.2) x.1.pre,
    buffer pool (.post x.2) x.1.post,x.1.operation⟩

def split (r : Input) : Row × List Ticket :=
  let (key,a) := intoParts r.key
  let (pre,b) := intoParts r.pre
  let (post,c) := intoParts r.post
  (⟨key,pre,post,r.op⟩,[a,b,c])

def row (pool : Nat) (x : Transition × Nat) := (split (input pool x)).1

theorem parts (pool : Nat) (x : Transition × Nat) :
    (row pool x).data = x.1 ∧
    (split (input pool x)).2 = originals (row pool x) := ⟨rfl,rfl⟩

structure Store where
  capacity : Nat
  values : List Row
  ledger : List Ticket
  outer : Ticket
  charges : Ticket

def Store.data (s : Store) := s.values.map Row.data

def packed (pool count : Nat) (xs : List (Transition × Nat)) : Store :=
  let rows := xs.map (row pool)
  ⟨count,rows,rows.flatMap originals,valueTicket pool count,ledgerTicket pool count⟩

def store (pool count : Nat) (xs : List Transition) := packed pool count xs.zipIdx

inductive Failure where
  | layout | insufficient | allocator
  deriving DecidableEq

inductive Result (α : Type) where
  | failed (reason : Failure) (remaining : Nat) (events : List Event)
  | ready (owner : α) (remaining : Nat)

/-- Layout and credit failures do not consume any credit. A null
allocator result refunds the split charge to its pool, leaving the
remaining reservation reduced. An empty layout bypasses allocation. -/
def reserve (t : Ticket) (credits : Nat) (grant : Bool) : Result Unit :=
  if 2^63 ≤ t.bytes then .failed .layout credits []
  else if credits < t.bytes then .failed .insufficient credits []
  else if t.bytes = 0 ∨ grant = true then .ready () (credits - t.bytes)
  else .failed .allocator (credits - t.bytes) [.refund t]

def new (pool count credits : Nat) (valueGrant ledgerGrant : Bool) : Result Store :=
  let v := valueTicket pool count
  match reserve v credits valueGrant with
  | .failed reason left events => .failed reason left events
  | .ready _ left =>
    if 2^64 ≤ 3 * count then .failed .layout left (close v)
    else match reserve (ledgerTicket pool count) left ledgerGrant with
    | .failed reason rem events => .failed reason rem (events ++ close v)
    | .ready _ rem => .ready (store pool count []) rem

def Fits (count credits : Nat) (valueGrant ledgerGrant : Bool) :=
  152 * count < 2^63 ∧ 224 * count ≤ credits ∧
    (count = 0 ∨ valueGrant = true ∧ ledgerGrant = true)

variable {pool count credits left : Nat} {v g : Bool} {s : Store}

theorem reserve_iff {t : Ticket} : reserve t credits g = .ready () left ↔
    t.bytes < 2^63 ∧ t.bytes ≤ credits ∧ (t.bytes = 0 ∨ g = true) ∧
      left = credits - t.bytes := by
  unfold reserve
  split
  · exact ⟨fun _ => by contradiction,fun _ => by omega⟩
  split
  · exact ⟨fun _ => by contradiction,fun _ => by omega⟩
  split
  · next pass =>
    exact ⟨fun eq => ⟨by omega,by omega,pass,(Result.ready.inj eq).2.symm⟩,
      by rintro ⟨_,_,_,rfl⟩;rfl⟩
  · next fail => exact ⟨fun _ => by contradiction,fun h => (fail h.2.2.1).elim⟩

theorem new_iff : new pool count credits v g = .ready s left ↔
    Fits count credits v g ∧ s = store pool count [] ∧ left = credits - 224 * count := by
  constructor
  · intro pass
    unfold new at pass
    dsimp only at pass
    split at pass
    · contradiction
    next first =>
      split at pass
      · contradiction
      split at pass
      · contradiction
      next second =>
        have hv := reserve_iff.mp first
        have hg := reserve_iff.mp second
        simp only [valueTicket,ledgerTicket] at hv hg
        cases pass
        refine ⟨⟨hv.1,by omega,?_⟩,rfl,by omega⟩
        by_cases z : count = 0
        · exact .inl z
        exact .inr ⟨hv.2.2.1.resolve_left (by omega),hg.2.2.1.resolve_left (by omega)⟩
  · rintro ⟨⟨size,room,given⟩,rfl,rfl⟩
    have first : reserve (valueTicket pool count) credits v = .ready () (credits - 152 * count) := by
      apply reserve_iff.mpr
      refine ⟨size,by simp only [valueTicket]; omega,?_,rfl⟩
      rcases given with rfl|both
      · exact .inl rfl
      · exact .inr both.1
    have second : reserve (ledgerTicket pool count) (credits - 152 * count) g =
        .ready () (credits - 224 * count) := by
      apply reserve_iff.mpr
      simp only [ledgerTicket]
      refine ⟨by omega,by omega,?_,by omega⟩
      rcases given with rfl|both
      · exact .inl rfl
      · exact .inr both.2
    simp only [new,first,show ¬ 2^64 ≤ 3*count by omega,↓reduceIte,second]

def returned : List Event → Nat
  | [] => 0
  | .release _ :: es => returned es
  | .refund t :: es => t.bytes + returned es

theorem returned_append (xs ys : List Event) :
    returned (xs ++ ys) = returned xs + returned ys := by
  induction xs with
  | nil => simp [returned]
  | cons e xs ih => cases e <;> simp [returned,ih,Nat.add_assoc]

theorem reserve_failure {t : Ticket} {reason events}
    (h : reserve t credits g = .failed reason left events) :
    left + returned events = credits ∧
    ((reason = .allocator ∧ events = [.refund t] ∧ left = credits - t.bytes) ∨
      (events = [] ∧ left = credits ∧ reason ≠ .allocator)) := by
  unfold reserve at h
  split at h
  · cases h; simp [returned]
  split at h
  · cases h; simp [returned]
  split at h
  · contradiction
  cases h
  exact ⟨by simp only [returned];omega,.inl ⟨rfl,rfl,rfl⟩⟩

/-- If the second allocation fails, its split charge (if any) returns
before the first buffer is dropped. No successful first allocation is
charged against the parent's available remainder a second time. -/
theorem failure {reason events}
    (h : new pool count credits v g = .failed reason left events) :
    left + returned events = credits ∧
    (events = [] ∨ events = [.refund (valueTicket pool count)] ∨
      events = close (valueTicket pool count) ∨
      events = .refund (ledgerTicket pool count) :: close (valueTicket pool count)) := by
  unfold new at h
  dsimp only at h
  split at h
  · next first =>
    cases h
    obtain ⟨cost,failed⟩ := reserve_failure first
    exact ⟨cost,failed.elim (fun x => .inr (.inl x.2.1)) (fun x => .inl x.1)⟩
  next first =>
    obtain ⟨small,room,_,rem⟩ := reserve_iff.mp first
    split at h
    · simp only [valueTicket] at small;omega
    split at h
    · next second =>
      cases h
      obtain ⟨cost,failed⟩ := reserve_failure second
      refine ⟨?_,.inr (.inr ?_)⟩
      · rw [returned_append]
        simp only [close,returned]
        omega
      · rcases failed with h|h
        · rw [h.2.1];exact .inr rfl
        · rw [h.1];exact .inl rfl
    · contradiction

theorem insufficient (layout : 152 * count < 2^63) (short : credits < 224 * count) :
    ∃ rem events, new pool count credits true g = .failed .insufficient rem events ∧
      rem + returned events = credits := by
  by_cases low : credits < 152 * count
  · exact ⟨credits,[],by simp [new,reserve,valueTicket,low,Nat.not_le.mpr layout],rfl⟩
  have first := reserve_iff.mpr (show (valueTicket pool count).bytes < 2^63 ∧
      (valueTicket pool count).bytes ≤ credits ∧
      ((valueTicket pool count).bytes = 0 ∨ true = true) ∧
      credits - 152 * count = credits - (valueTicket pool count).bytes from
    ⟨layout,Nat.le_of_not_lt low,.inr rfl,rfl⟩)
  have second : reserve (ledgerTicket pool count) (credits - 152 * count) g =
      .failed .insufficient (credits - 152 * count) [] := by
    simp only [reserve,ledgerTicket,show ¬ 2^63 ≤ 24 * (3 * count) by omega,
      show credits - 152 * count < 24 * (3 * count) by omega,↓reduceIte]
  refine ⟨credits - 152 * count,close (valueTicket pool count),?_,?_⟩
  · simp only [new,first,second,show ¬ 2^64 ≤ 3 * count by omega,↓reduceIte,List.nil_append]
  · simp only [close,returned,valueTicket];omega

def pushReserved {α : Type} (cap : Nat) (xs : List α) (x : α) : Option (List α) :=
  if xs.length < cap then some (xs ++ [x]) else none

/-- Both capacity assertions precede extraction. Each push independently
checks the logical capacity, as in ChargedBuffer::push_reserved. -/
def push (s : Store) (r : Input) : Option Store := do
  let cap := 3 * s.capacity
  if s.values.length < s.capacity ∧ 3 ≤ cap - s.ledger.length then
    let (value,charges) := split r
    let [a,b,c] := charges | none
    let vs ← pushReserved s.capacity s.values value
    let ca ← pushReserved cap s.ledger a
    let cb ← pushReserved cap ca b
    let cc ← pushReserved cap cb c
    return {s with values := vs,ledger := cc}
  else none

def move (s : Store) : List Input → Option Store
  | [] => some s
  | r :: rs => (push s r).bind fun next => move next rs

theorem ledger_size (rows : List Row) : (rows.flatMap originals).length = 3 * rows.length := by
  induction rows with
  | nil => rfl
  | cons r rs ih =>
    rw [List.flatMap_cons,List.length_append,List.length_cons,ih]
    have : (originals r).length = 3 := rfl
    omega

theorem pushed (pool : Nat) (xs : List (Transition × Nat)) (x : Transition × Nat)
    (space : xs.length < count) :
    push (packed pool count xs) (input pool x) = some (packed pool count (xs ++ [x])) := by
  have h0 : 3 ≤ 3 * count - 3 * xs.length := by omega
  have h1 : 3 * xs.length < 3 * count := by omega
  have h2 : 3 * xs.length + 1 < 3 * count := by omega
  have h3 : 3 * xs.length + 1 + 1 < 3 * count := by omega
  simp only [push,packed,pushReserved,List.length_append,List.length_singleton,ledger_size,
    List.length_map,split,space,h0,h1,h2,h3,and_self,↓reduceIte,Option.bind_eq_bind,
    Option.bind_some,Option.pure_def,List.map_append,List.flatMap_append,List.map_cons,
    List.map_nil,List.flatMap_cons,List.flatMap_nil,List.append_nil]
  simp only [List.append_assoc,List.cons_append,
    List.nil_append]
  rfl

theorem moved (pool : Nat) (xs ys : List (Transition × Nat))
    (space : xs.length + ys.length ≤ count) :
    move (packed pool count xs) (ys.map (input pool)) = some (packed pool count (xs ++ ys)) := by
  induction ys generalizing xs with
  | nil => simp [move]
  | cons y ys ih =>
    rw [List.length_cons] at space
    rw [List.map_cons,move,pushed _ _ _ (by omega),Option.bind_some,
      ih _ (by simp only [List.length_append,List.length_singleton];omega)]
    simp

theorem staged (pool : Nat) (xs : List Transition) (space : xs.length ≤ count) :
    move (store pool count []) (xs.zipIdx.map (input pool)) = some (store pool count xs) := by
  exact moved pool [] xs.zipIdx (by simp [space])


theorem exhausted (pool : Nat) (xs : List Transition) (r : Input) :
    push (store pool xs.length xs) r = none := by
  simp [push,store,packed]

theorem data_eq (pool count : Nat) (xs : List Transition) : (store pool count xs).data = xs := by
  change (xs.zipIdx.map (row pool)).map Row.data = xs
  rw [List.map_map]
  exact List.zipIdx_map_fst 0 xs

theorem charges_eq (pool count : Nat) (xs : List Transition) :
    (store pool count xs).ledger.length = 3 * xs.length := by
  simp only [store,packed,ledger_size,List.length_map,List.length_zipIdx]

theorem source {xs : List Transition} {i : Nat} {t : Ticket}
    (mem : t ∈ (packed pool count (xs.zipIdx i)).ledger) :
    t.pool = pool ∧ t.alignment = 1 ∧
      ∃ k, i ≤ k ∧ k < i + xs.length ∧ (t.slot = .key k ∨ t.slot = .pre k ∨ t.slot = .post k) := by
  obtain ⟨r,occ,m⟩ := List.mem_flatMap.mp mem
  obtain ⟨x,h,rfl⟩ := List.mem_map.mp occ
  have lo := List.le_snd_of_mem_zipIdx h
  have hi := List.snd_lt_add_of_mem_zipIdx h
  simp only [originals,List.mem_cons,List.not_mem_nil,or_false] at m
  rcases m with rfl|rfl|rfl <;> refine ⟨rfl,rfl,x.2,lo,by omega,?_⟩
  · exact .inl rfl
  · exact .inr (.inl rfl)
  · exact .inr (.inr rfl)

theorem unique (pool count : Nat) (xs : List Transition) (i : Nat) :
    ((packed pool count (xs.zipIdx i)).ledger.map Ticket.slot).Nodup := by
  induction xs generalizing i with
  | nil => exact List.nodup_nil
  | cons x xs ih =>
    let tail := (packed pool count (xs.zipIdx (i+1))).ledger.map Ticket.slot
    have fresh : ∀ s ∈ tail, s ≠ .key i ∧ s ≠ .pre i ∧ s ≠ .post i := by
      intro s mem
      obtain ⟨t,m,rfl⟩ := List.mem_map.mp mem
      obtain ⟨_,_,k,lo,_,choice⟩ := source m
      have ne : k ≠ i := by omega
      rcases choice with h|h|h <;> simp [h,ne]
    change (Slot.key i :: Slot.pre i :: Slot.post i :: tail).Nodup
    have key : Slot.key i ∉ tail := fun m => (fresh _ m).1 rfl
    have pre : Slot.pre i ∉ tail := fun m => (fresh _ m).2.1 rfl
    have post : Slot.post i ∉ tail := fun m => (fresh _ m).2.2 rfl
    have rest : tail.Nodup := ih _
    simp [List.nodup_cons,key,pre,post,rest]

/-- Rust drops in declaration order. The transitions own the raw byte
vectors, while the second ChargedBuffer keeps their charges alive. -/
def dropStore (s : Store) : List Event :=
  (s.values.flatMap originals).map Event.release ++
    (close s.outer ++ (s.ledger.map Event.refund ++ close s.charges))

theorem order (pool count : Nat) (xs : List Transition) :
    dropStore (store pool count xs) =
    (store pool count xs).ledger.map Event.release ++
      (close (valueTicket pool count) ++ ((store pool count xs).ledger.map Event.refund ++
        close (ledgerTicket pool count))) := rfl

def nesting (xs : List Transition) :=
  (xs.map fun x => x.key.length + x.pre.length + x.post.length).sum

private theorem releases (ts : List Ticket) : returned (ts.map Event.release) = 0 := by
  induction ts <;> simp_all [returned]

private theorem refunds (pool count : Nat) (xs : List Transition) (i : Nat) :
    returned ((packed pool count (xs.zipIdx i)).ledger.map Event.refund) = nesting xs := by
  induction xs generalizing i with
  | nil => rfl
  | cons x xs ih =>
    change x.key.length + (x.pre.length + (x.post.length +
        returned ((packed pool count (xs.zipIdx (i+1))).ledger.map Event.refund))) = _
    rw [ih]
    simp [nesting,Nat.add_assoc]

theorem refund (pool count : Nat) (xs : List Transition) :
    returned (dropStore (store pool count xs)) = 224 * count + nesting xs := by
  rw [order,returned_append,releases,returned_append,returned_append,store,refunds]
  simp only [close,returned,valueTicket,ledgerTicket]
  omega


/-- A row still owned by the draining input drops each charged buffer
individually, in declaration order. Its operation has no heap payload. -/
def dropInput (b : Input) :=
  close b.key.charge ++ close b.pre.charge ++ close b.post.charge

def drainRest (pool i : Nat) (xs : List Transition) :=
  ((xs.zipIdx i).map (input pool)).flatMap dropInput

theorem drain_refund (pool i : Nat) (xs : List Transition) :
    returned (drainRest pool i xs) = nesting xs := by
  induction xs generalizing i with
  | nil => rfl
  | cons x xs ih =>
    change x.key.length + (x.pre.length + (x.post.length +
        returned (drainRest pool (i+1) xs))) = _
    rw [ih]
    simp [nesting,Nat.add_assoc]

/-- At any cut between pushes, the unconsumed inputs still own their
vectors and charges. On unwind, the drain drops its remaining elements
before the enclosing transition buffers are destroyed. This accounts
only for those vectors and the two outer transition buffers. -/
theorem cleanup (pool : Nat) (xs ys : List Transition)
    (ok : Fits (xs ++ ys).length credits v g) :
    new pool (xs ++ ys).length credits v g =
      .ready (store pool (xs ++ ys).length []) (credits - 224 * (xs ++ ys).length) ∧
    move (store pool (xs ++ ys).length []) (xs.zipIdx.map (input pool)) =
      some (store pool (xs ++ ys).length xs) ∧
    (store pool (xs ++ ys).length xs).ledger.length = 3 * xs.length ∧
    credits - 224 * (xs ++ ys).length +
      returned (drainRest pool xs.length ys ++ dropStore (store pool (xs ++ ys).length xs)) =
      credits + nesting (xs ++ ys) := by
  refine ⟨new_iff.mpr ⟨ok,rfl,rfl⟩,staged _ _ (by simp),charges_eq _ _ _,?_⟩
  rw [returned_append,drain_refund,refund]
  have total : nesting (xs ++ ys) = nesting xs + nesting ys := by
    simp only [nesting,List.map_append,List.sum_append]
  have room := ok.2.1
  omega

structure Built (pool : Nat) (xs : List Transition) (credits : Nat) (v g : Bool) : Prop where
  allocated : new pool xs.length credits v g =
    .ready (store pool xs.length []) (credits - 224 * xs.length)
  moved : move (store pool xs.length []) (xs.zipIdx.map (input pool)) =
    some (store pool xs.length xs)
  data : (store pool xs.length xs).data = xs
  charges : (store pool xs.length xs).ledger.length = 3 * xs.length
  custody : (store pool xs.length xs).ledger = (store pool xs.length xs).values.flatMap originals
  distinct : ((store pool xs.length xs).ledger.map Ticket.slot).Nodup
  order : dropStore (store pool xs.length xs) =
    (store pool xs.length xs).ledger.map Event.release ++
      (close (valueTicket pool xs.length) ++ ((store pool xs.length xs).ledger.map Event.refund ++
        close (ledgerTicket pool xs.length)))
  refund : returned (dropStore (store pool xs.length xs)) = 224 * xs.length + nesting xs

theorem complete (pool : Nat) (xs : List Transition) (ok : Fits xs.length credits v g) :
    Built pool xs credits v g :=
  ⟨new_iff.mpr ⟨ok,rfl,rfl⟩,staged _ _ (Nat.le_refl _),data_eq _ _ _,charges_eq _ _ _,rfl,
    unique _ _ _ 0,order _ _ _,refund _ _ _⟩

end Fastpq.Security.TransitionStorage
