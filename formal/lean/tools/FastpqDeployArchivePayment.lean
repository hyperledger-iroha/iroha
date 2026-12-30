import FastpqDeployArchiveMount
import FastpqDeployArchiveJournal
import FastpqDeploySealed

/-! Nonempty recovered transfers. Construct the inventory, the two
logical lookups and the projected leaf array. The recovered record
must be the actual bytes published by the modeled producer. This is
a file-continuity hypothesis, independent of D7 authentication.

TODO: discharge the live file and witness provenance, the four-byte
artifact decoding correspondence, runtime callbacks and the common
memory behind the recovered owner and the materializer. -/

-- Rust: crates/iroha_core/src/query/native_context_archive/fastpq_source.rs::let projection = SourceRef {
-- Rust: crates/iroha_core/src/fastpq/lane/source.rs::impl SourceOwner
-- Rust: crates/iroha_core/src/state/fastpq_source_inventory.rs::fn build_owned_fastpq_source_inventory(
namespace Fastpq.Security.DeployArchivePayment
open SourceAdmission (Hash Leaf)
open NoritoProof (Bytes)
open IteratorExecution (Request)
open DeployResult (Image)
open DeployArchiveRead (Full Body Media Tape)
open DeployArchiveMount (Plan Ready mount)
open DeployArchiveJournal (consistent store)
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

def request (original : Request) (r : Full) : Request :=
  {original with ctx := {original.ctx with archive := {original.ctx.archive with
    complete := true,inventory := r.entries,leaves := r.leaves}}}

def submission (original : Request) (r : Full) (cost : FundedTape.Limits) :=
  ArchiveJournal.specialize (request original r) (store (.complete r)) cost

/-- The independent carrier, height, manifest and sequence of original
tape payloads come from the writer. Both fixed sequences come from the
same inventory run. Only this branch actually publishes a file. -/
def publish (x : Trace) (q : Request) (key : Hash) (w : Body) : Option (Image × Bytes) := do
  let (out,ls) ← DeploySealed.capture x q key
  return (out,DeployArchiveWire.frame {w with entries := x.journal.entries,leaves := ls})

variable {P : Type} [DecidableEq P] {c : DeployArchiveRecord.Context P}
  {lim : DeployArchiveRecord.Limits} {file : Media} {r : Full} {plan : Plan}

theorem continuity (h : Ready c lim file r plan) {x q key w out}
    (written : publish x q key w = some (out,file.raw)) :
    DeploySealed.capture x q key = some (out,r.leaves) ∧
    x.journal.entries = r.entries ∧ w.tapes = r.tapes.map DeployArchiveRead.bytes ∧
    w.carrier = c.native.carrier ∧ w.height = c.native.source.height ∧
    w.manifest = (DeployArchiveRecord.frame r.manifest).drop 40 := by
  obtain ⟨⟨y,ls⟩,run,eq⟩ := Option.bind_eq_some_iff.mp written
  change some (y,DeployArchiveWire.frame {w with entries := x.journal.entries,leaves := ls}) =
    some (out,file.raw) at eq
  obtain ⟨rfl,same⟩ := Prod.mk.inj (Option.some.inj eq)
  have fields := DeployArchiveRead.retained h.ok same.symm
  have v := DeployArchiveRecord.verify_iff.mp (DeployArchiveRead.accepted.mp h.ok).verified
  have leaf : ls = r.leaves := congrArg DeployArchiveWire.Record.leaves fields.symm
  rw [leaf] at run
  exact ⟨run,congrArg DeployArchiveWire.Record.entries fields.symm,
    congrArg DeployArchiveWire.Record.tapes fields.symm,
    (congrArg DeployArchiveWire.Record.carrier fields.symm).trans v.carrier,
    (congrArg DeployArchiveWire.Record.height fields.symm).trans v.height,
    congrArg DeployArchiveWire.Record.manifest fields.symm⟩

/-- This result uses the selected journal computed from the recovered
tapes. Repeated keys are permitted when their bodies agree. -/
structure Match (c : DeployArchiveRecord.Context P) (lim : DeployArchiveRecord.Limits)
    (r : Full) (q : Request) (cost : FundedTape.Limits) (t : Tape) : Prop where
  entry : DeployArchiveRecord.entry (.complete r) q.ctx.index = some (t,q.offered)
  payload : q.data.tape = DeployArchiveRead.bytes t
  journal : DeployArchiveJournal.Joined c lim (request q r) (store (.complete r)) cost t
  preflight : ∀ inputs, SourceAdmission.preflight (2^64-1) q.ctx.selection.tape inputs
    q.offered (ArchiveJournal.source (DeployArchiveRecord.data t)) = true ↔
    inputs = SourceAdmission.expected q.offered

theorem matchesTape (h : Ready c lim file r plan) {q cost}
    (keys : consistent (.complete r) = true)
    (pass : ArchiveBinding.Submitted (submission q r cost)) :
    ∃ t, Match c lim r q cost t := by
  have row : r.leaves[q.ctx.index]? = some q.offered := DeployResident.selected pass
  obtain ⟨t,hit,wire,_⟩ := DeployArchiveRead.selected h.ok row
  have read := DeployArchiveRead.read h.ok
  obtain ⟨same,link⟩ := DeployArchiveJournal.from_store
    (q := request q r) read hit wire keys pass
  exact ⟨t,hit,same,link,DeployArchiveJournal.normalized_preflight (q := request q r) read hit link⟩

/-- The decoded statement index occupies the four bytes beginning at
608. The native cursor and its correspondence with the chosen leaf are
conclusions. The caller supplies the decoder's relation to the request. -/
theorem joined {σ : Type} (profile : Verifier.Profile Base Extension) (p : Bytes)
    (h : StatementVerifier.Program) (code : RustLib.Failure → Fin 13 → Nat)
    (f : VerifierReport.Event → σ) (q : Request) (calls : Oracle.Table)
    {d cfg ptr s state node v env o exit started slot}
    (x : Trace) (out : Image) (w : Body) (cost : FundedTape.Limits) (original : Request)
    (ready : Ready c lim file r plan)
    (placed : node = mount plan r) (used : q = submission original r cost)
    (keys : consistent (.complete r) = true)
    (ok : ChargedSelection.execute profile p h code f (decoder (budget cfg) ptr s)
      q calls = some (d,state))
    (run : DeployDurable.Normal (DeployCredit.install (DeployChecked.invoke node v) env)
      o exit started slot)
    (valid : DeployBinding.Addressable (DeployCredit.install (DeployChecked.invoke node v) env) o)
    (chain : DeployCredit.Chain (DeployChecked.invoke node v) env)
    (live : ∀ e, DeployBinding.selected (DeployCredit.install (DeployChecked.invoke node v) env) o = some e →
      DeployCredit.owner (DeployChecked.invoke node v) env e.pool < 2^64)
    (decision : DeployRecover.decision o = 198)
    (written : publish x q d.block.hash w = some (out,file.raw))
    (index : DeployContext.read (DeployArtifact.decoded
      (DeployChecked.frame (DeployChecked.invoke node v) env o)) 608 4 = q.offered.index.toNat) :
    let ctx := DeployChecked.invoke node v
    ∃ b e a t tape,
      DeployCredit.Receipt ctx env o e ∧ q.ctx.origin.material d.block.hash = some b ∧
      PaymentEvidence.Bound (budget cfg) ptr s (context a t) q.signedBytes d ∧
      PaymentAuthorization.AtPaths (context a t).request q.candidate.source.fixed.statement d ∧
      LocatedPayment.EveryWitness profile h q a t d ∧
      Match c lim r original cost tape ∧
      DeployCustody.select (DeployCustody.record (DeployArchiveMount.destination plan))
        (DeployArchiveMount.addr plan) o.cursor = some e ∧
      o.cursor = q.ctx.index ∧ Origin x b out q.offered o.cursor ∧
      let xs := bodies x.other b
      digest xs = q.offered.txSetHash ∧
      atIndex (image xs) q.offered.entryIndex.toNat = some q.signedBytes ∧
      (atIndex (image xs) q.offered.entryIndex.toNat).bind PaymentInput.extract = some d.tx ∧
      (∀ j : Fin 32, DeployArtifact.decoded (DeployChecked.frame ctx env o) (272+j.val) =
        out (55206+j.val) ∧ out (55206+j.val) = (digest xs).toList[j.val]?) ∧
      (DeployChecked.Decoded ctx env o (projected q) ↔
        DeployResident.Roots (DeploySelection.tree ctx env e) q) := by
  subst node
  have same : q.ctx.archive.leaves = r.leaves := by rw [used];rfl
  have saved := (continuity ready written).1
  rw [← same] at saved
  obtain ⟨e,a,t,receipt,verified,_⟩ :=
    DeployChecked.payment profile p h code f q calls ok run valid chain live decision
  have seen := ((ChargedSelection.exact_gate ..).mp ok).1
  obtain ⟨b,mat,_,_⟩ := DeployOccurrence.occurrence seen verified x.other
  have pass := ArchiveBinding.submitted verified
  have origin := DeploySealed.captured saved mat pass
  have cursor := (DeployArchiveMount.cursor ready receipt).symm.trans (index.trans origin.statement)
  have resident := DeployArchiveMount.resident ready
  rw [← same] at resident
  obtain ⟨b',e',a',t',paid,material,bound,auth,witness,result⟩ :=
    DeploySealed.joined profile p h code f q calls x out ok run valid chain live decision
      saved resident cursor
  rw [used] at pass
  obtain ⟨tape,matched⟩ := matchesTape ready keys pass
  exact ⟨b',e',a',t',tape,paid,material,bound,auth,witness,matched,
    DeployArchiveMount.native ready paid.bound.entry,cursor,result⟩

#print axioms continuity
#print axioms matchesTape
#print axioms joined
end
end Fastpq.Security.DeployArchivePayment
