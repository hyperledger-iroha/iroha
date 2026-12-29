import FastpqTransitionMaterial
import FastpqTransitionSerial

/-! Close the producer side of a selected transfer. Leave the offered
statement bytes, compact context, signed input and candidate alone. The
source selection instead uses the transitions and roots derived from
the archive. Equality is checked on the payload before hashing. -/
namespace Fastpq.Security.TransitionReceipt
open IteratorExecution (Request)
open TransitionMaterial (build Product Made)
open TransitionStatement (Statement payload)
open SourceAdmission (Hash)
open EffectTape (Data)
open FundedLeaf (limbs)
set_option maxHeartbeats 2400000
set_option maxRecDepth 16384
noncomputable section

def origin (q : Request) (d : Data) (p : Product) : Request :=
  let s := build q.offered d p
  {q with ctx := {q.ctx with selection := {q.ctx.selection with
    inputs := s.inputs.inputs, oldRoot := limbs p.roots.oldRoot, newRoot := limbs p.roots.newRoot,
    intermediate := p.roots.intermediate.map limbs, ordering := s.ordering,
    rows := s.transitions.map TransitionWire.body}}}

def chain (p : Product) :=
  limbs p.roots.oldRoot :: (p.roots.intermediate.map limbs ++ [limbs p.roots.newRoot])

def Ports (c : PaymentInput.Context) (s : SmtFixedRows.Statement) :=
  (EffectSelection.chain c.selection)[c.ordinal.toNat]? = some s.roots.oldRoot ∧
    (EffectSelection.chain c.selection)[c.ordinal.toNat+1]? = some s.roots.newRoot ∧
    s.updates = EffectExecution.pair c.request.hash c.request.entry

theorem ports {c raw s d} (ok : PaymentInput.admit c raw s = some d) :
    Ports c s.fixed.statement := by
  obtain ⟨wire,gate⟩ := (PaymentInput.exact_gate ..).mp ok
  obtain ⟨tx,_,next⟩ := Option.bind_eq_some_iff.mp wire
  obtain ⟨act,_,eq⟩ := Option.bind_eq_some_iff.mp next
  cases eq
  obtain ⟨prep,transfer⟩ := (Bool.and_eq_true ..).mp gate.2.2.1.1.2
  have binding := (EffectSelection.binding_iff ..).mp ((Bool.and_eq_true ..).mp prep).2
  obtain ⟨_,matched,_⟩ := (TransferAdmission.gate_iff ..).mp transfer
  rw [matched.2.2.1]
  exact ⟨binding.2.2.2.2.2.2.2.1,binding.2.2.2.2.2.2.2.2.1,rfl⟩

theorem selected {σ : Type} {f : VerifierReport.Event → σ}
    {v bytes h raw q calls a t d state}
    (verified : IteratorExecution.Verified v bytes h raw f q calls a t d state) :
    Ports q.ctx q.candidate.source.fixed.statement := by
  have gate := verified.batch.admitted
  unfold IteratorBatch.payment at gate
  have pass := ((BundleAdmission.exact_gate _ _ _ _ _ _ _ _ _ _ _ _ _ a.input.mapped d).mp gate).1
  have seen := ports pass
  simp only [Ports,EffectSelection.chain,ManifestEvidence.install,BundleSelection.canonical,
    IteratorAdmission.context,LedgerReplay.install,IteratorAdmission.submission,
    BundleSelection.source,verified.candidate,verified.ctx] at seen
  exact seen

def batch (q : Request) (d : Data) (p : Product) :=
  BundleSelection.batch q.offered (payload (build q.offered d p)) p.roots.intermediate

structure Exact (q : Request) (d : Data) (p : Product) : Prop where
  offered : q.data = payload (build q.offered d p)
  parsed : TransitionStatement.read (EffectFrame.payload q.data) = some (build q.offered d p)
  context : q.ctx.request.context = EffectFrame.segment (batch q d p) q.ctx.ordinal
  unique : ∀ b i, q.ctx.request.context = EffectFrame.segment b i →
    i = q.ctx.ordinal ∧ b = batch q d p ∧
      TransitionStatement.read (EffectFrame.payload b.payload) = some (build q.offered d p)

private theorem reassemble (x y : EffectFrame.Payload) (inputs : x.inputs = y.inputs)
    (order : x.ordering = y.ordering) (rows : x.rows = y.rows) (inner : x.tape = y.tape) :
    x = y := by
  cases x;cases y
  simp only [EffectFrame.Payload.mk.injEq]
  exact ⟨inputs,order,rows,inner⟩

private theorem restored (rs : List Hash) :
    (rs.map limbs).map EffectSelection.rootBytes = rs := by
  induction rs with
  | nil => rfl
  | cons r rs ih => rw [List.map_cons,List.map_cons,EffectPublic.roundtrip,ih]

