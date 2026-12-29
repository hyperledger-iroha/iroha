import FastpqDeployCredit

/-! Carry the selected leaf and witness bytes across the cursor store.
Track a continuation that consumes the resulting verification credit.

TODO: recover the nested charge sequence and the lifetime of the route
from the linked callees. The prefix theorem quantifies over projected
split and refund histories, without asserting that a given Rust execution
runs a specific prefix or that a waiter eventually resumes. -/

-- Rust: crates/iroha_core/src/fastpq/lane/source.rs::fn prepare_owned<'a>(
-- Rust: crates/fastpq_prover/src/gadgets/public_transfer_statement/execution_effect.rs::pub fn materialize_source_execution_effect_statement
-- Rust: crates/iroha_allocation/src/lib.rs::impl Drop for AllocationReservation
namespace Fastpq.Security.DeploySettlement

open DeployCredit (Environment Receipt install plan owner)
open DeployResult (Image)
open DeployPrepare (Entry window)
open DeployBinding (Context)
open DeployRecover (Observation)
open DeploySplit (fromImage Batch Request spent)
open DeployContext (read64)
set_option maxRecDepth 8192
set_option maxHeartbeats 600000

/-- A single step in the recovery cursor is equivalent to the existence
of a receipt for the actual selected entry. -/
theorem step {c env o r s slot} (run : DeployDurable.Normal (install c env) o r s slot)
    (valid : DeployBinding.Addressable (install c env) o)
    (chain : DeployCredit.Chain c env)
    (live : ∀ e, DeployBinding.selected (install c env) o = some e → owner c env e.pool < 2^64)
    (ready : DeployRecover.Ready o) (done : o.verifyReturned = true)
    (pos : o.cursor < o.count) (small : o.count < 2^64) :
    DeployRecover.cursorAfter o = o.cursor+1 ↔ ∃ e, Receipt c env o e := by
  rw [DeployDurable.cursorIff run ready done pos small]
  constructor
  · intro checks
    exact DeployCredit.collected run valid ((DeployDurable.exactStore run).mpr
      ⟨ready,done,checks⟩) chain live
  · rintro ⟨_,h⟩
    exact ⟨h.bound.checks,h.bound.length⟩

theorem unique {c env o a b} (ha : Receipt c env o a) (hb : Receipt c env o b) :
    a = b := Option.some.inj (ha.bound.entry.symm.trans hb.bound.entry)

/-- The two 32-byte roots come from the witness reply.
The rest are the leaf's two 32-byte fields, zero-extended data space ID
and final eight-byte field. No placeholder bytes are copied directly. -/
def publicByte (leaf witness : Image) (i : Nat) : Option UInt8 :=
  if i < 64 then witness (112+i)
  else if i < 128 then leaf (160+(i-64))
  else if i < 136 then leaf (112+(i-128))
  else if i < 144 then some 0
  else leaf (152+(i-144))

theorem bytes (x : DeployMaterial.Frame) (p t : Image) (i : Fin 152) :
    DeployMaterial.object x p t (336+i.val) = publicByte x.leaf t i.val := by
  have hi := i.isLt
  simp only [DeployMaterial.object,show ¬336+i.val < 112 by omega,
    show ¬336+i.val < 328 by omega,show ¬336+i.val < 336 by omega,
    show 336+i.val < 488 by omega,ite_false,ite_true,Nat.add_sub_cancel_left,publicByte]
  by_cases front : i.val < 64
  · simp only [show 336+i.val < 400 by omega,front,ite_true]
  · simp only [show ¬336+i.val < 400 by omega,front,ite_false,
      show 64+(336+i.val-400) = i.val by omega]
    simp only [DeployMaterial.inputs,show ¬i.val < 32 by omega,front,hi,ite_false,ite_true]

theorem submitted {c env o e} (h : Receipt c env o e) (i : Fin 152) :
    let w := DeployBinding.work (install c env) e
    let x := plan c env e (DeployDemand.total w)
    let tree := (DeployMaterial.work x ⟨owner c env e.pool,read64 w.first 8⟩).witness
    (DeployArtifact.child (DeployBinding.frame (install c env) o)).input (80+i.val) =
      publicByte (c.image e.leaf) tree i.val := by
  intro w x tree
  have obj := h.object
  dsimp only at obj
  rw [h.bound.matchEntry.publicInputs i,obj]
  exact bytes x (DeployMaterial.work x ⟨owner c env e.pool,read64 w.first 8⟩).prepared tree i

