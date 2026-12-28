import FastpqEffectTape
import FastpqFundedAuthority

/-! Archive bytes by entry hash. The selected batch and the digest
calculation use the same lookup. Every admitted leaf must have a canonical
tape with the matching source, entry, ordinal, normalized rows and count.
The archive model supplies allocation identities and the manifest order. -/
namespace Fastpq.Security.ArchiveJournal
open SourceAdmission (Hash Leaf)
open NoritoProof (Bytes)
open IteratorExecution (Request)
open EffectSelection (Record)
open FundedTape (Limits)
open PaymentInput (Context)
set_option maxHeartbeats 1800000
set_option maxRecDepth 16384

abbrev Tape := SourceAdmission.Tape Record
abbrev Store := List (Hash × Bytes)

def fetch (files : Store) (t : Tape) := files.lookup t.entry.hash

def bytes (files : Store) (t : Tape) := (fetch files t).getD []

def digest (files : Store) (lim : Limits) (t : Tape) : Option Hash := do
  let raw ← fetch files t
  let d ← EffectTape.read raw
  if d.context ≠ (t.source,t.entry) then none else
    let o ← FundedTape.prepare d.effects lim
    if FundedOrigin.align d.effects o.rows t.effects then EffectTape.digest d else none

def archive (a : CapturedArchive.Archive Record) (files : Store) (lim : Limits) :=
  {a with digest := digest files lim}

def specialize (q : Request) (files : Store) (lim : Limits) : Request :=
  {q with ctx := {q.ctx with
    archive := archive q.ctx.archive files lim,
    selection := {q.ctx.selection with tapeBytes := bytes files}}}

theorem independent (q : Request) (files : Store) (lim : Limits)
    (encode : Tape → Bytes) (hash : Tape → Option Hash) :
    specialize {q with ctx := {q.ctx with
      selection := {q.ctx.selection with tapeBytes := encode},
      archive := {q.ctx.archive with digest := hash}}} files lim =
      specialize q files lim := rfl

def source (d : EffectTape.Data) :=
  EffectJournal.source EffectWire.frame (EffectContext.frame d.context) d.effects

structure Committed (files : Store) (lim : Limits) (t : Tape) (hash : Hash)
    (d : EffectTape.Data) : Prop where
  fetched : fetch files t = some (EffectTape.body d)
  parsed : EffectTape.read (bytes files t) = some d
  valid : EffectTape.Valid d
  context : d.context = (t.source,t.entry)
  rows : ∃ o, FundedTape.prepare d.effects lim = some o ∧
    FundedOrigin.Aligned d.effects o.rows t.effects
  length : d.effects.length = t.effects.length
  journal : ∃ j, EffectJournal.build EffectWire.frame (EffectContext.frame d.context) d.effects =
    some j ∧ j.context = EffectContext.frame d.context ∧ j.count.toNat = d.effects.length ∧
    EffectJournal.digest j = hash
  calculated : EffectTape.digest d = some hash
  exactHash : source d = hash

theorem committed {files lim t h} (ok : digest files lim t = some h) :
    ∃ d, Committed files lim t h d := by
  obtain ⟨raw,get,afterFetch⟩ := Option.bind_eq_some_iff.mp ok
  obtain ⟨d,read,checked⟩ := Option.bind_eq_some_iff.mp afterFetch
  obtain ⟨valid,rfl⟩ := EffectTape.read_iff.mp read
  split at checked
  · contradiction
  rename_i same
  obtain ⟨o,prep,done⟩ := Option.bind_eq_some_iff.mp checked
  split at done
  · rename_i linked
    have rows := FundedOrigin.aligned linked
    obtain ⟨j,built,ctx,count,eq,builtHash⟩ := EffectJournal.prepared EffectWire.frame
      (EffectContext.frame d.context) prep valid.1
    have exactHash : source d = h := Option.some.inj (builtHash.symm.trans done)
    exact ⟨d,get,by rw [bytes,get];exact read,valid,by simpa using same,
      ⟨o,prep,rows⟩,rows.1,⟨j,built,ctx,count,eq.trans exactHash⟩,done,exactHash⟩
  · contradiction

theorem unique {files lim t h k d e} (x : Committed files lim t h d)
    (y : Committed files lim t k e) : d = e ∧ h = k := by
  obtain rfl := Option.some.inj (x.parsed.symm.trans y.parsed)
  exact ⟨rfl,x.exactHash.symm.trans y.exactHash⟩

def Every (a : CapturedArchive.Archive Record) (files : Store) (lim : Limits) :=
  ∀ i l, a.leaves[i]? = some l →
    ∃ t d, CapturedArchive.entry a i = some (l,t) ∧ Committed files lim t l.digest d ∧
      t.source = l.source ∧ a.inventory[l.entryIndex.toNat]? = some t.entry ∧
      l.count.toNat = d.effects.length

theorem every {a files lim} (ok : CapturedArchive.admit (archive a files lim) = true) :
    Every a files lim := by
  intro i l found
  obtain ⟨t,pass⟩ := CapturedArchive.check_all _ ok i l found
  obtain ⟨_,_,_,inv,src,n,checked⟩ := CapturedArchive.check_spec _ _ _ _ pass
  obtain ⟨d,proof⟩ := committed (files := files) (lim := lim) (t := t) checked
  exact ⟨t,d,((CapturedArchive.check_iff ..).mp pass).2,proof,src,inv,n.trans proof.length.symm⟩

end Fastpq.Security.ArchiveJournal
