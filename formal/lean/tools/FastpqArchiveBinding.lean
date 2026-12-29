import FastpqArchiveJournal

/-! Link the bytes supplied to the iterator to the tape selected from the
archive. The equality is on the nested segment and the bare tape before
hashing. Archive digests are computed for every admitted leaf. -/
namespace Fastpq.Security.ArchiveBinding
open IteratorExecution (Request)
open PaymentInput (Context)
open ArchiveJournal (Store Committed)
open FundedTape (Limits)
open SourceAdmission (Hash)
open AuthenticatedExecution (Evidence)
set_option maxHeartbeats 2300000
set_option maxRecDepth 16384
noncomputable section

def Captured (c : Context) :=
  let o := c.selection
  CapturedArchive.admit c.archive = true ∧
    CapturedArchive.entry c.archive c.index = some (o.leaf,o.tape) ∧
    o.tape.source = c.block.source ∧ o.tape.entry = o.leaf.entry ∧
    o.leaf.count.toNat = o.tape.effects.length ∧ c.archive.digest o.tape = some o.leaf.digest ∧
    c.request.context = EffectFrame.segment (EffectSelection.batch o) c.ordinal

theorem captured {c raw s d} (ok : PaymentInput.admit c raw s = some d) : Captured c := by
  obtain ⟨wire,gate⟩ := (PaymentInput.exact_gate ..).mp ok
  obtain ⟨tx,_,next⟩ := Option.bind_eq_some_iff.mp wire
  obtain ⟨act,_,eq⟩ := Option.bind_eq_some_iff.mp next
  cases eq
  have prep := ((Bool.and_eq_true ..).mp gate.2.2.1.1.2).1
  have custody := ((Bool.and_eq_true ..).mp ((Bool.and_eq_true ..).mp prep).1).1
  obtain ⟨_,_,entry,src,count,digest,_⟩ := AuthenticatedExecution.origin custody
  obtain ⟨_,_,_,admitted,found,_,_,bound⟩ := (AuthenticatedExecution.prepared_iff ..).mp prep
  exact ⟨admitted,found,src,entry,count,digest,(EffectSelection.bounds bound).2.2⟩

def Submitted (q : Request) :=
  Captured (BundleSelection.canonical q.ctx) ∧ q.offered = q.ctx.selection.leaf ∧
    ∃ roots, BundleSelection.batch q.offered q.data roots =
      EffectSelection.batch (BundleSelection.canonical q.ctx).selection

theorem submitted {σ : Type} {f : VerifierReport.Event → σ}
    {v p h raw q calls a t d state}
    (verified : IteratorExecution.Verified v p h raw f q calls a t d state) : Submitted q := by
  have gate := verified.batch.admitted
  unfold IteratorBatch.payment at gate
  have pass := ((BundleAdmission.exact_gate _ _ _ _ _ _ _ _ _ _ _ _ _ a.input.mapped d).mp gate).1
  have found := captured pass
  have selected := verified.batch.bound.selection
  obtain ⟨r,_,rfl⟩ := Option.map_eq_some_iff.mp verified.prepared
  exact ⟨found,selected.sameLeaf,t.wire.roots,selected.sameBatch⟩

structure Bound (q : Request) (files : Store) (lim : Limits) (d : EffectTape.Data) : Prop where
  every : ArchiveJournal.Every q.ctx.archive files lim
  selected : CapturedArchive.entry q.ctx.archive q.ctx.index = some (q.offered,q.ctx.selection.tape)
  committed : Committed files lim q.ctx.selection.tape q.offered.digest d
  context : d.context = (q.ctx.block.source,q.offered.entry)
  count : q.offered.count.toNat = d.effects.length
  bare : q.data.tape = EffectTape.body d
  segment : ∃ roots, q.ctx.request.context =
    EffectFrame.segment (BundleSelection.batch q.offered q.data roots) q.ctx.ordinal
  unique : ∀ b i, q.ctx.request.context = EffectFrame.segment b i →
    i = q.ctx.ordinal ∧ EffectTape.read b.payload.tape = some d

theorem accepted {q files lim d} (read : EffectTape.read q.data.tape = some d)
    (pass : Submitted (ArchiveJournal.specialize q files lim)) : Bound q files lim d := by
  obtain ⟨⟨ok,atLeaf,src,entry,count,digest,ctx⟩,leaf,roots,same⟩ := pass
  have all := ArchiveJournal.every (a := q.ctx.archive) (files := files) (lim := lim) ok
  obtain ⟨u,linked⟩ := ArchiveJournal.committed (files := files) (lim := lim)
    (t := q.ctx.selection.tape) (h := q.ctx.selection.leaf.digest) digest
  have raw : q.data.tape = ArchiveJournal.bytes files q.ctx.selection.tape :=
    congrArg (fun b : EffectFrame.Batch => b.payload.tape) same
  have agree := linked.parsed
  rw [← raw,read] at agree
  obtain rfl := Option.some.inj agree
  have seg : q.ctx.request.context =
      EffectFrame.segment (BundleSelection.batch q.offered q.data roots) q.ctx.ordinal :=
    ctx.trans (congrArg (fun b => EffectFrame.segment b q.ctx.ordinal) same.symm)
  change q.offered = q.ctx.selection.leaf at leaf
  refine ⟨all,by rw [leaf];exact atLeaf,by rw [leaf];exact linked,?_,?_,
    (EffectTape.read_iff.mp read).2,⟨roots,seg⟩,?_⟩
  · rw [leaf,linked.context]
    exact Prod.ext src entry
  · rw [leaf]
    exact count.trans linked.length.symm
  · intro b i eq
    obtain ⟨rfl,rfl⟩ := EffectFrame.segment_eq (eq.symm.trans seg)
    exact ⟨rfl,read⟩

end
end Fastpq.Security.ArchiveBinding
