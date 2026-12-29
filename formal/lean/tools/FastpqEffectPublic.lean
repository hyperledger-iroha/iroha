import FastpqArchiveBinding
import Fastpq.Security.CompactFields

/-! Decode all six fields of FastpqPublicInputs, including the two roots
outside the ordinary source leaf. Match the four source fields through
the admission gate. Relate each root byte to the eight AIR words. -/
namespace Fastpq.Security.EffectPublic
open SourceAdmission (Inputs Hash Leaf)
open NoritoProof (Bytes)
open DecoderRefinement (writeLE little)
open StatementBinding (field wide)
open TransferWire (splitField split_append split_single fixed fixed_eq)
open EffectSelection (Origin rootBytes)
open IteratorExecution (Request)
set_option maxHeartbeats 1600000
set_option maxRecDepth 8192

structure Public where
  inputs : Inputs
  oldRoot : Hash
  newRoot : Hash
  deriving DecidableEq

def schema : Bytes := [197,35,149,35,178,192,45,221,108,171,193,34,157,35,101,115]

def body (p : Public) :=
  field p.inputs.dataSpace ++ wide p.inputs.slot.toNat ++
    field p.oldRoot.toList ++ field p.newRoot.toList ++
    field p.inputs.permissionRoot.toList ++ field p.inputs.txSetHash.toList

def frame (p : Public) := StatementBinding.frame schema (body p)

def unpack (raw : Bytes) : Public :=
  let d := splitField raw
  let s := splitField d.2
  let old := splitField s.2
  let new := splitField old.2
  let rest := splitField new.2
  ⟨⟨d.1,(little s.1).toUInt64,fixed 32 rest.1,fixed 32 (splitField rest.2).1⟩,
    fixed 32 old.1,fixed 32 new.1⟩

def read (raw : Bytes) : Option Public :=
  let p := unpack raw
  if p.inputs.dataSpace.length = 16 ∧ raw = body p then some p else none

theorem recover (p : Public) : unpack (body p) = p := by
  rcases p with ⟨⟨ds,s,perm,tx⟩,old,new⟩
  simp only [body,unpack,wide,List.append_assoc,split_append,split_single,fixed_eq,
    TransferWire.load 8 _ s.toNat_lt]
  simp [Nat.toUInt64]

theorem read_iff {raw p} : read raw = some p ↔
    p.inputs.dataSpace.length = 16 ∧ raw = body p := by
  constructor
  · simp only [read]
    split
    · intro eq
      rw [← Option.some.inj eq]
      assumption
    · simp
  · rintro ⟨valid,rfl⟩
    simp [read,recover,valid]

private theorem width {b : Bytes} {n : Nat} (h : b.length = n) (short : n < 128) :
    (field b).length = 1+n := by
  rw [field,List.length_append,NoritoProof.digits]
  simp only [h,short,↓reduceIte,List.length_singleton]

theorem size {p : Public} (widthDS : p.inputs.dataSpace.length = 16) :
    (body p).length = 158 ∧ (frame p).length = 198 := by
  have word (h : Hash) : (field h.toList).length = 33 :=
    width (n:=32) (by simp) (by decide)
  have len : (body p).length = 158 := by
    simp only [body,List.length_append,width widthDS (by decide),wide,
      width (TransferWire.written 8 p.inputs.slot.toNat) (by decide),word]
  exact ⟨len,by simp only [frame,StatementBinding.frame,StatementBinding.header,List.length_append,
    TransferWire.written,len];rfl⟩

theorem bytes (d : SmtFixedRows.Digest) :
    (rootBytes d).toList = StatementBinding.digest d := by
  simp [rootBytes]

theorem hash_eq {a b : SmtFixedRows.Digest} (same : rootBytes a = rootBytes b) : a = b :=
  StatementBinding.digest_eq (by rw [← bytes,← bytes,same])

