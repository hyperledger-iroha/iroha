import Fastpq.Security.EffectFrame
import Fastpq.Security.TransactionAuth

/-! Bind a user's signed transfer to the effect selected by the compact
segment. Each captured record carries the normalized entry and the two
resolved account keys. The inner wire projections, key allocation,
commitments and tree construction are separate from this check. -/

-- Rust: crates/fastpq_prover/src/backend/compact_execution_effect_batch.rs::fn preflight(
-- Rust: crates/fastpq_prover/src/backend/compact_execution_effect_batch.rs::fn segment_context(
-- Rust: crates/fastpq_prover/src/gadgets/public_transfer_statement/execution_effect.rs::pub fn compact_statements(
-- Rust: crates/iroha_data_model/src/fastpq.rs::pub struct FastpqPublicInputs {
-- Rust: crates/iroha_data_model/src/fastpq/execution_effect.rs::pub struct FastpqExecutionEffectV1 {
-- Rust: crates/iroha_core/src/state/fastpq_quantity_capture.rs::fn prepare_resolved_quantity_inputs<
-- Rust: crates/iroha_core/src/smartcontracts/isi/asset.rs::fn quantity_authorization_context_stream(
-- Rust: crates/iroha_core/src/fastpq/transfer_digest_plan/accounts.rs::fn authority_digest(
-- Rust: crates/iroha_core/src/fastpq/lane/source.rs::fn prepare_owned<

namespace Fastpq.Security.EffectSelection
open NoritoProof (Bytes)
open SourceAdmission (Leaf Tape Hash Inputs)
open StatementBinding (field digest)
open TransferPolicy (Asset)
open TransferAdmission (Request)
open SmtFixedRows (Digest)
set_option maxHeartbeats 1400000
set_option maxRecDepth 4096

deriving instance DecidableEq for EffectExecution.Row
deriving instance DecidableEq for EffectExecution.Entry

/-- A typed projection of the original tape after path allocation and
normalization. The original bytes remain available for the batch frame. -/
structure Record where
  ordinal : UInt32
  authority : Hash
  purpose : Hash
  source : Asset
  destination : Asset
  entry : EffectExecution.Entry
  deriving DecidableEq

structure Origin where
  leaf : Leaf
  tape : Tape Record
  inputs : Inputs
  oldRoot : Digest
  newRoot : Digest
  intermediate : List Digest
  ordering : Hash
  rows : List Bytes
  leafBytes : Leaf → Bytes
  tapeBytes : Tape Record → Bytes
  authority : Nat → Hash
  purpose : Nat → Asset → Asset → QuantityWords.Units → Hash

def amount (u : QuantityWords.Units) :=
  QuantityWords.units u * 10 ^ (28 - u.scale.val)

/-- The authenticated source may omit a scope. It may not specify a
different account, definition or explicit scope from the resolved key. -/
def routes (key resolved : Asset) : Bool :=
  decide (key.account = resolved.account) && decide (key.definition = resolved.definition) &&
    (key.scope.isNone || decide (key.scope = resolved.scope))

def publicBytes (o : Origin) :=
  field o.inputs.dataSpace ++ StatementBinding.wide o.inputs.slot.toNat ++
    field (digest o.oldRoot) ++ field (digest o.newRoot) ++
    field o.inputs.permissionRoot.toList ++ field o.inputs.txSetHash.toList

def rootBytes (d : Digest) : Hash :=
  ⟨(digest d).toArray,by
    simp only [List.size_toArray]
    have length (l : List UInt32) : (StatementBinding.limbs l).length = 4 * l.length := by
      induction l with
      | nil => rfl
      | cons k xs ih =>
        change (DecoderRefinement.writeLE 4 k.toNat ++ StatementBinding.limbs xs).length = _
        rw [List.length_append,ih,List.length_cons]
        simp only [DecoderRefinement.writeLE,List.length_cons,List.length_nil]
        omega
    rw [digest,length,List.length_ofFn]⟩

def batch (o : Origin) : EffectFrame.Batch :=
  ⟨o.leaf.count,o.leafBytes o.leaf,
    ⟨publicBytes o,o.ordering,o.rows,o.tapeBytes o.tape⟩,o.intermediate.map rootBytes⟩

/-- The first port of the next segment is the second port of this one. -/
def chain (o : Origin) : List Digest := o.oldRoot :: (o.intermediate ++ [o.newRoot])

def expected (o : Origin) (i : UInt32) (x : Request) : Record :=
  ⟨i,o.authority x.actor,o.purpose x.actor x.source x.destination x.entry.amount,
    x.source,x.destination,x.entry⟩

def sameRoot (a b : Digest) := decide (∀ j, a j = b j)

private theorem root_eq (a b : Digest) : sameRoot a b = true ↔ a = b := by
  rw [sameRoot,decide_eq_true_eq]
  exact ⟨funext, fun h j => congrFun h j⟩

def binding (o : Origin) (i : UInt32) (x : Request) (action : TransactionAuth.Transfer) :=
  SourceAdmission.checkSourceLeaf (2^64-1) o.tape o.inputs o.leaf &&
  decide (o.leaf.entry.kind = .executionCall) &&
  decide (o.rows.length = 2 * o.tape.effects.length) &&
  o.intermediate.all SmtFixedRows.marker &&
  decide (o.tape.effects[i.toNat]? = some (expected o i x)) &&
  decide (EffectFrame.select (batch o) i = some x.context) &&
  decide (x.identity = EffectFrame.identity) &&
  (chain o)[i.toNat]?.any (sameRoot x.roots.oldRoot) &&
  (chain o)[i.toNat+1]?.any (sameRoot x.roots.newRoot) &&
  routes action.source x.source && decide (action.destination = x.destination.account) &&
  decide (action.quantity = amount x.entry.amount)

def Bound (o : Origin) (i : UInt32) (x : Request) (a : TransactionAuth.Transfer) : Prop :=
  SourceAdmission.Matches (2^64-1) o.tape o.inputs o.leaf ∧
  o.leaf.entry.kind = .executionCall ∧ o.rows.length = 2 * o.tape.effects.length ∧
  (∀ d ∈ o.intermediate, SmtFixedRows.marker d = true) ∧
  o.tape.effects[i.toNat]? = some (expected o i x) ∧
  EffectFrame.select (batch o) i = some x.context ∧ x.identity = EffectFrame.identity ∧
  (chain o)[i.toNat]? = some x.roots.oldRoot ∧
  (chain o)[i.toNat+1]? = some x.roots.newRoot ∧
  a.source.account = x.source.account ∧ a.source.definition = x.source.definition ∧
  (a.source.scope = none ∨ a.source.scope = x.source.scope) ∧
  a.destination = x.destination.account ∧ a.quantity = amount x.entry.amount

theorem binding_iff (o i x a) : binding o i x a = true ↔ Bound o i x a := by
  have port (d : Digest) (ds : Option Digest) :
      ds.any (sameRoot d) = true ↔ ds = some d := by
    cases ds with
    | none => simp
    | some e =>
      change sameRoot d e = true ↔ some e = some d
      rw [root_eq,Option.some.injEq]
      exact eq_comm
  simp only [binding,Bound,routes,port,SourceAdmission.check_source_leaf_iff,
    Bool.and_eq_true,Bool.or_eq_true,List.all_eq_true,decide_eq_true_eq,
    Option.isNone_iff_eq_none,and_assoc]

theorem bounds {o i x a} (h : Bound o i x a) :
    i.toNat < o.tape.effects.length ∧ o.intermediate.length + 1 = o.tape.effects.length ∧
      x.context = EffectFrame.segment (batch o) i := by
  have sel := h.2.2.2.2.2.1
  have count := h.1.2.2.2.2.1
  unfold EffectFrame.select at sel
  split at sel
  · rename_i ok
    simp only [batch,UInt32.lt_iff_toNat_lt,List.length_map] at ok
    exact ⟨count ▸ ok.1,ok.2.trans count,(Option.some.inj sel).symm⟩
  · contradiction

theorem neighbors {o i j x y a b} (l : Bound o i x a) (r : Bound o j y b)
    (next : j.toNat = i.toNat + 1) : x.roots.newRoot = y.roots.oldRoot := by
  have hx := l.2.2.2.2.2.2.2.2.1
  have hy := r.2.2.2.2.2.2.2.1
  rw [next] at hy
  exact Option.some.inj (hx.symm.trans hy)

theorem same_context {o o' i j x y a b} (l : Bound o i x a) (r : Bound o' j y b)
    (eq : x.context = y.context) : batch o = batch o' ∧ i = j := by
  exact EffectFrame.segment_eq ((bounds l).2.2.symm.trans (eq.trans (bounds r).2.2))

end Fastpq.Security.EffectSelection
