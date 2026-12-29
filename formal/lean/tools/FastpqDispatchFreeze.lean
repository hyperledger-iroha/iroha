import FastpqDispatchNetwork

/-! Successor Network admission up to freeze_network_order. A position
indexes the immutable carrier, while a receipt index counts only signed
inputs. Worker completion can occur in any permutation. Validation,
physical policy, resource checks and codec scopes are observations from
one invocation. An observed validation result cannot supply a reference.
AdmittedEntrypoint wraps the input of that exact call.

TODO: connect the observed calls, worker scopes and ordered collection
to the native Rayon implementation and Rust allocator. -/

-- Rust: crates/iroha_core/src/state/output_network.rs::fn prepare_network_admission(
-- Rust: crates/iroha_core/src/state/output_network.rs::fn freeze_network_sources(
-- Rust: crates/iroha_core/src/state/output_network.rs::fn signed_source(
-- Rust: crates/iroha_core/src/state/output_network.rs::pub(super) fn execute_network_source(
-- Rust: crates/iroha_core/src/tx.rs::pub(crate) fn execution_attempt_from_admission_failure(
-- Rust: crates/iroha_core/src/tx.rs::pub(crate) struct AdmittedEntrypoint
-- Rust: crates/iroha_core/src/tx.rs::fn validate_entrypoint_with_signature_check(
namespace Fastpq.Security.DispatchFreeze
open BlockReader (Block Slot borrow ordinal)
open DispatchNetwork (Pending consume attempt)
set_option maxRecDepth 8192
set_option maxHeartbeats 700000

abbrev Receipt := SourceAdmission.Hash

/-- Classification after execution_attempt_from_admission_failure. -/
inductive Check where
  | accepted
  | rejected
  | deferred
  deriving DecidableEq

inductive Rejection where
  | validation
  | time
  | fraud

inductive Failure where
  | invalidSource
  | missingRoutes
  | invalidCarrier
  | allocation
  | incompleteWorkers
  | missingRoute
  | cryptoPolicy
  | validation
  | fraud

/-- The same frozen network, drift, limits, policy and time are used at
each call. validate observes the sole effective invocation for a slot.
Different worker environments can yield different Context values. -/
structure Context where
  isGenesis : Bool
  genesisAuthority : Bool
  routes : Bool
  carrierValid : Bool
  reserved : Bool
  receipts : List Receipt
  unmetered : Bool
  attachments : Slot → Bool
  metadataEmpty : Slot → Bool
  instructions : Slot → Bool
  poolThreads : Option Nat
  parallelPolicy : Bool
  workerUnmetered : Nat → Bool
  routeAvailable : Nat → Bool
  serialPolicy : Nat → Bool
  validate : Nat → Slot → Option Receipt → Check
  now : UInt64
  created : Nat → Slot → UInt64
  physical : Nat → Bool
  fraud : Nat → Slot → Check

structure Row where
  lane : UInt32
  space : UInt64
  admission : Except Rejection Nat

def plain (c : Context) (s : Slot) : Bool :=
  match s.input with
  | .external .. => !c.attachments s && c.metadataEmpty s && c.instructions s
  | _ => false

def parallel (c : Context) (b : Block) : Bool :=
  2 * 32 ≤ b.slots.length && c.receipts.length == b.slots.length &&
    c.unmetered && b.slots.all (plain c) &&
    c.poolThreads.any (· > 1) && c.parallelPolicy

def ticket (receipts : List Receipt) (xs : List Slot) (i : Nat) (s : Slot) :=
  if (borrow s).isSome then receipts[((xs.take i).filterMap borrow).length]? else none

def receipt (c : Context) (b : Block) (i : Nat) (s : Slot) : Option Receipt :=
  if (borrow s).isSome then c.receipts[ordinal b i]? else none

inductive Prepared where
  | accepted (owner : Nat)
  | rejected
  | deferred

/-- AdmittedEntrypoint::validate creates Self(tx) on the success branch.
The error branches carry no reference to a transaction. -/
def wrap (i : Nat) : Check → Prepared
  | .accepted => .accepted i
  | .rejected => .rejected
  | .deferred => .deferred

abbrev Table := Nat → Option Prepared

/-- Slots with an active worker codec scope contain None. -/
def worker (c : Context) (b : Block) (i : Nat) : Option Prepared :=
  if c.workerUnmetered i then b.slots[i]?.map (fun s => wrap i (c.validate i s c.receipts[i]?))
  else none

def store (c : Context) (b : Block) (t : Table) (i : Nat) : Table :=
  fun j => if j = i then worker c b i else t j

def prepare (c : Context) (b : Block) (schedule : List Nat) : Table :=
  if parallel c b then schedule.foldl (store c b) (fun _ => none)
  else fun _ => none

private theorem collected (c : Context) (b : Block) (schedule : List Nat) (t : Table) (i : Nat) :
    schedule.foldl (store c b) t i = if i ∈ schedule then worker c b i else t i := by
  induction schedule generalizing t with
  | nil => simp
  | cons j rest ih =>
    rw [List.foldl_cons,ih]
    by_cases hit : i ∈ rest <;> simp [hit,store]
    split <;> simp_all

/-- With fixed per-position call observations, every completion order
produces the same table, including the slots needing serial fallback. -/
theorem ordered {c : Context} {b : Block} {a z : List Nat} (perm : a.Perm z) :
    prepare c b a = prepare c b z := by
  funext i
  unfold prepare
  split
  · simp only [collected,perm.mem_iff]
  · rfl

private theorem signedLength {c : Context} {xs : List Slot} (plainInputs : xs.all (plain c) = true)
    (i : Nat) (bound : i ≤ xs.length) :
    ((xs.take i).filterMap borrow).length = i := by
  induction xs generalizing i with
  | nil => simp_all
  | cons s ss ih =>
    cases i with
    | zero => rfl
    | succ i =>
      simp only [List.all_cons,Bool.and_eq_true] at plainInputs
      obtain ⟨ok,rest⟩ := plainInputs
      have tail := ih rest i (by simpa using bound)
      cases h : s.input <;> simp [plain,h] at ok <;> simp [borrow,h,tail]

/-- Parallel preparation implies that no unsigned carrier precedes i.
The zipped receipt at i is therefore the one taken by the serial owner. -/
theorem zipped {c : Context} {b : Block} {i : Nat} {s : Slot}
    (enabled : parallel c b = true) (slot : b.slots[i]? = some s) :
    ordinal b i = i ∧ (borrow s).isSome = true ∧
    ∃ r, c.receipts[i]? = some r ∧ receipt c b i s = some r := by
  simp only [parallel,Bool.and_eq_true,beq_iff_eq] at enabled
  obtain ⟨⟨⟨⟨⟨_,len⟩,_⟩,xs⟩,_⟩,_⟩ := enabled
  have bound := (List.getElem?_eq_some_iff.mp slot).choose
  have eq : ordinal b i = i := signedLength xs i (by omega)
  have simple := List.all_eq_true.mp xs s (List.mem_of_getElem? slot)
  have sig : (borrow s).isSome = true := by
    cases h : s.input <;> simp [plain,h] at simple <;> simp [borrow,h]
  have got := List.getElem?_eq_getElem (l:=c.receipts) (i:=i) (by omega)
  exact ⟨eq,sig,_,got,by simp [receipt,sig,eq]⟩

theorem prepared {c : Context} {b : Block} {schedule : List Nat} {i : Nat} {s : Slot}
    (slot : b.slots[i]? = some s) :
    prepare c b schedule i =
      if parallel c b = true ∧ i ∈ schedule ∧ c.workerUnmetered i = true
      then some (wrap i (c.validate i s (receipt c b i s))) else none := by
  by_cases enabled : parallel c b = true
  · obtain ⟨_,_,r,atIndex,atOrdinal⟩ := zipped enabled slot
    by_cases used : i ∈ schedule <;>
      simp [prepare,enabled,collected,used,worker,slot,atIndex,atOrdinal]
  · simp [prepare,enabled]

/-- Capture the approved route only after a completed check. A local
deferral exits before the timestamp filter. Fraud can replace an earlier
rejection, and a deferred fraud check still aborts the whole collection. -/
def filterRow (c : Context) (i : Nat) (s : Slot) (admitted : Except Rejection Nat) :
    Except Failure Row :=
  let done : Except Rejection Nat → Except Failure Row := fun result =>
    .ok ⟨s.lane,s.dataSpace,result⟩
  if (borrow s).isSome then
    if c.created i s ≥ c.now then done (.error .time)
    else if c.physical i then
      match c.fraud i s with
      | .deferred => .error .fraud
      | .rejected => done (.error .fraud)
      | .accepted => done admitted
    else done admitted
  else done admitted

def finish (c : Context) (i : Nat) (s : Slot) : Prepared → Except Failure Row
  | .deferred => .error .validation
  | .accepted owner => filterRow c i s (.ok owner)
  | .rejected => filterRow c i s (.error .validation)

def step (c : Context) (i : Nat) (s : Slot) (preparedSlot : Option Prepared)
    (next : Option Receipt) : Except Failure Row :=
  if c.routeAvailable i then
    match preparedSlot with
    | some check => finish c i s check
    | none =>
      if c.serialPolicy i then finish c i s (wrap i (c.validate i s next))
      else .error .cryptoPolicy
  else .error .missingRoute

/-- The mutable vector splits at the cursor into a finished prefix
and untouched worker observations. Consing the returned suffix installs
the row in the same position on both overwrite and push. An exhausted
receipt iterator stays empty. A worker hit also advances the iterator. -/
def fill (c : Context) (t : Table) (start : Nat) (receipts : List Receipt) :
    List Slot → Except Failure (List Row)
  | [] => .ok []
  | s :: ss =>
    let signed := (borrow s).isSome
    match step c start s (t start) (if signed then receipts.head? else none) with
    | .error e => .error e
    | .ok x =>
      match fill c t (start+1) (if signed then receipts.tail else receipts) ss with
      | .error e => .error e
      | .ok xs => .ok (x :: xs)

/-- Successor projection. A parallel return requires exactly one completion
per indexed task. incompleteWorkers marks an incomplete observation and is
never interpreted as a Rust transaction rejection. -/
def freeze (c : Context) (b : Block) (schedule : List Nat) : Except Failure (List Row) :=
  if c.isGenesis || c.genesisAuthority then .error .invalidSource
  else if !c.routes then .error .missingRoutes
  else if !c.carrierValid then .error .invalidCarrier
  else if !c.reserved then .error .allocation
  else if parallel c b = true ∧ ¬schedule.Perm (List.range b.slots.length)
    then .error .incompleteWorkers
  else fill c (prepare c b schedule) 0 c.receipts b.slots

def pending (rows : List Row) : Pending :=
  fun i => rows[i]?.bind fun row => row.admission.toOption

def verdict (rows : List Row) (i : Nat) : Bool := (pending rows i).isSome

variable {c : Context} {b : Block} {schedule : List Nat} {rows : List Row}
  {i : Nat} {s : Slot}

theorem permuted {other : List Nat} (perm : schedule.Perm other) :
    freeze c b schedule = freeze c b other := by
  have iff : schedule.Perm (List.range b.slots.length) ↔
      other.Perm (List.range b.slots.length) :=
    ⟨perm.symm.trans,perm.trans⟩
  simp only [freeze,iff,ordered (c:=c) (b:=b) perm]

private theorem filled (ok : freeze c b schedule = .ok rows) :
    fill c (prepare c b schedule) 0 c.receipts b.slots = .ok rows := by
  unfold freeze at ok
  repeat' first | split at ok | contradiction | exact ok

private theorem shifted (receipts : List Receipt) (s : Slot) (xs : List Slot) (i : Nat)
    (x : Slot) :
    ticket receipts (s::xs) (i+1) x =
      ticket (if (borrow s).isSome then receipts.tail else receipts) xs i x := by
  cases h : borrow s <;> simp [ticket,h]

/-- At any cursor, the signed prefix alone determines the next receipt.
Neither a worker result nor a slot rejection changes this accounting. -/
private theorem alignment {t : Table} {xs : List Slot} {start : Nat}
    {receipts : List Receipt} (ok : fill c t start receipts xs = .ok rows) :
    rows.length = xs.length ∧ ∀ j x, xs[j]? = some x →
      ∃ r, rows[j]? = some r ∧
        step c (start+j) x (t (start+j)) (ticket receipts xs j x) = .ok r := by
  induction xs generalizing start receipts rows with
  | nil =>
    simp only [fill,Except.ok.injEq] at ok
    subst rows
    simp
  | cons s xs ih =>
    rw [fill] at ok
    split at ok
    · contradiction
    · next r first =>
      split at ok
      · contradiction
      · next rs tail =>
        cases ok
        obtain ⟨len,atSlot⟩ := ih tail
        refine ⟨by simp [len],?_⟩
        intro j x atX
        cases j with
        | zero =>
          have eq : s = x := Option.some.inj atX
          subst x
          exact ⟨r,rfl,by cases receipts <;> simpa [ticket] using first⟩
        | succ j =>
          obtain ⟨y,found,done⟩ := atSlot j x atX
          refine ⟨y,found,?_⟩
          rw [shifted,show start + (j+1) = start+1+j by omega]
          exact done

theorem rowStep (ok : freeze c b schedule = .ok rows) (slot : b.slots[i]? = some s) :
    ∃ r, rows[i]? = some r ∧
      step c i s (prepare c b schedule i) (receipt c b i s) = .ok r := by
  simpa only [Nat.zero_add,ticket,receipt,ordinal] using (alignment (filled ok)).2 i s slot

theorem finished (ok : freeze c b schedule = .ok rows) (slot : b.slots[i]? = some s) :
    ∃ r, rows[i]? = some r ∧
      finish c i s (wrap i (c.validate i s (receipt c b i s))) = .ok r := by
  obtain ⟨r,found,done⟩ := rowStep ok slot
  refine ⟨r,found,?_⟩
  rw [prepared slot] at done
  split at done <;> simp only [step] at done <;>
    repeat' first | split at done | exact done | contradiction

/-- The only successful constructor stores the original reference.
The routing pair is preserved on every completed row. -/
private theorem finishSpec {x : Check} {r : Row} (ok : finish c i s (wrap i x) = .ok r) :
    r.lane = s.lane ∧ r.space = s.dataSpace ∧
    (r.admission.toOption = some i ∨ r.admission.toOption = none) ∧
    (r.admission.toOption.isSome = true ↔
      x = .accepted ∧ ((borrow s).isSome = true → c.created i s < c.now ∧
        (c.physical i = true → c.fraud i s = .accepted))) := by
  cases x <;> simp [wrap,finish,filterRow] at ok
  all_goals
    repeat' split at ok
    all_goals first
      | contradiction
      | (cases ok; simp_all [Except.toOption] <;>
          (intro early; exact False.elim (UInt64.not_le.mpr early (by assumption))))

theorem route (ok : freeze c b schedule = .ok rows) (slot : b.slots[i]? = some s) :
    ∃ r, rows[i]? = some r ∧ r.lane = s.lane ∧ r.space = s.dataSpace ∧
      (r.admission.toOption = some i ∨ r.admission.toOption = none) := by
  obtain ⟨r,found,done⟩ := finished ok slot
  obtain ⟨lane,space,ref,_⟩ := finishSpec done
  exact ⟨r,found,lane,space,ref⟩

theorem accepted (ok : freeze c b schedule = .ok rows) (slot : b.slots[i]? = some s) :
    verdict rows i = true ↔ c.validate i s (receipt c b i s) = .accepted ∧
      ((borrow s).isSome = true → c.created i s < c.now ∧
        (c.physical i = true → c.fraud i s = .accepted)) := by
  obtain ⟨r,found,done⟩ := finished ok slot
  simpa [verdict,pending,found] using (finishSpec done).2.2.2

theorem projected (ok : freeze c b schedule = .ok rows) :
    rows.length = b.slots.length ∧ pending rows = DispatchNetwork.freeze b (verdict rows) := by
  have len := (alignment (filled ok)).1
  refine ⟨len,?_⟩
  funext i
  cases slot : b.slots[i]? with
  | none =>
    have miss : rows[i]? = none :=
      List.getElem?_eq_none (len ▸ List.getElem?_eq_none_iff.mp slot)
    simp [DispatchNetwork.freeze,pending,miss,slot]
  | some s =>
    obtain ⟨r,found,_,_,ref⟩ := route ok slot
    rcases ref with ref|ref <;>
      simp [DispatchNetwork.freeze,verdict,pending,found,slot,ref]

/-- Exactly the unconsumed accepted External slot passes the shared-borrow
check at execute_network_source. Later calls may still fail during budget
or quarantine handling. -/
theorem entered {index : UInt32} {ptr : UInt64} {raw : NoritoProof.Bytes} {lane : UInt32}
    {space : UInt64} {e : SignedWire.Envelope} {earlier : List Nat}
    (ok : freeze c b schedule = .ok rows)
    (slot : b.slots[index.toNat]? = some ⟨.external ptr raw,lane,space⟩)
    (decoded : SignedWire.decode raw = some e) :
    attempt b (consume (pending rows) earlier) index =
      some ⟨ptr,raw,e,lane,space,index.toUInt64⟩ ↔
      verdict rows index.toNat = true ∧ index.toNat ∉ earlier := by
  rw [(projected ok).2]
  by_cases fresh : index.toNat ∈ earlier <;>
    cases yes : verdict rows index.toNat <;>
    simp [attempt,DispatchNetwork.pending,fresh,DispatchNetwork.freeze,yes,slot,decoded,guard]

/-- The prepared call wins even when the caller lacks policy. Without a
prepared call the serial owner requires its own policy and forwards exactly
the next optional receipt, including the exhausted case. -/
theorem fallback (slot : b.slots[i]? = some s) :
    step c i s (prepare c b schedule i) (receipt c b i s) =
      if c.routeAvailable i then
        if (parallel c b = true ∧ i ∈ schedule ∧ c.workerUnmetered i = true) ∨
            c.serialPolicy i = true then
          finish c i s (wrap i (c.validate i s (receipt c b i s)))
        else .error .cryptoPolicy
      else .error .missingRoute := by
  rw [prepared slot]
  by_cases used : parallel c b = true ∧ i ∈ schedule ∧ c.workerUnmetered i = true <;>
    simp [step,used]

/-- A worker can return only a reference to its own input, paired with
the exact receipt at both the zipped and signed-input ordinal. -/
theorem workerAccepted {owner : Nat} (slot : b.slots[i]? = some s)
    (hit : prepare c b schedule i = some (.accepted owner)) :
    owner = i ∧ i ∈ schedule ∧ c.workerUnmetered i = true ∧
      ∃ r, c.receipts[i]? = some r ∧ c.receipts[ordinal b i]? = some r ∧
        c.validate i s (some r) = .accepted := by
  rw [prepared slot] at hit
  split at hit
  · next gate =>
    obtain ⟨eq,_,r,atIndex,atOrdinal⟩ := zipped gate.1 slot
    rw [atOrdinal] at hit
    cases checked : c.validate i s (some r) <;> simp [checked,wrap] at hit
    exact ⟨hit.symm,gate.2.1,gate.2.2,r,atIndex,by rw [eq]; exact atIndex,checked⟩
  · contradiction

theorem workerDeferred (next : Option Receipt) (route : c.routeAvailable i = true) :
    step c i s (some .deferred) next = .error .validation := by
  simp [step,route,finish]

theorem serialDeferred (next : Option Receipt) (route : c.routeAvailable i = true)
    (checked : c.validate i s next = .deferred) (policy : c.serialPolicy i = true) :
    step c i s none next = .error .validation := by
  simp [step,route,policy,checked,wrap,finish]

theorem missingPolicy (next : Option Receipt) (route : c.routeAvailable i = true)
    (missing : c.serialPolicy i = false) :
    step c i s none next = .error .cryptoPolicy := by
  simp [step,missing,route]

theorem notEarlier {x : Check} (complete : x ≠ .deferred) (signed : (borrow s).isSome = true)
    (late : c.now ≤ c.created i s) :
    finish c i s (wrap i x) = .ok ⟨s.lane,s.dataSpace,.error .time⟩ := by
  cases x <;> simp_all [wrap,finish,filterRow]

theorem fraudDeferred {x : Check} (complete : x ≠ .deferred) (signed : (borrow s).isSome = true)
    (early : c.created i s < c.now) (physical : c.physical i = true)
    (localFailure : c.fraud i s = .deferred) :
    finish c i s (wrap i x) = .error .fraud := by
  cases x <;> simp_all [wrap,finish,filterRow,UInt64.not_le.mpr early]

/-- A complete successor trace has a carrier with physical policy, space
for all slots and, on the parallel arm, one worker observation per index. -/
def Ready (c : Context) (b : Block) (schedule : List Nat) : Prop :=
  c.isGenesis = false ∧ c.genesisAuthority = false ∧ c.routes = true ∧
  c.carrierValid = true ∧ c.reserved = true ∧
  (parallel c b = true → schedule.Perm (List.range b.slots.length))

theorem ready (ok : freeze c b schedule = .ok rows) : Ready c b schedule := by
  unfold freeze at ok
  repeat' first | split at ok | contradiction
  simp_all [Ready]

theorem readyFill (checked : Ready c b schedule) :
    freeze c b schedule = fill c (prepare c b schedule) 0 c.receipts b.slots := by
  obtain ⟨a,z,r,v,m,p⟩ := checked
  by_cases usePool : parallel c b = true
  · simp [freeze,a,z,r,v,m,usePool,p usePool]
  · simp [freeze,a,z,r,v,m,usePool]

private theorem full {t : Table} {xs : List Slot} {start : Nat} {receipts : List Receipt}
    (done : ∀ j x, xs[j]? = some x → ∃ r,
      step c (start+j) x (t (start+j)) (ticket receipts xs j x) = .ok r) :
    ∃ rows, fill c t start receipts xs = .ok rows := by
  induction xs generalizing start receipts with
  | nil => exact ⟨[],rfl⟩
  | cons s ss ih =>
    obtain ⟨r,first⟩ := done 0 s rfl
    have head : ticket receipts (s::ss) 0 s =
        if (borrow s).isSome then receipts.head? else none := by
      simp [ticket,List.head?_eq_getElem?]
    rw [head,Nat.add_zero] at first
    obtain ⟨rest,tail⟩ := ih (start:=start+1)
      (receipts:=if (borrow s).isSome then receipts.tail else receipts) (by
        intro j x slot
        have next := done (j+1) x slot
        rw [shifted,show start + (j+1) = start+1+j by omega] at next
        exact next)
    exact ⟨r::rest,by simp [fill,first,tail]⟩

/-- The serial owner publishes a full vector exactly when every slot
completes. Both Ok and Rejected complete. A later local deferral cannot
publish even the earlier successful rows. -/
theorem completes :
    (∃ rows, freeze c b schedule = .ok rows) ↔
    Ready c b schedule ∧ ∀ i s, b.slots[i]? = some s →
      ∃ r, step c i s (prepare c b schedule i) (receipt c b i s) = .ok r := by
  constructor
  · rintro ⟨rows,ok⟩
    refine ⟨ready ok,?_⟩
    intro i s slot
    obtain ⟨r,_,done⟩ := rowStep ok slot
    exact ⟨r,done⟩
  · rintro ⟨checked,done⟩
    rw [readyFill checked]
    apply full
    simpa only [Nat.zero_add,receipt,ticket,ordinal] using done

theorem aborts {e : Failure} (slot : b.slots[i]? = some s)
    (failed : step c i s (prepare c b schedule i) (receipt c b i s) = .error e) :
    ∃ failure, freeze c b schedule = .error failure := by
  cases h : freeze c b schedule with
  | error failure => exact ⟨failure,rfl⟩
  | ok rows =>
    obtain ⟨r,_,done⟩ := rowStep h slot
    rw [done] at failed
    contradiction


#print axioms ordered
#print axioms zipped
#print axioms prepared
#print axioms permuted
#print axioms rowStep
#print axioms finished
#print axioms route
#print axioms accepted
#print axioms projected
#print axioms entered
#print axioms fallback
#print axioms workerAccepted
#print axioms workerDeferred
#print axioms serialDeferred
#print axioms missingPolicy
#print axioms notEarlier
#print axioms fraudDeferred
#print axioms ready
#print axioms readyFill
#print axioms completes
#print axioms aborts
end Fastpq.Security.DispatchFreeze