theorem exact_payload {q : Request} {d : Data} {p : Product} {files lim}
    (read : EffectTape.read q.data.tape = some d)
    (ok : ArchiveBinding.Submitted (ArchiveJournal.specialize (origin q d p) files lim)) :
    q.data = payload (build q.offered d p) ∧
      q.ctx.request.context = EffectFrame.segment (batch q d p) q.ctx.ordinal := by
  obtain ⟨captured,_,roots,same⟩ := ok
  have inputs : q.data.inputs = EffectSelection.publicBytes (origin q d p).ctx.selection :=
    congrArg (fun b : EffectFrame.Batch => b.payload.inputs) same
  rw [← EffectPublic.encoded,EffectPublic.ofOrigin] at inputs
  change q.data.inputs = EffectPublic.body
    ⟨SourceAdmission.expected q.offered,EffectSelection.rootBytes (limbs p.roots.oldRoot),
      EffectSelection.rootBytes (limbs p.roots.newRoot)⟩ at inputs
  rw [EffectPublic.roundtrip,EffectPublic.roundtrip] at inputs
  have order : q.data.ordering = (build q.offered d p).ordering :=
    congrArg (fun b : EffectFrame.Batch => b.payload.ordering) same
  have rows : q.data.rows = (build q.offered d p).transitions.map TransitionWire.body :=
    congrArg (fun b : EffectFrame.Batch => b.payload.rows) same
  have inner : q.data.tape = EffectTape.body d := (EffectTape.read_iff.mp read).2
  have eq : q.data = payload (build q.offered d p) :=
    reassemble q.data (payload (build q.offered d p)) inputs order rows inner
  have rs : roots = (p.roots.intermediate.map limbs).map EffectSelection.rootBytes :=
    congrArg EffectFrame.Batch.roots same
  rw [restored] at rs
  have ctx : q.ctx.request.context =
      EffectFrame.segment (BundleSelection.batch q.offered q.data roots) q.ctx.ordinal :=
    captured.2.2.2.2.2.2.trans (congrArg (fun b => EffectFrame.segment b q.ctx.ordinal) same.symm)
  rw [rs,eq] at ctx
  exact ⟨eq,ctx⟩

theorem exact_segment {q : Request} {d p files lim l updates}
    (made : Made q.offered d lim l updates p)
    (read : EffectTape.read q.data.tape = some d)
    (ok : ArchiveBinding.Submitted (ArchiveJournal.specialize (origin q d p) files lim)) :
    Exact q d p := by
  obtain ⟨eq,ctx⟩ := exact_payload (q := q) read ok
  have valid := TransitionMaterial.valid made (EffectTape.read_iff.mp read).1
  have parsed := TransitionStatement.read_iff.mpr ⟨valid,rfl⟩
  refine ⟨eq,by rw [eq];exact parsed,ctx,?_⟩
  intro b i same
  obtain ⟨he,hi⟩ := EffectFrame.segment_eq (same.symm.trans ctx)
  exact ⟨hi,he,by rw [he];exact parsed⟩

def Selected (q : Request) (d : Data) (p : Product) (b : FundedOrigin.Choice) :=
  let s := q.candidate.source.fixed.statement
  let xs := (build q.offered d p).transitions
  p.out = b.tape ∧
    (∀ initial : EffectExecution.State, TransitionSerial.Bound p.out p.roots
      (FundedHistory.initial (FundedTrace.trace p.out) initial)
      (FundedHistory.finish b.history initial)) ∧
    (chain p)[q.ctx.ordinal.toNat]? = some s.roots.oldRoot ∧
    (chain p)[q.ctx.ordinal.toNat+1]? = some s.roots.newRoot ∧
    ∀ leg : Fin 2, let j := TransitionRows.position d.effects b.effect.ordinal.toNat leg
      j < xs.length ∧ xs[j]? = some (TransitionRows.transition b.effect b.entry leg) ∧
      xs[j]?.map (fun x => TransitionRows.update x (TransitionRows.side b.entry leg).path) =
        some (s.updates leg)

theorem updates {q : Request} {d : Data} {p lim l max} {b : FundedOrigin.Choice}
    (made : Made q.offered d lim l max p)
    (full : FundedTape.prepare d.effects lim = some b.tape)
    (chron : FundedHistory.chronology (FundedTrace.trace b.tape) = some b.history)
    (effect : d.effects[q.ctx.ordinal.toNat]? = some b.effect)
    (entry : b.tape.rows[q.ctx.ordinal.toNat]? = some b.entry)
    (seen : Ports (FundedBinding.install (origin q d p) d.effects lim b).ctx
      q.candidate.source.fixed.statement) : Selected q d p b := by
  have eq := Option.some.inj (made.prepared.symm.trans full)
  refine ⟨eq,?_,seen.1,seen.2.1,?_⟩
  · intro initial
    have nz : d.effects ≠ [] := by
      intro h
      rw [h] at effect
      simp at effect
    rw [← eq] at chron
    obtain ⟨r,tree,rep⟩ := TransitionSerial.serial made.prepared nz chron initial
    rw [Option.some.inj (made.derived.symm.trans tree)]
    exact rep
  · intro leg
    have found := TransitionRows.at_ordinal full effect entry leg
    simp only [build,eq,seen.2.2]
    exact found

end
end Fastpq.Security.TransitionReceipt
