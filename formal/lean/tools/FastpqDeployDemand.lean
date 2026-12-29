import FastpqDeployPrepare

/-! Core 62 at e3ab3bf1dc1a, prepare_owned with prove = false.
The block numbers below are the normal successors in prepare-IR.txt
from block 91, after source selection. They distinguish a reservation
request from a value in the pure success-path wiring. In particular the
default zero in wire for a missing amount is never sent to the pool.

TODO: prove callee behavior, including any internal allocations, effects of
destructors, and unwinding. Only the normal returns of invoked functions are
traced. The scalar reads use the same defined-load contract as DeployPrepare. -/

-- Rust: crates/iroha_core/src/fastpq/lane/source.rs::fn prepare_owned<'a>(
namespace Fastpq.Security.DeployDemand

open DeployResult (Image)
open DeployContext (read read64)
open DeployPrepare
set_option maxHeartbeats 70000
set_option maxRecDepth 4096

/-- The range follows from the number of bytes, including for a value
computed with the byte model's default for an unavailable byte. -/
theorem readBound (x : Image) (off width : Nat) : read x off width < 256 ^ width := by
  induction width generalizing off with
  | zero => exact Nat.zero_lt_one
  | succ k ih =>
    rw [DeployContext.read, Nat.pow_succ]
    have hi := ih (off + 1)
    have lo := UInt8.toNat_lt ((x off).getD 0)
    omega

theorem wordBound (x : Image) (off : Nat) : read64 x off ≤ maxWord := by
  exact Nat.le_of_lt_succ (readBound x off 8)

def total (w : Invocation) : Nat := read64 w.first 8 + read64 w.second 8

theorem amount (c : Calls) (p v : Image) (e : Entry) :
    let w := wire c p v e
    w.amount = if total w ≤ maxWord then some (total w) else none := by
  dsimp only [wire,total]
  apply checkedAddition
  · apply wordBound
  · apply wordBound

/-- Classification by the first failed guard on the verification arm. -/
inductive Exit where
  | cost | verifyCost | overflow | refused | materialize | unmarked | digest | prepared
  deriving DecidableEq, Repr

def classify (leaf : Image) (w : Invocation) : Exit :=
  if read w.first 0 2 = 65535 then
    if read w.second 0 2 = 65535 then
      if w.amount.isSome then
        if read64 w.allocated 0 = maxWord then
          if read64 w.materialized 0 = maxWord then .materialize
          else if marked leaf then
            if read w.digestResult 0 2 = 65535 then .prepared else .digest
          else .unmarked
        else .refused
      else .overflow
    else .verifyCost
  else .cost

/-- 151 issues the request, 175 invokes the materializer, and 218 invokes
the digest. On the ordinary error exits 232 drops the materialization and
257 drops the reservation. 264 drops its shared route. -/
def blocks : Exit → List Nat
  | .cost        => [91,119,156,256]
  | .verifyCost  => [91,128,133,155,156,256]
  | .overflow    => [91,128,142,148,155,156,256]
  | .refused     => [91,128,142,147,151,164,267,256]
  | .materialize => [91,128,142,147,151,175,191,194,257,264,267,256]
  | .unmarked    => [91,128,142,147,151,175,191,197,217,222,232,257,264,267,256]
  | .digest      => [91,128,142,147,151,175,191,197,218,233,236,232,257,264,267,256]
  | .prepared    => [91,128,142,147,151,175,191,197,218,233,242,256]

theorem successGuards (leaf : Image) (w : Invocation) :
    classify leaf w = .prepared ↔ guards leaf w = true := by
  simp only [guards, Bool.and_eq_true, decide_eq_true_eq]
  unfold classify
  repeat' split
  all_goals simp_all

theorem reserveSite (leaf : Image) (w : Invocation) :
    151 ∈ blocks (classify leaf w) ↔
      read w.first 0 2 = 65535 ∧ read w.second 0 2 = 65535 ∧ w.amount.isSome = true := by
  unfold classify
  repeat' split
  all_goals simp_all [blocks]

theorem digestSite (leaf : Image) (w : Invocation) :
    218 ∈ blocks (classify leaf w) ↔
      151 ∈ blocks (classify leaf w) ∧ read64 w.allocated 0 = maxWord ∧
      read64 w.materialized 0 ≠ maxWord ∧ marked leaf = true := by
  rw [reserveSite]
  unfold classify
  repeat' split
  all_goals simp_all [blocks]

def request (e : Entry) (leaf : Image) (w : Invocation) : Option (Nat × Nat) :=
  if 151 ∈ blocks (classify leaf w) then some (e.pool, w.amount.getD 0) else none

