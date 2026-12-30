import FastpqCompoundDebit
import FastpqDeployTapeBacking

/-! Logical work for the prepared effect sequence on the pinned 64-bit
layout. Start inside the Vec field, before count inspection, with its
outer framing and depth checks complete. For an unchanged source the count
and each body length are those of the prepared spans. Physical grants
are separate. This projection reaches the first callback, or the first
logical refusal, with all earlier counter writes retained.

The same live owners and protocol order apply until callback entry.
The synchronous store excludes competing counter writes. The errors
identify the refusing charge or guard, excluding observer diagnostics. -/

-- Rust: crates/iroha_data_model/src/fastpq/execution_effect/admitted.rs::let (count, _) = ncore::inspect_seq_len_slice(bytes)?;
-- Rust: crates/iroha_data_model/src/fastpq/execution_effect/admitted.rs::prepared.decode_elements::<FastpqExecutionEffectV1, Error>(|index, field| {
-- Rust: crates/norito/src/core/prepared_sequence.rs::pub fn prepare(&mut self, bytes: &[u8]) -> Result<(), RetainedSequenceError> {
-- Rust: crates/norito/src/core/prepared_sequence.rs::reserve_decode_sequence_storage::<SequenceSpan>(header.count)
-- Rust: crates/norito/src/core/prepared_sequence.rs::pub fn decode_elements<T, E>(
-- Rust: crates/norito/src/core/prepared_sequence.rs::reserve_decode_sequence_storage::<T>(self.spans.len())?;
-- Rust: crates/norito/src/core.rs::pub(crate) fn enforce_decode_sequence_length(length: u64) -> Result<(), Error> {
-- Rust: crates/norito/src/core.rs::fn read_charged_field_len(&self, bytes: &[u8], flags: u8) -> Result<(usize, usize), Error> {
-- Rust: crates/norito/src/core.rs::pub(crate) fn reserve_decode_sequence_storage<T>(capacity: usize) -> Result<usize, Error> {
-- Rust: crates/norito/src/core.rs::fn reserve_allocation_in(layers: budget_scope::BudgetLayers<'_>, length: u64) -> Result<(), Error> {
-- Rust: crates/norito/src/core.rs::fn charge_atomic_budget(counter: &AtomicU64, amount: u64, limit: u64) -> Result<u64, u64> {
-- Rust: crates/norito/src/core/field_destination.rs::pub fn with_payload<R, E>(
namespace Fastpq.Security.DeployTapeWork
open Fastpq.Security.Runtime (Store Address)
open NoritoScope.Order (Counter)
open CompoundDebit (Cost Debit)
open FieldDebit (Tls)
open DeployTapeBacking (Kind)
set_option maxHeartbeats 740000
set_option maxRecDepth 12288

inductive Stage where
  | metadata | spans | field (index : Nat) | effects
  deriving Repr, DecidableEq

inductive Error where
  | lengthMismatch | sequenceLengthExceeded | effectLimit | totalElementsExceeded
  | fieldLengthExceeded (index : Nat)
  | totalAllocationExceeded (stage : Stage)
  deriving Repr, DecidableEq

structure Reply where
  outcome : Except Error Nat
  store : Store

def Reply.ok (r : Reply) : Bool := r.outcome.isOk

inductive Op where
  | test (error : Error) (pass : Bool)
  | charge (error : Error) (debit : Debit)

/-- Return the original checked product on success. Stop immediately
on a failed guard or counter. Runtime.reserve preserves the paid prefix
of the failed walk in protocol order. -/
def run (ret : Nat) (ids : List Address) : List Op → Store → Reply
  | [],st => ⟨.ok ret,st⟩
  | .test err b :: rest,st => if b then run ret ids rest st else ⟨.error err,st⟩
  | .charge err d :: rest,st =>
    let paid := Runtime.reserve d.1 d.2 st ids
    if paid.1 then run ret ids rest paid.2 else ⟨.error err,paid.2⟩

def inWord (n : Nat) : Bool := decide (n < 2^64)

theorem inWord_iff (n : Nat) : inWord n = true ↔ n < 2^64 := by
  exact decide_eq_true_iff

def storage (stage : Stage) (stride n : Nat) : List Op :=
  [.test .lengthMismatch (inWord (stride*n)),
   .charge (.totalAllocationExceeded stage) (.bytes,stride*n)]

def extent (n : Nat) := Kind.effect.stride * n

/-- PreparedElementSequence::decode_elements does a single checked
reservation before enumerating the borrowed spans. -/
def reserve (s : Tls) (n : Nat) :=
  run (extent n) s.active.ids (storage .effects Kind.effect.stride n) s.thread.store

def sequence (s : Tls) (n : Nat) :=
  s.active.ids.all fun i => decide (n ≤ (s.thread.store i).sequence)

def field (s : Tls) (n : Nat) :=
  s.active.ids.all fun i => decide (n ≤ (s.thread.store i).field)

/-- Inspection performs only the first ceiling check. The retained
header reads the count again and charges both cumulative counters.
The span pair contains two usize offsets. -/
def start (s : Tls) (maximum n : Nat) : List Op :=
  [.test .lengthMismatch (decide (n < 2^64)),
   .test .sequenceLengthExceeded (sequence s n),
   .test .effectLimit (decide (n ≤ maximum)),
   .test .sequenceLengthExceeded (sequence s n),
   .charge .totalElementsExceeded (.elements,n),
   .charge (.totalAllocationExceeded .metadata) (.bytes,n)] ++
    storage .spans (8+8) n

/-- read_charged_field_len charges the declared payload, excluding its
prefix. No element callback runs during this walk. -/
def fields (s : Tls) : Nat → List Nat → List Op
  | _,[] => []
  | j,z::zs => .test .lengthMismatch (decide (z < 2^64)) ::
    .test (.fieldLengthExceeded j) (field s z) ::
    .charge (.totalAllocationExceeded (.field j)) (.bytes,z) :: fields s (j+1) zs

def program (s : Tls) (maximum : Nat) (sizes : List Nat) :=
  start s maximum sizes.length ++ fields s 0 sizes ++ storage .effects Kind.effect.stride sizes.length

def admit (s : Tls) (maximum : Nat) (sizes : List Nat) :=
  run (extent sizes.length) s.active.ids (program s maximum sizes) s.thread.store

def Fits (s : Tls) (maximum : Nat) (sizes : List Nat) : Prop :=
  let n := sizes.length
  n ≤ maximum ∧ 512*n < 2^64 ∧ (∀ z ∈ sizes, z < 2^64) ∧
  ∀ i ∈ s.active.ids, n ≤ (s.thread.store i).sequence ∧
    (∀ z ∈ sizes, z ≤ (s.thread.store i).field) ∧
    n ≤ (s.thread.store i).elements.free ∧ 529*n + sizes.sum ≤ (s.thread.store i).bytes.free

def valid : List Op → Prop
  | [] => True
  | .test _ b :: rest => b = true ∧ valid rest
  | .charge _ _ :: rest => valid rest

def debits : List Op → List Debit
  | [] => []
  | .test _ _ :: rest => debits rest
  | .charge _ d :: rest => d :: debits rest

theorem exactRun (ret : Nat) (ids : List Address) (ops : List Op) (st : Store) :
    (run ret ids ops st).ok = true ↔
    valid ops ∧ (CompoundDebit.run (debits ops) st ids).1 = true := by
  induction ops generalizing st with
  | nil => exact ⟨fun _ => ⟨trivial,rfl⟩,fun _ => rfl⟩
  | cons op ops ih =>
    cases op with
    | test err b =>
      cases b with
      | false => exact ⟨fun h => by contradiction,fun h => by cases h.1.1⟩
      | true => simp only [run,valid,debits,↓reduceIte,true_and,ih]
    | charge err d =>
      simp only [run,debits,valid,CompoundDebit.run]
      split
      · exact ih _
      · rename_i bad
        exact ⟨fun h => by contradiction,fun h => False.elim (bad h.2)⟩

theorem committed (ret : Nat) (ids : List Address) (ops : List Op) (st : Store)
    (ok : (run ret ids ops st).ok = true) :
    (run ret ids ops st).outcome = .ok ret ∧
    CompoundDebit.run (debits ops) st ids = (true,(run ret ids ops st).store) := by
  induction ops generalizing st with
  | nil => exact ⟨rfl,rfl⟩
  | cons op ops ih =>
    cases op with
    | test err b =>
      simp only [run,debits] at ok ⊢
      split at ok
      · rename_i yes
        simp only [yes,↓reduceIte]
        exact ih _ ok
      · contradiction
    | charge err d =>
      simp only [run,debits,CompoundDebit.run] at ok ⊢
      split at ok
      · rename_i yes
        simp only [yes,↓reduceIte]
        exact ih _ ok
      · contradiction

theorem exactChecks (ret : Nat) (s : Tls) (ops : List Op) :
    (run ret s.active.ids ops s.thread.store).ok = true ↔
    valid ops ∧ CompoundDebit.Fits (CompoundDebit.total (debits ops)) s.thread.store s.active.ids := by
  rw [exactRun]
  exact and_congr Iff.rfl (CompoundDebit.run_iff (Runtime.layers_nodup _ _))

theorem reserve_iff (s : Tls) (n : Nat) :
    (reserve s n).ok = true ↔ 512*n < 2^64 ∧
      ∀ i ∈ s.active.ids, 512*n ≤ (s.thread.store i).bytes.free := by
  simp [reserve,exactChecks,storage,inWord_iff,Kind.stride,valid,debits,CompoundDebit.total,
    CompoundDebit.add,CompoundDebit.cost,CompoundDebit.Fits]

theorem overflow (s : Tls) (n : Nat) (bad : 2^64 ≤ 512*n) :
    reserve s n = ⟨.error .lengthMismatch,s.thread.store⟩ := by
  simp only [reserve,storage,Kind.stride,run,inWord_iff,Nat.not_lt.mpr bad,↓reduceIte]

theorem remaining (s : Tls) (j : Nat) (sizes : List Nat) (tail : List Op) :
    CompoundDebit.total (debits (fields s j sizes ++ tail)) =
      let c := CompoundDebit.total (debits tail)
      ⟨c.elements,sizes.sum+c.bytes⟩ := by
  induction sizes generalizing j with
  | nil => simp [fields]
  | cons z zs ih =>
    simp only [fields,List.cons_append,debits,CompoundDebit.total,CompoundDebit.add,
      CompoundDebit.cost,ih,List.sum_cons,Nat.zero_add,Nat.add_assoc]

theorem total (s : Tls) (maximum : Nat) (sizes : List Nat) :
    CompoundDebit.total (debits (program s maximum sizes)) =
      ⟨sizes.length,529*sizes.length + sizes.sum⟩ := by
  simp only [program,start,storage,Kind.stride,List.cons_append,
    List.nil_append,debits,CompoundDebit.total,CompoundDebit.add,CompoundDebit.cost,remaining]
  congr 1 <;> omega

theorem constraints (s : Tls) (j : Nat) (sizes : List Nat) (tail : List Op) :
    valid (fields s j sizes ++ tail) ↔
    (∀ z ∈ sizes, z < 2^64 ∧ field s z = true) ∧ valid tail := by
  induction sizes generalizing j with
  | nil => simp [fields]
  | cons z zs ih => simp [fields,valid,ih,and_assoc]

theorem admit_iff (s : Tls) (maximum : Nat) (sizes : List Nat) :
    (admit s maximum sizes).ok = true ↔ Fits s maximum sizes := by
  rw [admit,exactChecks,total]
  simp only [program,start,storage,Kind.stride,List.cons_append,
    List.nil_append,valid,inWord_iff,decide_eq_true_eq,constraints,sequence,field,List.all_eq_true,
    CompoundDebit.Fits,Fits]
  constructor
  · rintro ⟨⟨_,seq,limit,_,_,checks,fit,_⟩,payment⟩
    exact ⟨limit,fit,fun z mem => (checks z mem).1,
      fun i hi => ⟨seq i hi,fun z hz => (checks z hz).2 i hi,payment i hi⟩⟩
  · rintro ⟨limit,fit,width,all⟩
    have seq := fun i hi => (all i hi).1
    exact ⟨⟨by omega,seq,limit,seq,by omega,
      fun z hz => ⟨width z hz,fun i hi => (all i hi).2.1 z hz⟩,fit,trivial⟩,
      fun i hi => (all i hi).2.2⟩

theorem paid {s : Tls} {maximum : Nat} {sizes : List Nat} {i : Address}
    (ok : (admit s maximum sizes).ok = true) (mem : i ∈ s.active.ids) :
    CompoundDebit.delta s.thread.store (admit s maximum sizes).store i =
      ⟨sizes.length,529*sizes.length + sizes.sum⟩ := by
  have runOK := (committed _ _ _ _ ok).2
  exact (CompoundDebit.delta_eq (Runtime.layers_nodup _ _) runOK mem).trans (total _ _ _)


/-- On the fixed chain the later CanonicalField::with_payload length
check is redundant. Its depth guard and the callback's own work are
separate. Neither the check nor record_slice_access debits body bytes. -/
theorem recheck {s : Tls} {maximum z : Nat} {sizes : List Nat}
    (ok : (admit s maximum sizes).ok = true) (mem : z ∈ sizes) : field s z = true := by
  simp only [field,List.all_eq_true,decide_eq_true_eq]
  exact fun i hi => (((admit_iff ..).mp ok).2.2.2 i hi).2.1 z mem

/-- A guard preserves its input store. An unsuccessful debit carries
the store returned at the first refusing owner. -/
def Stops (ids : List Address) (u : Store) (err : Error) (t : Store) : Op → Prop
  | .test code b => b = false ∧ err = code ∧ u = t
  | .charge code d => err = code ∧ Runtime.reserve d.1 d.2 u ids = (false,t)

theorem refusal {ret : Nat} {ids : List Address} {ops : List Op} {st t : Store} {err : Error}
    (failed : run ret ids ops st = ⟨.error err,t⟩) :
    ∃ pre op rest u, ops = pre ++ op::rest ∧
      run ret ids pre st = ⟨.ok ret,u⟩ ∧ Stops ids u err t op := by
  induction ops generalizing st with
  | nil => cases failed
  | cons op ops ih =>
    cases op with
    | test code b =>
      cases b with
      | false =>
        simp only [run,Bool.false_eq_true,↓reduceIte] at failed
        cases failed
        exact ⟨[],_,_,_,rfl,rfl,rfl,rfl,rfl⟩
      | true =>
        simp only [run,↓reduceIte] at failed
        obtain ⟨pre,op,rest,u,rfl,ok,bad⟩ := ih failed
        exact ⟨.test code true :: pre,op,rest,u,rfl,ok,bad⟩
    | charge code d =>
      cases h : Runtime.reserve d.1 d.2 st ids with
      | mk paid u =>
        simp only [run,h] at failed
        cases paid with
        | false =>
          simp only [Bool.false_eq_true,↓reduceIte] at failed
          cases failed
          exact ⟨[],_,_,_,rfl,rfl,rfl,h⟩
        | true =>
          simp only [↓reduceIte] at failed
          obtain ⟨pre,op,rest,v,rfl,ok,bad⟩ := ih failed
          exact ⟨.charge code d :: pre,op,rest,v,rfl,by simp only [run,h,↓reduceIte,ok],bad⟩

/-- The unsuccessful atomic does not update its counter. All owners in
the earlier part of the walk have paid, including on arithmetic carry. -/
theorem partialPayment {k : Counter} {n : Nat} {ids : List Address} {st t : Store}
    (failed : Runtime.reserve k n st ids = (false,t)) :
    ∃ seen i rest, ids = seen ++ i :: rest ∧
      Runtime.reserve k n st seen = (true,t) ∧
      (Runtime.account k (t i)).free < n := by
  induction ids generalizing st with
  | nil => cases failed
  | cons i is ih =>
    rw [Runtime.reserve] at failed
    cases h : Runtime.charge (Runtime.account k (st i)) n with
    | none =>
      rw [h] at failed
      cases failed
      refine ⟨[],i,is,rfl,rfl,Nat.lt_of_not_ge ?_⟩
      intro ok
      have bad := (Runtime.success _ _).mpr ok
      rw [h] at bad
      contradiction
    | some m =>
      rw [h] at failed
      obtain ⟨seen,j,tail,rfl,charged,refused⟩ := ih failed
      exact ⟨i::seen,j,tail,rfl,by simp only [Runtime.reserve,h,charged],refused⟩

/-- The multiplication precedes every budget access. This distinguishes
an overflowing usize product from a failed total-allocation debit. -/
theorem reserveFailure (s : Tls) (n : Nat) (err : Error) (t : Store) :
    reserve s n = ⟨.error err,t⟩ ↔
      (2^64 ≤ 512*n ∧ err = .lengthMismatch ∧ t = s.thread.store) ∨
      (512*n < 2^64 ∧ err = .totalAllocationExceeded .effects ∧
        Runtime.reserve .bytes (512*n) s.thread.store s.active.ids = (false,t)) := by
  by_cases bound : 512*n < 2^64
  · cases h : Runtime.reserve .bytes (512*n) s.thread.store s.active.ids with
    | mk b u =>
      cases b <;> simp [reserve,storage,inWord_iff,Kind.stride,run,bound,Nat.not_le.mpr bound,h,
        Reply.mk.injEq]
      exact fun _ => eq_comm
  · simp [overflow s n (Nat.le_of_not_gt bound),bound,Nat.le_of_not_gt bound,Reply.mk.injEq]
    exact and_congr eq_comm eq_comm

theorem admitFailure {s : Tls} {maximum : Nat} {sizes : List Nat} {err : Error} {t : Store}
    (failed : admit s maximum sizes = ⟨.error err,t⟩) :
    ∃ pre op rest u, program s maximum sizes = pre ++ op::rest ∧
      valid pre ∧ CompoundDebit.run (debits pre) s.thread.store s.active.ids = (true,u) ∧
      Stops s.active.ids u err t op := by
  obtain ⟨pre,op,rest,u,path,ok,bad⟩ := refusal failed
  have pass : (run (extent sizes.length) s.active.ids pre s.thread.store).ok = true := by
    rw [ok];rfl
  have committedPrefix := (committed _ _ _ _ pass).2
  rw [ok] at committedPrefix
  exact ⟨pre,op,rest,u,path,((exactRun ..).mp pass).1,committedPrefix,bad⟩

#print axioms exactRun
#print axioms committed
#print axioms reserve_iff
#print axioms overflow
#print axioms total
#print axioms admit_iff
#print axioms paid
#print axioms recheck
#print axioms refusal
#print axioms partialPayment
#print axioms reserveFailure
#print axioms admitFailure
end Fastpq.Security.DeployTapeWork
