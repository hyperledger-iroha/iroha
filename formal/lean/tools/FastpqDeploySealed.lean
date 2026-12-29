import FastpqDeployAssignment
import FastpqDeployInventory
import FastpqDeployResident

/-! The ordinary producer and the charged transfer share the same block
reader. The inventory consumes the StateBlock bytes produced by the seal.
The durable verifier reads the stored vector at its statement cursor.
The Network slot is supplied by admission, not by that cursor.

TODO: prove that the actual producer creates the observed journal from
this execution, persists the resulting inventory, and installs that same
allocation in recovery. Prove the per-profile codec, memory and callback
relations from the linked program. -/

-- Rust: crates/iroha_core/src/state/output_seal.rs::state.set_fastpq_tx_set_hash(tx_set.into());
-- Rust: crates/iroha_core/src/state/fastpq_source_inventory.rs::fn build_owned_fastpq_source_inventory(
-- Rust: crates/iroha_core/src/fastpq/lane/source.rs::impl SourceOwner
namespace Fastpq.Security.DeploySealed
open NoritoProof (Bytes)
open BlockReader (Block Slot)
open SourceAdmission (Hash Leaf)
open DeployAssignment (Machine readBack value)
open DeployProposal (Stamp Writer Event Reader)
open DeploySealIR (Image)
open DeployOccurrence (bodies sealDigest atIndex)
open DeployOrdered (digest image)
open IteratorExecution (Request)
open FieldRealization FixedAirInputs
open ChargedSelection (context)
open PaymentChildren (decoder)
open ComputedPayment (budget)
open EffectPublic (projected)
set_option maxHeartbeats 1100000
set_option maxRecDepth 16384
noncomputable section

structure Trace where
  machine : Machine
  reader : Reader
  history : List Event
  journal : DeployInventory.State
  other : Slot → Bytes
  alternate : Stamp → Slot → Bytes

/-- At the consuming profile the External bytes are the signed input of
the block reader. Every other profile may encode every slot differently. -/
def write (x : Trace) (b : Block) : Writer := fun s =>
  if s = x.reader.view.stamp then bodies x.other b else b.slots.map (x.alternate s)

def produce (x : Trace) (b : Block) : Option (Image × List Leaf) := do
  let out ← DeployAssignment.execute x.machine (write x b) x.history x.reader
  let rows ← DeployInventory.prepare x.journal (readBack out)
  return (out,rows)

/-- All journal fields here are conclusions about a constructed leaf. -/
structure Origin (x : Trace) (b : Block) (out : Image) (l : Leaf) (index : Nat) : Prop where
  result : sealDigest x.other b = some l.txSetHash
  tag : out 55205 = some 1
  stored : ∀ i : Fin 32, out (55206+i.val) = l.txSetHash.toList[i.val]?
  statement : l.index.toNat = index
  entry : x.journal.entries[l.entryIndex.toNat]? = some l.entry
  position : DeployInventory.rank x.journal (x.journal.entries.take l.entryIndex.toNat) = index
  effect : l.count ≠ 0
  row : x.journal.journal l.entry.hash = some ⟨l.source,l.entry,l.count,some l.digest⟩
  permission : l.permissionRoot = x.journal.permissionRoot
  time : l.slot = DeployInventory.slot x.journal.createdMs

theorem source {x b out ls l index} (ok : produce x b = some (out,ls))
    (chosen : ls[index]? = some l) : Origin x b out l index := by
  obtain ⟨after,executed,next⟩ := Option.bind_eq_some_iff.mp ok
  obtain ⟨rows,prepared,eq⟩ := Option.bind_eq_some_iff.mp next
  cases eq
  obtain ⟨_,tag,used,loaded,bytes⟩ := DeployAssignment.assigned executed
  obtain ⟨hash,idx,entry,pos,_,time,perm,active,row⟩ := DeployInventory.atLeaf prepared chosen
  have same := Option.some.inj (loaded.symm.trans hash)
  have commit := DeployProposal.sealed used
  simp only [write,↓reduceIte] at commit
  rw [same] at bytes commit
  exact ⟨commit,tag,bytes,idx,entry,pos,active,row,perm,time⟩

/-- Material read by this payment and the complete ordered list of
leaves at the archive boundary, before selection. -/
def capture (x : Trace) (q : Request) (key : Hash) : Option (Image × List Leaf) :=
  (q.ctx.origin.material key).bind (produce x)

theorem captured {x q key b out}
    (saved : capture x q key = some (out,q.ctx.archive.leaves))
    (read : q.ctx.origin.material key = some b)
    (submitted : ArchiveBinding.Submitted q) :
    Origin x b out q.offered q.ctx.index := by
  rw [capture,read,Option.bind_some] at saved
  exact source saved (DeployResident.selected submitted)

/-- No equality between an offered hash and the proposal digest is
required. The result follows from the seal, journal walk and archive
selection. The two witness roots matter only for the rest of the public
input. This theorem concerns the admitted transfer branch. -/
theorem joined {σ : Type} (profile : Verifier.Profile Base Extension) (p : Bytes)
    (h : StatementVerifier.Program) (code : RustLib.Failure → Fin 13 → Nat)
    (f : VerifierReport.Event → σ) (q : Request) (calls : Oracle.Table)
    {d cfg ptr s state c v env o r started slot}
    (x : Trace) (out : Image)
    (ok : ChargedSelection.execute profile p h code f (decoder (budget cfg) ptr s)
      q calls = some (d,state))
    (run : DeployDurable.Normal (DeployCredit.install (DeployChecked.invoke c v) env) o r started slot)
    (valid : DeployBinding.Addressable (DeployCredit.install (DeployChecked.invoke c v) env) o)
    (chain : DeployCredit.Chain (DeployChecked.invoke c v) env)
    (live : ∀ e, DeployBinding.selected (DeployCredit.install (DeployChecked.invoke c v) env) o = some e →
      DeployCredit.owner (DeployChecked.invoke c v) env e.pool < 2^64)
    (store : DeployRecover.decision o = 198)
    (saved : capture x q d.block.hash = some (out,q.ctx.archive.leaves))
    (resident : DeployResident.Resident c q.ctx.archive.leaves)
    (cursor : o.cursor = q.ctx.index) :
    let ctx := DeployChecked.invoke c v
    ∃ b e a t,
      DeployCredit.Receipt ctx env o e ∧ q.ctx.origin.material d.block.hash = some b ∧
      PaymentEvidence.Bound (budget cfg) ptr s (context a t) q.signedBytes d ∧
      PaymentAuthorization.AtPaths (context a t).request q.candidate.source.fixed.statement d ∧
      LocatedPayment.EveryWitness profile h q a t d ∧
      Origin x b out q.offered o.cursor ∧
      let xs := bodies x.other b
      digest xs = q.offered.txSetHash ∧
      atIndex (image xs) q.offered.entryIndex.toNat = some q.signedBytes ∧
      (atIndex (image xs) q.offered.entryIndex.toNat).bind PaymentInput.extract = some d.tx ∧
      (∀ j : Fin 32, DeployArtifact.decoded (DeployChecked.frame ctx env o) (272+j.val) =
        out (55206+j.val) ∧ out (55206+j.val) = (digest xs).toList[j.val]?) ∧
      (DeployChecked.Decoded ctx env o (projected q) ↔
        DeployResident.Roots (DeploySelection.tree ctx env e) q) := by
  obtain ⟨e,a,t,receipt,verified,bound,paths,witness,_,_⟩ :=
    DeployChecked.payment profile p h code f q calls ok run valid chain live store
  have seen := ((ChargedSelection.exact_gate ..).mp ok).1
  obtain ⟨b,mat,tx,all⟩ := DeployOccurrence.occurrence seen verified x.other
  have submitted := ArchiveBinding.submitted verified
  have fromBlock := captured saved mat submitted
  obtain ⟨_,hash,hit,_⟩ := all _ fromBlock.result
  have row : q.ctx.archive.leaves[o.cursor]? = some q.offered := by
    rw [cursor]
    exact DeployResident.selected submitted
  refine ⟨b,e,a,t,receipt,mat,bound,paths,witness,?_,hash,hit,?_,?_,
    DeployResident.criterion receipt resident row⟩
  · rw [cursor]; exact fromBlock
  · rw [hit]; exact tx
  · intro j
    rw [hash]
    exact ⟨(DeployResident.transaction receipt resident row j).trans (fromBlock.stored j).symm,
      fromBlock.stored j⟩

#print axioms source
#print axioms captured
#print axioms joined
end
end Fastpq.Security.DeploySealed
