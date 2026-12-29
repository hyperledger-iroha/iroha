import FastpqDeployTapeConcrete
import FastpqDeployTapeAllocate
import FastpqDeployTapeWriter

/-! A recovered payment from retained producer rows. Construct the native
record, derive its handles and read the selected tape from the same memory
used to price materialization. The original writer supplies typed rows.
Repeated-key consistency and decoded tape bytes follow from publication.

TODO: derive live file continuity, the allocation observations, nonoverlap
and the accepted execution premises from one concrete node execution. -/

-- Rust: crates/iroha_core/src/query/native_context_archive/fastpq_source.rs::let projection = SourceRef {
-- Rust: crates/iroha_core/src/query/native_context_archive/fastpq_source/read.rs::fn verify_record(
-- Rust: crates/iroha_core/src/fastpq/lane/source.rs::fn prepare_owned<'a>(
namespace Fastpq.Security.DeployTapePayment
open DeployArchivePayment (Match submission)
open DeployTapeAllocate (Supply Issued)
open DeployTapeWriter (Writer Bounded gather archive)
open DeployTapeHeap (State regions)
open DeployTapeStorage (Separate)
open SourceAdmission (Hash Leaf)
open NoritoProof (Bytes)
open IteratorExecution (Request)
open DeployResult (Image)
open DeployArchiveRead (Full Body Media Tape)
open DeployArchiveMount (Plan Ready mount)
open DeploySealed (Trace Origin)
open FieldRealization FixedAirInputs
open ChargedSelection (context)
open PaymentChildren (decoder)
open ComputedPayment (budget)
open DeployOccurrence (bodies atIndex)
open DeployOrdered (digest image)
open EffectPublic (projected)
set_option maxRecDepth 16384
set_option maxHeartbeats 1400000
noncomputable section

variable {P : Type} [DecidableEq P] {c : DeployArchiveRecord.Context P}
  {lim : DeployArchiveRecord.Limits} {file : Media} {r : Full} {u : Supply}

structure Mounted (s : State) (r : Full) (c : DeployArchiveRecord.Context P)
    (lim : DeployArchiveRecord.Limits) (file : Media) : Prop where
  ready : Ready c lim file r (DeployTapeHeap.plan s r)
  separate : Separate (regions s r)
  handles : DeployTapeVerify.Handles s r
  loop : DeployTapeVerify.run s r lim = DeployPrepare.maxWord

theorem mounted (grants : Issued u r lim) (read : DeployArchiveRead.recover c lim file = some r)
    (fits : lim.effects < 2^64) (aligned : u.prior.producer % 8 = 0)
    (apart : (regions (DeployTapeAllocate.state grants) r).Pairwise DeployTapeStorage.apart) :
    Mounted (DeployTapeAllocate.state grants) r c lim file := by
  have sep := DeployTapeAllocate.separate grants aligned apart
  have hdr := DeployTapeAllocate.handles grants
  exact ⟨DeployTapeAllocate.ready grants read,sep,hdr,DeployTapeVerify.allRows sep hdr read fits⟩

/-- The cursor comes from the decoded statement index. It is independent
of the execution index used to recover the signed transaction. -/
theorem joined {σ : Type} (profile : Verifier.Profile Base Extension) (p : Bytes)
    (h : StatementVerifier.Program) (code : RustLib.Failure → Fin 13 → Nat)
    (f : VerifierReport.Event → σ) (q : Request) (calls : Oracle.Table)
    {d cfg ptr s state node v env o exit started slot}
    (x : Trace) (out : Image) (w : Writer) (cost : FundedTape.Limits) (original : Request)
    (grants : Issued u r lim) (read : DeployArchiveRead.recover c lim file = some r)
    (fits : lim.effects < 2^64) (aligned : u.prior.producer % 8 = 0)
    (apart : (regions (DeployTapeAllocate.state grants) r).Pairwise DeployTapeStorage.apart)
    (backing : State) (built : backing = DeployTapeAllocate.state grants)
    (placed : node = DeployTapeHeap.node backing r) (used : q = submission original r cost)
    (bounded : Bounded w)
    (ok : ChargedSelection.execute profile p h code f (decoder (budget cfg) ptr s)
      q calls = some (d,state))
    (run : DeployDurable.Normal (DeployCredit.install (DeployChecked.invoke node v) env)
      o exit started slot)
    (valid : DeployBinding.Addressable (DeployCredit.install (DeployChecked.invoke node v) env) o)
    (chain : DeployCredit.Chain (DeployChecked.invoke node v) env)
    (live : ∀ e, DeployBinding.selected (DeployCredit.install (DeployChecked.invoke node v) env) o = some e →
      DeployCredit.owner (DeployChecked.invoke node v) env e.pool < 2^64)
    (decision : DeployRecover.decision o = 198)
    (written : DeployTapeWriter.publish x q d.block.hash w = some (out,file.raw))
    (index : DeployContext.read (DeployArtifact.decoded
      (DeployChecked.frame (DeployChecked.invoke node v) env o)) 608 4 = q.offered.index.toNat) :
    let ctx := DeployChecked.invoke node v
    gather (archive w r.entries r.leaves) 0 r.leaves.length = some r.tapes ∧
    DeployTapeVerify.run backing r lim = DeployPrepare.maxWord ∧
    DeployTapeConcrete.run backing r lim = DeployPrepare.maxWord ∧
    ∃ b e a t tape,
      DeployCredit.Receipt ctx env o e ∧ q.ctx.origin.material d.block.hash = some b ∧
      PaymentEvidence.Bound (budget cfg) ptr s (context a t) q.signedBytes d ∧
      PaymentAuthorization.AtPaths (context a t).request q.candidate.source.fixed.statement d ∧
      LocatedPayment.EveryWitness profile h q a t d ∧
      Match c lim r original cost tape ∧
      DeployTapeSelection.Selected backing r o.cursor tape q.offered v env e ∧
      DeployTapeConcrete.Readback backing r o.cursor tape q.offered e ∧
      DeployCustody.select (DeployTapeHeap.record backing)
        (DeployArchiveMount.addr (DeployTapeHeap.plan backing r)) o.cursor = some e ∧
      o.cursor = q.ctx.index ∧ Origin x b out q.offered o.cursor ∧
      let xs := bodies x.other b
      digest xs = q.offered.txSetHash ∧
      atIndex (image xs) q.offered.entryIndex.toNat = some q.signedBytes ∧
      (atIndex (image xs) q.offered.entryIndex.toNat).bind PaymentInput.extract = some d.tx ∧
      (∀ j : Fin 32, DeployArtifact.decoded (DeployChecked.frame ctx env o) (272+j.val) =
        out (55206+j.val) ∧ out (55206+j.val) = (digest xs).toList[j.val]?) ∧
      (DeployChecked.Decoded ctx env o (projected q) ↔
        DeployResident.Roots (DeploySelection.tree ctx env e) q) := by
  have loaded : Mounted backing r c lim file := by
    rw [built]
    exact mounted grants read fits aligned apart
  have link := DeployTapeWriter.continuity loaded.ready.ok written
  have tapes := DeployTapeWriter.bounded_tapes loaded.ready.ok link.projected bounded
  obtain ⟨b,e,a,t,tape,paid,mat,bound,auth,witness,matched,chosen,cursor,rest⟩ :=
    DeployArchivePayment.joined profile p h code f q calls x out (DeployArchiveRead.body r)
      cost original loaded.ready placed used link.consistent ok run valid chain live decision
      link.encoded index
  have row : DeployArchiveRecord.entry (.complete r) o.cursor = some (tape,q.offered) := by
    rw [cursor,used]
    exact matched.entry
  have receipt : DeployCredit.Receipt (DeployChecked.invoke (DeployTapeHeap.node backing r) v)
      env o e := by rw [← placed];exact paid
  have actual := DeployTapeSelection.selected loaded.ready loaded.separate receipt row
  have concrete := DeployTapeConcrete.allRows loaded.separate loaded.handles read fits
  have same := DeployTapeHeap.destinationEq backing (DeployTapeHeap.memory backing r)
  have pick := (congrArg (fun dest => DeployCustody.select (DeployCustody.record dest)
    (DeployArchiveMount.addr (DeployTapeHeap.plan backing r)) o.cursor) same).symm.trans chosen
  exact ⟨tapes,loaded.loop,concrete,b,e,a,t,tape,paid,mat,bound,auth,witness,matched,actual,
    DeployTapeConcrete.selected loaded.separate actual,pick,
    cursor,rest⟩

#print axioms mounted
#print axioms joined
end
end Fastpq.Security.DeployTapePayment
