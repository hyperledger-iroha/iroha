import FastpqDeployTapeWriter
import FastpqPermitDomain
import FastpqCapturePermit
import FastpqExecutorEntry
import FastpqDeployAccountRows
import FastpqDeploySelector

/-! Recover the opening state at the very same binary-search index as the
archive writer. The tape format erases the snapshot. Keep the provenance
on the producer side, even if several snapshots have equal entry hashes.
TODO: refine the snapshot inputs and their physical lifetimes in State. -/

namespace Fastpq.Security.DeployLedgerArchive
open DeployTapeWriter (Writer gather archive)
open DeployArchiveRead (Full Tape)
open SourceAdmission (Hash)
open Iroha.Isi.Asset.Numeric (W)
set_option maxRecDepth 16384
set_option maxHeartbeats 1800000

structure Opening where
  state : W
  routes : DeployPlanKeys.Words
  accounts : DeployAccountRows.Rows
  sns : DeploySelector.Directory
  tokens : TransferWire.Definition → Option Hash

def Opening.directory (o : Opening) := DeploySelector.store o.sns

/-- Take all three account fields from the same row. The directory
supplies the same storage results to the opening and receiver views. -/
def Opening.world (o : Opening) :=
  DeployAccountRows.project (DeployAliasStore.world o.state o.directory) o.routes o.accounts

theorem Opening.width (o : Opening) (bytes x) :
    DeployPlanKeys.Width (ExecutorEntry.enter o.world bytes) x := by
  have typed := DeployAccountRows.width (DeployAliasStore.world o.state o.directory)
    o.routes o.accounts x
  exact ⟨typed.home,typed.source,typed.destination⟩

def view (o : Opening) : CaptureLedger.World :=
  ⟨fun k => o.world.ledger.bal (TransferBridge.decode k.project),
   fun d => o.world.ledger.supply ⟨GrantLookup.defId d⟩,o.tokens⟩

abbrev Snapshot := CaptureArchive.Snapshot Opening view

def tape (s : Snapshot) : Tape := TransitionMaterial.tape s.data

def freeze (xs : List Snapshot) : DeployTapeWriter.Rows :=
  xs.map fun s => (s.context.2.hash,tape s)

def writer (w : Writer) (xs : List Snapshot) : Writer :=
  {w with rows := some (w.pool,freeze xs)}

/-- `pick` uses the original slice index. Looking up a hash again in a
linear list would lose the identity of a repeated occurrence. -/
def pick (xs : List Snapshot) (key : Hash) : Option Snapshot :=
  let rs := freeze xs
  if live : 0 < rs.length then
    let j := CapturedArchive.locate rs key 0 rs.length live (by omega)
    if rs[j.val].1 = key then xs[j.val]? else none
  else none

theorem pick_eq (xs : List Snapshot) (key : Hash) :
    (pick xs key).map tape = CapturedArchive.search (freeze xs) key := by
  unfold pick CapturedArchive.search
  dsimp only
  split
  · split
    · have atRow : ∀ i : Fin (freeze xs).length,
          xs[i.val]?.map tape = some (freeze xs)[i.val].2 := by
        intro i
        have bound : i.val < xs.length := by simpa [freeze] using i.isLt
        rw [List.getElem?_eq_getElem bound,Option.map_some]
        simp only [freeze,List.getElem_map]
      exact atRow _
    · rfl
  · rfl

theorem bounded (w : Writer) (xs : List Snapshot) : DeployTapeWriter.Bounded (writer w xs) := by
  intro p rs eq key t mem e hit
  cases eq
  obtain ⟨s,_,same⟩ := List.mem_map.mp mem
  cases same
  have valid := s.typed.2 e hit
  simp only [FundedBinding.valid,Bool.and_eq_true] at valid
  exact valid.1.1.1.1.1.1

variable {w : Writer} {xs : List Snapshot} {r : Full} {i : Nat}
  {t : Tape} {l : SourceAdmission.Leaf} {s : Snapshot}

theorem picked
    (done : gather (archive (writer w xs) r.entries r.leaves) 0 r.leaves.length = some r.tapes)
    (hit : DeployArchiveRecord.entry (.complete r) i = some (t,l)) :
    ∃ a, pick xs l.entry.hash = some a ∧ tape a = t := by
  obtain ⟨ht,hl⟩ := DeployArchiveRecord.entry_iff.mp hit
  obtain ⟨lt,_⟩ := List.getElem?_eq_some_iff.mp hl
  obtain ⟨b,u,entry,atTape⟩ := (DeployTapeWriter.ordered done).2 i lt
  rw [Nat.zero_add] at entry
  obtain ⟨atLeaf,⟨p,rs⟩,found,search⟩ := (CapturedArchive.entry_iff ..).mp entry
  have atLeaf' : r.leaves[i]? = some b := atLeaf
  obtain rfl := Option.some.inj (atLeaf'.symm.trans hl)
  obtain rfl := Option.some.inj (atTape.symm.trans ht)
  have ne : r.leaves.isEmpty = false := by
    cases eq : r.leaves with
    | nil => rw [eq] at lt; contradiction
    | cons => rfl
  simp only [archive,ne,Bool.false_eq_true,↓reduceIte,writer] at found
  cases found
  exact Option.map_eq_some_iff.mp ((pick_eq ..).trans search)

theorem selected
    (done : gather (archive (writer w xs) r.entries r.leaves) 0 r.leaves.length = some r.tapes)
    (hit : DeployArchiveRecord.entry (.complete r) i = some (t,l))
    (lookup : pick xs l.entry.hash = some s) : t = tape s := by
  obtain ⟨a,atKey,same⟩ := picked done hit
  rw [lookup] at atKey
  cases atKey
  exact same.symm

/-- Reconstruct capture provenance without assuming that an independently
indexed association list returns the same bytes as the writer. -/
theorem linked {q : IteratorExecution.Request} {files cost policy count prod}
    (bound : ArchiveBinding.Bound q files cost s.data)
    (made : TransitionMaterial.Made q.offered s.data cost policy count prod)
    (ne : s.data.effects ≠ []) :
    CaptureArchive.Linked q s.data s prod ∧ PermitDomain.Verified s ∧
    PermitBatch.Batches (CaptureStamp.start s.context (view s.initial) s.explicitEmpty)
      s.batches s.finalState ∧
    CapturePermit.execute s.context (CaptureStamp.start s.context (view s.initial) s.explicitEmpty)
      s.batches = some s.finalState := by
  obtain ⟨steps,fin,hist⟩ := CaptureArchive.checked (CaptureStamp.empty _ _ _) (.nil _)
    s.sound s.passed
  obtain ⟨j,hj,_,_,digest⟩ := bound.committed.journal
  have same : j = s.finalState.journal := Option.some.inj (hj.symm.trans fin)
  subst j
  refine ⟨⟨rfl,steps,digest,CaptureTrace.backed made.prepared ne made.derived hist,?_⟩,
    PermitDomain.snapshot s,PermitBatch.every steps,CapturePermit.snapshot s⟩
  intro j e h
  exact (CaptureArchive.locate steps h).resolve_left (by simp [CaptureStamp.start])

#print axioms Opening.width
#print axioms pick_eq
#print axioms bounded
#print axioms picked
#print axioms selected
#print axioms linked
end Fastpq.Security.DeployLedgerArchive
