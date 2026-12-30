import FastpqDeployOccurrence
import FastpqArchiveBinding

/-! Select a source record at the recovery cursor. Both native owner
layouts use 240-byte leaves. The submitted artifact's leaf comparison
propagates the stored public fields independently of the witness roots.

TODO: derive the placement of the inventory from actual archive
serialization, custody and native allocation. -/

-- Rust: crates/iroha_core/src/fastpq/lane/source.rs::impl SourceOwner
-- Rust: crates/iroha_core/src/state/fastpq_quantity_capture/commitment_journal/finalized_source/witness.rs::impl AdmittedQuantityArchive
-- Rust: crates/iroha_data_model/src/fastpq/source_statement.rs::pub struct FastpqOrdinarySourceStatementLeafV1
namespace Fastpq.Security.DeployResident
open SourceAdmission (Leaf)
open DeployBinding (Context)
open DeployPrepare (recovered originalMatch)
open DeployResult (Image)
open DeploySelection (span offered tree)
open IteratorExecution (Request)
open EffectPublic (projected)
open DecoderRefinement (writeLE)
set_option maxHeartbeats 600000
set_option maxRecDepth 16384
noncomputable section

def vectorBase (c : Context) :=
  let owner := c.producer + DeployRecover.code.job
  if c.m owner = 2 then c.m (owner+13712) else c.m (c.m (owner+14272)+16)

theorem address {c o e} (hit : DeployBinding.selected c o = some e) :
    e.leaf = vectorBase c + 240 * o.cursor := by
  let owner := c.producer + DeployRecover.code.job
  by_cases tag : c.m owner = 2
  · obtain ⟨_,_,_,eq⟩ := (recovered c.m _ owner o.cursor tag e).mp hit
    unfold vectorBase
    simp only [eq,← show owner = c.producer + DeployRecover.code.job from rfl,tag,↓reduceIte]
  · have eq := (originalMatch c.m c.bytes owner o.cursor tag e hit).2.2.2.2.1
    unfold vectorBase
    simp only [eq,← show owner = c.producer + DeployRecover.code.job from rfl,tag,↓reduceIte]
    rfl

/-- Only the bytes contributing to public inputs are projected.
In particular the eight bytes after the data space ID are the start
of a different field, not the high word of the verifier's ID. -/
def read (l : Leaf) : Image := fun i =>
  if i < 120 then (writeLE 8 l.entry.dataSpace.toNat)[i-112]?
  else if i < 160 then (writeLE 8 l.slot.toNat)[i-152]?
  else if i < 192 then l.permissionRoot.toList[i-160]?
  else l.txSetHash.toList[i-192]?

def used (i : Nat) := (112 ≤ i ∧ i < 120) ∨ (152 ≤ i ∧ i < 224)

def Resident (c : Context) (leaves : List Leaf) : Prop :=
  ∀ j l, leaves[j]? = some l → ∀ i, used i →
    c.image (vectorBase c + 240*j) i = read l i

theorem selected {q : Request} (ok : ArchiveBinding.Submitted q) :
    q.ctx.archive.leaves[q.ctx.index]? = some q.offered := by
  have found : CapturedArchive.entry q.ctx.archive q.ctx.index =
      some (q.ctx.selection.leaf,q.ctx.selection.tape) := ok.1.2.1
  have eq := ((CapturedArchive.entry_iff ..).mp found).1
  exact eq.trans (congrArg some ok.2.1.symm)

theorem stored {c v env o e} {ls : List Leaf} {l : Leaf}
    (receipt : DeployCredit.Receipt (DeployChecked.invoke c v) env o e)
    (resident : Resident c ls) (row : ls[o.cursor]? = some l)
    (i : Nat) (inUse : used i) :
    offered (DeployChecked.invoke c v) env o i = read l i := by
  have same := ((DeployEquality.coverage ..).mp receipt.bound.matchEntry.source).2.2
  have loc : e.leaf = vectorBase c + 240 * o.cursor := address
    (c := c) (o := o) receipt.bound.entry
  unfold used at inUse
  exact (same i (by omega) (by omega)).trans (by
    change c.image e.leaf i = read l i
    rw [loc]
    exact resident _ _ row i inUse)

def Roots (src : Image) (q : Request) :=
  span src 112 32 (projected q).oldRoot.toList ∧ span src 144 32 (projected q).newRoot.toList

theorem criterion {c v env o e} {q : Request}
    (receipt : DeployCredit.Receipt (DeployChecked.invoke c v) env o e)
    (resident : Resident c q.ctx.archive.leaves)
    (row : q.ctx.archive.leaves[o.cursor]? = some q.offered) :
    DeployChecked.Decoded (DeployChecked.invoke c v) env o (projected q) ↔
      Roots (tree (DeployChecked.invoke c v) env e) q := by
  rw [DeployChecked.criterion receipt q]
  constructor
  · exact fun h => ⟨h.old,h.new⟩
  · intro roots
    refine ⟨roots.1,roots.2,?_,?_,?_,?_⟩
    · intro j
      rw [stored receipt resident row _ (by unfold used; omega)]
      simp only [read,show ¬160+j.val < 120 by omega,show ¬160+j.val < 160 by omega,
        show 160+j.val < 192 by omega,↓reduceIte,Nat.add_sub_cancel_left]
      rfl
    · intro j
      rw [stored receipt resident row _ (by unfold used; omega)]
      simp only [read,show ¬192+j.val < 120 by omega,show ¬192+j.val < 160 by omega,
        show ¬192+j.val < 192 by omega,↓reduceIte,Nat.add_sub_cancel_left]
      rfl
    · intro j
      rw [stored receipt resident row _ (by unfold used; omega)]
      simp only [read,show 112+j.val < 120 by omega,↓reduceIte,Nat.add_sub_cancel_left]
      change _ = (writeLE 8 q.offered.entry.dataSpace.toNat ++ List.replicate 8 0)[j.val]?
      rw [List.getElem?_append_left (by rw [CompactFields.width]; exact j.isLt)]
    · intro j
      rw [stored receipt resident row _ (by unfold used; omega)]
      simp only [read,show ¬152+j.val < 120 by omega,show 152+j.val < 160 by omega,
        ↓reduceIte,Nat.add_sub_cancel_left]
      rfl

/-- Digest agreement uses no premise about either witness root. -/
theorem transaction {c v env o e} {ls : List Leaf} {l : Leaf}
    (receipt : DeployCredit.Receipt (DeployChecked.invoke c v) env o e)
    (resident : Resident c ls) (row : ls[o.cursor]? = some l) (j : Fin 32) :
    DeployArtifact.decoded (DeployChecked.frame (DeployChecked.invoke c v) env o) (272+j.val) =
      l.txSetHash.toList[j.val]? := by
  have copied := DeployChecked.bytes receipt ⟨96+j.val,by omega⟩
  simp only [DeploySettlement.publicByte,show ¬96+j.val < 64 by omega,
    show 96+j.val < 128 by omega,↓reduceIte,← Nat.add_assoc,
    show 160+(96+j.val-64) = 192+j.val by omega] at copied
  refine copied.trans ((stored receipt resident row (192+j.val) (by unfold used; omega)).trans ?_)
  simp only [read,show ¬192+j.val < 120 by omega,show ¬192+j.val < 160 by omega,
    show ¬192+j.val < 192 by omega,↓reduceIte,Nat.add_sub_cancel_left]

#print axioms address
#print axioms selected
#print axioms stored
#print axioms criterion
#print axioms transaction
end
end Fastpq.Security.DeployResident
