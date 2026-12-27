import FastpqIteratorMemory
import FastpqIteratorWire
import FastpqLedgerSource
import FastpqBundleSelection

/-! Recover the selected effect call from an outer frame and a history of
published carriers. Neither the journal, the membership index, the ordinal
register nor the proof slice is supplied to the gate by the submitter.
The allocation contract describes placement of the initialized regions.
TODO: derive this layout, the prepared batch, the sealed carriers and the
starting world from the production allocator and node execution. -/
namespace Fastpq.Security.IteratorAdmission
open NoritoProof (Bytes)
open Link.NativeLoading (placement)
open LedgerHistory (Block Fresh retained signed index)
open IteratorWire (Bundle Limits preflight Ready encode)
open IteratorMemory (Layout LayoutOK array)
open BundleSelection (batch canonical source)
open AuthenticatedExecution (Evidence)
set_option maxRecDepth 16384
set_option maxHeartbeats 1400000

structure Input where
  bytes : Bytes
  policy : Limits
  limits : Codegen.Segment
  offered : SourceAdmission.Leaf
  data : EffectFrame.Payload
  initial : ReturnBytes.Memory
  layout : Layout
  actions : List LedgerReplay.Action
  ctx : PaymentInput.Context
  signedBytes : Bytes
  candidate : Implementation.Submission
  position : Nat
  slide : UInt64
  mapped : placement slide
  allocated : ∀ w, preflight .effect policy limits offered.count.toNat bytes = some w →
    LayoutOK layout w.frames limits

structure Prepared where
  blocks : List Block
  lookup : PaymentOrigin.Index
  wire : Bundle
  args : BundleCall.Input UInt64

def memory (u : Input) (w : Bundle) :=
  IteratorMemory.install u.initial u.layout w.frames u.limits

def prepare (u : Input) : Option Prepared := do
  let s ← LedgerSource.replay u.actions
  let w ← preflight .effect u.policy u.limits u.offered.count.toNat u.bytes
  let x ← IteratorFrames.registers (memory u w) u.layout.outer u.position
  return ⟨s.1,s.2,w,x⟩

def context (u : Input) (t : Prepared) := LedgerReplay.install t.blocks u.ctx

def submission (u : Input) (t : Prepared) :=
  BundleSelection.source u.candidate t.args (BundleSelection.batch u.offered u.data t.wire.roots)

theorem prepared (u : Input) (t : Prepared) :
    prepare u = some t ↔
    LedgerSource.replay u.actions = some (t.blocks,t.lookup) ∧
    preflight .effect u.policy u.limits u.offered.count.toNat u.bytes = some t.wire ∧
    IteratorFrames.registers (memory u t.wire) u.layout.outer u.position = some t.args := by
  constructor
  · intro ok
    obtain ⟨⟨bs,k⟩,a,b⟩ := Option.bind_eq_some_iff.mp ok
    obtain ⟨w,c,d⟩ := Option.bind_eq_some_iff.mp b
    obtain ⟨x,e,f⟩ := Option.bind_eq_some_iff.mp d
    cases f
    exact ⟨a,c,e⟩
  · rintro ⟨past,read,issue⟩
    simp only [prepare,past,bind,Option.bind_some,read,issue]
    <;> rfl

variable {u : Input} {t : Prepared}

theorem stored (ok : prepare u = some t) :
    IteratorFrames.Stored (memory u t.wire) u.layout.outer (array u.layout t.wire.frames)
      t.wire.frames u.limits :=
  IteratorMemory.recovered _ _ _ _ (u.allocated _ ((prepared ..).mp ok).2.1)

structure Issued (u : Input) (t : Prepared) : Prop where
  canonicalWire : u.bytes = encode .effect t.wire
  limits : Ready .effect u.policy u.limits u.offered.count.toNat t.wire
  live : u.position < t.wire.frames.length
  register : t.args.ordinal.toNat = u.position
  address : t.args.frame.toNat = u.layout.base + 24*u.position
  proof : ∃ bs, t.wire.frames[u.position]? = some bs ∧
    BundleVerify.enter .effect u.slide t.args (memory u t.wire) = some (bs,u.limits)

theorem issued (ok : prepare u = some t) : Issued u t := by
  obtain ⟨_,read,args⟩ := (prepared ..).mp ok
  obtain ⟨_,enc,ready⟩ := (IteratorWire.admitted ..).mp read
  obtain ⟨pos,num,ptr,bs,get,sup⟩ := IteratorFrames.position (stored ok) args
  exact ⟨enc,ready,pos,num,ptr,bs,get,BundleVerify.read .effect u.slide u.mapped sup⟩

structure Bound (u : Input) (t : Prepared) (d : Evidence) : Prop extends Issued u t where
  replay : LedgerSource.replay u.actions = some (t.blocks,t.lookup)
  indexed : t.lookup = index t.blocks
  unused : Fresh (LedgerHistory.retained t.blocks u.ctx.origin.origin.replacing) (signed d.tx.payloadBytes)
  selection : BundleSelection.Bound (context u t) t.args u.offered
    (BundleSelection.batch u.offered u.data t.wire.roots) d
  ordinal : d.ordinal.toNat = u.position
  count : u.position < u.offered.count.toNat

theorem bound {d : Evidence} (ok : prepare u = some t)
    (gate : PaymentInput.admit (ManifestEvidence.install (canonical (context u t)))
      u.signedBytes (submission u t).source = some d) :
    Bound u t d := by
  have p := issued ok
  have hit := ((prepared ..).mp ok).1
  have sel := BundleSelection.selected u.candidate u.slide t.args (context u t)
    u.signedBytes u.offered u.data t.wire.roots u.mapped gate
  obtain ⟨idx,fresh⟩ := LedgerSource.fresh
    (c := ManifestEvidence.install (canonical u.ctx)) hit gate
  exact ⟨p,hit,idx,fresh,sel,by rw [sel.evidence,← sel.number,p.register],
    by rw [← p.register]; exact sel.range⟩

end Fastpq.Security.IteratorAdmission