/-- At block 151, %152 is %145 on the %147 edge. Both earlier cost
calls have succeeded, and no truncated sum reaches try_reserve_bytes. -/
theorem requestExact (c : Calls) (p v leaf : Image) (e : Entry) (pool n : Nat) :
    let w := wire c p v e
    request e leaf w = some (pool,n) ↔
      read w.first 0 2 = 65535 ∧ read w.second 0 2 = 65535 ∧
      total w ≤ maxWord ∧ e.pool = pool ∧ total w = n := by
  intro w
  have sumEq : w.amount = if total w ≤ maxWord then some (total w) else none :=
    amount c p v e
  by_cases bound : total w ≤ maxWord
  · simp [request,reserveSite,sumEq,bound,and_assoc]
  · simp [request,reserveSite,sumEq,bound]

def replyMatches (c : Calls) (e : Entry) (w : Invocation) : Prop :=
  ∀ leaf pool n, request e leaf w = some (pool,n) → w.allocated = c.reserve pool n

theorem replyFromSlot (c : Calls) (e : Entry) (a b : Image) (q : Option Nat)
    (m r d : Image) :
    replyMatches c e ⟨a,b,q,c.reserve e.pool (q.getD 0),m,r,d⟩ := by
  intro leaf pool n issued
  unfold request at issued
  split at issued
  · cases issued
    rfl
  · contradiction

/-- The model supplies total functions for call replies. Only a request on
the control-flow path binds an actual allocation reply. -/
theorem allocated (c : Calls) (p v leaf : Image) (e : Entry) (pool n : Nat)
    (issued : request e leaf (wire c p v e) = some (pool,n)) :
    (wire c p v e).allocated = c.reserve pool n := by
  have binds : replyMatches c e (wire c p v e) := by
    unfold wire
    apply replyFromSlot
  exact binds leaf pool n issued

variable (m : Words) (bytes : Nat → UInt8) (image : Nat → Image) (owner index : Nat)
  (c : Calls) (p v : Image)

/-- Source rejection and every failed guard return no prepared image. -/
theorem failure :
    run m bytes image owner index c p v = none ↔
      ∀ e, selectEntry m (archiveEntry m bytes) owner index = some e →
        classify (image e.leaf) (wire c p v e) ≠ .prepared := by
  constructor
  · intro no e sel ok
    let w := wire c p v e
    have yes := (returned m bytes image owner index c p v
      (assemble e (image e.leaf) w.materialized w.reserved w.digestResult)).mpr
      ⟨e,sel,(successGuards _ _).mp ok,rfl⟩
    rw [no] at yes
    contradiction
  · intro no
    cases success : run m bytes image owner index c p v with
    | none => rfl
    | some output =>
      obtain ⟨e,sel,ok,_⟩ := (returned _ _ _ _ _ _ _ _ _).mp success
      exact False.elim (no e sel ((successGuards _ _).mpr ok))

theorem selectedFailure (e : Entry)
    (sel : selectEntry m (archiveEntry m bytes) owner index = some e) :
    run m bytes image owner index c p v = none ↔
      classify (image e.leaf) (wire c p v e) ≠ .prepared := by
  rw [failure]
  constructor
  · exact fun no => no e sel
  · intro no other otherSel
    rw [sel] at otherSel
    cases otherSel
    exact no

theorem overflow (e : Entry)
    (sel : selectEntry m (archiveEntry m bytes) owner index = some e)
    (cost : read (wire c p v e).first 0 2 = 65535)
    (verify : read (wire c p v e).second 0 2 = 65535)
    (excess : maxWord < total (wire c p v e)) :
    let w := wire c p v e
    run m bytes image owner index c p v = none ∧
    blocks (classify (image e.leaf) w) = [91,128,142,148,155,156,256] ∧
    request e (image e.leaf) w = none := by
  intro w
  have no : w.amount = none := (amount c p v e).trans (by simp [Nat.not_le.mpr excess])
  have stop : classify (image e.leaf) w = .overflow := by
    unfold classify
    change read w.first 0 2 = 65535 at cost
    change read w.second 0 2 = 65535 at verify
    rw [cost,verify,no]
    rfl
  rw [selectedFailure m bytes image owner index c p v e sel]
  change classify (image e.leaf) w ≠ .prepared ∧ _
  unfold request
  rw [stop]
  exact ⟨by decide,rfl,by simp [blocks]⟩

/-- A refused pool request takes block 164 and does not call the
materializer. The classification accounts for the earlier cost guards. -/
theorem refused (e : Entry) (pool n : Nat)
    (sel : selectEntry m (archiveEntry m bytes) owner index = some e)
    (issued : request e (image e.leaf) (wire c p v e) = some (pool,n))
    (denied : read64 (c.reserve pool n) 0 ≠ maxWord) :
    let w := wire c p v e
    run m bytes image owner index c p v = none ∧
    classify (image e.leaf) w = .refused ∧ 175 ∉ blocks (classify (image e.leaf) w) := by
  intro w
  have bad : read64 w.allocated 0 ≠ maxWord := by
    have reply : w.allocated = c.reserve pool n := allocated _ _ _ _ _ _ _ issued
    rw [reply]
    exact denied
  have site : 151 ∈ blocks (classify (image e.leaf) w) := by
    unfold request at issued
    split at issued
    · assumption
    · cases issued
  obtain ⟨a,b,d⟩ := (reserveSite _ _).mp site
  have stop : classify (image e.leaf) w = .refused := by
    simp [classify,a,b,d,bad]
  rw [selectedFailure m bytes image owner index c p v e sel]
  change classify (image e.leaf) w ≠ .prepared ∧ _
  rw [stop]
  decide