theorem roundtrip (h : Hash) : rootBytes (FundedLeaf.limbs h) = h := by
  apply Vector.toList_inj.mp
  apply List.ext_getElem?
  intro i
  by_cases ok : i < 32
  · let j : Fin 8 := ⟨i/4,by omega⟩
    let bs := (h.toList.drop (4 * j.val)).take 4
    have len : bs.length = 4 := FundedLeaf.limb_width h j
    have packed := CompactFields.write_little bs
    rw [len] at packed
    have fit : little bs < 2^32 := packed.2
    have conv : (little bs).toUInt32.toNat = little bs := by
      rw [Nat.toUInt32,UInt32.toNat_ofNat',Nat.mod_eq_of_lt fit]
    rw [bytes,StatementBinding.digest,StatementBinding.digest_bytes _ ⟨i,ok⟩]
    change (writeLE 4 (little bs).toUInt32.toNat)[i%4]? = _
    rw [conv,packed.1]
    simp only [bs,List.getElem?_take,List.getElem?_drop,Nat.mod_lt i (by decide : 0<4),
      ↓reduceIte,j]
    rw [show 4*(i/4)+i%4 = i by omega]
  · rw [List.getElem?_eq_none (by rw [Vector.length_toList];omega),List.getElem?_eq_none (by rw [Vector.length_toList];omega)]

theorem limbs (d : SmtFixedRows.Digest) : FundedLeaf.limbs (rootBytes d) = d :=
  hash_eq (roundtrip _)

def ofOrigin (o : Origin) : Public := ⟨o.inputs,rootBytes o.oldRoot,rootBytes o.newRoot⟩

theorem encoded (o : Origin) : body (ofOrigin o) = EffectSelection.publicBytes o := by
  simp only [body,ofOrigin,bytes,EffectSelection.publicBytes]

def fromLeaf (l : Leaf) (old new : Hash) : Public := ⟨SourceAdmission.expected l,old,new⟩

theorem valid (l : Leaf) (old new : Hash) :
    read (body (fromLeaf l old new)) = some (fromLeaf l old new) :=
  read_iff.mpr ⟨(SourceAdmission.data_space l.entry.dataSpace).1,rfl⟩

def projected (q : Request) : Public :=
  fromLeaf q.offered (rootBytes q.ctx.selection.oldRoot) (rootBytes q.ctx.selection.newRoot)

theorem admitted {c raw s d} (ok : PaymentInput.admit c raw s = some d) :
    c.selection.inputs = SourceAdmission.expected c.selection.leaf := by
  obtain ⟨wire,gate⟩ := (PaymentInput.exact_gate ..).mp ok
  obtain ⟨tx,_,next⟩ := Option.bind_eq_some_iff.mp wire
  obtain ⟨act,_,eq⟩ := Option.bind_eq_some_iff.mp next
  cases eq
  have prep := ((Bool.and_eq_true ..).mp gate.2.2.1.1.2).1
  have binding := (EffectSelection.binding_iff ..).mp ((Bool.and_eq_true ..).mp prep).2
  exact binding.1.2.2.2.2.2.2.2.2

theorem selected {σ : Type} {f : VerifierReport.Event → σ}
    {v p h raw q calls a t d state}
    (verified : IteratorExecution.Verified v p h raw f q calls a t d state) :
    q.ctx.selection.inputs = SourceAdmission.expected q.offered ∧
    q.data.inputs = body (projected q) ∧ read q.data.inputs = some (projected q) := by
  have gate := verified.batch.admitted
  unfold IteratorBatch.payment at gate
  have pass := ((BundleAdmission.exact_gate _ _ _ _ _ _ _ _ _ _ _ _ _ a.input.mapped d).mp gate).1
  have good : a.input.ctx.selection.inputs = SourceAdmission.expected a.input.ctx.selection.leaf :=
    by have same := admitted pass;exact same
  rw [verified.ctx] at good
  obtain ⟨_,leaf,roots,batch⟩ := ArchiveBinding.submitted verified
  rw [← leaf] at good
  have same : q.data.inputs = EffectSelection.publicBytes q.ctx.selection :=
    congrArg (fun b : EffectFrame.Batch => b.payload.inputs) batch
  rw [← encoded,ofOrigin,good] at same
  exact ⟨good,same,by rw [same];exact valid ..⟩

end Fastpq.Security.EffectPublic
