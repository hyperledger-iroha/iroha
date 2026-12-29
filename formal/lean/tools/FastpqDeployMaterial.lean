import FastpqDeploySplit

/-! FASTPQ prover unit 06, e3ab3bf1dc1a. The external quote and the
inlined quote in materialize_source_execution_effect_statement use the
same two metering routines. Both quotes read the same 40-byte objects.

This projection follows defined normal returns. None means no successful
route, including an unmet llvm.assume bound. Failure payloads and unwinds
are not projected. The proof uses the same pure metering functions on
equal inputs. The mutable child supplied to preparation, SMT construction
and destruction is distinct from the outer reservation.

TODO: verify the callee bodies, the memory model for disjoint live views,
the atomic observation and the destructor effects. -/

-- Rust: crates/fastpq_prover/src/gadgets/public_transfer_statement/execution_effect.rs::pub fn materialize_source_execution_effect_statement<'a>(
-- Rust: crates/fastpq_prover/src/gadgets/public_transfer_statement/execution_effect.rs::pub fn materialization_allocation_bytes(
-- Rust: crates/fastpq_prover/src/gadgets/public_transfer_statement/execution_effect.rs::fn materialize_effect_components(
namespace Fastpq.Security.DeployMaterial
open DeployResult (Image)
open DeployContext (read64 encode)
open DeploySplit (Account)
open DeployPrepare (maxWord window)
set_option maxHeartbeats 180000
set_option maxRecDepth 4096

/-- Replies of calls reached along a normal execution. The two operations
that receive the local reservation can change both of its words arbitrarily.
The fresh owner count is observed by the inlined Shared clone. -/
structure Calls where
  publicCost : Nat → Image → Image
  treeCost : Image → Nat → Nat → Image
  placeholder : Image
  checkLeaf : Nat → Image → Image → Image
  observed : Nat
  preflight : Nat → Image → Image
  checkDigest : Nat → Image → Nat → Image
  scratch : Image
  prepare : Nat → Image → Image → Nat → Account → Image × Account
  derive : Image → Image → Nat → Account → Image × Account
  dropPrepared : Image → Bool
  dropChild : Account → Bool
  digest : Image → Nat → Image

structure Frame where
  outer : Account
  m : Nat → Nat
  budget : Nat
  effects : Nat
  leaf : Image
  policy : Image
  tree : Image
  calls : Calls

structure Meter where
  length : Nat
  bound : Nat
  shift : Nat
  publicKeys : Nat
  treeKeys : Nat
  publicResult : Nat
  treeResult : Nat

def externalMeter : Meter := ⟨16,18014398509481984,1,24,8,8,8⟩
def inlineMeter : Meter := ⟨16,18014398509481984,1,24,8,8,8⟩

def view (x : Image) : Image := window x 0 40

theorem copied (x : Image) : view (view x) = view x := by
  funext i
  by_cases inside : i < 40 <;> simp [view,window,inside]

def ok16 (reply : Image) : Bool :=
  decide (DeployContext.read reply 0 2 = 65535)

def meter (layout : Meter) (x : Frame) (input : Image) : Option Nat :=
  let policy := view x.policy
  let tree := view input
  let publicReply := x.calls.publicCost x.effects policy
  let count := x.m (x.effects + layout.length)
  let rows := count * 2^layout.shift
  let keys := min (read64 tree layout.treeKeys) (min (read64 policy layout.publicKeys) rows)
  let treeReply := x.calls.treeCost tree rows keys
  if ok16 publicReply && decide (count < layout.bound) && ok16 treeReply then
    DeployPrepare.demand (read64 publicReply layout.publicResult)
      (read64 treeReply layout.treeResult)
  else none

def quote (x : Frame) : Option Nat := meter externalMeter x x.tree
def inlineCost (x : Frame) : Option Nat := meter inlineMeter x (view x.tree)

theorem sameCost (x : Frame) : inlineCost x = quote x := by
  unfold inlineCost quote meter
  rw [copied]
  rfl

theorem rowsFit (n : Nat) (valid : n < 18014398509481984) :
    n * 2^inlineMeter.shift = 2*n ∧ 2*n < 9223372036854775808 := by
  change n*2 = 2*n ∧ _
  omega

theorem checked (x : Frame) (n : Nat) (success : quote x = some n) :
    let count := x.m (x.effects+16)
    let rows := count * 2
    let keys := min (read64 (view x.tree) 8) (min (read64 (view x.policy) 24) rows)
    let publicReply := x.calls.publicCost x.effects (view x.policy)
    let treeReply := x.calls.treeCost (view x.tree) rows keys
    ok16 publicReply = true ∧ count < 18014398509481984 ∧ ok16 treeReply = true ∧
      n = read64 publicReply 8 + read64 treeReply 8 ∧ n ≤ maxWord := by
  intro count rows keys publicReply treeReply
  change (if ok16 publicReply && decide (count < 18014398509481984) && ok16 treeReply then
    DeployPrepare.demand (read64 publicReply 8) (read64 treeReply 8) else none) =
      some n at success
  split at success
  · next guards =>
      simp only [Bool.and_eq_true,decide_eq_true_eq] at guards
      rw [DeployPrepare.checkedAddition _ _ (DeployDemand.wordBound publicReply 8)
        (DeployDemand.wordBound treeReply 8)] at success
      split at success
      · next bound =>
          cases success
          exact ⟨guards.1.1,guards.1.2,guards.2,rfl,bound⟩
      · cases success
  · cases success

/-- %27 holds the partition result. A zero first word selects %144,
which moves its second and third words into the local %28. -/
def partition (a : Account) (n old : Nat) : Option (Account × Account) :=
  let s := DeploySplit.step a (.partition n) old
  match s.result with
  | none => none
  | some row =>
    if row.first = 0 then some (s.account,⟨row.second,row.third⟩) else none

theorem partitioned (a : Account) (n old : Nat) (after child : Account) :
    partition a n old = some (after,child) ↔
      n ≤ a.remaining ∧ old < 9223372036854775807 ∧
      after = ⟨a.owner,a.remaining-n⟩ ∧ child = ⟨a.owner,n⟩ := by
  unfold partition
  by_cases enough : n ≤ a.remaining
  · by_cases safe : old < 9223372036854775807
    · rw [DeploySplit.issued a (.partition n) old enough safe]
      simp only [DeploySplit.successRow,DeploySplit.Request.bytes,ite_true,Option.some.injEq,
        Prod.mk.injEq]
      exact ⟨fun ⟨left,right⟩ => ⟨enough,safe,left.symm,right.symm⟩,
             fun h => ⟨h.2.2.1.symm,h.2.2.2.symm⟩⟩
    · rw [DeploySplit.abort a (.partition n) old enough (Nat.le_of_not_gt safe)]
      simp [safe]
  · rw [DeploySplit.refusal a (.partition n) old (Nat.lt_of_not_ge enough)]
    simp [DeploySplit.failureTag,enough]

/-- Initial public input, including little-endian data space ID extended
to 16 bytes. The nonempty branch replaces the two scratch roots. -/
def inputs (leaf root : Image) : Image := fun i =>
  if i < 32 then root i
  else if i < 64 then root (i-32)
  else if i < 128 then leaf (160+(i-64))
  else if i < 136 then leaf (112+(i-128))
  else if i < 144 then some 0
  else if i < 152 then leaf (152+(i-144))
  else none

/-- The returned 520-byte object in %35. Public roots come from the
witness reply. The last 32 bytes come from prepared effects +376. -/
def object (x : Frame) (prepared witness : Image) : Image := fun i =>
  if i < 112 then prepared i
  else if i < 328 then witness (i-112)
  else if i < 336 then encode x.effects (i-328)
  else if i < 400 then witness (112+(i-336))
  else if i < 488 then inputs x.leaf x.calls.placeholder (64+(i-400))
  else if i < 520 then prepared (488+(i-488))
  else none

/-- %82 and %83 are the loaded Arc pointers. They need not have come
from the same refund route. -/
def enabled (x : Frame) : Bool :=
  ok16 (x.calls.checkLeaf x.effects (inputs x.leaf x.calls.placeholder) x.leaf) &&
  DeployPrepare.marked x.leaf &&
  decide (x.m (x.outer.owner + 8) = x.m (x.m x.budget + 8))

structure Work where
  prepared : Image
  afterPrepare : Account
  witness : Image
  afterTree : Account
  output : Image

/-- %28 is the only reservation passed on to either operation. The
prepared output at +112 becomes the SMT input and is later dropped. -/
def work (x : Frame) (child : Account) : Work :=
  let root := if x.m (x.effects+16) = 0 then x.calls.placeholder else x.calls.scratch
  let first := x.calls.prepare x.effects (inputs x.leaf root) (view x.policy) x.budget child
  let second := x.calls.derive (window first.1 112 448) (view x.tree) x.budget first.2
  ⟨first.1,first.2,second.1,second.2,object x first.1 second.1⟩

/-- Read each callee's return niche in the order of the normal path.
The reported image exists only if both local drops returned normally. -/
def finish (x : Frame) (child : Account) : Option Image :=
  let w := work x child
  let limit := read64 (view x.policy) 16
  let good :=
    ok16 (x.calls.preflight x.effects (view x.policy)) &&
    decide (x.m (x.effects+16) * 2 ≤ read64 (view x.tree) 0) &&
    ok16 (x.calls.checkDigest x.effects (window x.leaf 120 32) limit) &&
    decide (read64 w.prepared 0 ≠ maxWord) &&
    decide (read64 w.witness 0 ≠ maxWord) &&
    x.calls.dropPrepared (window w.prepared 112 448) &&
    x.calls.dropChild w.afterTree &&
    ok16 (x.calls.digest (DeployPrepare.statement w.output) limit)
  if good then some w.output else none

def proceed (gate : Bool) (cost : Option Nat) (initial : Account) (old : Nat)
    (complete : Account → Option Image) : Option Account :=
  if gate then
    match cost with
    | none => none
    | some n =>
      match partition initial n old with
      | none => none
      | some (outer,child) => if (complete child).isSome then some outer else none
  else none

def run (x : Frame) : Option Account :=
  proceed (enabled x) (inlineCost x) x.outer x.calls.observed (finish x)

theorem routed (gate : Bool) (cost : Option Nat) (initial : Account) (old : Nat)
    (complete : Account → Option Image) (after : Account)
    (ok : proceed gate cost initial old complete = some after) :
    gate = true ∧ ∃ n, cost = some n ∧ n ≤ initial.remaining ∧
      old < 9223372036854775807 ∧ after = ⟨initial.owner,initial.remaining-n⟩ ∧
      (complete ⟨initial.owner,n⟩).isSome = true := by
  unfold proceed at ok
  split at ok
  · next yes =>
      refine ⟨yes,?_⟩
      cases cost with
      | none => cases ok
      | some n =>
        refine ⟨n,rfl,?_⟩
        cases step : partition initial n old with
        | none => simp [step] at ok
        | some pair =>
          obtain ⟨outer,child⟩ := pair
          obtain ⟨bound,low,remaining,localEq⟩ := (partitioned _ _ _ _ _).mp step
          simp only [step] at ok
          split at ok
          · next done =>
              cases ok
              subst child
              exact ⟨bound,low,remaining,done⟩
          · cases ok
  · cases ok

theorem exactDebit (x : Frame) (after : Account) (ok : run x = some after) :
    x.m (x.outer.owner+8) = x.m (x.m x.budget+8) ∧
    ∃ n, quote x = some n ∧ n ≤ x.outer.remaining ∧
      x.calls.observed < 9223372036854775807 ∧
      after = ⟨x.outer.owner,x.outer.remaining-n⟩ ∧
      (finish x ⟨x.outer.owner,n⟩).isSome = true := by
  unfold run at ok
  rw [sameCost] at ok
  obtain ⟨gate,rest⟩ := routed _ _ _ _ _ _ ok
  simp only [enabled,Bool.and_eq_true,decide_eq_true_eq] at gate
  exact ⟨gate.2,rest⟩

/-- The amount charged in block 136 is the quoted materialization cost.
Only the verification budget remains in the caller's original route. -/
theorem settled (x : Frame) (after : Account) (material verify : Nat)
    (quoted : quote x = some material) (full : x.outer.remaining = material + verify)
    (ok : run x = some after) :
    after = ⟨x.outer.owner,verify⟩ ∧
      x.m (x.outer.owner + 8) = x.m (x.m x.budget + 8) := by
  obtain ⟨pool,n,actual,_,_,balance,_⟩ := exactDebit _ _ ok
  have eq := Option.some.inj (actual.symm.trans quoted)
  rw [balance,eq,full,Nat.add_sub_cancel_left]
  exact ⟨rfl,pool⟩

#print axioms copied
#print axioms sameCost
#print axioms rowsFit
#print axioms checked
#print axioms partitioned
#print axioms routed
#print axioms exactDebit
#print axioms settled
end Fastpq.Security.DeployMaterial