theorem noncanonical (e : Entry)
    (sel : selectEntry m (archiveEntry m bytes) owner index = some e)
    (bad : (((image e.leaf) 151).getD 0 &&& 1) = 0) :
    run m bytes image owner index c p v = none ∧
      218 ∉ blocks (classify (image e.leaf) (wire c p v e)) := by
  have no : marked (image e.leaf) ≠ true := by simp [marked,bad]
  rw [selectedFailure m bytes image owner index c p v e sel]
  constructor
  · intro stop
    exact no (retainedMark e _ _ ((successGuards _ _).mp stop)).1
  · intro reached
    exact no ((digestSite _ _).mp reached).2.2.2

/-- The materializer receives the two words after the reserve-result tag.
Its updated reservation is a separate value, potentially different. -/
def work (c : Calls) (p v : Image) (e : Entry) (n : Nat) : Image × Image :=
  c.materialize e.effects e.leaf (policy v) (window p 0 40) e.pool
    (window (c.reserve e.pool n) 8 16)

theorem selectedTag (e : Entry)
    (sel : selectEntry m (archiveEntry m bytes) owner index = some e) :
    e.tag = if m owner = 2 then 1 else 0 := by
  split
  · next source =>
      rw [((recovered _ _ _ _ source _).mp sel).2.2.2]
  · next source =>
      rw [((original _ _ _ _ source _).mp sel).2]

theorem success (result : Image) (ok : run m bytes image owner index c p v = some result) :
    ∃ e, selectEntry m (archiveEntry m bytes) owner index = some e ∧
      let w := wire c p v e
      let leaf := image e.leaf
      let paid := work c p v e (total w)
      total w ≤ maxWord ∧ request e leaf w = some (e.pool,total w) ∧
      w.allocated = c.reserve e.pool (total w) ∧
      read64 (c.reserve e.pool (total w)) 0 = maxWord ∧
      w.materialized = paid.1 ∧ marked leaf = true ∧ result 599 = leaf 151 ∧
      read64 result 0 = (if m owner = 2 then 1 else 0) ∧
      (∀ i : Fin 16, result (552 + i.val) = paid.2 i.val) := by
  obtain ⟨e,sel,good,eq⟩ := (returned _ _ _ _ _ _ _ _ _).mp ok
  refine ⟨e,sel,?_⟩
  intro w leaf paid
  have stop : classify leaf w = .prepared := (successGuards _ _).mpr good
  have site : 151 ∈ blocks (classify leaf w) := by rw [stop]; decide
  obtain ⟨first,second,someAmount⟩ := (reserveSite _ _).mp site
  have bound : total w ≤ maxWord := by
    apply Nat.le_of_not_gt
    intro excess
    have no : w.amount = none := (amount c p v e).trans (by
      have over : ¬total (wire c p v e) ≤ maxWord := Nat.not_le.mpr excess
      simp [over])
    rw [no] at someAmount
    exact Bool.false_ne_true someAmount
  have issued : request e leaf w = some (e.pool,total w) :=
    (requestExact _ _ _ _ _ _ _).mpr ⟨first,second,bound,rfl,rfl⟩
  have reply : w.allocated = c.reserve e.pool (total w) := allocated _ _ _ _ _ _ _ issued
  have visited : 218 ∈ blocks (classify leaf w) := by rw [stop]; decide
  have accepted := ((digestSite _ _).mp visited).2.1
  rw [reply] at accepted
  have transfer : (w.materialized,w.reserved) = paid := by
    change c.materialize e.effects e.leaf (policy v) (window p 0 40) e.pool
      (window w.allocated 8 16) = paid
    rw [reply]
    rfl
  have source := selectedTag _ _ _ _ _ sel
  have tagBound : e.tag < 2^64 := by rw [source]; split <;> decide
  obtain ⟨markedOk,kept⟩ := retainedMark e leaf w good
  refine ⟨bound,issued,reply,accepted,congrArg Prod.fst transfer,markedOk,?_,?_,?_⟩
  · rw [eq]
    exact kept
  · rw [eq, DeployPrepare.tag _ _ _ _ _ tagBound]
    exact source
  · intro i
    rw [eq]
    exact ((ownership e leaf w.materialized w.reserved w.digestResult).2 i).trans
      (congrArg (fun x : Image × Image => x.2 i.val) transfer)

#print axioms readBound
#print axioms wordBound
#print axioms amount
#print axioms successGuards
#print axioms reserveSite
#print axioms digestSite
#print axioms requestExact
#print axioms replyFromSlot
#print axioms allocated
#print axioms failure
#print axioms selectedFailure
#print axioms overflow
#print axioms refused
#print axioms noncanonical
#print axioms selectedTag
#print axioms success
end Fastpq.Security.DeployDemand
