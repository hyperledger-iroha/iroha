import FastpqDispatchAdmission

/-! The successor Network path after the admission vector has been
built. Freeze ranks admitted signed candidates by (input hash, index).
Only the initial prefix is selected. The execution loop cannot refill
a slot after a later rejection. An admitted External takes the overlay
branch exactly when its frozen flag is not Overflow.

TODO: derive the JSON conversion, input hashes for the other entries,
sort implementation, allocations, policy and route observations from
the native program. The dispatch result describes the branch after
the identity, height, budget, lifecycle and binding guards succeed. -/

-- Rust: crates/iroha_core/src/tx.rs::pub(crate) fn is_quarantine_transaction(
-- Rust: crates/iroha_core/src/state/output_network.rs::fn freeze_network_order(
-- Rust: crates/iroha_core/src/state/output_network.rs::pub(super) fn execute_network_source(
-- Rust: crates/iroha_core/src/state/output_network.rs::pub(super) fn execute_network_attempt_with_amx<
namespace Fastpq.Security.DispatchQuarantine
open SourceAdmission (Hash)
open BlockReader (Block borrow)
open NoritoProof (Bytes)
open DispatchNetwork (Borrow attempt consume)
open DispatchFreeze (freeze pending verdict)
open DispatchAdmission (Selected slot position context Reached visits)
open AuthenticatedExecution (Evidence)
set_option maxRecDepth 8192
set_option maxHeartbeats 1200000
noncomputable section

/-- JSON conversion failure is treated as false. No conversion is
requested for an absent field. -/
def marked (decode : Bytes → Option Bool) (tx : TransactionAuth.Signed) : Bool :=
  ((tx.payload.metadata.lookup "quarantine").bind decode).getD false

theorem absent {tx : TransactionAuth.Signed} (decode : Bytes → Option Bool)
    (noneGiven : tx.payload.metadata.lookup "quarantine" = none) : marked decode tx = false := by
  simp [marked,noneGiven]

structure Inputs where
  hash : Nat → Hash
  other : Nat → Bool
  decode : Bytes → Option Bool
  limit : Nat

def candidate (q : Inputs) (b : Block) (rs : List DispatchFreeze.Row) (d : Evidence) (i : Nat) :=
  verdict rs i && (b.slots[i]?.bind borrow).isSome &&
    (if i = position d then marked q.decode d.tx else q.other i)

def candidates (q : Inputs) (b : Block) (rs : List DispatchFreeze.Row) (d : Evidence) :=
  (List.range b.slots.length).filter (candidate q b rs d)

/-- All 32 octets precede the original position in the sort key.
The index breaks ties even if two hash values are equal. -/
def key (q : Inputs) (i : Nat) := (q.hash i).toList.map UInt8.toNat ++ [i]
def le (q : Inputs) (i j : Nat) := decide (key q i ≤ key q j)

theorem unique (q : Inputs) (i j : Nat) (ij : le q i j) (ji : le q j i) : i = j := by
  have eq : key q i = key q j := Std.le_antisymm (of_decide_eq_true ij) (of_decide_eq_true ji)
  simpa [key] using congrArg List.getLast? eq

def ranking (q : Inputs) (b : Block) (rs : List DispatchFreeze.Row) (d : Evidence) :=
  (candidates q b rs d).mergeSort (le q)

variable {q : Inputs} {b : Block} {rs : List DispatchFreeze.Row} {d : Evidence}
  {raw : Bytes} {x : Borrow} {c : PaymentInput.Context}

theorem sorted (q : Inputs) (b : Block) (rs : List DispatchFreeze.Row) (d : Evidence) :
    (ranking q b rs d).Pairwise (fun i j => le q i j = true) := by
  apply List.pairwise_mergeSort
  · intro a w z aw wz
    exact decide_eq_true (List.le_trans (of_decide_eq_true aw) (of_decide_eq_true wz))
  · intro a w
    simp only [le,Bool.or_eq_true,decide_eq_true_eq]
    exact List.le_total _ _

theorem exactOrder {out : List Nat} (perm : out.Perm (candidates q b rs d))
    (order : out.Pairwise (fun i j => le q i j = true)) :
    out = ranking q b rs d :=
  List.Perm.eq_of_pairwise (fun i j _ _ => unique q i j) order (sorted ..)
    (perm.trans (List.mergeSort_perm _ _).symm)

theorem membership (q : Inputs) (b : Block) (rs : List DispatchFreeze.Row) (d : Evidence) (i : Nat) :
    i ∈ ranking q b rs d ↔ i < b.slots.length ∧ candidate q b rs d i = true := by
  rw [ranking,(List.mergeSort_perm ..).mem_iff]
  simp [candidates]

theorem firstSlots (xs : List Nat) (n i : Nat) :
    i ∈ xs.take n ↔ i ∈ xs ∧ xs.idxOf i < n := by
  induction xs generalizing n with
  | nil => simp
  | cons a xs ih =>
    cases n with
    | zero => simp
    | succ n =>
      by_cases same : i = a
      · subst a; simp
      · have different : (a == i) = false := by simp [Ne.symm same]
        rw [List.idxOf_cons,different]
        simp [same,ih]

inductive Flag where
  | normal
  | selected
  | overflow
  deriving DecidableEq

/-- Mark every candidate as overflow. Only the slots overwritten by
take(max_sources) become selected. -/
def flag (q : Inputs) (b : Block) (rs : List DispatchFreeze.Row) (d : Evidence) (i : Nat) :=
  if i ∈ (ranking q b rs d).take q.limit then Flag.selected
  else if i ∈ candidates q b rs d then Flag.overflow else Flag.normal

theorem atSlot (q : Inputs) (found : b.slots[position d]? = some (DispatchAdmission.slot x raw))
    (rs : List DispatchFreeze.Row) :
    flag q b rs d (position d) =
      if verdict rs (position d) && marked q.decode d.tx then
        if (ranking q b rs d).idxOf (position d) < q.limit then .selected else .overflow
      else .normal := by
  have lt := List.getElem?_eq_some_iff.mp found
  have listed : position d ∈ candidates q b rs d ↔
      verdict rs (position d) = true ∧ marked q.decode d.tx = true := by
    simp only [candidates,List.mem_filter,List.mem_range,lt.1,candidate,found,Option.bind_some,DispatchAdmission.slot,borrow]
    simp
  have ranked : position d ∈ ranking q b rs d ↔ position d ∈ candidates q b rs d :=
    (List.mergeSort_perm ..).mem_iff
  simp only [flag,firstSlots,ranked,listed,Bool.and_eq_true]
  by_cases h : verdict rs (position d) = true ∧ marked q.decode d.tx = true <;> simp only [h, true_and, false_and, ite_true, ite_false]

/-- Bind the selected sort key to the actual external entry. -/
def install (inputs : Inputs) (x : Borrow) (d : Evidence) : Inputs :=
  { inputs with hash := fun j => if j = position d then x.entry d.env else inputs.hash j }

inductive Target where
  | unavailable
  | overflow
  | overlay (owner : Borrow)

def dispatch (q : Inputs) (b : Block) (rs : List DispatchFreeze.Row) (d : Evidence)
    (earlier : List Nat) : Target :=
  match attempt b (consume (pending rs) earlier) d.origin.leaf.entryIndex with
  | none => .unavailable
  | some owner =>
    if flag q b rs d (position d) = .overflow then .overflow else .overlay owner

def Decision (c : PaymentInput.Context) (d : Evidence) (raw : Bytes) (b : Block) (x : Borrow) :=
  ∀ inputs : Inputs, let q := install inputs x d;
    q.hash (position d) = DispatchOrigin.digest d ∧
    ∀ base mode workers rs, freeze (context base c d mode) b workers = .ok rs →
      (∀ out : List Nat, out.Perm (candidates q b rs d) →
        out.Pairwise (fun i j => le q i j = true) → out = ranking q b rs d) ∧
      (∀ i, i ∈ ranking q b rs d ↔ i < b.slots.length ∧ candidate q b rs d i = true) ∧
      ∀ sorted : List Nat, sorted.Perm (DispatchOrder.reveals b) → ∀ cfg,
        ¬ DispatchAdmission.refused mode raw (DispatchAdmission.ticketAt base b d) .invalid →
        (base.physical (position d) = true →
          base.fraud (position d) (DispatchAdmission.slot x raw) = .accepted) →
        let prior := (visits cfg b sorted).take (position d)
        let chosen := dispatch q b rs d prior
        (d.tx.payload.metadata.lookup "quarantine" = none → chosen = .overlay x) ∧
        chosen = if marked q.decode d.tx then
            if (ranking q b rs d).idxOf (position d) < q.limit then .overlay x else .overflow
          else .overlay x

theorem decision
    (entry : x.entry d.env = DispatchOrigin.digest d)
    (signed : PaymentInput.extract raw = some d.tx)
    (wire : SignedWire.decode raw = some x.envelope)
    (found : b.slots[position d]? = some (DispatchAdmission.slot x raw))
    (selected : Selected c d raw b x) : Decision c d raw b x := by
  intro inputs q
  refine ⟨by simp [q,install,entry],?_⟩
  intro base mode workers rows ok
  refine ⟨fun _ => exactOrder, membership q b rows d,?_⟩
  intro sorted perm cfg valid fraud prior chosen
  have reached := ((selected.2 base mode workers).2 rows ok).2.2.2 sorted perm cfg valid fraud
  have active := DispatchAdmission.enabled selected.1 signed wire found ok valid
  have yes := (DispatchAdmission.gate selected.1 signed wire found ok).1.mpr ⟨active,fraud⟩
  have call : chosen = if marked q.decode d.tx then
        if (ranking q b rows d).idxOf (position d) < q.limit then .overlay x else .overflow
      else .overlay x := by
    unfold chosen dispatch
    rw [show attempt b (consume (pending rows) prior) d.origin.leaf.entryIndex = some x from
      reached.2.2.2.1]
    simp only [atSlot q found rows,yes,Bool.true_and]
    cases marked q.decode d.tx <;> by_cases h : (ranking q b rows d).idxOf (position d) < q.limit <;> simp [h]
  exact ⟨fun missing => by rw [call,absent q.decode missing]; rfl,call⟩

#print axioms absent
#print axioms unique
#print axioms sorted
#print axioms exactOrder
#print axioms membership
#print axioms firstSlots
#print axioms atSlot
#print axioms decision
end
end Fastpq.Security.DispatchQuarantine
