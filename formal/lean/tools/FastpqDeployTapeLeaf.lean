import FastpqDeployTapeCombined

/-! Compare the complete active source of a recovered verifier receipt
to an arbitrary leaf in the same archive. This is an equivalence, with
no index match required in advance. The decoded entry index, not the
statement index, addresses the ordered transaction bytes.
TODO: identify the native artifact received by the production caller
with the submitted job and derive the receipt from machine execution. -/

-- Rust: crates/fastpq_prover/src/backend/compact_artifact/execution_effect.rs::pub(in crate::backend) fn verify(
-- Rust: crates/iroha_core/src/fastpq/lane/source.rs::pub(crate) fn verify_current(
-- Rust: crates/iroha_core/src/query/native_context_archive/fastpq_source/read/decode.rs::macro_rules! fixed_sequence {
namespace Fastpq.Security.DeployTapeLeaf
open DeployArchiveMount (mount Plan Ready)
open DeployArchiveMemory (fields)
open DeployArchiveRead (Media Full)
open DeployChecked (invoke frame)
open DeployEquality (readLeaf coverage)
open DeployArtifact (decoded offered)
open DeployContext (read encode)
open DeployCredit (Receipt)
open SourceAdmission (Leaf)
set_option maxRecDepth 16384
set_option maxHeartbeats 810000
noncomputable section

variable {P : Type} [DecidableEq P] {c : DeployArchiveRecord.Context P}
  {lim : DeployArchiveRecord.Limits} {file : Media} {r : Full} {p : Plan}
  {v : DeployView.Calls} {env : DeployCredit.Environment} {o : DeployRecover.Observation}
  {e : DeployPrepare.Entry} {l : Leaf} {j : Nat}

theorem resident (h : Ready c lim file r p)
    (paid : Receipt (invoke (mount p r) v) env o e) (row : r.leaves[o.cursor]? = some l) :
    readLeaf (offered (frame (invoke (mount p r) v) env o)) = readLeaf (fields l) := by
  have same := paid.bound.matchEntry.source
  obtain ⟨_,loc⟩ := (DeployArchiveMount.lookup h o e).mp paid.bound.entry
  refine same.trans ((coverage ..).mpr ?_)
  have seen : ∀ i, i < 240 → (mount p r).image e.leaf i = fields l i := by
    intro i lt
    rw [loc]
    exact DeployArchiveMemory.placed {p.prior with m := DeployArchiveMount.load p}
      p.leaves p.heap row i lt
  exact ⟨fun i _ hi => seen i (by omega),fun _ i _ hi => seen i (by omega),
    fun i _ hi => seen i (by omega)⟩

def Matches (x : DeployArtifact.Frame) (l : Leaf) :=
  readLeaf (offered x) = readLeaf (fields l)

theorem index (x : DeployArtifact.Frame) (eq : Matches x l) :
    read (decoded x) 608 4 = l.index.toNat := by
  refine Eq.trans ?_ (DeployArchiveMemory.indexRead l)
  apply DeployCustody.sameRead
  intro i hi
  rw [show 608+i = 384+(224+i) by omega]
  exact ((coverage ..).mp eq).2.2 (224+i) (by omega) (by omega)

theorem identifies (h : Ready c lim file r p)
    (paid : Receipt (invoke (mount p r) v) env o e) (row : r.leaves[j]? = some l) :
    let x := frame (invoke (mount p r) v) env o
    Matches x l ↔ read (decoded x) 608 4 = l.index.toNat := by
  refine ⟨fun eq => index _ eq,fun agree => ?_⟩
  obtain ⟨_,_,_,_,_,_,pos,_⟩ := DeployArchiveRead.selected h.ok row
  have cursor := (DeployArchiveMount.cursor h paid).symm.trans (agree.trans pos)
  exact resident h paid (cursor.symm ▸ row)

theorem words (x : DeployArtifact.Frame) (eq : Matches x l) :
    read (decoded x) 612 4 = l.entryIndex.toNat ∧
    read (decoded x) 616 4 = l.count.toNat := by
  have same := ((coverage ..).mp eq).2.2
  constructor
  · apply DeployContext.readWritten _ _ _ _ _ l.entryIndex.toNat_lt
    intro i hi
    rw [show 612+i = 384+(228+i) by omega]
    refine (same (228+i) (by omega) (by omega)).trans ?_
    have h : i = 0 ∨ i = 1 ∨ i = 2 ∨ i = 3 := by omega
    rcases h with rfl | rfl | rfl | rfl <;> rfl
  · apply DeployContext.readWritten _ _ _ _ _ l.count.toNat_lt
    intro i hi
    rw [show 616+i = 384+(232+i) by omega]
    refine (same (232+i) (by omega) (by omega)).trans ?_
    have h : i = 0 ∨ i = 1 ∨ i = 2 ∨ i = 3 := by omega
    rcases h with rfl | rfl | rfl | rfl <;> rfl

#print axioms resident
#print axioms index
#print axioms identifies
#print axioms words
end
end Fastpq.Security.DeployTapeLeaf
