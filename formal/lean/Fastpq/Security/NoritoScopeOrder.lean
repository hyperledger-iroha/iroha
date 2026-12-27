import Fastpq.Security.NoritoScopeVerifier

/-! Event order for synchronous Norito charges on distinct active counters.
Each debit visits layers in protocol order. A refusal leaves the successfully
visited prefix charged. The verifier only observes success, which is invariant
under the rotation at an enclosing decode-attempt boundary. -/

-- Rust: crates/norito/src/core.rs::fn charge_atomic_budget(
-- Rust: crates/norito/src/core.rs::fn enforce_decode_sequence_length(
-- Rust: crates/norito/src/core.rs::fn reserve_allocation_in(
-- Rust: crates/norito/src/core/decode_attempt.rs::fn layers_in_order<'a>(
-- Rust: crates/norito/src/core/budget_scope.rs::fn get(self, index: usize)
-- Rust: crates/norito/src/core/budget_context_tests.rs::fn sequence_ceiling_and_cumulative_refusals_keep_each_original_charge()
-- Rust: crates/norito/src/lib.rs::fn decode_canonical_with_limits_into_slot<

namespace Fastpq.Security.NoritoScope.Order

inductive Counter where
  | elements | bytes

def left : Counter → Usage → Nat
  | .elements, b => b.elements
  | .bytes, b => b.bytes

def setLeft : Counter → Nat → Usage → Usage
  | .elements, n, b => { b with elements := n }
  | .bytes, n, b => { b with bytes := n }

def spend (k : Counter) (n : Nat) (b : Usage) :=
  setLeft k (left k b - n) b

def debit (k : Counter) (n : Nat) : List Usage → Bool × List Usage
  | [] => (true,[])
  | b::bs =>
    if n ≤ left k b then
      let r := debit k n bs
      (r.1,spend k n b :: r.2)
    else (false,b::bs)

/-- A checked counter update, including a zero charge, in residual form. -/
theorem charged (k : Counter) (n used limit : Nat) (b : Usage) (bs : List Usage)
    (valid : used ≤ limit) (width : limit < 2^64) (balance : left k b = limit - used) :
    debit k n (b::bs) =
      match atomic used n limit with
      | none => (false,b::bs)
      | some now =>
        let r := debit k n bs
        (r.1,setLeft k (limit - now) b :: r.2) := by
  rw [debit,atomic_exact _ _ _ width,balance]
  by_cases ok : used + n ≤ limit
  · rw [if_pos ok,if_pos (by omega : n ≤ limit - used)]
    simp only [spend,balance,Nat.sub_sub]
  · rw [if_neg ok,if_neg (by omega : ¬n ≤ limit - used)]

theorem refusal (k : Counter) (n : Nat) (before : List Usage) (b : Usage) (after : List Usage)
    (paid : ∀ a ∈ before, n ≤ left k a) (short : left k b < n) :
    debit k n (before ++ b::after) = (false,before.map (spend k n) ++ b::after) := by
  induction before with
  | nil => simp [debit,Nat.not_le.mpr short]
  | cons a as ih =>
    simp only [List.cons_append,debit,if_pos (paid a (by simp)),List.map_cons,
      ih (fun x hx => paid x (List.mem_cons_of_mem _ hx))]

theorem passes (k : Counter) (n : Nat) (bs : List Usage) :
    (debit k n bs).1 = true ↔ ∀ b ∈ bs, n ≤ left k b := by
  induction bs with
  | nil => simp [debit]
  | cons a as ih =>
    rw [debit]
    split
    · next h => simp [h,ih]
    · next h => simp [h]

theorem balances (k : Counter) (n : Nat) (bs : List Usage) (ok : (debit k n bs).1 = true) :
    (debit k n bs).2 = bs.map (spend k n) := by
  induction bs with
  | nil => rfl
  | cons a as ih =>
    rw [debit] at ok ⊢
    split at ok <;> rename_i h
    · rw [if_pos h]
      exact congrArg (List.cons _) (ih ok)
    · contradiction

/-- Stateless tests precede the element walk. A failed element walk
skips the allocation walk. The two walks keep independent balances. -/
abbrev admit (u b : Usage) := u.sequence ≤ b.sequence ∧ u.field ≤ b.field ∧ u.depth ≤ b.depth

def event (u : Usage) (bs : List Usage) : Bool × List Usage :=
  if bs.all (fun b => decide (admit u b)) then
    let r := debit .elements u.elements bs
    if r.1 then debit .bytes u.bytes r.2 else r
  else (false,bs)

def result (r : Bool × List Usage) : Option (List Usage) := if r.1 then some r.2 else none

theorem event_exact (u : Usage) (bs : List Usage) :
    result (event u bs) =
      if bs.all (fits u) then some (bs.map (fun b => remaining b u)) else none := by
  have eq : bs.all (fits u) = true ↔
      bs.all (fun b => decide (admit u b)) = true ∧
      (debit .elements u.elements bs).1 = true ∧
      (debit .bytes u.bytes (bs.map (spend .elements u.elements))).1 = true := by
    simp only [List.all_eq_true,fits_exact,decide_eq_true_eq,admit,passes,
      List.forall_mem_map,left,spend,setLeft]
    constructor
    · intro h
      exact ⟨fun b hb => ⟨(h b hb).1,(h b hb).2.1,(h b hb).2.2.2.2⟩,
        fun b hb => (h b hb).2.2.1, fun b hb => (h b hb).2.2.2.1⟩
    · rintro ⟨a,c,d⟩ b hb
      exact ⟨(a b hb).1,(a b hb).2.1,c b hb,d b hb,(a b hb).2.2⟩
  simp only [event,eq]
  split
  · next h =>
    simp only [h,true_and]
    split
    · next he =>
      rw [balances _ _ _ he]
      unfold result
      split
      · next ha =>
        rw [if_pos ⟨he,ha⟩,balances _ _ _ ha, List.map_map]
        rfl
      · next ha => rw [if_neg (fun e => ha e.2)]
    · next he => simp [result,he]
  · next h => rw [if_neg (fun e => h e.1)]; rfl

def runEvents (bs : List Usage) : List Usage → Option (List Usage)
  | [] => some bs
  | u::us => (result (event u bs)).bind fun next => runEvents next us

private theorem joined (u v b : Usage) :
    fits (join u v) b = true ↔ fits u b = true ∧ fits v (remaining b u) = true := by
  simp only [fits_exact,join,remaining]
  omega

/-- Transposing the two loops preserves acceptance and all final balances
on success. Refusal order is retained by debit, before applying result. -/
theorem transpose (bs us : List Usage) : runEvents bs us = walk bs us := by
  induction us generalizing bs with
  | nil => simp [runEvents,walk_exact,total,zero,fits,remaining]
  | cons u us ih =>
    have eq : bs.all (fits (join u (total us))) = true ↔
        bs.all (fits u) = true ∧ (bs.map (fun b => remaining b u)).all (fits (total us)) = true := by
      simp only [List.all_eq_true,joined,List.forall_mem_map]
      exact ⟨fun h => ⟨fun b hb => (h b hb).1,fun b hb => (h b hb).2⟩,
        fun h b hb => ⟨h.1 b hb,h.2 b hb⟩⟩
    simp only [runEvents,event_exact,walk_exact,total,eq]
    split
    · next h =>
      rw [Option.bind_some,ih,walk_exact]
      simp only [h,true_and,List.map_map,Function.comp_def,remaining,join,Nat.sub_sub]
    · next h => simp [h]

def ordered (bs : List Usage) (split : Nat) :=
  bs.drop split ++ bs.take split

theorem rotated (bs us : List Usage) (split : Nat) :
    (runEvents (ordered bs split) us).isSome = (walk bs us).isSome := by
  have same (f : Usage → Bool) : (ordered bs split).all f = bs.all f := by
    rw [ordered,List.all_append,Bool.and_comm,← List.all_append,List.take_append_drop]
  rw [transpose,walk_exact,walk_exact,same]
  split <;> rfl

/-- Rust first installs the defaults and then the explicit schema limits.
The logical intersection in nested lists the same scopes in reverse. -/
theorem typed (bs us : List Usage) (n allocation split : Nat) :
    (runEvents (ordered (bs ++ [defaults 64 n,schema n allocation]) split) us).isSome =
      nested bs n allocation us := by
  rw [rotated,nested,walk_exact,walk_exact]
  simp only [List.all_append,List.all_cons,List.all_nil,Bool.true_and,
    Bool.and_assoc,Bool.and_comm]
  split <;> rfl

theorem acceptance (e : Environment) (s : Submission) (d : ProofArrays.DeepProof) (split : Nat) :
    decode e s = some d ↔
      (s.bytes = NoritoProof.encode d ∧ ProofArrays.preflight d = true ∧
        NoritoProof.limits s.policy.proof d = true) ∧
      s.bytes.length - 40 ≤ e.archive ∧
      (runEvents (ordered (e.layers ++ [defaults 64 s.bytes.length,
        schema s.bytes.length s.policy.allocation]) split) (trace e.layout d)).isSome = true := by
  rw [decode_exact,resources,Bool.and_eq_true,decide_eq_true_eq,typed]

/-- The two distinct counters of the Rust cumulative-refusal test.
Each sequence charges its element count and one metadata byte per entry. -/
theorem resumed :
    let outer : Usage := ⟨9,1024,10,10,16⟩
    let inner : Usage := ⟨5,1024,9,7,16⟩
    let seq := fun n => event ⟨n,0,n,n,0⟩
    let r := seq 6 [outer,inner]
    let a := seq 5 r.2
    let b := seq 3 a.2
    let c := seq 2 b.2
    r = (false,[outer,inner]) ∧ a.1 = true ∧
      b = (false,[⟨9,1024,2,2,16⟩,⟨5,1024,1,2,16⟩]) ∧
      c = (false,[⟨9,1024,0,2,16⟩,⟨5,1024,1,2,16⟩]) := by decide

end Fastpq.Security.NoritoScope.Order