/-- Every completed split prefix accounts for the full verification
cost. Refusals debit nothing. For any subsequent drop of the remainder
there is at most one credit update, even after arbitrarily many retries. -/
theorem accounted {c env o e} (h : Receipt c env o e)
    (xs : List (Request × Nat)) (b : Batch)
    (valid : ∀ x ∈ xs, x.1.Valid)
    (ran : DeploySplit.run (fromImage (window o.prepared 552 16)) xs = some b)
    (initial : Nat) (history : List DeployRefund.Sample) :
    let route := owner c env e.pool
    let n := b.account.remaining
    let t := DeployRefund.refund c.m b.account.owner n initial history
    b.account.owner = route ∧ n + spent b =
      read64 (DeployBinding.work (install c env) e).second 8 ∧
    (∀ a ∈ b.issued, a.owner = route) ∧
    b.issued.length + b.refused.length = xs.length ∧
    DeployRefund.updates t = DeployRefund.expected t.outcome ∧
    ∀ credit, t.outcome = some credit →
      (n = 0 ∧ credit = .zero) ∨
      (n ≠ 0 ∧ DeployRefund.targets (route+16) (c.m (c.m e.pool+8)) n credit) := by
  rw [h.balance] at ran
  obtain ⟨eq,debits,owners,count⟩ := DeploySplit.conservation _ _ _ valid ran
  intro route n t
  have same : b.account.owner = route := eq
  have pool : c.m (b.account.owner+8) = c.m (c.m e.pool+8) := by rw [same]; exact h.pool
  obtain ⟨update,target⟩ := DeployRefund.single c.m b.account.owner n initial history
  refine ⟨same,debits,owners,count,update,?_⟩
  intro credit out
  have result := target credit out
  rw [pool,same] at result
  exact result

/-- At worker entry the borrowed range is still live. Model the
byte loads and word loads separately. Only the two aligned loads in
this 16-byte range require coherence. -/
structure Borrow (c : Context) (o : Observation) : Prop where
  bytes : ∀ i : Fin 16, some (c.bytes (c.base+552+i.val)) = o.prepared (552+i.val)
  words : ∀ i : Fin 2, c.m (c.base+552+8*i.val) =
    read64 (fun j => some (c.bytes j)) (c.base+552+8*i.val)

def load (c : Context) (p : Nat) : DeploySplit.Account := ⟨c.m p,c.m (p+8)⟩

theorem borrowed {c o} (mem : Borrow c o) :
    load c (c.base+552) = fromImage (window o.prepared 552 16) := by
  have read (i : Fin 2) : c.m (c.base+552+8*i.val) = read64 o.prepared (552+8*i.val) := by
    rw [mem.words i]
    apply DeploySplit.readEqual
    intro j hj
    change some (c.bytes (c.base+552+8*i.val+j)) = o.prepared (552+8*i.val+j)
    rw [Nat.add_assoc (c.base+552),Nat.add_assoc 552]
    exact mem.bytes ⟨8*i.val+j,by omega⟩
  rw [DeploySplit.fromWindow,load]
  have route : c.m (c.base+552) = read64 o.prepared 552 := read 0
  have amount : c.m (c.base+552+8) = read64 o.prepared (552+8) := read 1
  rw [route,amount]

/-- The final field of the captured block is the address passed to
the pool guard. Before verification consumes credit, its two words
are the route of the selected attempt and the verification estimate. -/
theorem worker {c env o e r s slot j} (h : Receipt c env o e)
    (run : DeployDurable.Normal (install c env) o r s slot)
    (site : DeployDurable.Storage (install c env) o j)
    (valid : DeployBinding.Addressable (install c env) o) (mem : Borrow c o) :
    let arg := (DeployBinding.frame (install c env) o).args
    s.call.fields[6]? = some arg.reservation ∧
    load c arg.reservation =
      ⟨owner c env e.pool,read64 (DeployBinding.work (install c env) e).second 8⟩ ∧
    DeployPool.same c.m arg := by
  intro arg
  have ptr : arg.reservation = c.base + 552 := rfl
  have hit := (DeployDurable.captured run site valid h.bound.entry).1
  have balance := (borrowed mem).trans h.balance
  refine ⟨by rw [hit]; rfl,by rw [ptr]; exact balance,?_⟩
  apply (DeployPool.comparison ..).mpr
  have route : c.m (c.base+552) = owner c env e.pool := congrArg DeploySplit.Account.owner balance
  have pool : arg.budget = e.pool := h.bound.pool
  rw [DeployPool.pool,ptr,route,pool]
  exact h.pool

#print axioms borrowed
#print axioms worker
#print axioms step
#print axioms unique
#print axioms bytes
#print axioms submitted
#print axioms accounted
end Fastpq.Security.DeploySettlement
