import FastpqDeployTapeOwner
import FastpqDeployTapeBorrow

/-! Reconstruct the charged verifier snapshot from the retained owners.
A single byte function supplies numeric, journal and header loads and
the mounted caller's reads. The selected tape, billed count, witness
and ordered transaction follow from the same successful invocation.

TODO: derive the retained owner trace, durable call and file-read
history from the production binary, including refusals and unwinding. -/

-- Rust: crates/iroha_core/src/query/native_context_archive/fastpq_source.rs::let projection = SourceRef {
-- Rust: crates/iroha_core/src/query/native_context_archive/fastpq_source/read.rs::fn verify_record(
-- Rust: crates/iroha_core/src/fastpq/lane/source.rs::fn prepare_owned<'a>(
namespace Fastpq.Security.DeployTapeCombined
open DeployArchivePayment (Match submission)
open DeployTapeAllocate (Supply Issued)
open DeployTapeWriter (Writer Bounded gather archive)
open DeployTapeHeap (State regions)
open DeployTapeLifetimes (Heap Reachable Retained)
open DeployTapeDigitPool (Requests)
open DeployTapeSnapshot (plan heap)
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

structure Mounted (s : State) (r : Full) (x : Requests) (hist : Heap)
    (c : DeployArchiveRecord.Context P) (lim : DeployArchiveRecord.Limits) (file : Media) : Prop where
  ready : Ready c lim file r (plan s r x)
  image : DeployTapeUnified.Ready (regions s r) x
  loop : DeployTapeSnapshot.run s r x lim = DeployPrepare.maxWord
  coherent : ∀ a off, let node := DeployTapeSnapshot.node s r x
    DeployContext.read64 (node.image a) off = node.m (a+off) ∧
      (node.image a off).getD 0 = node.bytes (a+off)
  retained : ∀ a, DeployTapeMagnitude.active (regions s r) a = true →
    ∃ id w, DeployTapeOwner.Bound (regions s r) x hist s.initial a id w

theorem mounted {hist : Heap} {req : Requests} {s : State}
    (grants : Issued u r lim) (read : DeployArchiveRead.recover c lim file = some r)
    (fits : lim.effects < 2^64) (built : s = DeployTapeAllocate.state grants)
    (reach : Reachable hist) (held : Retained (regions s r) req hist) :
    Mounted s r req hist c lim file := by
  have h := DeployTapeOwner.ready reach held read
  have handles : DeployTapeVerify.Handles s r := by
    rw [built]
    exact DeployTapeAllocate.handles grants
  have size : r.leaves.length = s.plan.leaves.capacity := by
    rw [built]
    exact (DeployTapeAllocate.count grants.leaves).symm
  exact ⟨⟨read,size⟩,h,DeployTapeSnapshot.allRows h handles read fits,
    DeployTapeSnapshot.coherence h,fun _ on => DeployTapeOwner.bound reach held h s.initial on⟩

/-- The cursor comes from the decoded statement index. It is independent
of the execution index used to recover the signed transaction. -/
theorem joined {σ : Type} (profile : Verifier.Profile Base Extension) (p : Bytes)
    (h : StatementVerifier.Program) (code : RustLib.Failure → Fin 13 → Nat)
    (f : VerifierReport.Event → σ) (q : Request) (calls : Oracle.Table)
    {d cfg ptr s state node v env o exit started slot}
    (x : Trace) (out : Image) (w : Writer) (cost : FundedTape.Limits) (original : Request)
    (grants : Issued u r lim) (read : DeployArchiveRead.recover c lim file = some r)
    (fits : lim.effects < 2^64)
    (backing : State) (built : backing = DeployTapeAllocate.state grants)
    (req : Requests) {hist : Heap} (reach : Reachable hist)
    (held : Retained (regions backing r) req hist)
    (placed : node = DeployTapeSnapshot.node backing r req) (used : q = submission original r cost)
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
    Mounted backing r req hist c lim file ∧
    ∃ b e a t tape,
      DeployCredit.Receipt ctx env o e ∧ q.ctx.origin.material d.block.hash = some b ∧
      PaymentEvidence.Bound (budget cfg) ptr s (context a t) q.signedBytes d ∧
      PaymentAuthorization.AtPaths (context a t).request q.candidate.source.fixed.statement d ∧
      LocatedPayment.EveryWitness profile h q a t d ∧
      Match c lim r original cost tape ∧
      DeployTapeBorrow.Selected backing r req o.cursor tape q.offered v env e ∧
      DeployCustody.select (DeployTapeHeap.record backing)
        (DeployArchiveMount.addr (plan backing r req)) o.cursor = some e ∧
      o.cursor = q.ctx.index ∧ Origin x b out q.offered o.cursor ∧
      let xs := bodies x.other b
      digest xs = q.offered.txSetHash ∧
      atIndex (image xs) q.offered.entryIndex.toNat = some q.signedBytes ∧
      (atIndex (image xs) q.offered.entryIndex.toNat).bind PaymentInput.extract = some d.tx ∧
      (∀ j : Fin 32, DeployArtifact.decoded (DeployChecked.frame ctx env o) (272+j.val) =
        out (55206+j.val) ∧ out (55206+j.val) = (digest xs).toList[j.val]?) ∧
      (DeployChecked.Decoded ctx env o (projected q) ↔
        DeployResident.Roots (DeploySelection.tree ctx env e) q) := by
  have loaded := mounted grants read fits built reach held
  have link := DeployTapeWriter.continuity loaded.ready.ok written
  have tapes := DeployTapeWriter.bounded_tapes loaded.ready.ok link.projected bounded
  obtain ⟨b,e,a,t,tape,paid,mat,bound,auth,witness,matched,chosen,cursor,rest⟩ :=
    DeployArchivePayment.joined profile p h code f q calls x out (DeployArchiveRead.body r)
      cost original loaded.ready placed used link.consistent ok run valid chain live decision
      link.encoded index
  have row : DeployArchiveRecord.entry (.complete r) o.cursor = some (tape,q.offered) := by
    rw [cursor,used]
    exact matched.entry
  have receipt : DeployCredit.Receipt (DeployChecked.invoke (DeployTapeSnapshot.node backing r req) v)
      env o e := by rw [← placed];exact paid
  have actual := DeployTapeBorrow.selected loaded.ready loaded.image receipt row
  have same := DeployTapeHeap.destinationEq backing (heap backing r req)
  have pick := (congrArg (fun dest => DeployCustody.select (DeployCustody.record dest)
    (DeployArchiveMount.addr (plan backing r req)) o.cursor) same).symm.trans chosen
  exact ⟨tapes,loaded,b,e,a,t,tape,paid,mat,bound,auth,witness,matched,actual,
    pick,
    cursor,rest⟩

#print axioms mounted
#print axioms joined
end
end Fastpq.Security.DeployTapeCombined
