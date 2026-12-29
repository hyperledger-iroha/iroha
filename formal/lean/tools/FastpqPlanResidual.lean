import FastpqPlanCollect
import FastpqHeapGrants

/-! Collection of the five FRI multiproof plans can stop before the
array conversion. Rust 1.99.1 core::iter::adapters::try_process drops
the partial Vec when a residual is returned. Vec::drop visits the
initialized slice, then RawVec::drop deallocates its full capacity.

This module models the collect expression. The caller still owns its
earlier locals. The constructor supplies the current error or plan, and
the allocator supplies the addresses. An infallible allocation failure
takes the abort path of the default std allocation error handler. -/

-- Rust: crates/fastpq_prover/src/backend/deep_proof.rs::fn new(queries: &[usize])
-- Rust: crates/fastpq_prover/src/backend/merkle_multiproof.rs::struct MultiproofPlan {
-- Rust: crates/fastpq_prover/src/backend/merkle_multiproof.rs::struct SiblingPosition {
namespace Fastpq.Security.PlanResidual
open PlanCollect (Input Field request off before Vec collect payload)
open HeapGrants (Safe)
open HeapWrite (alloc Before)
open DecodedHeap (Request State header retire)
open HeapBridge (Placed)
open HeapPlan (Address Valid)
open ReturnBytes (Memory)
open ReportDrop (Owners consume unmap)
open ProofArrays (DeepProof)
set_option maxRecDepth 16384
set_option maxHeartbeats 2400000

/-- The record is 96 bytes wide. The two vector headers occupy the first
48 bytes. The remaining scalar fields need no destructor. -/
def moved (a : Address) (d : DeepProof) (u : Nat) (j : Fin 5) (f : Field) : Request :=
  {request a d j f with slot := u+96*j.val+off f}

def pair (a : Address) (d : DeepProof) (u : Nat) (j : Fin 5) :=
  [moved a d u j .indices,moved a d u j .siblings]

def rows (a : Address) (d : DeepProof) (u : Nat) (i : Fin 5) :=
  ((List.finRange 5).take i.val).flatMap (pair a d u)

/-- The Vec itself is held as a value, with no modeled memory slot.
Slot zero is unused by the allocation table and never read. -/
def backing (v : Vec) : Request := ⟨0,8,96,⟨v.ptr,v.len,v.cap⟩⟩

def buffer (u : Nat) (i : Fin 5) : Request :=
  ⟨0,8,96,⟨if i.val = 0 then 8 else u,i.val,if i.val = 0 then 0 else 4⟩⟩

def owned (a : Address) (d : DeepProof) (u : Nat) (i : Fin 5) :=
  rows a d u i ++ [buffer u i]

/-- The first request for space is made after producing the first
plan. An empty prefix therefore requires no valid allocator response. -/
def Fits (u : Nat) (i : Fin 5) :=
  0 < i.val → BodyArguments.entrySP ≤ u ∧ u%8 = 0 ∧ u+384 ≤ 2^64

def code (q : Request) := (q.slot,q.alignment,q.stride)

/-- Drops proceed in increasing element order, with indices before
siblings in each element. The full RawVec is released separately. -/
def program (v : Vec) :=
  (List.range v.len).flatMap (fun j => [(v.ptr+96*j,8,8),(v.ptr+96*j+24,8,16)])

theorem layout (m tape : Memory) (a : Address) (d : DeepProof) (u : Nat) (i : Fin 5) :
    let v := before m tape u i
    v.len = i.val ∧ backing v = buffer u i ∧
    (backing v).bytes = (if i.val = 0 then 0 else 384) ∧
    (rows a d u i).length = 2*i.val ∧ (rows a d u i).map code = program v := by
  have cases5 : i = 0 ∨ i = 1 ∨ i = 2 ∨ i = 3 ∨ i = 4 := by omega
  rcases cases5 with rfl|rfl|rfl|rfl|rfl <;> exact ⟨rfl,rfl,rfl,rfl,rfl⟩

private theorem where_row {a d u i q} (mem : q ∈ rows a d u i) :
    ∃ j : Fin 5, j.val < i.val ∧ ∃ f, q = moved a d u j f := by
  obtain ⟨j,seen,which⟩ := List.mem_flatMap.mp mem
  obtain ⟨k,hk,eq⟩ := List.getElem_of_mem seen
  rw [List.getElem_take,List.getElem_finRange] at eq
  rw [List.length_take] at hk
  have lt : j.val < i.val := by subst j; change k < i.val; omega
  refine ⟨j,lt,?_⟩
  simp only [pair,List.mem_cons,List.not_mem_nil,or_false] at which
  rcases which with eq|eq
  · exact ⟨.indices,eq⟩
  · exact ⟨.siblings,eq⟩

private theorem write_here (b r : Memory) (p j : Nat) (inside : j < 96) :
    PlanCollect.write b r p (p+j) = r j := by simp [PlanCollect.write,inside]

private theorem earlier (b r : Memory) (p j : Nat) (lt : j < p) :
    PlanCollect.write b r p j = b j := by
  simp [PlanCollect.write,Nat.not_le_of_gt lt]

/-- Even the shortest prefix is read from the bytes written so far.
The fourth and fifth plans need never be produced. -/
theorem initialized (base tape : Memory) (u : Nat) (i j : Fin 5) (lt : j.val < i.val)
    (k : Nat) (within : k < 96) :
    (before base tape u i).mem (u+96*j.val+k) = payload tape j k := by
  have cases5 : i = 0 ∨ i = 1 ∨ i = 2 ∨ i = 3 ∨ i = 4 := by omega
  rcases cases5 with rfl|rfl|rfl|rfl|rfl
  · omega
  · have eq : j = 0 := by omega
    subst j
    exact write_here _ _ _ _ within
  · change PlanCollect.write _ _ (u+96) _ = _
    by_cases first : j = 0
    · subst j
      rw [earlier _ _ _ _ (by simp; omega)]
      exact write_here _ _ _ _ within
    · have eq : j = 1 := by omega
      subst j
      exact write_here _ _ _ _ within
  · change PlanCollect.write _ _ (u+192) _ = _
    have cases3 : j = 0 ∨ j = 1 ∨ j = 2 := by omega
    rcases cases3 with rfl|rfl|rfl
    · rw [earlier _ _ _ _ (by simp; omega),PlanCollect.two,earlier _ _ _ _ (by simp; omega)]
      exact write_here _ _ _ _ within
    · rw [earlier _ _ _ _ (by simp; omega)]
      exact write_here _ _ _ _ within
    · exact write_here _ _ _ _ within
  · exact PlanCollect.prefix_byte _ _ _ _ (by omega) _ within

theorem descriptors (m base : Memory) (a : Address) (d : DeepProof) (ok : Placed a d)
    (u : Nat) (i : Fin 5) (fit : Fits u i) (q : Request) (mem : q ∈ rows a d u i) :
    Valid q ∧ header (before base (PlanEntry.tape m a d) u i).mem q.slot = some q.header ∧
      (buffer u i).header.pointer ≤ q.slot ∧
      q.slot+24 ≤ (buffer u i).header.pointer+(buffer u i).bytes := by
  obtain ⟨j,lt,f,rfl⟩ := where_row mem
  have pos : 0 < i.val := by omega
  obtain ⟨_,align,room⟩ := fit pos
  have field : off f = 0 ∨ off f = 24 := by cases f <;> simp [off]
  have original := (ok.2.2 _ (List.mem_of_getElem? (PlanCollect.indexed a d j f))).1
  refine ⟨⟨?_,?_,original.2.2⟩,?_,?_⟩
  · change (u+96*j.val+off f)%8 = 0
    omega
  · change u+96*j.val+off f+24 ≤ 2^64
    omega
  · refine Eq.trans ?_ (PlanCollect.produced m a d ok j f)
    apply DecodeMoves.header_eq
    intro k hk
    change (before base (PlanEntry.tape m a d) u i).mem (u+96*j.val+off f+k) = _
    rw [Nat.add_assoc]
    exact initialized _ _ _ i j lt _ (by omega)
  · simp only [moved,buffer,Nat.ne_of_gt pos,↓reduceIte,Request.bytes]
    omega

/-- Read and consume each descriptor before reading the next one.
No descriptor list is supplied by the caller. -/
def execute : State → List (Nat × Nat × Nat) → Option (List Request × State)
  | s, [] => some ([],s)
  | s, (p,alignment,stride)::ops => do
    let q ← DecodedHeap.read s.2 p ⟨0,alignment,stride⟩
    let u ← DecodedHeap.step s q
    let later ← execute u ops
    return (q::later.1,later.2)

private theorem execute_exact {s t : State} {qs : List Request}
    (valid : ∀ q ∈ qs, Valid q) (run : retire s qs = some t) :
    execute s (qs.map code) = some (qs,t) := by
  induction qs generalizing s with
  | nil => cases run; rfl
  | cons q qs ih =>
    obtain ⟨u,head,tail⟩ := Option.bind_eq_some_iff.mp run
    have found := (DecodedHeap.request _ _ _ head).1
    have ok := valid q (.head _)
    have read : DecodedHeap.read s.2 q.slot ⟨0,q.alignment,q.stride⟩ = some q :=
      (DecodedHeap.read_iff ..).mpr ⟨rfl,rfl,rfl,ok.1,ok.2.1,found,ok.2.2⟩
    have more := ih (fun r mem => valid r (.tail _ mem)) tail
    simp only [List.map_cons,code,execute,read,head,more,bind,Option.bind_some]
    rfl

/-- RawVec::drop uses the backing layout even when only one of the
four elements has been initialized. No Vec header is read here. -/
def deallocate (t : State) (q : Request) : Option State :=
  if q.bytes = 0 then some t else
    ReportDrop.execute t.1 t.2 0 0 (.free q.header.pointer q.bytes q.alignment)

def dispose (h : Owners) (v : Vec) : Option (List Request × State) := do
  let tail ← execute (h,v.mem) (program v)
  let finalState ← deallocate tail.2 (backing v)
  return (tail.1 ++ [backing v],finalState)

private theorem raw {q : Request} {rest : List Request} (m : Memory)
    (ok : Safe (q::rest)) :
    deallocate (alloc (q::rest),m) q =
      some (alloc rest,unmap m q.header.pointer q.bytes) := by
  by_cases empty : q.bytes = 0
  · have noChange : unmap m q.header.pointer q.bytes = m := by
      funext i
      unfold unmap
      split
      · omega
      · rfl
    rw [noChange]
    simp only [deallocate,alloc,empty,↓reduceIte]
  · have pos := Nat.pos_of_ne_zero empty
    have last : Safe (rest ++ [q]) := ok.perm (List.perm_append_comm (l₁ := [q]) (l₂ := rest))
    have noneAt := last.unused q (.head _) pos
    have pop : consume (alloc (q::rest)) q.header.pointer = alloc rest := by
      simp only [consume,alloc,empty,↓reduceIte]
      change Owners.mk _ = Owners.mk (alloc rest).live
      rw [Owners.mk.injEq]
      funext p
      by_cases same : p = q.header.pointer <;> simp [same,noneAt]
    simp only [deallocate,empty,ReportDrop.execute,ok.live q (.head _) pos,↓reduceIte,pop]

private theorem ordered {qs : List Request} {parent : Request} {rest : List Request}
    (safe : Safe (qs ++ parent::rest))
    (inside : ∀ q ∈ qs, parent.header.pointer ≤ q.slot ∧
      q.slot+24 ≤ parent.header.pointer+parent.bytes) :
    qs.Pairwise Before := by
  have all (q) (hq : q ∈ qs) (r) (hr : r ∈ qs) : Before q r := by
    intro pos
    have bounds := inside r hr
    have apart := safe.cross q hq parent (.head _) pos (by omega)
    unfold ReturnBytes.Apart at apart ⊢
    omega
  clear safe inside
  induction qs with
  | nil => exact .nil
  | cons q qs ih =>
    exact List.pairwise_cons.mpr ⟨fun r mem => all q (.head _) r (.tail _ mem),
      ih (fun x hx y hy => all x (.tail _ hx) y (.tail _ hy))⟩

/-- The contents of unrelated addresses are the original bytes before
entering the collecting loop. -/
theorem untouched (base tape : Memory) (u : Nat) (i : Fin 5) (p : Nat)
    (outside : p < (buffer u i).header.pointer ∨
      (buffer u i).header.pointer+(buffer u i).bytes ≤ p) :
    (before base tape u i).mem p = base p := by
  by_cases empty : i.val = 0
  · have eq : i = 0 := by omega
    subst i
    rfl
  simp only [buffer,empty,↓reduceIte,Request.bytes] at outside
  have cases4 : i = 1 ∨ i = 2 ∨ i = 3 ∨ i = 4 := by omega
  have here (b r : Memory) (k : Nat) (small : k ≤ 288) :
      PlanCollect.write b r (u+k) p = b p := by
    unfold PlanCollect.write
    split
    · omega
    · rfl
  have one : PlanCollect.one base tape u p = base p := here _ _ 0 (by decide)
  have two : PlanCollect.two base tape u p = base p := (here _ _ 96 (by decide)).trans one
  have three : PlanCollect.three base tape u p = base p := (here _ _ 192 (by decide)).trans two
  have four : PlanCollect.four base tape u p = base p := (here _ _ 288 (by decide)).trans three
  rcases cases4 with rfl|rfl|rfl|rfl
  · exact one
  · exact two
  · exact three
  · exact four

def erase (m : Memory) (qs : List Request) : Memory :=
  fun p => if qs.any (fun q => decide (q.header.pointer ≤ p ∧ p < q.header.pointer+q.bytes))
    then none else m p

private theorem footprint (base tape : Memory) (u : Nat) (i : Fin 5) (qs : List Request) :
    unmap (erase (before base tape u i).mem qs)
        (buffer u i).header.pointer (buffer u i).bytes =
      erase base (qs ++ [buffer u i]) := by
  funext p
  unfold unmap erase
  simp only [List.any_append,List.any_cons,List.any_nil,Bool.or_false,Bool.or_eq_true,
    decide_eq_true_eq]
  split
  · rename_i hit
    simp [hit]
  · rename_i miss
    simp only [miss,or_false,untouched base tape u i p (by omega)]

/-- No unused element is read. Exactly the initialized field grants
and the full nonempty backing allocation are consumed. -/
theorem disposed (m base : Memory) (a : Address) (d : DeepProof) (ok : Placed a d)
    (u : Nat) (i : Fin 5) (fit : Fits u i) (rest : List Request)
    (safe : Safe (owned a d u i ++ rest)) :
    dispose (alloc (owned a d u i ++ rest)) (before base (PlanEntry.tape m a d) u i) =
      some (owned a d u i,alloc rest,erase base (owned a d u i)) := by
  simp only [owned,List.append_assoc,List.singleton_append] at safe ⊢
  have reads := descriptors m base a d ok u i fit
  have order := ordered safe (fun q mem => (reads q mem).2.2)
  have live := fun q mem => safe.live q (List.mem_append_left _ mem)
  obtain ⟨t,done⟩ := HeapWrite.retire_ok
    (alloc (rows a d u i ++ buffer u i :: rest),(before base (PlanEntry.tape m a d) u i).mem)
    (rows a d u i) (fun q mem => (reads q mem).2.1) live order safe.left.nodup
  have exactRun := execute_exact (fun q mem => (reads q mem).1) done
  have shape := layout base (PlanEntry.tape m a d) a d u i
  rw [shape.2.2.2.2] at exactRun
  have remaining := (safe.retired done).1
  have memEq : t.2 = erase (before base (PlanEntry.tape m a d) u i).mem (rows a d u i) :=
    funext (HeapWrite.retire_memory _ _ _ done)
  simp only [dispose,exactRun,bind,Option.bind_some,shape.2.1]
  have old : t = (alloc (buffer u i::rest),
      erase (before base (PlanEntry.tape m a d) u i).mem (rows a d u i)) :=
    Prod.ext remaining memEq
  rw [old,raw _ safe.right,Option.bind_some,footprint]
  rfl


theorem removed {qs : List Request} (m : Memory) {q : Request} (mem : q ∈ qs)
    (p : Nat) (inside : q.header.pointer ≤ p ∧ p < q.header.pointer+q.bytes) :
    erase m qs p = none := by
  unfold erase
  have hit : qs.any (fun x => decide (x.header.pointer ≤ p ∧ p < x.header.pointer+x.bytes)) =
      true := List.any_eq_true.mpr ⟨q,mem,decide_eq_true inside⟩
  rw [hit]
  rfl

theorem preserved {qs rest : List Request} (m : Memory) (safe : Safe (qs ++ rest))
    (r : Request) (mem : r ∈ rest) (pos : 0 < r.bytes) :
    (alloc rest).live r.header.pointer = some (.allocation r.bytes r.alignment) ∧
    ∀ p, r.header.pointer ≤ p → p < r.header.pointer+r.bytes → erase m qs p = m p := by
  refine ⟨safe.right.live r mem pos,?_⟩
  intro p lo hi
  unfold erase
  split
  · rename_i hit
    obtain ⟨q,mq,active⟩ := List.any_eq_true.mp hit
    have inside := of_decide_eq_true active
    have apart := safe.cross q mq r mem (by omega) pos
    unfold ReturnBytes.Apart at apart
    omega
  · rfl

variable {ε : Type}

def Failed (d : DeepProof) (fail : Input → Option ε) (i : Fin 5) (e : ε) :=
  (∀ j : Fin 5, j < i → fail (PlanCollect.input d j) = none) ∧
    fail (PlanCollect.input d i) = some e

private theorem first (d : DeepProof) (fail : Input → Option ε) :
    PlanCollect.Clear d fail ∨ ∃ i e, Failed d fail i e := by
  have least (k : Nat) :
      (∀ j : Fin 5, j.val < k → fail (PlanCollect.input d j) = none) ∨
      ∃ i e, Failed d fail i e := by
    induction k with
    | zero => exact .inl (fun _ h => by omega)
    | succ k ih =>
      rcases ih with prev|bad
      · by_cases lt : k < 5
        · cases now : fail (PlanCollect.input d ⟨k,lt⟩) with
          | none =>
            left
            intro j h
            by_cases earlier : j.val < k
            · exact prev j earlier
            · have eq : j = ⟨k,lt⟩ := Fin.ext (by change j.val = k; omega)
              exact eq.symm ▸ now
          | some e => exact .inr ⟨⟨k,lt⟩,e,prev,now⟩
        · exact .inl (fun j _ => prev j (by omega))
      · exact .inr bad
  rcases least 5 with all|bad
  · exact .inl (fun i => all i i.isLt)
  · exact .inr bad

/-- Every returned residual has the first failing index and the
corresponding initialized Vec, including the no-allocation case. -/
theorem residual_inv (d : DeepProof) (base tape : Memory) (space : PlanCollect.Allocation)
    (fail : Input → Option ε) (i : Fin 5) (e : ε) (v : Vec)
    (run : collect d base tape space fail = .residual i e v) :
    Failed d fail i e ∧ (i.val = 0 ∨ space.first = some v.ptr) ∧ v = before base tape v.ptr i := by
  obtain ⟨_|u,grown⟩ := space
  · cases initial : fail (PlanCollect.input d 0) with
    | none =>
      rw [PlanCollect.first_abort _ _ _ _ _ initial] at run
      contradiction
    | some err =>
      rw [PlanCollect.initial_error _ _ _ _ _ _ initial] at run
      obtain ⟨rfl,rfl,rfl⟩ := PlanCollect.Exit.residual.inj run
      exact ⟨⟨fun j h => by omega,initial⟩,.inl rfl,rfl⟩
  · rcases first d fail with all|⟨j,err,bad⟩
    · rw [PlanCollect.outcome _ _ _ _ _ _ all] at run
      cases grown <;> cases run
    · rw [PlanCollect.first_error _ _ _ _ _ _ _ _ bad.1 bad.2] at run
      obtain ⟨rfl,rfl,rfl⟩ := PlanCollect.Exit.residual.inj run
      refine ⟨bad,?_⟩
      have choices : j = 0 ∨ j = 1 ∨ j = 2 ∨ j = 3 ∨ j = 4 := by omega
      rcases choices with rfl|rfl|rfl|rfl|rfl
      · exact ⟨.inl rfl,rfl⟩
      all_goals exact ⟨.inr rfl,rfl⟩

/-- The error path drops the partial value. Abort captures the
pre-termination state and has no Rust continuation or drop trace. -/
inductive Outcome (ε : Type) where
  | ready (h : Owners) (v : Vec)
  | error (i : Fin 5) (e : ε) (drops : List Request) (finalState : State)
  | abort (i : Fin 5) (h : Owners) (v : Vec)

def finish (h : Owners) : PlanCollect.Exit ε → Option (Outcome ε)
  | .done v => some (.ready h v)
  | .residual i e v => (dispose h v).map (fun t => .error i e t.1 t.2)
  | .abort i v => some (.abort i h v)

/-- An error from the first constructor precedes any backing grant.
Later errors use only the first grant and never consult the growth
response, even if all four original slots have been filled. -/
theorem residual (m base : Memory) (a : Address) (d : DeepProof) (ok : Placed a d)
    (fail : Input → Option ε) (i : Fin 5) (e : ε) (bad : Failed d fail i e)
    (u : Nat) (space : PlanCollect.Allocation) (reached : i.val = 0 ∨ space.first = some u)
    (fit : Fits u i) (rest : List Request) (safe : Safe (owned a d u i ++ rest)) :
    finish (alloc (owned a d u i ++ rest))
        (collect d base (PlanEntry.tape m a d) space fail) =
      some (.error i e (owned a d u i) (alloc rest,erase base (owned a d u i))) := by
  have result : collect d base (PlanEntry.tape m a d) space fail =
      .residual i e (before base (PlanEntry.tape m a d) u i) := by
    rcases reached with empty|grant
    · have eq : i = 0 := by omega
      subst i
      exact PlanCollect.initial_error _ _ _ _ _ _ bad.2
    · obtain ⟨_,v⟩ := space
      simp only at grant
      subst_vars
      exact PlanCollect.first_error _ _ _ _ v _ _ _ bad.1 bad.2
  rw [result,finish,disposed _ _ _ _ ok _ _ fit rest safe]
  rfl

/-- The two infallible reserve calls can fail only after the producer
has returned a plan. A first constructor error therefore outranks a
missing initial grant. The fifth error outranks a missing growth grant. -/
theorem abort_iff (d : DeepProof) (base tape : Memory) (space : PlanCollect.Allocation)
    (fail : Input → Option ε) (h : Owners) (i : Fin 5) (v : Vec) :
    finish h (collect d base tape space fail) = some (.abort i h v) ↔
      (space.first = none ∧ fail (PlanCollect.input d 0) = none ∧ i = 0 ∧ v = ⟨base,8,0,0⟩) ∨
      (∃ u, space = ⟨some u,none⟩ ∧ PlanCollect.Clear d fail ∧
        i = 4 ∧ v = before base tape u 4) := by
  constructor
  · intro run
    obtain ⟨_|u,grown⟩ := space
    · cases initial : fail (PlanCollect.input d 0) with
      | none =>
        rw [PlanCollect.first_abort _ _ _ _ _ initial,finish] at run
        obtain ⟨rfl,_,rfl⟩ := Outcome.abort.inj (Option.some.inj run)
        exact .inl ⟨rfl,rfl,rfl,rfl⟩
      | some e =>
        rw [PlanCollect.initial_error _ _ _ _ _ _ initial,finish] at run
        cases Option.map_eq_some_iff.mp run with
        | intro _ hit => cases hit.2
    · rcases first d fail with clear|⟨j,e,bad⟩
      · rw [PlanCollect.outcome _ _ _ _ _ _ clear] at run
        cases grown with
        | none =>
          obtain ⟨rfl,_,rfl⟩ := Outcome.abort.inj (Option.some.inj run)
          exact .inr ⟨u,rfl,clear,rfl,rfl⟩
        | some p => cases run
      · rw [PlanCollect.first_error _ _ _ _ _ _ _ _ bad.1 bad.2,finish] at run
        obtain ⟨_,_,absurd⟩ := Option.map_eq_some_iff.mp run
        cases absurd
  · rintro (⟨missing,initial,rfl,rfl⟩|⟨u,rfl,all,rfl,rfl⟩)
    · obtain ⟨p,grown⟩ := space
      change p = none at missing
      subst p
      rw [PlanCollect.first_abort _ _ _ _ _ initial]
      rfl
    · rw [PlanCollect.outcome _ _ _ _ _ _ all]
      rfl

/-- The zero-capacity entry in the descriptor trace never emits a
deallocation. Every nonempty prefix releases the outer buffer last. -/
theorem release_order (a : Address) (d : DeepProof) (u : Nat) (i : Fin 5) :
    DecodedHeap.released (owned a d u i) =
      DecodedHeap.released (rows a d u i) ++ (if i.val = 0 then [] else [u]) := by
  have last : DecodedHeap.released [buffer u i] = (if i.val = 0 then [] else [u]) := by
    by_cases eq : i.val = 0 <;> simp [DecodedHeap.released,buffer,eq,Request.bytes]
  unfold owned
  induction rows a d u i with
  | nil => exact last
  | cons q qs ih =>
    simp only [List.cons_append,DecodedHeap.released,ih]
    split <;> rfl

/-- Earlier retained descriptors consist of the twenty decoded vectors,
the initial plan's two fields and five cloned index vectors. Additional
caller-owned allocations, including the working indices, can be passed
through rest. No terminal plan or later round has been constructed. -/
def retained (a : Address) (d : DeepProof) (rest : List Request) :=
  (HeapBridge.dst a d).take 27 ++ rest

/-- Grant records use the retained slots. The active collection holds
the very same allocations at different descriptor addresses. -/
def inventory (a : Address) (d : DeepProof) (u : Nat) (i : Fin 5)
    (count : Nat) (rest : List Request) :=
  (HeapBridge.dst a d).take (27+2*count) ++ [buffer u i] ++ rest

private theorem same_grants (a : Address) (d : DeepProof) (u : Nat) (i : Fin 5)
    (rest : List Request) :
    (inventory a d u i i.val rest).map HeapWrite.grant =
      (((HeapBridge.dst a d).take 27 ++ owned a d u i) ++ rest).map HeapWrite.grant := by
  unfold inventory
  simp only [List.map_append]
  have cases5 : i = 0 ∨ i = 1 ∨ i = 2 ∨ i = 3 ∨ i = 4 := by omega
  rcases cases5 with rfl|rfl|rfl|rfl|rfl <;> rfl

private theorem rehome {xs ys : List Request}
    (same : xs.map HeapWrite.grant = ys.map HeapWrite.grant) (safe : Safe xs) : Safe ys := by
  induction xs generalizing ys with
  | nil =>
    cases ys with
    | nil => exact safe
    | cons => cases same
  | cons q qs ih =>
    cases ys with
    | nil => cases same
    | cons r rs =>
      simp only [List.map_cons,List.cons.injEq] at same
      have tail := ih same.2 safe.tail
      obtain ⟨ptr,size,_⟩ := Prod.mk.inj same.1 |>.imp_right Prod.mk.inj
      refine ⟨?_,List.pairwise_cons.mpr ⟨?_,tail.2⟩⟩
      · intro x mem
        rcases List.mem_cons.mp mem with rfl|later
        · rw [← ptr,← size]
          exact safe.1 q (.head _)
        · exact tail.1 x later
      · intro x mem
        have hit : HeapWrite.grant x ∈ qs.map HeapWrite.grant := by
          rw [same.2]
          exact List.mem_map.mpr ⟨x,mem,rfl⟩
        obtain ⟨y,hy,eq⟩ := List.mem_map.mp hit
        simp only [HeapWrite.grant,Prod.mk.injEq] at eq
        unfold HeapGrants.Fresh
        rw [← ptr,← size,← eq.1,← eq.2.1]
        exact (List.pairwise_cons.mp safe.2).1 y hy

theorem inventory_eq {a d u i rest} (safe : Safe (inventory a d u i i.val rest)) :
    Safe (owned a d u i ++ retained a d rest) ∧
    alloc (inventory a d u i i.val rest) = alloc (owned a d u i ++ retained a d rest) := by
  have same := same_grants a d u i rest
  have moved := rehome same safe
  have perm : (((HeapBridge.dst a d).take 27 ++ owned a d u i) ++ rest).Perm
      (owned a d u i ++ retained a d rest) := by
    rw [retained,← List.append_assoc]
    exact List.perm_append_comm.append_right _
  exact ⟨moved.perm perm,(HeapWrite.alloc_eq _ _ same).trans (moved.alloc_perm perm)⟩

/-- An ordinary residual leaves the earlier allocations owned by the
caller. Each surviving byte agrees with the memory before collection. -/
theorem cleanup (m base : Memory) (a : Address) (d : DeepProof) (ok : Placed a d)
    (fail : Input → Option ε) (i : Fin 5) (e : ε) (bad : Failed d fail i e)
    (u : Nat) (space : PlanCollect.Allocation) (reached : i.val = 0 ∨ space.first = some u)
    (fit : Fits u i) (rest : List Request) (safe : Safe (inventory a d u i i.val rest)) :
    finish (alloc (inventory a d u i i.val rest))
        (collect d base (PlanEntry.tape m a d) space fail) =
      some (.error i e (owned a d u i) (alloc (retained a d rest),erase base (owned a d u i))) ∧
    (DecodedHeap.released (owned a d u i)).Nodup ∧
    (∀ q ∈ owned a d u i, ∀ p, q.header.pointer ≤ p → p < q.header.pointer+q.bytes →
      erase base (owned a d u i) p = none) ∧
    ∀ q ∈ retained a d rest, 0 < q.bytes →
      (alloc (retained a d rest)).live q.header.pointer = some (.allocation q.bytes q.alignment) ∧
      ∀ p, q.header.pointer ≤ p → p < q.header.pointer+q.bytes →
        erase base (owned a d u i) p = base p := by
  obtain ⟨valid,eq⟩ := inventory_eq safe
  rw [eq]
  exact ⟨residual m base a d ok fail i e bad u space reached fit _ valid,valid.left.nodup,
    fun q mem p lo hi => removed base mem p ⟨lo,hi⟩,preserved base valid⟩

/-- On both abort branches the pending item has been produced and its
two initialized fields remain owned. A failed reallocation leaves the
previous four plans in their original backing memory at termination. -/
theorem pending (m base : Memory) (a : Address) (d : DeepProof) (ok : Placed a d)
    (fail : Input → Option ε) (i : Fin 5) (space : PlanCollect.Allocation)
    (v : Vec) (rest : List Request)
    (run : collect d base (PlanEntry.tape m a d) space fail = .abort i v)
    (safe : Safe (inventory a d v.ptr i (i.val+1) rest)) :
    let h := alloc (inventory a d v.ptr i (i.val+1) rest)
    finish h (collect d base (PlanEntry.tape m a d) space fail) = some (.abort i h v) ∧
    fail (PlanCollect.input d i) = none ∧
    (v.len = i.val ∧ ((i = 0 ∧ v.cap = 0) ∨ (i = 4 ∧ v.cap = 4 ∧
      h.live v.ptr = some (.allocation 384 8)))) ∧
    ∀ j : Fin 5, j ≤ i → ∀ f,
      header (payload (PlanEntry.tape m a d) j) (off f) = some (request a d j f).header ∧
      (j < i → header v.mem (v.ptr+96*j.val+off f) = some (request a d j f).header) ∧
      (0 < (request a d j f).bytes → h.live (request a d j f).header.pointer =
        some (.allocation (request a d j f).bytes (request a d j f).alignment)) := by
  let h := alloc (inventory a d v.ptr i (i.val+1) rest)
  have stop : finish h (collect d base (PlanEntry.tape m a d) space fail) =
      some (.abort i h v) := by rw [run]; rfl
  have cases := (abort_iff _ _ _ _ _ _ _ _).mp stop
  refine ⟨stop,?_,?_,?_⟩
  · rcases cases with ⟨_,initial,rfl,_⟩|⟨_,_,all,_,_⟩
    · exact initial
    · exact all _
  · rcases cases with ⟨_,_,rfl,rfl⟩|⟨u,_,_,rfl,rfl⟩
    · exact ⟨rfl,.inl ⟨rfl,rfl⟩⟩
    · exact ⟨rfl,.inr ⟨rfl,rfl,safe.live (buffer u 4)
        (List.mem_append_left _ (List.mem_append_right _ (.head _))) (show 0 < 384 by decide)⟩⟩
  · intro j le f
    refine ⟨PlanCollect.produced m a d ok j f,?_,?_⟩
    · intro earlier
      rcases cases with ⟨_,_,rfl,_⟩|⟨u,_,_,rfl,rfl⟩
      · omega
      · refine Eq.trans ?_ (PlanCollect.produced m a d ok j f)
        apply DecodeMoves.header_eq
        intro k hk
        change PlanCollect.four base (PlanEntry.tape m a d) u (u+96*j.val+off f+k) = _
        rw [Nat.add_assoc]
        exact PlanCollect.prefix_byte _ _ _ _ (by omega) _ (by cases f <;> simp [off] <;> omega)
    · apply safe.live
      apply List.mem_append_left
      apply List.mem_append_left
      have bound : 27+2*j.val+off f/24 < 27+2*(i.val+1) := by
        cases f <;> simp only [off] <;> omega
      exact List.mem_of_getElem? ((List.getElem?_take_of_lt bound).trans
        (PlanCollect.indexed a d j f))

/-- An arbitrary observed residual suffices to determine the complete
drop result, without a supplied failing position in the input stream. -/
theorem observed (m base : Memory) (a : Address) (d : DeepProof) (ok : Placed a d)
    (fail : Input → Option ε) (i : Fin 5) (e : ε) (v : Vec) (space : PlanCollect.Allocation)
    (run : collect d base (PlanEntry.tape m a d) space fail = .residual i e v)
    (fit : Fits v.ptr i) (rest : List Request)
    (safe : Safe (inventory a d v.ptr i i.val rest)) :
    finish (alloc (inventory a d v.ptr i i.val rest)) (.residual i e v) =
      some (.error i e (owned a d v.ptr i)
        (alloc (retained a d rest),erase base (owned a d v.ptr i))) := by
  obtain ⟨bad,reached,_⟩ := residual_inv _ _ _ _ _ _ _ _ run
  exact run ▸ (cleanup m base a d ok fail i e bad v.ptr space reached fit rest safe).1

end Fastpq.Security.PlanResidual
